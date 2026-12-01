//! No Tauri Builder, GTK initialization, window, or display. The same journaled
//! catalog, download state machine, verifier and engine as the desktop app.
use crate::{
    catalog, commands,
    download::{DlState, DownloadManager, StartRequest},
    egress::Journal,
    engine::{
        EngineEvent, GenMessage, GenerateOutcome, GenerateRequest, LoadRequest, RecordingSink,
    },
    net::Net,
    paths::{self, Dirs},
    verify::{self, Verdict},
};
use std::{
    path::PathBuf,
    sync::{atomic::AtomicBool, Arc},
    time::{Duration, Instant},
};

const HELP: &str = "hbay-desktop [--data-dir PATH] catalog [QUERY]
hbay-desktop [--data-dir PATH] download ARTIFACT_ID [EXACT_FILE]
hbay-desktop [--data-dir PATH] prompt MODEL_PATH --sha256 SHA --prompt TEXT [--max-tokens N]
Linux AppImage (no FUSE, display or desktop libraries needed):
  ./The.Hugging.Bay_<version>_amd64.AppImage --appimage-extract-and-run --headless <same arguments>
Catalog/download print JSON; prompt prints a direct answer (Qwen3 thinking is disabled).
Diagnostics/timing go to stderr.
The SHA is mandatory before inference. No requests send the prompt off-device.";

#[derive(Debug, PartialEq)]
enum Command {
    Catalog(Option<String>),
    Download(String, Option<String>),
    Prompt {
        path: PathBuf,
        sha: String,
        text: String,
        max_tokens: u32,
    },
}

fn parse(args: &[String]) -> Result<(Option<PathBuf>, Command), String> {
    let mut a = args;
    let data = if a.first().map(String::as_str) == Some("--data-dir") {
        let p = a.get(1).ok_or("--data-dir needs a path")?;
        a = &a[2..];
        Some(PathBuf::from(p))
    } else {
        None
    };
    let cmd = match a.first().map(String::as_str) {
        Some("catalog") if a.len() <= 2 => Command::Catalog(a.get(1).cloned()),
        Some("download") if (2..=3).contains(&a.len()) => {
            Command::Download(a[1].clone(), a.get(2).cloned())
        }
        Some("prompt") if a.len() >= 2 => {
            let (mut sha, mut text, mut max_tokens) = (None, None, 96);
            let mut pairs = a[2..].chunks_exact(2);
            for pair in &mut pairs {
                match pair[0].as_str() {
                    "--sha256" if sha.is_none() => sha = Some(pair[1].clone()),
                    "--prompt" if text.is_none() => text = Some(pair[1].clone()),
                    "--max-tokens" => {
                        max_tokens = pair[1]
                            .parse::<u32>()
                            .ok()
                            .filter(|n| (1..=4096).contains(n))
                            .ok_or("max-tokens must be 1..4096")?
                    }
                    _ => return Err(format!("unknown or duplicate option: {}", pair[0])),
                }
            }
            if !pairs.remainder().is_empty() {
                return Err("option needs a value".into());
            }
            let sha = sha
                .filter(|s| s.len() == 64 && s.bytes().all(|c| c.is_ascii_hexdigit()))
                .ok_or("--sha256 needs 64 hex digits")?;
            let text = text
                .filter(|s| !s.trim().is_empty())
                .ok_or("--prompt needs text")?;
            Command::Prompt {
                path: PathBuf::from(&a[1]),
                sha,
                text,
                max_tokens,
            }
        }
        _ => return Err(HELP.into()),
    };
    Ok((data, cmd))
}

/// Why a download was refused, in words a script can log. Never an empty list.
fn download_refusal(plan: &catalog::ServeCheck) -> String {
    let source = plan.source_plan.as_ref();
    let text = |key: &str| source.and_then(|v| v.get(key)).and_then(|v| v.as_str()).filter(|s| !s.is_empty()).map(str::to_owned);
    let detail = if !plan.reason_codes.is_empty() { plan.reason_codes.join(", ") }
        else { text("reason").or_else(|| text("serveExplanation")).unwrap_or_else(|| "the server gave no reason".into()) };
    match plan.state.as_str() {
        "unknown" => format!("download readiness unknown (server busy, stale or degraded): {detail}; try again later"),
        state => format!("download not ready ({state}): {detail}"),
    }
}

pub fn main(args: Vec<String>) -> i32 {
    if args.is_empty() || args.iter().any(|a| a == "--help" || a == "-h") {
        println!("{HELP}");
        return 0;
    }
    // Review-only: a real split across two computers (cluster/split_bench.rs). Never in a release build.

    let result = (|| {
        let (data, cmd) = parse(&args)?;
        let data = match data {
            Some(p) => p,
            None => paths::headless_data_dir()?,
        };
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .map_err(|e| e.to_string())?;
        runtime.block_on(execute(Dirs::new(data), cmd))
    })();
    match result {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("hbay-desktop: {e}");
            1
        }
    }
}

async fn execute(dirs: Dirs, cmd: Command) -> Result<(), String> {
    std::fs::create_dir_all(&dirs.data).map_err(|e| e.to_string())?;
    let net = Net::new(Journal::new(dirs.egress_file()));
    let t0 = Instant::now();
    match cmd {
        Command::Catalog(query) => {
            let cat = catalog::fetch_catalog(&net, query.as_deref())
                .await
                .map_err(|e| e.to_string())?;
            println!(
                "{}",
                serde_json::to_string(&cat).map_err(|e| e.to_string())?
            );
            eprintln!("catalog_ms={}", t0.elapsed().as_millis());
        }
        Command::Download(id, name) => {
            // An "unknown" answer (server busy, stale or degraded) is not a
            // refusal: check again a few times, like the app's Retry, before failing.
            let mut attempt = 0;
            let plan = loop {
                let plan = catalog::serve_check(&net, &id, |_| {})
                    .await
                    .map_err(|e| e.to_string())?;
                if plan.download_ready || plan.state != "unknown" || attempt == 3 { break plan; }
                attempt += 1;
                eprintln!("download readiness unknown; checking again ({attempt}/3)");
                tokio::time::sleep(Duration::from_secs(5 * attempt)).await;
            };
            if !plan.download_ready {
                return Err(download_refusal(&plan));
            }
            let file = match name {
                Some(n) => plan.files.iter().find(|f| f.path == n).cloned(),
                None => plan.default_file,
            }
            .ok_or("GGUF file not found in download plan")?;
            if !file.format.eq_ignore_ascii_case("gguf") {
                return Err("expected a GGUF model".into());
            }
            let sha = file.sha256.clone().ok_or("no published SHA-256")?;
            let mgr = DownloadManager::new(
                net,
                dirs.downloads_file(),
                dirs.default_models_dir(),
                Arc::new(|_| {}),
            );
            let job = mgr.start(StartRequest {
                program_id: id.clone(),
                name: id,
                file_name: file.path,
                url: file.download_url.ok_or("no ready download URL")?,
                expected_sha256: Some(sha.clone()),
                expected_size: Some(file.size_bytes),
                handoff: false,
                new_version: false,
                license_label: plan.license_label,
                scan_flagged: file.scan_flagged,
            });
            loop {
                let j = mgr.get(&job.id).ok_or("download disappeared")?;
                if j.state == DlState::Ready {
                    // Re-read final bytes too: a failed rename must never be reported as success.
                    let result = verify::check_file(
                        std::path::Path::new(&j.final_path),
                        Some(&sha),
                        |_, _| {},
                    );
                    if result.verdict != Verdict::Matched {
                        return Err("final model failed SHA-256 verification".into());
                    }
                    println!(
                        "{}",
                        serde_json::json!({"path": j.final_path, "sha256": result.actual_sha256,
                        "bytes": result.bytes_hashed, "verified": true, "elapsedMs": t0.elapsed().as_millis()})
                    );
                    break;
                }
                if !j.state.is_active() && j.state != DlState::Queued {
                    return Err(format!("download {:?}: {:?}", j.state, j.fail_reason));
                }
                if t0.elapsed() > Duration::from_secs(1200) {
                    mgr.pause(&job.id);
                    return Err("download timed out after 1200 seconds; partial bytes kept".into());
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        }
        Command::Prompt {
            path,
            sha,
            text,
            max_tokens,
        } => {
            let result = verify::check_file(&path, Some(&sha), |_, _| {});
            if result.verdict != Verdict::Matched {
                return Err("model SHA-256 did not match; inference refused".into());
            }
            let verified_ms = t0.elapsed().as_millis();
            // Same measured CPU-vs-GPU choice as the app: benchmark once per
            // machine and model size, then reuse the cached choice.
            crate::engine::backend_choice::set_cache_dir(dirs.data.clone());
            let mut engine = commands::build_engine();
            let sink = Arc::new(RecordingSink::default());
            let flag = AtomicBool::new(false);
            let loaded = engine
                .load(
                    &LoadRequest {
                        model_id: "headless".into(),
                        model_name: "headless".into(),
                        path: path.to_string_lossy().into(), expected_sha256: Some(sha.to_string()),
                    },
                    sink.clone(),
                    &flag,
                )
                .map_err(|e| e.to_string())?;
            let gen_start = Instant::now();
            let outcome = engine
                .generate(
                    &GenerateRequest { images: vec![], local_only: false,
                        chat_id: "headless".into(),
                        message_id: "answer".into(),
                        messages: vec![GenMessage {
                            role: "system".into(),
                            content: "/no_think".into(),
                        }, GenMessage {
                            role: "user".into(),
                            content: text,
                        }],
                        max_tokens,
                        deterministic: false,
                    },
                    sink.clone(),
                    &flag,
                )
                .map_err(|e| e.to_string())?;
            engine.unload();
            let answer: String = sink
                .snapshot()
                .into_iter()
                .filter_map(|e| match e {
                    EngineEvent::Token { text, .. } => Some(text),
                    _ => None,
                })
                .collect();
            if answer.trim().is_empty() {
                return Err("engine produced no answer".into());
            }
            let length_limited = matches!(&outcome, GenerateOutcome::LengthLimited { .. });
            let (GenerateOutcome::Complete { tokens, first_token_ms, .. } | GenerateOutcome::LengthLimited { tokens, first_token_ms, .. }) = outcome
            else {
                return Err("generation stopped".into());
            };
            println!("{answer}");
            if length_limited { eprintln!("Stopped at the length limit. This answer is incomplete."); }
            eprintln!(
                "{}",
                serde_json::json!({"verifyMs": verified_ms, "loadMs": loaded.load_ms,
                "generateMs": gen_start.elapsed().as_millis(), "elapsedMs": t0.elapsed().as_millis(),
                "tokens": tokens, "lengthLimited":length_limited, "firstTokenMs": first_token_ms, "device": loaded.device,
                "cpuFasterThanGpu": crate::engine::backend_choice::engine_backend_note().cpu_faster_than_gpu})
            );
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn args(s: &[&str]) -> Vec<String> {
        s.iter().map(|s| s.to_string()).collect()
    }
    #[test]
    fn download_refusals_are_never_an_empty_list() {
        let mut unknown = catalog::parse_download_plan(r#"{"artifactId":"a","degraded":true,"serve":{"downloadReady":true,"degraded":true},"files":[]}"#).unwrap();
        assert_eq!(unknown.state, "unknown");
        let msg = download_refusal(&unknown);
        assert!(msg.contains("readiness unknown") && msg.contains("DOWNLOAD_CHECK_UNAVAILABLE"), "{msg}");
        // Even an older response with neither codes nor explanation stays useful.
        unknown.reason_codes.clear();
        assert!(download_refusal(&unknown).contains("no reason"));
        let blocked = catalog::parse_download_plan(r#"{"artifactId":"a","reason":"Not mirrored yet.","serve":{"downloadReady":false},"files":[]}"#).unwrap();
        assert_eq!(download_refusal(&blocked), "download not ready (blocked): Not mirrored yet.");
    }

    #[test]
    fn prompts_require_a_fingerprint_and_nonempty_text() {
        assert!(parse(&args(&["prompt", "m.gguf", "--prompt", "Hi"])).is_err());
        assert!(parse(&args(&[
            "prompt", "m.gguf", "--sha256", "bad", "--prompt", "Hi"
        ]))
        .is_err());
        assert!(parse(&args(&["catalog", "qwen", "unexpected"])).is_err());
        let sha = "a".repeat(64);
        assert!(parse(&args(&[
            "prompt",
            "m.gguf",
            "--sha256",
            &sha,
            "--prompt",
            "Hi",
            "--max-tokens",
            "96"
        ]))
        .is_ok());
    }
    #[tokio::test]
    async fn mismatched_model_is_refused_before_loading() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("m.gguf");
        std::fs::write(&path, b"not a model").unwrap();
        let e = execute(
            Dirs::new(tmp.path().to_path_buf()),
            Command::Prompt {
                path,
                sha: "0".repeat(64),
                text: "Hi".into(),
                max_tokens: 1,
            },
        )
        .await
        .unwrap_err();
        assert!(e.contains("inference refused"));
    }
}

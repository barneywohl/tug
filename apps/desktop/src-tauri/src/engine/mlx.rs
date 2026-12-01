//! Managed MLX-LM adapter. No path/suffix based runtime selection or installer.
//! The caller must hold a store lease and supply planner-bound snapshot identity
//! and a release-trusted runtime manifest digest for the whole child lifetime.
use super::*;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::Ordering;
use std::sync::mpsc::{sync_channel, Receiver, RecvTimeoutError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

const FRAME: usize = 65536;
const QUEUE: usize = 8;
const SIDECAR: &str = include_str!("../../../../../packages/mlx-runtime/sidecar.py");
/// `sidecar.py` imports its sibling `stops` module, but the sidecar runs as
/// `python -I -c <source>` (no script directory on sys.path). Register the
/// embedded module before the sidecar's own imports run.
const STOPS: &str = include_str!("../../../../../packages/mlx-runtime/stops.py");
const STOPS_PRELUDE: &str = "import os as _hb_os, sys as _hb_sys, types as _hb_types\n_hb_stops = _hb_types.ModuleType('stops')\nexec(compile(_hb_os.environ.pop('HB_STOPS_SOURCE', ''), 'stops.py', 'exec'), _hb_stops.__dict__)\n_hb_sys.modules['stops'] = _hb_stops\ndel _hb_os, _hb_sys, _hb_types, _hb_stops\n";

fn sidecar_script() -> String {
    format!("{STOPS_PRELUDE}{SIDECAR}")
}

#[derive(Clone)]
pub struct MlxInstall {
    pub root: PathBuf,
    /// Pin from trusted installed-runtime metadata, never from the model repo.
    pub manifest_sha256: String,
}

#[derive(Clone)]
pub struct MlxSnapshot {
    pub path: PathBuf,
    pub manifest: PathBuf,
    pub manifest_sha256: String,
    pub revision: String,
    pub task: String,
}

pub(crate) fn hash_file(path: &Path, cancel: &AtomicBool) -> Result<String, String> {
    let mut file = fs::File::open(path).map_err(|_| "runtime_missing")?;
    let mut hash = Sha256::new();
    let mut buffer = [0; 65536];
    loop {
        if cancel.load(Ordering::SeqCst) {
            return Err("cancelled".into());
        }
        let n = file.read(&mut buffer).map_err(|_| "runtime_corrupt")?;
        if n == 0 {
            break;
        }
        hash.update(&buffer[..n]);
    }
    Ok(hex::encode(hash.finalize()))
}

fn regular(path: &Path) -> bool {
    fs::symlink_metadata(path)
        .map(|m| m.file_type().is_file())
        .unwrap_or(false)
}

impl MlxInstall {
    /// Candidate capability only: Ready still requires a successful engine load.
    pub fn capabilities(&self) -> Value {
        let os = sysinfo::System::os_version().unwrap_or_default();
        let major = os
            .split('.')
            .next()
            .and_then(|s| s.parse::<u32>().ok())
            .unwrap_or(0);
        let reason = if !cfg!(all(target_os = "macos", target_arch = "aarch64")) || major < 14 {
            Some("unsupported_platform".to_string())
        } else {
            self.verify(&AtomicBool::new(false)).err()
        };
        json!({"id":"mlx-lm","version":"0.32.0","buildDigest":self.manifest_sha256,
            "available":reason.is_none(),"reason":reason,"platform":"macos-arm64","minimumOs":"14.0","abi":"cp311",
            "artifactFormats":["mlx-snapshot"],"tasks":["text-generation"],"inputModalities":["text"],
            "chatArchitectures":["qwen2","qwen3","llama","gemma3_text","gemma3","phi3"],"quantization":{"bits":4,"groupSize":64,"mode":"affine"},
            "contextTokens":4096,"maximumSnapshotBytes":4_000_000_000u64,"evidence":"pinned-package-and-local-integrity"})
    }

    pub fn verify(&self, cancel: &AtomicBool) -> Result<PathBuf, String> {
        if !self.root.is_absolute()
            || fs::symlink_metadata(&self.root)
                .map(|m| !m.is_dir() || m.file_type().is_symlink())
                .unwrap_or(true)
        {
            return Err("runtime_missing".into());
        }
        let manifest = self.root.join("runtime.json");
        if !regular(&manifest)
            || fs::metadata(&manifest)
                .map(|m| m.len() > 4 * 1024 * 1024)
                .unwrap_or(true)
            || hash_file(&manifest, cancel)? != self.manifest_sha256
        {
            return Err("runtime_manifest_corrupt".into());
        }
        let value: Value =
            serde_json::from_slice(&fs::read(&manifest).map_err(|_| "runtime_missing")?)
                .map_err(|_| "runtime_manifest_invalid")?;
        let files = value["files"]
            .as_object()
            .ok_or("runtime_manifest_invalid")?;
        if value["schema"] != "hugging-bay.mlx-runtime.v1"
            || files.is_empty()
            || files.len() > 20000
            || !files.contains_key("bin/python3")
        {
            return Err("runtime_manifest_invalid".into());
        }
        // Check both inventory and closure so an unlisted .pth/module cannot run.
        let mut pending = vec![self.root.clone()];
        let mut actual = 0;
        let mut entries = 0;
        let mut total_bytes = 0u64;
        while let Some(dir) = pending.pop() {
            for entry in fs::read_dir(dir).map_err(|_| "runtime_missing")? {
                entries += 1;
                if entries > 40000 {
                    return Err("runtime_entry_limit".into());
                }
                let entry = entry.map_err(|_| "runtime_corrupt")?;
                let kind = entry.file_type().map_err(|_| "runtime_corrupt")?;
                let path = entry.path();
                if kind.is_dir() {
                    pending.push(path);
                    continue;
                }
                if !kind.is_file() {
                    return Err("runtime_symlink".into());
                }
                total_bytes = total_bytes
                    .saturating_add(entry.metadata().map_err(|_| "runtime_corrupt")?.len());
                if total_bytes > 2_000_000_000 {
                    return Err("runtime_size_limit".into());
                }
                if path == manifest {
                    continue;
                }
                let relative = path.strip_prefix(&self.root).map_err(|_| "runtime_path")?;
                if relative
                    .components()
                    .any(|p| !matches!(p, Component::Normal(_)))
                {
                    return Err("runtime_path".into());
                }
                let name = relative.to_str().ok_or("runtime_path")?;
                let wanted = files
                    .get(name)
                    .and_then(Value::as_str)
                    .ok_or("runtime_unlisted_file")?;
                if hash_file(&path, cancel)? != wanted {
                    return Err("runtime_corrupt".into());
                }
                actual += 1;
            }
        }
        if actual != files.len() {
            return Err("runtime_incomplete".into());
        }
        Ok(self.root.join("bin/python3"))
    }
}

struct Process {
    child: Child,
    input: Option<ChildStdin>,
    events: Option<Receiver<Result<Value, String>>>,
    reader: Option<JoinHandle<()>>,
}

impl Process {
    fn spawn(python: &Path, script: &str, directory: &Path) -> Result<Self, String> {
        let mut child = Command::new(python)
            .args(["-I", "-B", "-u", "-c", script])
            .env_clear()
            .env("HF_HUB_OFFLINE", "1")
            .env("TRANSFORMERS_OFFLINE", "1")
            .env("HB_STOPS_SOURCE", STOPS)
            .current_dir(directory)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| "sidecar_start_failed")?;
        let input = child.stdin.take();
        let output = child.stdout.take().ok_or("sidecar_pipe_failed")?;
        let (tx, rx) = sync_channel(QUEUE);
        let reader = std::thread::spawn(move || {
            let mut reader = BufReader::new(output);
            loop {
                let mut bytes = Vec::new();
                let count = reader
                    .by_ref()
                    .take((FRAME + 1) as u64)
                    .read_until(b'\n', &mut bytes);
                let event = match count {
                    Ok(0) => Err("sidecar_exited".into()),
                    Ok(n) if n <= FRAME && bytes.ends_with(b"\n") => {
                        serde_json::from_slice::<Value>(&bytes)
                            .map_err(|_| "invalid_frame".into())
                            .and_then(|v| {
                                if v["v"] == 1 && v["type"].is_string() {
                                    Ok(v)
                                } else {
                                    Err("invalid_frame".into())
                                }
                            })
                    }
                    _ => Err("frame_limit".into()),
                };
                let failed = event.is_err();
                if tx.send(event).is_err() || failed {
                    break;
                }
            }
        });
        Ok(Self {
            child,
            input,
            events: Some(rx),
            reader: Some(reader),
        })
    }

    fn write(&mut self, value: Value, cancel: &AtomicBool) -> Result<(), String> {
        let mut bytes = serde_json::to_vec(&value).map_err(|_| "invalid_request")?;
        bytes.push(b'\n');
        if bytes.len() > FRAME {
            return Err("frame_limit".into());
        }
        let mut input = self.input.take().ok_or("sidecar_closed")?;
        // A pipe write may block. Put it on a bounded, owned writer and kill/reap
        // on timeout/cancellation, which closes the read end and releases it.
        let (tx, rx) = sync_channel(1);
        let writer = std::thread::spawn(move || {
            let result = input.write_all(&bytes).and_then(|_| input.flush());
            let _ = tx.send((input, result));
        });
        let start = Instant::now();
        let result = loop {
            if cancel.load(Ordering::SeqCst) || start.elapsed() > Duration::from_secs(5) {
                let _ = self.child.kill();
                let _ = self.child.wait();
                break Err(if cancel.load(Ordering::SeqCst) {
                    "cancelled"
                } else {
                    "write_timeout"
                }
                .into());
            }
            match rx.recv_timeout(Duration::from_millis(25)) {
                Ok((input, result)) => {
                    self.input = Some(input);
                    break result.map_err(|_| "sidecar_closed".into());
                }
                Err(RecvTimeoutError::Timeout) => (),
                Err(_) => break Err("sidecar_closed".into()),
            }
        };
        let _ = writer.join();
        result
    }

    fn next(&self, cancel: &AtomicBool, deadline: Instant) -> Result<Value, String> {
        loop {
            if cancel.load(Ordering::SeqCst) {
                return Err("cancelled".into());
            }
            if Instant::now() >= deadline {
                return Err("sidecar_timeout".into());
            }
            match self
                .events
                .as_ref()
                .ok_or("sidecar_closed")?
                .recv_timeout(Duration::from_millis(25))
            {
                Ok(value) => return value,
                Err(RecvTimeoutError::Timeout) => (),
                Err(_) => return Err("sidecar_exited".into()),
            }
        }
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        self.input.take();
        self.events.take(); // Release a reader blocked on the bounded queue.
        if let Some(reader) = self.reader.take() {
            let _ = reader.join();
        }
    }
}

pub struct MlxEngine {
    install: MlxInstall,
    snapshot: MlxSnapshot,
    process: Option<Process>,
    state: EngineStatus,
    pub(crate) measurements: Value,
}

impl MlxEngine {
    pub fn new(install: MlxInstall, snapshot: MlxSnapshot) -> Self {
        Self {
            install,
            snapshot,
            process: None,
            state: EngineStatus::idle("mlx-lm"),
            measurements: Value::Null,
        }
    }

    fn load_inner(
        &mut self,
        req: &LoadRequest,
        sink: Arc<dyn EngineSink>,
        cancel: &AtomicBool,
    ) -> Result<Loaded, String> {
        self.unload();
        if !cfg!(all(target_os = "macos", target_arch = "aarch64")) {
            return Err("unsupported_platform".into());
        }
        if Path::new(&req.path) != self.snapshot.path {
            return Err("snapshot_identity_mismatch".into());
        }
        let start = Instant::now();
        let python = self.install.verify(cancel)?;
        let mut process = Process::spawn(&python, &sidecar_script(), &self.install.root)?;
        process.write(json!({"v":1,"type":"load","path":self.snapshot.path,"manifest":self.snapshot.manifest,
            "manifestSha256":self.snapshot.manifest_sha256,"revision":self.snapshot.revision,"task":self.snapshot.task,"artifactId":req.model_id}), cancel)?;
        self.measurements = Self::await_loaded(&process, req, sink, cancel, start)?;
        if cancel.load(Ordering::SeqCst) {
            return Err("cancelled".into());
        }
        self.process = Some(process);
        self.state = EngineStatus {
            context_tokens: Some(4096),
            engine: "mlx-lm".into(),
            state: EngineStateKind::Ready,
            model_id: Some(req.model_id.clone()),
            model_name: Some(req.model_name.clone()),
            device: Some(Device::Gpu),
            gpu_expected: true,
        };
        // MLX has no llama.cpp layer-offload count. Zero is deliberately not an invented measurement.
        Ok(Loaded {
            device: Device::Gpu,
            gpu_layers: 0,
            gpu_expected: true,
            load_ms: start.elapsed().as_millis() as u64,
        })
    }

    fn await_loaded(
        process: &Process,
        req: &LoadRequest,
        sink: Arc<dyn EngineSink>,
        cancel: &AtomicBool,
        start: Instant,
    ) -> Result<Value, String> {
        let mut phase = 0;
        let mut previous_bytes = 0;
        let mut total_bytes = None;
        let mut events = 0;
        let ready = loop {
            let event = process.next(cancel, start + Duration::from_secs(120))?;
            events += 1;
            if events > 132 {
                return Err("load_event_limit".into());
            }
            match event["type"].as_str() {
                Some("loadPhase") if phase == 0 && event["phase"] == "verifying" => {
                    phase = 1;
                    sink.emit(EngineEvent::LoadPhase {
                        model_id: req.model_id.clone(),
                        phase: LoadPhase::LoadingFile,
                    });
                }
                Some("loadProgress") if phase == 1 => {
                    let bytes = event["bytes"].as_u64().ok_or("invalid_progress")?;
                    let total = event["total"].as_u64().ok_or("invalid_progress")?;
                    if bytes <= previous_bytes
                        || bytes > total
                        || total == 0
                        || total > 4_000_000_000
                        || total_bytes.is_some_and(|previous| previous != total)
                    {
                        return Err("invalid_progress".into());
                    }
                    previous_bytes = bytes;
                    total_bytes = Some(total);
                    // Verification has its own byte events. Do not mislabel it as
                    // engine-load progress in the existing EngineEvent surface.
                }
                Some("loadPhase")
                    if phase == 1
                        && event["phase"] == "loading"
                        && total_bytes == Some(previous_bytes) =>
                {
                    phase = 2;
                    sink.emit(EngineEvent::LoadPhase {
                        model_id: req.model_id.clone(),
                        phase: LoadPhase::WarmingUp,
                    });
                }
                Some("ready")
                    if phase == 2
                        && event["device"] == "gpu"
                        && event["runtime"] == "mlx-lm"
                        && event["version"] == "0.32.0" =>
                {
                    break event
                }
                Some("error") => return Err(sidecar_reason(&event, "sidecar_load_failed")),
                _ => return Err("unexpected_load_event".into()),
            }
        };
        Ok(ready)
    }

    fn generate_inner(
        &mut self,
        req: &GenerateRequest,
        sink: Arc<dyn EngineSink>,
        stop: &AtomicBool,
    ) -> Result<GenerateOutcome, String> {
        let process = self.process.as_mut().ok_or("not_loaded")?;
        if req.max_tokens == 0 || req.max_tokens > 4096 {
            return Err("tokens_limit".into());
        }
        process.write(
            json!({"v":1,"type":"generate","messages":req.messages,"maxTokens":req.max_tokens}),
            stop,
        )?;
        let start = Instant::now();
        let mut first = None;
        let mut bytes = 0;
        let mut chunks = 0;
        loop {
            let event = process.next(stop, start + Duration::from_secs(180))?;
            match event["type"].as_str() {
                Some("token") => {
                    let text = event["text"].as_str().ok_or("invalid_token")?;
                    bytes += text.len();
                    chunks += 1;
                    if bytes > 1024 * 1024 || chunks > 4097 {
                        return Err("output_limit".into());
                    }
                    if !text.is_empty() {
                        first.get_or_insert(start.elapsed().as_millis() as u64);
                        sink.emit(EngineEvent::Token {
                            chat_id: req.chat_id.clone(),
                            message_id: req.message_id.clone(),
                            text: text.into(),
                        });
                    }
                }
                Some("done") => {
                    self.measurements = event.clone();
                    let tokens = event["tokens"].as_u64().ok_or("invalid_completion")?;
                    let fill = event["contextFillPct"]
                        .as_u64()
                        .ok_or("invalid_completion")?;
                    if tokens == 0 || first.is_none() || tokens > req.max_tokens as u64 || fill > 100 {
                        return Err("invalid_completion".into());
                    }
                    let limited = event["finishReason"].as_str() == Some("length") || (event["finishReason"].is_null() && tokens >= req.max_tokens as u64);
                    return Ok(if limited { GenerateOutcome::LengthLimited { tokens: tokens as u32, first_token_ms: first, history_complete: event["historyComplete"].as_bool().unwrap_or(true), context_fill_pct: Some(fill as u8) } } else { GenerateOutcome::Complete { tokens: tokens as u32, first_token_ms: first, history_complete: event["historyComplete"].as_bool().unwrap_or(true), context_fill_pct: Some(fill as u8) } });
                }
                Some("error") => return Err(sidecar_reason(&event, "sidecar_generation_failed")),
                _ => return Err("sidecar_generation_failed".into()),
            }
        }
    }
}

fn sidecar_reason(event: &Value, fallback: &str) -> String {
    // The sidecar emits only bounded, redacted reason codes, never exception
    // messages containing paths/prompts. Keep that useful diagnosis in the UI.
    event["reason"].as_str().filter(|s| !s.is_empty() && s.len() <= 80
        && s.bytes().all(|c| c.is_ascii_lowercase() || c == b'_'))
        .unwrap_or(fallback).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    const PYTHON: &str = "/usr/bin/python3";
    fn child(script: &str) -> Process {
        Process::spawn(Path::new(PYTHON), script, Path::new("/tmp")).unwrap()
    }
    #[test]
    fn the_sidecar_can_import_its_stops_module_in_isolated_mode() {
        // Regression: 0.2.6 MLX loads died with sidecar_exited (ModuleNotFoundError: stops).
        let script = format!("{STOPS_PRELUDE}from stops import StopBuffer, derive_stop_sequences, derive_stop_token_ids\nprint('{{\\\"v\\\":1,\\\"type\\\":\\\"ok\\\"}}', flush=True)\n");
        let p = child(&script);
        let event = p.events.as_ref().unwrap().recv_timeout(std::time::Duration::from_secs(20)).expect("sidecar answered");
        assert_eq!(event.unwrap()["type"], "ok");
        assert!(sidecar_script().starts_with(STOPS_PRELUDE) && sidecar_script().ends_with(SIDECAR));
    }
    fn no_stop() -> AtomicBool {
        AtomicBool::new(false)
    }
    fn request() -> GenerateRequest {
        GenerateRequest { images: vec![], local_only: false,
            chat_id: "c".into(),
            message_id: "a".into(),
            messages: vec![GenMessage {
                role: "user".into(),
                content: "Hi".into(),
            }],
            max_tokens: 32,
            deterministic: false,
        }
    }
    fn load_request() -> LoadRequest {
        LoadRequest {
            model_id: "m".into(),
            model_name: "M".into(),
            path: "/fixture".into(), expected_sha256: None, }
    }
    fn engine(script: &str) -> MlxEngine {
        let mut e = MlxEngine::new(
            MlxInstall {
                root: "/fixture".into(),
                manifest_sha256: String::new(),
            },
            MlxSnapshot {
                path: "/fixture".into(),
                manifest: "/fixture-manifest".into(),
                manifest_sha256: String::new(),
                revision: String::new(),
                task: "text-generation".into(),
            },
        );
        e.process = Some(child(script));
        e.state.state = EngineStateKind::Ready;
        e
    }

    #[test]
    fn load_failure_emits_one_terminal_event_before_returning() {
        let mut e = engine("import sys; sys.stdin.read()");
        let sink = Arc::new(RecordingSink::default());
        assert!(matches!(e.load(&load_request(), sink.clone(), &no_stop()), Err(EngineError::LoadFailed { .. })));
        assert!(matches!(sink.snapshot().as_slice(), [EngineEvent::LoadFailed { model_id, .. }] if model_id == "m"));
        assert_eq!(e.status().state, EngineStateKind::Idle);
        assert!(e.process.is_none());
    }

    #[test]
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    fn cancelling_runtime_verification_returns_not_loaded_without_failure() {
        let tmp = tempfile::tempdir().unwrap();
        // Cancellation is observed during hash verification, before any Python runs.
        fs::write(tmp.path().join("runtime.json"), b"{}").unwrap();
        let mut e = engine("import sys; sys.stdin.read()");
        e.install.root = tmp.path().into();
        let sink = Arc::new(RecordingSink::default());
        assert!(matches!(e.load(&load_request(), sink.clone(), &AtomicBool::new(true)), Err(EngineError::NotLoaded)));
        assert!(sink.snapshot().is_empty());
        assert!(e.process.is_none());
    }

    #[test]
    fn runtime_missing_corrupt_unlisted_and_cancelled() {
        let tmp = tempfile::tempdir().unwrap();
        let mut install = MlxInstall {
            root: tmp.path().to_path_buf(),
            manifest_sha256: String::new(),
        };
        assert!(install.verify(&no_stop()).is_err());
        fs::create_dir(tmp.path().join("bin")).unwrap();
        fs::write(tmp.path().join("bin/python3"), b"fixture interpreter").unwrap();
        let sha = hash_file(&tmp.path().join("bin/python3"), &no_stop()).unwrap();
        fs::write(
            tmp.path().join("runtime.json"),
            serde_json::to_vec(
                &json!({"schema":"hugging-bay.mlx-runtime.v1","files":{"bin/python3":sha}}),
            )
            .unwrap(),
        )
        .unwrap();
        install.manifest_sha256 = hash_file(&tmp.path().join("runtime.json"), &no_stop()).unwrap();
        assert!(install.verify(&no_stop()).is_ok());
        assert_eq!(
            install.verify(&AtomicBool::new(true)).unwrap_err(),
            "cancelled"
        );
        fs::write(tmp.path().join("bad.pth"), b"extra code").unwrap();
        assert_eq!(
            install.verify(&no_stop()).unwrap_err(),
            "runtime_unlisted_file"
        );
        fs::remove_file(tmp.path().join("bad.pth")).unwrap();
        fs::write(tmp.path().join("bin/python3"), b"corrupt").unwrap();
        assert_eq!(install.verify(&no_stop()).unwrap_err(), "runtime_corrupt");
    }

    #[test]
    fn load_event_order_refuses_premature_ready_and_tokens() {
        for script in [
            "print('{\"v\":1,\"type\":\"ready\"}')",
            "print('{\"v\":1,\"type\":\"token\",\"text\":\"fake\"}')",
        ] {
            let process = child(script);
            let sink = Arc::new(RecordingSink::default());
            assert!(MlxEngine::await_loaded(
                &process,
                &load_request(),
                sink.clone(),
                &no_stop(),
                Instant::now()
            )
            .is_err());
            assert!(sink.snapshot().is_empty());
        }
        let process = child("import json\nfor e in [{'type':'loadPhase','phase':'verifying'},{'type':'loadProgress','bytes':8,'total':8},{'type':'loadPhase','phase':'loading'},{'type':'ready','device':'gpu','runtime':'mlx-lm','version':'0.32.0'}]:\n print(json.dumps(dict(v=1,**e)),flush=True)");
        let sink = Arc::new(RecordingSink::default());
        MlxEngine::await_loaded(
            &process,
            &load_request(),
            sink.clone(),
            &no_stop(),
            Instant::now(),
        )
        .unwrap();
        assert_eq!(sink.snapshot().len(), 2); // Host alone emits Ready.
    }

    #[test]
    fn progress_accepts_four_bit_medium_snapshots_but_keeps_a_hard_limit() {
        for (total, accepted) in [(2_500_000_000u64,true),(4_000_000_000,true),(4_000_000_001,false)] {
            let script = format!("import json\nfor e in [{{'type':'loadPhase','phase':'verifying'}},{{'type':'loadProgress','bytes':{total},'total':{total}}},{{'type':'loadPhase','phase':'loading'}},{{'type':'ready','device':'gpu','runtime':'mlx-lm','version':'0.32.0'}}]:\n print(json.dumps(dict(v=1,**e)),flush=True)");
            let process = child(&script);
            assert_eq!(MlxEngine::await_loaded(&process, &load_request(), Arc::new(RecordingSink::default()), &no_stop(), Instant::now()).is_ok(),accepted);
        }
    }
    #[test]
    fn sidecar_errors_keep_safe_codes_and_redact_exception_text() {
        assert_eq!(sidecar_reason(&json!({"reason":"missing_chat_template"}),"failed"),"missing_chat_template");
        assert_eq!(sidecar_reason(&json!({"reason":"/private/prompt secret"}),"failed"),"failed");
    }

    #[test]
    fn load_cancel_and_drop_reap_own_child() {
        let mut process = child("import time; time.sleep(60)");
        assert_eq!(
            process
                .next(
                    &AtomicBool::new(true),
                    Instant::now() + Duration::from_secs(1)
                )
                .unwrap_err(),
            "cancelled"
        );
        process.child.kill().unwrap();
        process.child.wait().unwrap();
        assert!(process.child.try_wait().unwrap().is_some());
    }

    #[test]
    fn oversized_frame_crash_timeout_and_bounded_queue() {
        let process = child("print('x'*65537)");
        assert_eq!(
            process
                .next(&no_stop(), Instant::now() + Duration::from_secs(5))
                .unwrap_err(),
            "frame_limit"
        );
        let process = child("pass");
        assert_eq!(
            process
                .next(&no_stop(), Instant::now() + Duration::from_secs(5))
                .unwrap_err(),
            "sidecar_exited"
        );
        let process = child("import time; time.sleep(60)");
        assert_eq!(
            process.next(&no_stop(), Instant::now()).unwrap_err(),
            "sidecar_timeout"
        );
        let process =
            child("while True: print('{\"v\":1,\"type\":\"token\",\"text\":\"x\"}',flush=True)");
        std::thread::sleep(Duration::from_millis(50));
        let start = Instant::now();
        drop(process);
        assert!(start.elapsed() < Duration::from_secs(2)); // Full queue cannot deadlock Drop.
    }

    #[test]
    fn generation_tokens_then_outcome_never_persisted_complete() {
        let mut e = engine("import sys,json\njson.loads(sys.stdin.readline())\nprint('{\"v\":1,\"type\":\"token\",\"text\":\"Hello\"}',flush=True)\nprint('{\"v\":1,\"type\":\"done\",\"tokens\":1,\"contextFillPct\":1}',flush=True)");
        let sink = Arc::new(RecordingSink::default());
        let result = e.generate(&request(), sink.clone(), &no_stop()).unwrap();
        assert!(matches!(
            result,
            GenerateOutcome::Complete {
                tokens: 1,
                first_token_ms: Some(_),
                history_complete: true,
                ..
            }
        ));
        assert!(matches!(&sink.snapshot()[..], [EngineEvent::Token{text,..}] if text == "Hello"));
    }

    #[test]
    fn cancellation_and_crash_clear_ready() {
        let mut e = engine("import time; time.sleep(60)");
        assert!(matches!(
            e.generate(
                &request(),
                Arc::new(RecordingSink::default()),
                &AtomicBool::new(true)
            )
            .unwrap(),
            GenerateOutcome::Stopped { .. }
        ));
        assert_eq!(e.status().state, EngineStateKind::Idle);
        assert!(e.process.is_none());
        let mut e = engine("import sys; sys.stdin.readline()");
        assert!(e
            .generate(&request(), Arc::new(RecordingSink::default()), &no_stop())
            .is_err());
        assert!(e.process.is_none());
    }

    #[test]
    fn output_limits_and_invalid_completion_fail_closed() {
        for script in ["import sys;sys.stdin.readline();print('{\"v\":1,\"type\":\"done\",\"tokens\":999,\"contextFillPct\":1}',flush=True)",
            "import sys;sys.stdin.readline()\nfor _ in range(514): print('{\"v\":1,\"type\":\"token\",\"text\":\"x\"}',flush=True)"] {
            let mut e = engine(script);
            assert!(e.generate(&request(), Arc::new(RecordingSink::default()), &no_stop()).is_err());
            assert!(e.process.is_none());
        }
    }
}

/// Match the host's lifecycle contract, including failures before a child exists.
/// The runtime publishes Unloaded for NotLoaded; ordinary load failures must be
/// emitted by the adapter so the renderer cannot stay stuck in Loading.
pub(super) fn load_error(reason: String, model_id: &str, sink: &dyn EngineSink) -> EngineError {
    if reason == "cancelled" {
        return EngineError::NotLoaded;
    }
    sink.emit(EngineEvent::LoadFailed { model_id: model_id.into(), reason: reason.clone(), oom: false });
    EngineError::LoadFailed { reason, oom: false }
}

impl Engine for MlxEngine {
    fn name(&self) -> &'static str {
        "mlx-lm"
    }
    fn load(
        &mut self,
        req: &LoadRequest,
        sink: Arc<dyn EngineSink>,
        cancel: &AtomicBool,
    ) -> Result<Loaded, EngineError> {
        self.load_inner(req, sink.clone(), cancel)
            .map_err(|reason| load_error(reason, &req.model_id, sink.as_ref()))
    }
    fn generate(
        &mut self,
        req: &GenerateRequest,
        sink: Arc<dyn EngineSink>,
        stop: &AtomicBool,
    ) -> Result<GenerateOutcome, EngineError> {
        let result = self.generate_inner(req, sink, stop);
        if result.is_err() {
            self.unload();
        }
        match result {
            Err(reason) if reason == "cancelled" => Ok(GenerateOutcome::Stopped { tokens: 0 }),
            other => other.map_err(|reason| EngineError::Crashed { reason, oom: false }),
        }
    }
    fn unload(&mut self) {
        self.process.take();
        self.state = EngineStatus::idle("mlx-lm");
    }
    fn status(&self) -> EngineStatus {
        self.state.clone()
    }
}

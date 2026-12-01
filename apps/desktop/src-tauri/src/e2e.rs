//! End-to-end journey through the REAL modules (no Tauri IPC in the loop):
//!
//!   catalog (fixture origin) → serve check READY → download → real SHA-256
//!   ✓ Checked → ready hook → library row (`checked: true`) → engine load
//!   (llama.cpp, Metal) → a real on-device answer persisted to `chats.json`.
//!
//! It runs ONLY when `HB_API_BASE` points at a fixture origin (see
//! `fixture_server.py` in the assembly report) — otherwise it says so and
//! passes without claiming anything. `HB_E2E_DATA_DIR` picks the data dir
//! (default: a temp dir); pointing it at the app's data dir lets the built app
//! render the resulting records on relaunch.

#[cfg(all(test, feature = "llama-engine"))]
mod tests {
    use crate::download::{DlState, DownloadManager, Job, StartRequest};
    use crate::egress::Journal;
    use crate::engine::runtime::EngineRuntime;
    use crate::engine::{EngineEvent, GenMessage, GenerateRequest, LoadRequest, RecordingSink};
    use crate::net::Net;
    use crate::store::{new_id, now_iso, Chat, ChatMessage, Store};
    use crate::{catalog, commands, fit};
    use std::path::{Path, PathBuf};
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    fn wait_job(mgr: &DownloadManager, id: &str, states: &[DlState], secs: u64) -> Job {
        let t0 = Instant::now();
        loop {
            let j = mgr.get(id).expect("job exists");
            if states.contains(&j.state) {
                return j;
            }
            assert!(t0.elapsed() < Duration::from_secs(secs), "job stuck in {:?}", j.state);
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn journey_discover_download_check_library_chat() {
        let _env = crate::catalog::TEST_API_BASE_ENV.lock().await;
        let Ok(base) = std::env::var("HB_API_BASE") else {
            eprintln!("e2e: HB_API_BASE not set: no fixture origin, nothing to prove; skipping honestly");
            return;
        };
        let data: PathBuf = std::env::var("HB_E2E_DATA_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|_| std::env::temp_dir().join(format!("hb-e2e-{}", new_id())));
        std::fs::create_dir_all(&data).unwrap();
        let models_dir = data.join("models");
        let net = Net::new(Journal::new(data.join("egress.jsonl")));

        // 1. Discover: the real catalog fetch against the fixture origin.
        let cat = catalog::fetch_catalog(&net, None).await.expect("catalog");
        let program = cat.programs.iter().find(|p| p.file_name.as_deref().map(|f| f.ends_with(".gguf")).unwrap_or(false)).expect("a gguf program");
        let machine = fit::machine_memory_bytes();
        let fit_class = fit::fit_for(program.file_size_bytes, machine).class;
        eprintln!("e2e: discover → {} ({:?}) fit={fit_class:?}", program.name, program.file_name);
        assert_ne!(fit_class, fit::FitClass::TooBig);

        // 2. Detail: the NV-5 serve check. A Download button exists ONLY when READY with a URL.
        let mut phases = Vec::new();
        let plan = catalog::serve_check(&net, &program.id, |p| phases.push(p.to_string())).await.expect("plan");
        assert!(plan.download_ready, "fixture must answer READY");
        let file = plan.default_file.clone().expect("default file");
        let url = file.download_url.clone().expect("READY carries a URL");
        let sha = file.sha256.clone().expect("READY carries a fingerprint");
        eprintln!("e2e: serve READY phases={phases:?} url={url}");

        // 3. Download → real SHA-256 → ✓ Checked → ready hook → library row.
        let store = Store::new(data.clone()).with_models_dir(models_dir.clone());
        let events: Arc<Mutex<Vec<Job>>> = Arc::new(Mutex::new(Vec::new()));
        let ev = events.clone();
        let mgr = DownloadManager::new(net.clone(), data.join("downloads.json"), models_dir.clone(), Arc::new(move |j: &Job| ev.lock().unwrap().push(j.clone())));
        mgr.set_ready_hook(commands::ready_hook(store.clone()));
        let job = mgr.start(StartRequest {
            program_id: program.id.clone(),
            name: program.name.clone(),
            file_name: file.path.clone(),
            url,
            expected_sha256: Some(sha.clone()),
            expected_size: Some(file.size_bytes),
            handoff: false,
            new_version: false,
            license_label: Some(program.license_label.clone()),
            scan_flagged: program.scan_flagged,
        });
        let done = wait_job(&mgr, &job.id, &[DlState::Ready, DlState::Mismatch, DlState::CheckFailed, DlState::Failed], 600);
        assert_eq!(done.state, DlState::Ready, "✓ Checked only on a real match: {:?}", done.check);
        assert_eq!(done.check.as_ref().unwrap().actual_sha256.as_deref(), Some(sha.as_str()));
        let seen: Vec<DlState> = events.lock().unwrap().iter().map(|j| j.state).collect();
        assert!(seen.contains(&DlState::Getting) && seen.contains(&DlState::Checking), "rail phases were real: {seen:?}");
        let mut bound = mgr.get(&job.id).unwrap();
        let t0 = Instant::now();
        while bound.library_model_id.is_none() && t0.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(20));
            bound = mgr.get(&job.id).unwrap();
        }
        let row_id = bound.library_model_id.clone().expect("ready hook bound the row");
        let lib = store.load_library().unwrap();
        let row = lib.models.iter().find(|m| m.id == row_id).expect("appears in Library").clone();
        assert!(row.checked && row.app_managed);
        assert!(Path::new(&row.path).exists());
        eprintln!("e2e: ✓ Checked → library row {} at {}", row.name, row.path);

        // 4. Open in Chat: the real engine, a real answer, persisted before Complete.
        let sink = Arc::new(RecordingSink::default());
        let rt = EngineRuntime::start(commands::build_engine(), store.clone(), sink.clone());
        rt.load(LoadRequest { model_id: row.id.clone(), model_name: row.name.clone(), path: row.path.clone(), expected_sha256: row.expected_sha256.clone().or_else(|| row.sha256.clone()), });
        let t0 = Instant::now();
        loop {
            let evs = sink.events.lock().unwrap();
            if evs.iter().any(|e| matches!(e, EngineEvent::Ready { .. })) {
                break;
            }
            if let Some(f) = evs.iter().find(|e| matches!(e, EngineEvent::LoadFailed { .. } | EngineEvent::NotAvailable { .. })) {
                panic!("engine did not load: {f:?}");
            }
            drop(evs);
            assert!(t0.elapsed() < Duration::from_secs(120), "no Ready within 120 s");
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(rt.is_loaded());
        // The same shape `chat_send` writes: user turn + empty assistant turn flushed first.
        let user_text = "In one sentence, what is sourdough?";
        let message_id = new_id();
        let chat = Chat { tug: false, local_only: false,
            id: new_id(),
            model_id: row.id.clone(),
            model_name: row.name.clone(),
            messages: vec![
                ChatMessage { model_id: None, model_name: None, citations: vec![], id: new_id(), role: "user".into(), text: user_text.into(), complete: true, length_limited: false, stopped: false },
                ChatMessage { model_id: None, model_name: None, citations: vec![], id: message_id.clone(), role: "assistant".into(), text: String::new(), complete: false, length_limited: false, stopped: false },
            ],
            created_at: now_iso(),
            updated_at: now_iso(),
            generating: true,
            system_prompt: None,
            title: None,
        };
        store.flush_chat(&chat).unwrap();
        let _ = store.update_session(|s| {
            s.has_run_before = true;
            s.active_model_id = Some(row.id.clone());
            s.last_chat_id = Some(chat.id.clone());
        });
        rt.generate(GenerateRequest { images: vec![], local_only: false,
            chat_id: chat.id.clone(),
            message_id: message_id.clone(),
            messages: vec![GenMessage { role: "user".into(), content: user_text.into() }],
            max_tokens: 96,
            deterministic: false,
        });
        let t0 = Instant::now();
        let (tokens, first_ms) = loop {
            let evs = sink.events.lock().unwrap();
            if let Some(EngineEvent::Complete { persisted, tokens, first_token_ms, .. }) = evs.iter().find(|e| matches!(e, EngineEvent::Complete { .. })) {
                assert!(*persisted, "persist-before-complete");
                break (*tokens, *first_token_ms);
            }
            if let Some(c) = evs.iter().find(|e| matches!(e, EngineEvent::Crashed { .. })) {
                panic!("engine crashed: {c:?}");
            }
            drop(evs);
            assert!(t0.elapsed() < Duration::from_secs(180), "no Complete within 180 s");
            std::thread::sleep(Duration::from_millis(50));
        };
        let on_disk = store.get_chat(&chat.id).unwrap().unwrap();
        let answer = on_disk.messages.iter().find(|m| m.id == message_id).unwrap();
        assert!(answer.complete && !answer.text.trim().is_empty(), "a real answer is on disk");
        assert!(tokens > 0);
        eprintln!("e2e: real on-device answer ({tokens} tokens, first token {first_ms:?} ms): {:?}", answer.text);
        rt.unload();
        let _ = store.update_session(|s| s.clean_shutdown = true);
        drop(rt);
        eprintln!("e2e: data dir {}", data.display());
    }
}

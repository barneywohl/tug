//! Hugging Bay Runtime against a real tiny GGUF.
//!
//! Uses a model the app already downloaded and SHA-256 checked (a `checked`
//! library row), or `HB_RUNTIME_TEST_GGUF`. Nothing is downloaded here. With
//! no such model on the machine the test says so and passes.
//!
//!   cargo test --test runtime_server -- --nocapture
//!   cargo test --release --test runtime_server -- --ignored --nocapture   # benchmark

use hugging_bay_desktop_lib::runtime_server::{self, ServeConfig};
use serde_json::Value;
use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::{Arc, Barrier};
use std::time::{Duration, Instant};

const TOKEN: &str = "hb-local-integration-test-token-000000";

fn app_data() -> PathBuf {
    let home = std::env::var("HOME").unwrap_or_default();
    if cfg!(target_os = "macos") {
        PathBuf::from(home).join("Library/Application Support/xyz.huggingbay.desktop")
    } else if cfg!(target_os = "windows") {
        PathBuf::from(std::env::var("APPDATA").unwrap_or_default()).join("xyz.huggingbay.desktop")
    } else {
        PathBuf::from(home).join(".local/share/xyz.huggingbay.desktop")
    }
}

/// The smallest checked GGUF chat model in the app library (under 1.5 GB).
fn tiny_model() -> Option<(String, String)> {
    if let Ok(p) = std::env::var("HB_RUNTIME_TEST_GGUF") {
        return Some((runtime_server::api_model_id(&p), p));
    }
    let data = app_data();
    let store = hugging_bay_desktop_lib::store::Store::new(data);
    runtime_server::servable_models(&store).into_iter()
        .filter_map(|(m, p)| std::fs::metadata(&p).ok().map(|md| (md.len(), m.api_id, p)))
        .filter(|(len, _, _)| *len < 1_500_000_000)
        .min_by_key(|(len, _, _)| *len)
        .map(|(_, id, p)| (id, p))
}

fn start(slots: u32, queue: u32) -> Option<(runtime_server::http::Server, String)> {
    let Some((id, path)) = tiny_model() else {
        eprintln!("SKIP: no checked tiny GGUF in the app library and HB_RUNTIME_TEST_GGUF unset");
        return None;
    };
    let embed = hugging_bay_desktop_lib::file_chat::embedding::model_path(&app_data());
    let cfg = ServeConfig {
        port: 0,
        token: TOKEN.into(),
        model_sha256: Some(hugging_bay_desktop_lib::verify::sha256_file(std::path::Path::new(&path), |_, _| {}).unwrap().0),
        model_path: path,
        model_id: id.clone(),
        embed_path: embed.is_file().then(|| embed.to_string_lossy().into_owned()),
        slots: Some(slots),
        // The concurrency tests need exactly this many slots, also on CPU.
        slots_explicit: true,
        queue: Some(queue),
        slot_ctx: 1024,
        idle_secs: 0,
        data_dir: Some(app_data().to_string_lossy().into_owned()),
    };
    Some((runtime_server::start(&cfg).expect("server starts"), id))
}

/// (status, headers, body)
fn call(port: u16, method: &str, path: &str, body: Option<&str>) -> (u16, String, String) {
    let mut s = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(300))).unwrap();
    let body = body.unwrap_or("");
    write!(s, "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAuthorization: Bearer {TOKEN}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
    let mut out = String::new();
    s.read_to_string(&mut out).unwrap();
    let (head, body) = out.split_once("\r\n\r\n").unwrap_or((&out, ""));
    let status = head.split(' ').nth(1).and_then(|c| c.parse().ok()).unwrap_or(0);
    (status, head.to_string(), body.to_string())
}

fn chat(model: &str, prompt: &str, max_tokens: u32) -> String {
    serde_json::json!({"model": model, "temperature": 0, "max_tokens": max_tokens, "messages": [{"role": "user", "content": prompt}]}).to_string()
}

#[test]
#[ignore = "Explicit real-model proof: set HB_RUNTIME_TEST_GGUF and run this named test with --ignored"]
fn imported_model_admission_and_authenticated_api_inference() {
    let path = std::env::var("HB_RUNTIME_TEST_GGUF").expect("set HB_RUNTIME_TEST_GGUF to a lane-owned tiny GGUF for this proof");
    let dir = tempfile::tempdir().unwrap();
    let store = hugging_bay_desktop_lib::store::Store::new(dir.path());
    let hash = hugging_bay_desktop_lib::verify::sha256_file(std::path::Path::new(&path), |_, _| {}).unwrap().0;
    store.add_model(hugging_bay_desktop_lib::store::ModelRow { id: "import-proof".into(), name: "Imported local model".into(), path: path.clone(),
        added_at: String::new(), checked: false, app_managed: false, purpose: String::new(), license_label: None, scan_flagged: false,
        sha256: Some(hash.clone()), expected_sha256: None, import_check: None }).unwrap();
    let admitted = runtime_server::servable_models(&store);
    assert_eq!(admitted.len(), 1, "a working fingerprinted import must be eligible");
    assert_eq!(admitted[0].0.source, "local-import");
    let model = admitted[0].0.api_id.clone();
    let cfg = ServeConfig { port: 0, token: TOKEN.into(), model_path: path, model_sha256: Some(hash), model_id: model.clone(),
        embed_path: None, slots: Some(1), slots_explicit: false, queue: Some(1), slot_ctx: 1024, idle_secs: 0, data_dir: Some(dir.path().to_string_lossy().into_owned()) };
    let server = runtime_server::start(&cfg).expect("local imported-model server starts");
    assert_eq!(call(server.port, "GET", "/v1/models", None).0, 200);
    let (status, _, body) = call(server.port, "POST", "/v1/chat/completions", Some(&chat(&model, "Reply with the number 4.", 24)));
    assert_eq!(status, 200, "{body}");
    let value: Value = serde_json::from_str(&body).unwrap();
    assert!(!value["choices"][0]["message"]["content"].as_str().unwrap_or("").trim().is_empty());
    assert!(!store.load_library().unwrap().models[0].checked);
    println!("Imported file admitted; authenticated model listing and real local inference passed; publisher verification remains unavailable.");
}

#[test]
fn eight_concurrent_requests_succeed_and_overflow_gets_503() {
    let Some((server, model)) = start(4, 4) else { return };
    let port = server.port;

    let (code, _, body) = call(port, "GET", "/v1/models", None);
    assert_eq!(code, 200);
    assert!(body.contains(&model), "{body}");
    let (code, _, body) = call(port, "GET", "/health", None);
    assert_eq!(code, 200, "idle before the first request: {body}");

    // Watch /health while the model loads on the first burst.
    let watching = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let saw_loading = {
        let w = watching.clone();
        std::thread::spawn(move || {
            let mut saw = false;
            while w.load(std::sync::atomic::Ordering::SeqCst) {
                let (code, _, body) = call(port, "GET", "/health", None);
                if code == 503 && body.contains("loading") { saw = true; }
                std::thread::sleep(Duration::from_millis(20));
            }
            saw
        })
    };

    // 8 concurrent = 4 slots + 4 waiting: every one must succeed.
    let barrier = Arc::new(Barrier::new(8));
    let t0 = Instant::now();
    let results: Vec<(u16, String, String)> = (0..8).map(|i| {
        let (b, m) = (barrier.clone(), model.clone());
        std::thread::spawn(move || { b.wait(); call(port, "POST", "/v1/chat/completions", Some(&chat(&m, &format!("Say hello to agent number {i}."), 24))) })
    }).collect::<Vec<_>>().into_iter().map(|h| h.join().unwrap()).collect();
    watching.store(false, std::sync::atomic::Ordering::SeqCst);
    let saw_loading = saw_loading.join().unwrap();
    for (code, _, body) in &results {
        assert_eq!(*code, 200, "{body}");
        let v: Value = serde_json::from_str(body).unwrap();
        assert!(!v["choices"][0]["message"]["content"].as_str().unwrap_or("").is_empty(), "{body}");
        assert!(v["usage"]["completion_tokens"].as_u64().unwrap() > 0);
    }
    eprintln!("8 concurrent (incl. model load) in {:?}; /health showed loading: {saw_loading}", t0.elapsed());

    // 16 at once against capacity 8: the overflow is refused fast with 503.
    let barrier = Arc::new(Barrier::new(16));
    let results: Vec<(u16, String, String)> = (0..16).map(|_| {
        let (b, m) = (barrier.clone(), model.clone());
        std::thread::spawn(move || { b.wait(); call(port, "POST", "/v1/chat/completions", Some(&chat(&m, "Write a long story about the sea.", 200))) })
    }).collect::<Vec<_>>().into_iter().map(|h| h.join().unwrap()).collect();
    let ok = results.iter().filter(|r| r.0 == 200).count();
    let busy: Vec<_> = results.iter().filter(|r| r.0 == 503).collect();
    eprintln!("overflow burst: {ok} served, {} refused with 503", busy.len());
    assert_eq!(ok + busy.len(), 16, "{:?}", results.iter().map(|r| r.0).collect::<Vec<_>>());
    assert!(ok >= 8, "the 8 admitted requests all finish");
    assert!(!busy.is_empty(), "the queue bound holds");
    assert!(busy.iter().all(|r| r.1.to_ascii_lowercase().contains("retry-after:") && r.2.contains("server_busy")));

    // Streaming, completions, slots, embeddings.
    let (code, head, body) = call(port, "POST", "/v1/chat/completions", Some(&serde_json::json!({"model": model, "stream": true, "max_tokens": 8, "messages": [{"role": "user", "content": "Hi"}]}).to_string()));
    assert_eq!(code, 200);
    assert!(head.contains("text/event-stream") && body.contains("chat.completion.chunk") && body.contains("data: [DONE]"), "{body}");
    let (code, _, body) = call(port, "POST", "/v1/completions", Some(&serde_json::json!({"model": model, "prompt": "The capital of France is", "max_tokens": 4, "temperature": 0}).to_string()));
    assert_eq!(code, 200, "{body}");
    let (code, _, body) = call(port, "GET", "/slots", None);
    assert_eq!(code, 200);
    let v: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(v["slots"].as_array().unwrap().len(), 4);
    assert_eq!(v["capacity"], 8);
    let (code, _, body) = call(port, "POST", "/v1/embeddings", Some(r#"{"input":["a cat","a dog"]}"#));
    if hugging_bay_desktop_lib::file_chat::embedding::model_path(&app_data()).is_file() {
        assert_eq!(code, 200, "{body}");
        let v: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(v["data"].as_array().unwrap().len(), 2);
    } else {
        assert_eq!(code, 404, "{body}");
    }
}

/// Qwen thinking never reaches `content`: small models answer without
/// thinking by default (chat parity), and an explicit thinking request puts
/// the thought in `reasoning_content`.
#[test]
fn qwen_thinking_is_split_from_the_answer() {
    let Some((server, model)) = start(1, 2) else { return };
    let port = server.port;
    let (code, _, body) = call(port, "POST", "/v1/chat/completions", Some(&chat(&model, "What is 2+2? Reply with the number only.", 64)));
    assert_eq!(code, 200, "{body}");
    let v: Value = serde_json::from_str(&body).unwrap();
    let content = v["choices"][0]["message"]["content"].as_str().unwrap_or("");
    assert!(!content.contains("think>") && !content.trim().is_empty(), "{body}");
    eprintln!("default: {body}");
    let req = serde_json::json!({"model": model, "temperature": 0, "max_tokens": 400, "chat_template_kwargs": {"enable_thinking": true},
        "messages": [{"role": "user", "content": "What is 2+2? Reply with the number only."}]}).to_string();
    let (code, _, body) = call(port, "POST", "/v1/chat/completions", Some(&req));
    assert_eq!(code, 200, "{body}");
    let v: Value = serde_json::from_str(&body).unwrap();
    assert!(!v["choices"][0]["message"]["content"].as_str().unwrap_or("").contains("think>"), "{body}");
    eprintln!("thinking: {body}");
    let stream = serde_json::json!({"model": model, "temperature": 0, "max_tokens": 400, "stream": true, "think": true,
        "messages": [{"role": "user", "content": "What is 2+2? Reply with the number only."}]}).to_string();
    let (code, _, body) = call(port, "POST", "/v1/chat/completions", Some(&stream));
    assert_eq!(code, 200, "{body}");
    assert!(!body.contains("think>"), "{body}");
}

/// Aggregate decode throughput with 1, 4 and 8 concurrent requests.
#[test]
#[ignore]
fn bench_concurrency() {
    let Some((server, model)) = start(8, 8) else { return };
    let port = server.port;
    // Warm up: load the model.
    assert_eq!(call(port, "POST", "/v1/chat/completions", Some(&chat(&model, "Hi", 4))).0, 200);
    // A raw continuation that never reaches end-of-text, so every request
    // decodes exactly max_tokens.
    let body = serde_json::json!({"model": model, "prompt": "1, 2, 3, 4, 5, 6, 7, 8,", "max_tokens": 256, "temperature": 0}).to_string();
    for n in [1usize, 4, 8] {
        let barrier = Arc::new(Barrier::new(n));
        let t0 = Instant::now();
        let results: Vec<(u16, String, String, f64)> = (0..n).map(|_| {
            let (b, body) = (barrier.clone(), body.clone());
            std::thread::spawn(move || { b.wait(); let t = Instant::now(); let r = call(port, "POST", "/v1/completions", Some(&body)); (r.0, r.1, r.2, t.elapsed().as_secs_f64()) })
        }).collect::<Vec<_>>().into_iter().map(|h| h.join().unwrap()).collect();
        let wall = t0.elapsed().as_secs_f64();
        let mut tokens = 0u64;
        let mut per_req = Vec::new();
        for (code, _, body, secs) in &results {
            assert_eq!(*code, 200, "{body}");
            let v: Value = serde_json::from_str(body).unwrap();
            let t = v["usage"]["completion_tokens"].as_u64().unwrap();
            tokens += t;
            per_req.push(t as f64 / secs);
        }
        let mean = per_req.iter().sum::<f64>() / per_req.len() as f64;
        println!("BENCH concurrent={n} tokens={tokens} wall={wall:.2}s aggregate={:.1} tok/s per_request={mean:.1} tok/s", tokens as f64 / wall);
    }
}

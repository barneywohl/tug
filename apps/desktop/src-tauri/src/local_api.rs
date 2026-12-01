//! Loopback OpenAI-compatible API (127.0.0.1 only, bearer token, off by default).
//!
//! Exposes `/v1/models` and `/v1/chat/completions` (including SSE streaming) over
//! the app's loaded engine. Requests are queued on the single engine thread.

use crate::engine::runtime::EngineRuntime;
use crate::engine::{EngineStateKind, EngineStatus, GenMessage, GenerateOutcome};
use crate::prefs::PrefsStore;
use bytes::Bytes;
use http_body_util::{BodyExt, Full, Limited};
use hyper::body::Incoming;
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper::{Method, Request, Response, StatusCode};
use hyper_util::rt::{TokioIo, TokioTimer};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};
use tokio::net::TcpListener;
use tokio::sync::oneshot;

const LOOPBACK: &str = "127.0.0.1";
const MAX_REQUEST_BYTES: usize = 1024 * 1024;

pub fn new_token() -> String {
    let mut buf = [0u8; 32];
    getrandom::getrandom(&mut buf).expect("random token");
    hex::encode(buf)
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectedClient {
    pub id: String,
    pub addr: String,
    pub connected_at: String,
    pub last_path: String,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalApiStatus {
    pub enabled: bool,
    pub listening: bool,
    pub base_url: Option<String>,
    pub token: Option<String>,
    pub clients: Vec<ConnectedClient>,
}

impl std::fmt::Debug for LocalApiStatus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LocalApiStatus").field("enabled", &self.enabled)
            .field("listening", &self.listening).field("base_url", &self.base_url)
            .field("token", &self.token.as_ref().map(|_| "[redacted]")).finish()
    }
}

#[derive(Clone)]
pub struct LocalApiManager {
    inner: Arc<Inner>,
}

struct Inner {
    runtime: Arc<Mutex<Option<EngineRuntime>>>,
    prefs: PrefsStore,
    journal: std::path::PathBuf,
    token: Mutex<Option<String>>,
    port: Mutex<Option<u16>>,
    clients: Mutex<Vec<ConnectedClient>>,
    next_client: AtomicU64,
    shutdown_tx: Mutex<Option<oneshot::Sender<()>>>,
    io_runtime: Mutex<Option<tokio::runtime::Runtime>>,
}

impl LocalApiManager {
    pub fn new(
        runtime: Arc<Mutex<Option<EngineRuntime>>>,
        prefs: PrefsStore,
        journal: std::path::PathBuf,
    ) -> Self {
        LocalApiManager {
            inner: Arc::new(Inner {
                runtime,
                prefs,
                journal,
                token: Mutex::new(None),
                port: Mutex::new(None),
                clients: Mutex::new(Vec::new()),
                next_client: AtomicU64::new(1),
                shutdown_tx: Mutex::new(None),
                io_runtime: Mutex::new(None),
            }),
        }
    }

    pub fn status(&self) -> LocalApiStatus {
        let prefs = self.inner.prefs.read();
        let enabled = prefs.local_api_enabled;
        let listening = self.inner.port.lock().unwrap().is_some();
        let port = *self.inner.port.lock().unwrap();
        let base_url = port.map(|p| format!("http://{LOOPBACK}:{p}/v1"));
        let token = self
            .inner
            .token
            .lock()
            .unwrap()
            .clone()
            .or_else(|| prefs.local_api_token.clone());
        LocalApiStatus {
            enabled,
            listening,
            base_url,
            token: if enabled { token } else { None },
            clients: self.inner.clients.lock().unwrap().clone(),
        }
    }

    pub fn set_enabled(&self, enabled: bool) -> Result<LocalApiStatus, String> {
        if enabled {
            let token = self
                .inner
                .prefs
                .read()
                .local_api_token
                .clone()
                .filter(|t| !t.trim().is_empty())
                .unwrap_or_else(new_token);
            self.inner.prefs
                .update(("Local API on", "Local API off"), |p| {
                    p.local_api_enabled = true;
                    p.local_api_token = Some(token.clone());
                })
                .map_err(|e| e.to_string())?;
            *self.inner.token.lock().unwrap() = Some(token);
            self.start_listener()?;
        } else {
            self.stop_listener();
            self.inner.prefs
                .update(("Local API off", "Local API on"), |p| {
                    p.local_api_enabled = false;
                })
                .map_err(|e| e.to_string())?;
        }
        Ok(self.status())
    }

    pub fn ensure_from_prefs(&self) -> Result<(), String> {
        if self.inner.prefs.read().local_api_enabled {
            // Repair missing/empty credentials and persist them before listening.
            self.set_enabled(true)?;
        }
        Ok(())
    }

    fn start_listener(&self) -> Result<(), String> {
        if self.inner.port.lock().unwrap().is_some() {
            return Ok(());
        }
        let addr: SocketAddr = format!("{LOOPBACK}:0").parse().unwrap();
        let listener = std::net::TcpListener::bind(addr).map_err(|e| format!("bind failed: {e}"))?;
        listener.set_nonblocking(true).map_err(|e| e.to_string())?;
        let port = listener.local_addr().map_err(|e| e.to_string())?.port();
        *self.inner.port.lock().unwrap() = Some(port);

        let (shutdown_tx, shutdown_rx) = oneshot::channel();
        *self.inner.shutdown_tx.lock().unwrap() = Some(shutdown_tx);

        let inner = self.inner.clone();
        let rt = tokio::runtime::Builder::new_multi_thread()
            .enable_io()
            .enable_time()
            .worker_threads(2)
            .build()
            .map_err(|e| e.to_string())?;
        rt.spawn(async move {
            let listener = TcpListener::from_std(listener).expect("tcp listener");
            let connections = Arc::new(tokio::sync::Semaphore::new(32));
            let mut shutdown_rx = shutdown_rx;
            loop {
                let accept = listener.accept();
                let shutdown = &mut shutdown_rx;
                let accepted = tokio::select! {
                    res = accept => res,
                    _ = &mut *shutdown => break,
                };
                match accepted {
                    Ok((stream, peer)) => {
                        let Ok(permit) = connections.clone().try_acquire_owned() else { continue; };
                        let inner = inner.clone();
                        tokio::spawn(async move {
                            let _permit = permit;
                            let io = TokioIo::new(stream);
                            let svc = service_fn(move |req| {
                                let inner = inner.clone();
                                async move {
                                    Ok::<Response<Full<Bytes>>, std::convert::Infallible>(
                                        handle_request(req, inner, peer).await,
                                    )
                                }
                            });
                            if let Err(e) = http1::Builder::new().max_buf_size(8192)
                                .timer(TokioTimer::new()).header_read_timeout(std::time::Duration::from_secs(10))
                                .serve_connection(io, svc).await {
                                let _ = e;
                            }
                        });
                    }
                    Err(_) => break,
                }
            }
        });
        *self.inner.io_runtime.lock().unwrap() = Some(rt);
        Ok(())
    }

    pub fn shutdown(&self) {
        self.stop_listener();
    }

    fn stop_listener(&self) {
        if let Some(tx) = self.inner.shutdown_tx.lock().unwrap().take() {
            let _ = tx.send(());
        }
        if let Some(runtime) = self.inner.io_runtime.lock().unwrap().take() {
            runtime.shutdown_background();
        }
        *self.inner.port.lock().unwrap() = None;
        self.inner.clients.lock().unwrap().clear();
    }
}

async fn handle_request(
    req: Request<Incoming>,
    inner: Arc<Inner>,
    peer: SocketAddr,
) -> Response<Full<Bytes>> {
    let path = req.uri().path().to_string();
    if !peer.ip().is_loopback() || !local_request(&req, &inner) {
        return json_response(StatusCode::FORBIDDEN, json!({"error": {"message": "Local clients only"}}));
    }
    if !authorize(&req, &inner) {
        return json_response(
            StatusCode::UNAUTHORIZED,
            json!({"error": {"message": "Invalid or missing bearer token", "type": "invalid_request_error"}}),
        );
    }

    let client_id = register_client(&inner, peer, &path);
    let resp = match (req.method(), path.as_str()) {
        (&Method::GET, "/v1/models") => models_response(&inner),
        (&Method::POST, "/v1/chat/completions") => {
            let body = match read_body(req).await {
                Ok(b) => b,
                Err(msg) => {
                    unregister_client(&inner, &client_id);
                    return json_response(
                        StatusCode::BAD_REQUEST,
                        json!({"error": {"message": msg, "type": "invalid_request_error"}}),
                    );
                }
            };
            let parsed: ChatCompletionRequest = match serde_json::from_slice(&body) {
                Ok(v) => v,
                Err(e) => {
                    unregister_client(&inner, &client_id);
                    return json_response(
                        StatusCode::BAD_REQUEST,
                        json!({"error": {"message": e.to_string(), "type": "invalid_request_error"}}),
                    );
                }
            };
            let response = complete_chat(&inner, parsed).await;
            unregister_client(&inner, &client_id);
            return response;
        }
        _ => json_response(
            StatusCode::NOT_FOUND,
            json!({
                "error": {
                    "message": "Unknown route",
                    "type": "invalid_request_error",
                    "code": "unknown_route"
                }
            }),
        ),
    };
    unregister_client(&inner, &client_id);
    resp
}

/// Host pins the actual listener, blocking DNS rebinding. Browser requests must
/// be same-origin; absent Origin is permitted for native CLI/SDK clients only.
fn local_request<B>(req: &Request<B>, inner: &Inner) -> bool {
    let Some(port) = *inner.port.lock().unwrap() else { return false; };
    let headers = req.headers();
    if headers.get_all(hyper::header::HOST).iter().count() != 1
        || headers.get_all(hyper::header::ORIGIN).iter().count() > 1 {
        return false;
    }
    let Some(host) = headers.get(hyper::header::HOST).and_then(|v| v.to_str().ok()) else { return false; };
    if host != format!("{LOOPBACK}:{port}") && host != format!("localhost:{port}") { return false; }
    if let Some(authority) = req.uri().authority() {
        if authority.as_str() != host || req.uri().scheme_str() != Some("http") { return false; }
    }
    if let Some(origin) = headers.get(hyper::header::ORIGIN) {
        if origin.to_str().ok() != Some(format!("http://{host}").as_str()) { return false; }
    }
    if let Some(site) = headers.get("sec-fetch-site") {
        if !matches!(site.to_str().ok(), Some("none" | "same-origin")) { return false; }
    }
    true
}

fn authorize<B>(req: &Request<B>, inner: &Inner) -> bool {
    if !inner.prefs.read().local_api_enabled { return false; }
    let expected = inner.token.lock().unwrap().clone().or_else(|| inner.prefs.read().local_api_token.clone());
    let Some(expected) = expected else {
        return false;
    };
    if expected.trim().is_empty() || req.headers().get_all(hyper::header::AUTHORIZATION).iter().count() != 1 {
        return false;
    }
    let auth = req
        .headers()
        .get(hyper::header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    let expected = format!("Bearer {expected}");
    auth.len() == expected.len() && auth.bytes().zip(expected.bytes()).fold(0u8, |diff, (a, b)| diff | (a ^ b)) == 0
}

fn register_client(inner: &Inner, peer: SocketAddr, path: &str) -> String {
    let id = format!("c{}", inner.next_client.fetch_add(1, Ordering::SeqCst));
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let connected_at = format!("{now}");
    inner.clients.lock().unwrap().push(ConnectedClient {
        id: id.clone(),
        addr: peer.to_string(),
        connected_at,
        last_path: path.to_string(),
    });
    id
}

fn unregister_client(inner: &Inner, id: &str) {
    inner.clients.lock().unwrap().retain(|c| c.id != id);
}

fn models_response(inner: &Inner) -> Response<Full<Bytes>> {
    let status = engine_status(inner);
    if !engine_loaded(inner) {
        return json_response(
            StatusCode::SERVICE_UNAVAILABLE,
            json!({"error": {"message": "No model is loaded", "type": "invalid_request_error", "code": "model_not_loaded"}}),
        );
    }
    let model_id = status.model_id.clone().unwrap_or_else(|| "local".into());
    let created = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    json_response(
        StatusCode::OK,
        json!({
            "object": "list",
            "data": [{
                "id": model_id,
                "object": "model",
                "created": created,
                "owned_by": "hugging-bay"
            }]
        }),
    )
}

#[derive(Debug, Deserialize)]
struct ChatCompletionRequest {
    model: Option<String>,
    messages: Vec<ChatMessageIn>,
    #[serde(default)]
    stream: bool,
    #[serde(default = "default_max_tokens")]
    max_tokens: u32,
}

fn default_max_tokens() -> u32 {
    512
}

#[derive(Debug, Deserialize)]
struct ChatMessageIn {
    role: String,
    content: String,
}

async fn complete_chat(inner: &Arc<Inner>, req: ChatCompletionRequest) -> Response<Full<Bytes>> {
    journal_request(inner, "/v1/chat/completions", req.stream);
    let status = engine_status(inner);
    if !engine_loaded(inner) {
        return json_response(
            StatusCode::SERVICE_UNAVAILABLE,
            json!({"error": {"message": "No model is loaded", "type": "invalid_request_error", "code": "model_not_loaded"}}),
        );
    }
    if let Some(model) = &req.model {
        if let Some(loaded) = &status.model_id {
            if model != loaded && model != "local" {
                return json_response(
                    StatusCode::NOT_FOUND,
                    json!({"error": {"message": "Model not loaded", "type": "invalid_request_error", "code": "model_not_found"}}),
                );
            }
        }
    }
    let messages: Vec<GenMessage> = req
        .messages
        .iter()
        .map(|m| GenMessage {
            role: crate::diagnostics::redact_tug_text(&m.role),
            content: crate::diagnostics::redact_serialized_text(&m.content),
        })
        .collect();
    let max_tokens = req.max_tokens.min(8192);
    let runtime = inner.runtime.clone();
    if req.stream {
        let body = match tauri::async_runtime::spawn_blocking(move || {
            stream_completion_blocking(runtime, messages, max_tokens, status)
        })
        .await
        {
            Ok(s) => s,
            Err(_) => "data: [DONE]\n\n".to_string(),
        };
        return Response::builder()
            .status(StatusCode::OK)
            .header(hyper::header::CONTENT_TYPE, "text/event-stream")
            .header(hyper::header::CACHE_CONTROL, "no-cache")
            .body(Full::new(Bytes::from(body)))
            .unwrap();
    }
    let result = tauri::async_runtime::spawn_blocking(move || {
        let (stream_rx, done_rx) = {
            let guard = runtime.lock().unwrap();
            let rt = guard.as_ref().ok_or_else(|| "no runtime".to_string())?;
            rt.begin_generate_api(messages, max_tokens, false).map_err(|e| e.to_string())?
        };
        EngineRuntime::wait_generate_api(stream_rx, done_rx, None).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())
    .and_then(|r| r);

    match result {
        Ok((outcome, text)) => {
            let completion_id = format!("chatcmpl-{}", crate::store::new_id());
            let body = json!({
                    "id": completion_id,
                    "object": "chat.completion",
                    "created": unix_now(),
                    "model": status.model_id.unwrap_or_else(|| "local".into()),
                    "choices": [{
                        "index": 0,
                        "message": {"role": "assistant", "content": crate::diagnostics::redact_serialized_text(&text)},
                        "finish_reason": finish_reason(&outcome)
                    }],
                    "usage": usage_from(&outcome, &text)
                });
            json_response(StatusCode::OK, body)
        }
        Err(e) => {
            let code = if e.contains("no model") || e.contains("NotLoaded") {
                "model_not_loaded"
            } else {
                "engine_error"
            };
            json_response(
                StatusCode::SERVICE_UNAVAILABLE,
                json!({"error": {"message": crate::diagnostics::redact(&e), "type": "server_error", "code": code}}),
            )
        }
    }
}

fn stream_completion_blocking(
    runtime: Arc<Mutex<Option<EngineRuntime>>>,
    messages: Vec<GenMessage>,
    max_tokens: u32,
    status: EngineStatus,
) -> String {
    let completion_id = format!("chatcmpl-{}", crate::store::new_id());
    let model = status.model_id.clone().unwrap_or_else(|| "local".into());
    let outcome = (|| {
        let (stream, done) = {
            let guard = runtime.lock().map_err(|_| "Local model unavailable.")?;
            let engine = guard.as_ref().ok_or("Local model unavailable.")?;
            engine.begin_generate_api(messages, max_tokens, true).map_err(|_| "Local model unavailable.")?
        };
        EngineRuntime::wait_generate_api(stream, done, None).map_err(|_| "Local model unavailable.")
    })();

    let first = format!(
        "data: {}\n\n",
        serde_json::to_string(&json!({
            "id": completion_id,
            "object": "chat.completion.chunk",
            "created": unix_now(),
            "model": model,
            "choices": [{"index": 0, "delta": {"role": "assistant"}, "finish_reason": null}]
        }))
        .unwrap()
    );
    let mut body = first;
    // This endpoint already returns a buffered body. Check the whole answer
    // before formatting deltas so a label and value cannot straddle chunks.
    let finish = match outcome {
        Ok((outcome, text)) => {
            let safe = crate::diagnostics::redact_serialized_text(&text);
            if !safe.is_empty() {
                push_sse_chunk(&mut body, &completion_id, &model, &safe, None);
            }
            finish_reason(&outcome)
        }
        Err(_) => "error",
    };
    push_sse_chunk(&mut body, &completion_id, &model, "", Some(finish));
    body.push_str("data: [DONE]\n\n");
    body
}

fn push_sse_chunk(body: &mut String, id: &str, model: &str, content: &str, finish: Option<&str>) {
    let delta = if finish.is_some() {
        json!({})
    } else if content.is_empty() {
        json!({"role": "assistant"})
    } else {
        json!({"content": content})
    };
    let chunk = json!({
        "id": id,
        "object": "chat.completion.chunk",
        "created": unix_now(),
        "model": model,
        "choices": [{"index": 0, "delta": delta, "finish_reason": finish}]
    });
    body.push_str(&format!("data: {}\n\n", serde_json::to_string(&chunk).unwrap()));
}

fn finish_reason(outcome: &GenerateOutcome) -> &'static str {
    match outcome {
        GenerateOutcome::Complete { .. } => "stop",
        GenerateOutcome::LengthLimited { .. } => "length",
        GenerateOutcome::Stopped { .. } => "stop",
    }
}

fn usage_from(outcome: &GenerateOutcome, text: &str) -> serde_json::Value {
    let completion_tokens = match outcome {
        GenerateOutcome::Complete { tokens, .. } | GenerateOutcome::LengthLimited { tokens, .. } | GenerateOutcome::Stopped { tokens } => *tokens,
    };
    json!({
        "prompt_tokens": 0,
        "completion_tokens": completion_tokens,
        "total_tokens": completion_tokens,
        "text_length": text.len()
    })
}

fn engine_status(inner: &Inner) -> EngineStatus {
    let guard = inner.runtime.lock().unwrap();
    guard
        .as_ref()
        .map(|r| r.status())
        .unwrap_or_else(|| EngineStatus::idle("none"))
}

fn engine_loaded(inner: &Inner) -> bool {
    let guard = inner.runtime.lock().unwrap();
    guard.as_ref().map(|r| r.is_loaded()).unwrap_or(false)
}

fn unix_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

async fn read_body(req: Request<Incoming>) -> Result<Vec<u8>, String> {
    let body = tokio::time::timeout(std::time::Duration::from_secs(30), Limited::new(req.into_body(), MAX_REQUEST_BYTES).collect())
        .await.map_err(|_| "Request body timed out".to_string())?
        .map_err(|_| "Request body exceeds 1 MiB or could not be read".to_string())?.to_bytes();
    Ok(body.to_vec())
}

fn json_response(status: StatusCode, value: serde_json::Value) -> Response<Full<Bytes>> {
    Response::builder()
        .status(status)
        .header(hyper::header::CONTENT_TYPE, "application/json")
        .body(Full::new(Bytes::from(value.to_string())))
        .unwrap()
}

fn journal_request(inner: &Inner, path: &str, stream: bool) {
    let ts = crate::store::now_iso();
    let line = format!(
        "{{\"ts\":\"{ts}\",\"path\":\"{path}\",\"stream\":{stream}}}\n",
        stream = stream
    );
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&inner.journal)
    {
        use std::io::Write;
        let _ = f.write_all(line.as_bytes());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::runtime::EngineRuntime;
    use crate::engine::{
        Device, Engine, EngineError, EngineEvent, EngineSink, EngineStatus, GenerateRequest, LoadPhase, LoadRequest,
    };
    use crate::store::Store;
    use std::net::TcpStream;
    use std::sync::atomic::AtomicBool;
    use std::time::Duration;

    fn port_from(mgr: &LocalApiManager) -> u16 {
        mgr.status()
            .base_url
            .as_ref()
            .and_then(|u| {
                u.strip_prefix(&format!("http://{LOOPBACK}:"))
                    .and_then(|rest| rest.split('/').next())
                    .and_then(|p| p.parse().ok())
            })
            .expect("listening port")
    }

    struct SlowEngine {
        delay: Duration,
        token: &'static str,
        loaded: bool,
    }

    impl Engine for SlowEngine {
        fn name(&self) -> &'static str {
            "slow"
        }
        fn load(
            &mut self,
            req: &LoadRequest,
            sink: Arc<dyn EngineSink>,
            _cancel: &AtomicBool,
        ) -> Result<crate::engine::Loaded, EngineError> {
            sink.emit(EngineEvent::LoadPhase {
                model_id: req.model_id.clone(),
                phase: LoadPhase::LoadingFile,
            });
            std::thread::sleep(self.delay);
            self.loaded = true;
            Ok(crate::engine::Loaded {
                device: Device::Cpu,
                gpu_layers: 0,
                gpu_expected: false,
                load_ms: 1,
            })
        }
        fn generate(
            &mut self,
            req: &GenerateRequest,
            sink: Arc<dyn EngineSink>,
            _stop: &AtomicBool,
        ) -> Result<GenerateOutcome, EngineError> {
            std::thread::sleep(self.delay);
            sink.emit(EngineEvent::Token {
                chat_id: req.chat_id.clone(),
                message_id: req.message_id.clone(),
                text: self.token.to_string(),
            });
            Ok(GenerateOutcome::Complete {
                tokens: 1,
                first_token_ms: Some(1),
                history_complete: true,
                context_fill_pct: None,
            })
        }
        fn unload(&mut self) {
            self.loaded = false;
        }
        fn status(&self) -> EngineStatus {
            let mut s = EngineStatus::idle("slow");
            if self.loaded {
                s.state = EngineStateKind::Ready;
                s.model_id = Some("m1".into());
            }
            s
        }
    }

    fn test_manager(engine: Box<dyn Engine>) -> (LocalApiManager, Arc<Mutex<Option<EngineRuntime>>>) {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path().join("data"));
        let sink = Arc::new(crate::engine::RecordingSink::default());
        let runtime = Arc::new(Mutex::new(Some(EngineRuntime::start(engine, store, sink))));
        let prefs = PrefsStore::new(dir.path().join("prefs.json"));
        let mgr = LocalApiManager::new(runtime.clone(), prefs, dir.path().join("local_api.jsonl"));
        (mgr, runtime)
    }

    fn http_get(port: u16, path: &str, token: Option<&str>) -> (u16, String) {
        use std::io::{Read, Write};
        use std::net::TcpStream;
        let mut stream = TcpStream::connect(format!("{LOOPBACK}:{port}")).unwrap();
        let auth = token.map(|t| format!("Authorization: Bearer {t}\r\n")).unwrap_or_default();
        let req = format!(
            "GET {path} HTTP/1.1\r\nHost: {LOOPBACK}:{port}\r\n{auth}Connection: close\r\n\r\n"
        );
        stream.write_all(req.as_bytes()).unwrap();
        let mut buf = String::new();
        stream.read_to_string(&mut buf).unwrap();
        let status = buf
            .lines()
            .next()
            .and_then(|l| l.split_whitespace().nth(1))
            .and_then(|s| s.parse().ok())
            .unwrap_or(0);
        (status, buf)
    }

    fn http_post(port: u16, path: &str, token: &str, body: &str) -> (u16, String) {
        use std::io::{Read, Write};
        use std::net::TcpStream;
        let mut stream = TcpStream::connect(format!("{LOOPBACK}:{port}")).unwrap();
        let req = format!(
            "POST {path} HTTP/1.1\r\nHost: {LOOPBACK}:{port}\r\nAuthorization: Bearer {token}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            body.len(),
            body
        );
        stream.write_all(req.as_bytes()).unwrap();
        let mut buf = String::new();
        stream.read_to_string(&mut buf).unwrap();
        let status = buf
            .lines()
            .next()
            .and_then(|l| l.split_whitespace().nth(1))
            .and_then(|s| s.parse().ok())
            .unwrap_or(0);
        (status, buf)
    }


    #[test]
    fn hardening_api_journal_and_debug_never_contain_tokens_or_prompt_text() {
        let dir = tempfile::tempdir().unwrap();
        let journal = dir.path().join("api.jsonl");
        let mgr = LocalApiManager::new(Arc::new(Mutex::new(None)), PrefsStore::new(dir.path().join("prefs.json")), journal.clone());
        mgr.set_enabled(true).unwrap();
        let status = mgr.status(); let token = status.token.as_ref().unwrap();
        assert!(!format!("{status:?}").contains(token));
        assert_eq!(http_post(port_from(&mgr), "/v1/chat/completions", token,
            r#"{"messages":[{"role":"user","content":"private-prompt-fixture"}]}"#).0, 503);
        mgr.shutdown();
        let log = std::fs::read_to_string(journal).unwrap();
        assert!(!log.contains(token)); assert!(!log.contains("private-prompt-fixture"));
    }

    #[test]
    fn browser_origins_and_rebinding_hosts_are_refused_with_a_valid_token() {
        use std::io::{Read, Write};
        let (mgr, _) = test_manager(Box::new(SlowEngine {
            delay: Duration::from_millis(1), token: "x", loaded: false,
        }));
        assert!(!mgr.status().listening);
        mgr.set_enabled(true).unwrap();
        let port = port_from(&mgr);
        let token = mgr.status().token.unwrap();
        let host = format!("{LOOPBACK}:{port}");
        for (headers, expected) in [
            (format!("Host: {host}\r\n"), 503),
            (format!("Host: {host}\r\nOrigin: http://{host}\r\nSec-Fetch-Site: same-origin\r\n"), 503),
            (format!("Host: attacker.example:{port}\r\n"), 403),
            (format!("Host: {host}\r\nOrigin: https://attacker.example\r\n"), 403),
            (format!("Host: {host}\r\nOrigin: null\r\n"), 403),
            (format!("Host: {host}\r\nOrigin: http://127.0.0.1:1\r\n"), 403),
            (format!("Host: {host}\r\nSec-Fetch-Site: cross-site\r\n"), 403),
            (format!("Host: {host}\r\nOrigin: http://{host}\r\nOrigin: http://{host}\r\n"), 403),
        ] {
            let mut socket = std::net::TcpStream::connect((LOOPBACK, port)).unwrap();
            socket.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
            write!(socket, "GET /v1/models HTTP/1.1\r\n{headers}Authorization: Bearer {token}\r\nConnection: close\r\n\r\n").unwrap();
            let mut reply = String::new();
            socket.read_to_string(&mut reply).unwrap();
            assert!(reply.starts_with(&format!("HTTP/1.1 {expected}")), "{headers}: {reply}");
            assert!(!reply.to_ascii_lowercase().contains("access-control-allow-origin"));
        }
        mgr.shutdown();
    }

    #[test]
    fn empty_or_missing_tokens_fail_closed_and_restart_repairs_them() {
        let (mgr, _) = test_manager(Box::new(SlowEngine {
            delay: Duration::from_millis(1), token: "x", loaded: false,
        }));
        for saved in [None, Some(String::new()), Some("  ".into())] {
            mgr.inner.prefs.update(("on", "off"), |p| {
                p.local_api_enabled = true;
                p.local_api_token = saved.clone();
            }).unwrap();
            *mgr.inner.token.lock().unwrap() = saved;
            let req = Request::builder().header("Authorization", "Bearer ").body(()).unwrap();
            assert!(!authorize(&req, &mgr.inner));
            mgr.ensure_from_prefs().unwrap();
            let token = mgr.status().token.unwrap();
            assert_eq!(token.len(), 64);
            assert_eq!(mgr.inner.prefs.read().local_api_token.as_deref(), Some(token.as_str()));
            assert!(mgr.status().base_url.unwrap().starts_with("http://127.0.0.1:"));
            assert_eq!(http_get(port_from(&mgr), "/v1/models", None).0, 401);
            mgr.set_enabled(false).unwrap();
            assert!(!authorize(&Request::builder().header("Authorization", format!("Bearer {token}")).body(()).unwrap(), &mgr.inner));
        }
    }

    #[test]
    fn auth_rejects_missing_and_wrong_token() {
        let (mgr, runtime) = test_manager(Box::new(SlowEngine {
            delay: Duration::from_millis(1),
            token: "hi",
            loaded: true,
        }));
        let _ = runtime.lock().unwrap().as_ref().unwrap().load(LoadRequest {
            model_id: "m1".into(),
            model_name: "M".into(),
            path: "/dev/null".into(), expected_sha256: None, });
        std::thread::sleep(Duration::from_millis(50));
        mgr.set_enabled(true).unwrap();
        std::thread::sleep(Duration::from_millis(30));
        let port = port_from(&mgr);
        let (s1, _) = http_get(port, "/v1/models", None);
        assert_eq!(s1, 401);
        let (s2, _) = http_get(port, "/v1/models", Some("wrong"));
        assert_eq!(s2, 401);
        let token = mgr.status().token.unwrap();
        let (s3, body) = http_get(port, "/v1/models", Some(&token));
        assert_eq!(s3, 200);
        assert!(body.contains("m1"));
        mgr.set_enabled(false).unwrap();
    }

    #[test]
    fn model_not_loaded_returns_service_unavailable() {
        let (mgr, _) = test_manager(Box::new(SlowEngine {
            delay: Duration::from_millis(1),
            token: "x",
            loaded: false,
        }));
        mgr.set_enabled(true).unwrap();
        std::thread::sleep(Duration::from_millis(30));
        let port = port_from(&mgr);
        let token = mgr.status().token.unwrap();
        let (status, body) = http_get(port, "/v1/models", Some(&token));
        assert_eq!(status, 503);
        assert!(body.contains("model_not_loaded"));
        mgr.set_enabled(false).unwrap();
    }

    #[test]
    fn requests_are_bounded_before_json_or_inference() {
        let (mgr, _) = test_manager(Box::new(SlowEngine {
            delay: Duration::from_millis(1), token: "x", loaded: false,
        }));
        mgr.set_enabled(true).unwrap();
        let port = port_from(&mgr);
        let token = mgr.status().token.unwrap();
        let (status, body) = http_post(port, "/v1/chat/completions", &token, &" ".repeat(MAX_REQUEST_BYTES + 1));
        assert_eq!(status, 400);
        assert!(body.contains("exceeds 1 MiB"));
        mgr.set_enabled(false).unwrap();
        assert!(!mgr.status().listening);
        assert!(mgr.status().token.is_none());
    }

    #[test]
    fn streaming_completion_returns_sse_chunks() {
        let (mgr, runtime) = test_manager(Box::new(SlowEngine {
            delay: Duration::from_millis(5),
            token: "tok",
            loaded: true,
        }));
        runtime.lock().unwrap().as_ref().unwrap().load(LoadRequest {
            model_id: "m1".into(),
            model_name: "M".into(),
            path: "/dev/null".into(), expected_sha256: None, });
        for _ in 0..100 {
            if runtime.lock().unwrap().as_ref().unwrap().is_loaded() {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        mgr.set_enabled(true).unwrap();
        std::thread::sleep(Duration::from_millis(30));
        let port = port_from(&mgr);
        let token = mgr.status().token.unwrap();
        let body = r#"{"messages":[{"role":"user","content":"hi"}],"stream":true}"#;
        let (status, resp) = http_post(port, "/v1/chat/completions", &token, body);
        assert_eq!(status, 200);
        assert!(resp.contains("text/event-stream") || resp.contains("data:"));
        assert!(resp.contains("tok"));
        assert!(resp.contains("[DONE]"));
        mgr.set_enabled(false).unwrap();
    }

    #[test]
    fn concurrent_requests_are_serialized() {
        let (mgr, runtime) = test_manager(Box::new(SlowEngine {
            delay: Duration::from_millis(200),
            token: "a",
            loaded: true,
        }));
        runtime.lock().unwrap().as_ref().unwrap().load(LoadRequest {
            model_id: "m1".into(),
            model_name: "M".into(),
            path: "/dev/null".into(), expected_sha256: None, });
        for _ in 0..100 {
            if runtime.lock().unwrap().as_ref().unwrap().is_loaded() {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        mgr.set_enabled(true).unwrap();
        std::thread::sleep(Duration::from_millis(30));
        let port = port_from(&mgr);
        let token = mgr.status().token.unwrap().clone();
        let body = r#"{"messages":[{"role":"user","content":"hi"}],"stream":false}"#;
        let t1 = std::thread::spawn({
            let body = body.clone();
            let token = token.clone();
            move || {
                let start = std::time::Instant::now();
                let (status, _) = http_post(port, "/v1/chat/completions", &token, &body);
                (status, start.elapsed())
            }
        });
        std::thread::sleep(Duration::from_millis(20));
        let t2 = std::thread::spawn({
            let body = body.clone();
            let token = token.clone();
            move || {
                let start = std::time::Instant::now();
                let (status, _) = http_post(port, "/v1/chat/completions", &token, &body);
                (status, start.elapsed())
            }
        });
        let (s1, d1) = t1.join().unwrap();
        let (s2, d2) = t2.join().unwrap();
        assert_eq!(s1, 200);
        assert_eq!(s2, 200);
        assert!(d1 + d2 >= Duration::from_millis(350), "expected queueing: {:?} {:?}", d1, d2);
        mgr.set_enabled(false).unwrap();
    }
}

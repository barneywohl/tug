//! The HTTP face: 127.0.0.1 only, bearer token on every route, no CORS.
//!
//! Admission happens here: a request either gets a permit (a slot or a place
//! in the bounded waiting room) or an immediate 503 with `Retry-After`.

use super::openai::{self, ApiError, Kind};
use super::reasoning::ThinkSplit;
use super::scheduler::{self, Event, Job, ModelState, Shared};
use bytes::Bytes;
use futures_util::StreamExt;
use http_body_util::{combinators::BoxBody, BodyExt, Full, Limited, StreamBody};
use hyper::body::{Frame, Incoming};
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper::{Method, Request, Response, StatusCode};
use hyper_util::rt::{TokioIo, TokioTimer};
use serde_json::{json, Value};
use std::convert::Infallible;
use std::net::SocketAddr;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::sync::oneshot;

pub const LOOPBACK: &str = "127.0.0.1";
const MAX_BODY: usize = 4 * 1024 * 1024;

pub type Body = BoxBody<Bytes, Infallible>;
/// Embeds a list of texts. Runs on a blocking thread.
pub type EmbedFn = Arc<dyn Fn(&[String]) -> Result<Vec<openai::EmbedOut>, String> + Send + Sync>;
/// Is the embedding model on disk right now? Checked per request, so a model
/// downloaded after the server started works without a restart.
pub type ReadyFn = Arc<dyn Fn() -> bool + Send + Sync>;

pub struct Embeddings {
    pub model_id: String,
    pub run: EmbedFn,
    pub ready: ReadyFn,
}

pub const EMBED_MISSING: &str = "The file search model is not on this computer yet. In Tug, attach a file to a chat to download the file search model, then try again.";

pub struct Routes {
    pub token: String,
    pub model_id: String,
    pub embeddings: Option<Embeddings>,
}

pub struct Server {
    pub port: u16,
    pub shared: Arc<Shared>,
    scheduler: scheduler::Handle,
    shutdown: Option<oneshot::Sender<()>>,
    rt: Option<tokio::runtime::Runtime>,
}

impl Server {
    pub fn stop(&mut self) {
        if let Some(tx) = self.shutdown.take() { let _ = tx.send(()); }
        self.scheduler.shutdown();
        if let Some(rt) = self.rt.take() { rt.shutdown_timeout(Duration::from_secs(2)); }
    }
}

impl Drop for Server {
    fn drop(&mut self) { self.stop(); }
}

struct Ctx {
    routes: Routes,
    port: u16,
    scheduler_tx: scheduler::Submitter,
}

/// Bind 127.0.0.1:`port` (0 = any free port) and serve until stopped.
pub fn serve(port: u16, routes: Routes, config: scheduler::SchedulerConfig, loader: scheduler::Loader) -> Result<Server, String> {
    if routes.token.trim().len() < 16 { return Err("The access token is missing or too short.".into()); }
    let std_listener = std::net::TcpListener::bind((LOOPBACK, port)).map_err(|e| {
        if e.kind() == std::io::ErrorKind::AddrInUse { format!("Port {port} is already in use on this computer. Pick another port.") } else { format!("Could not open port {port}: {e}") }
    })?;
    std_listener.set_nonblocking(true).map_err(|e| e.to_string())?;
    let port = std_listener.local_addr().map_err(|e| e.to_string())?.port();
    let handle = scheduler::start(config, loader);
    let shared = handle.shared.clone();
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .thread_name("hb-runtime-http")
        .enable_all()
        .build()
        .map_err(|e| e.to_string())?;
    let (shutdown_tx, mut shutdown_rx) = oneshot::channel::<()>();
    let ctx = Arc::new(Ctx { routes, port, scheduler_tx: handle.submitter() });
    rt.spawn(async move {
        let listener = match tokio::net::TcpListener::from_std(std_listener) { Ok(l) => l, Err(_) => return };
        loop {
            tokio::select! {
                _ = &mut shutdown_rx => break,
                accepted = listener.accept() => {
                    let Ok((stream, peer)) = accepted else { continue };
                    let ctx = ctx.clone();
                    tokio::spawn(async move {
                        let io = TokioIo::new(stream);
                        let svc = service_fn(move |req| { let ctx = ctx.clone(); async move { Ok::<_, Infallible>(handle_request(req, ctx, peer).await) } });
                        let _ = http1::Builder::new()
                            .timer(TokioTimer::new())
                            .header_read_timeout(Duration::from_secs(10))
                            .keep_alive(true)
                            .serve_connection(io, svc)
                            .await;
                    });
                }
            }
        }
    });
    Ok(Server { port, shared, scheduler: handle, shutdown: Some(shutdown_tx), rt: Some(rt) })
}

fn now() -> i64 { SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0) }

fn json_body(status: StatusCode, v: Value) -> Response<Body> {
    Response::builder().status(status)
        .header(hyper::header::CONTENT_TYPE, "application/json")
        .header(hyper::header::CACHE_CONTROL, "no-store")
        .body(Full::new(Bytes::from(v.to_string())).boxed()).unwrap()
}

fn error(e: ApiError) -> Response<Body> {
    json_body(StatusCode::from_u16(e.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR), e.body())
}

fn busy(shared: &Shared) -> Response<Body> {
    let mut r = error(ApiError { status: 503, code: "server_busy", message: "Every slot is busy and the waiting line is full. Try again shortly.".into() });
    r.headers_mut().insert(hyper::header::RETRY_AFTER, shared.retry_after_secs().into());
    r
}

/// Host pins the real listener (blocks DNS rebinding); browsers must be
/// same-origin. Native clients send no Origin.
fn local_request<B>(req: &Request<B>, port: u16) -> bool {
    let h = req.headers();
    if h.get_all(hyper::header::HOST).iter().count() != 1 || h.get_all(hyper::header::ORIGIN).iter().count() > 1 { return false; }
    let Some(host) = h.get(hyper::header::HOST).and_then(|v| v.to_str().ok()) else { return false };
    if host != format!("{LOOPBACK}:{port}") && host != format!("localhost:{port}") { return false; }
    if let Some(origin) = h.get(hyper::header::ORIGIN) {
        if origin.to_str().ok() != Some(format!("http://{host}").as_str()) { return false; }
    }
    if let Some(site) = h.get("sec-fetch-site") {
        if !matches!(site.to_str().ok(), Some("none" | "same-origin")) { return false; }
    }
    true
}

fn authorized<B>(req: &Request<B>, token: &str) -> bool {
    let h = req.headers();
    if h.get_all(hyper::header::AUTHORIZATION).iter().count() != 1 { return false; }
    let got = h.get(hyper::header::AUTHORIZATION).and_then(|v| v.to_str().ok()).unwrap_or("");
    let want = format!("Bearer {token}");
    got.len() == want.len() && got.bytes().zip(want.bytes()).fold(0u8, |d, (a, b)| d | (a ^ b)) == 0
}

async fn handle_request(req: Request<Incoming>, ctx: Arc<Ctx>, peer: SocketAddr) -> Response<Body> {
    if !peer.ip().is_loopback() || !local_request(&req, ctx.port) {
        return error(ApiError { status: 403, code: "forbidden", message: "Only apps on this computer can use this server.".into() });
    }
    if !authorized(&req, &ctx.routes.token) {
        let mut r = error(ApiError { status: 401, code: "invalid_api_key", message: "Missing or wrong token. Copy it from Hugging Bay Settings, Local server.".into() });
        r.headers_mut().insert(hyper::header::WWW_AUTHENTICATE, hyper::header::HeaderValue::from_static("Bearer"));
        return r;
    }
    let shared = ctx.scheduler_tx.shared.clone();
    let path = req.uri().path().trim_end_matches('/').to_string();
    match (req.method().clone(), path.as_str()) {
        (Method::GET, "/health") => health(&shared),
        (Method::GET, "/slots") => slots(&shared),
        (Method::GET, "/v1/models") => models(&ctx),
        (Method::POST, "/v1/chat/completions") => generate(req, ctx, Kind::Chat).await,
        (Method::POST, "/v1/completions") => generate(req, ctx, Kind::Text).await,
        (Method::POST, "/v1/embeddings") => embeddings(req, ctx).await,
        (_, "/health" | "/slots" | "/v1/models" | "/v1/chat/completions" | "/v1/completions" | "/v1/embeddings") =>
            error(ApiError { status: 405, code: "method_not_allowed", message: "Wrong method for this route.".into() }),
        _ => error(ApiError { status: 404, code: "unknown_route", message: format!("No route {path}.") }),
    }
}

fn health(shared: &Shared) -> Response<Body> {
    let state = shared.state();
    let active = shared.active.load(Ordering::SeqCst);
    let slots = shared.slots_planned.load(Ordering::SeqCst);
    let body = json!({
        "status": state.as_str(),
        "slots_idle": slots.saturating_sub(active),
        "slots_processing": active,
        "error": if state == ModelState::Failed { shared.last_error.lock().unwrap().clone() } else { None },
    });
    let code = match state { ModelState::Loading | ModelState::Failed => StatusCode::SERVICE_UNAVAILABLE, _ => StatusCode::OK };
    json_body(code, body)
}

fn slots(shared: &Shared) -> Response<Body> {
    let in_flight = shared.in_flight.load(Ordering::SeqCst);
    let active = shared.active.load(Ordering::SeqCst);
    json_body(StatusCode::OK, json!({
        "state": shared.state().as_str(),
        "slots": *shared.slots.lock().unwrap(),
        "processing": active,
        "waiting": in_flight.saturating_sub(active),
        "capacity": shared.capacity.load(Ordering::SeqCst),
        "served": shared.served.load(Ordering::Relaxed),
        "tokens_generated": shared.tokens_out.load(Ordering::Relaxed),
    }))
}

fn models(ctx: &Ctx) -> Response<Body> {
    let mut data = vec![json!({"id": ctx.routes.model_id, "object": "model", "created": 0, "owned_by": "hugging-bay"})];
    if let Some(e) = ctx.routes.embeddings.as_ref().filter(|e| (e.ready)()) {
        data.push(json!({"id": e.model_id, "object": "model", "created": 0, "owned_by": "hugging-bay"}));
    }
    json_body(StatusCode::OK, json!({"object": "list", "data": data}))
}

async fn read_body(req: Request<Incoming>) -> Result<Bytes, ApiError> {
    Limited::new(req.into_body(), MAX_BODY).collect().await
        .map(|c| c.to_bytes())
        .map_err(|_| ApiError { status: 413, code: "body_too_large", message: "The request body is larger than 4 MB.".into() })
}

fn check_model(asked: Option<&str>, served: &str) -> Result<(), ApiError> {
    match asked {
        None => Ok(()),
        Some(m) if m == served => Ok(()),
        Some(m) => Err(ApiError { status: 404, code: "model_not_found", message: format!("This server runs {served}, not {m}. Use model \"{served}\".") }),
    }
}

async fn generate(req: Request<Incoming>, ctx: Arc<Ctx>, kind: Kind) -> Response<Body> {
    let body = match read_body(req).await { Ok(b) => b, Err(e) => return error(e) };
    let parsed = match if kind == Kind::Chat { openai::parse_chat(&body) } else { openai::parse_completion(&body) } {
        Ok(p) => p,
        Err(e) => return error(e),
    };
    if let Err(e) = check_model(parsed.model.as_deref(), &ctx.routes.model_id) { return error(e); }
    let shared = ctx.scheduler_tx.shared.clone();
    let Some(permit) = shared.try_admit() else { return busy(&shared) };
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let job = Job { prompt: parsed.prompt, sampling: parsed.sampling, max_tokens: parsed.max_tokens, stop: parsed.stop, tx, permit };
    if ctx.scheduler_tx.submit(job).is_err() {
        return error(ApiError { status: 503, code: "server_stopping", message: "The local server is stopping.".into() });
    }
    let prefix = if kind == Kind::Chat { "chatcmpl" } else { "cmpl" };
    let id = format!("{prefix}-{}", crate::store::new_id());
    let model = ctx.routes.model_id.clone();
    let created = now();

    if !parsed.stream {
        let mut text = String::new();
        loop {
            match rx.recv().await {
                Some(Event::Text(t)) => text.push_str(&t),
                Some(Event::Done { finish, prompt_tokens, completion_tokens }) =>
                    return json_body(StatusCode::OK, openai::full_response(kind, &id, &model, created, &text, finish, prompt_tokens, completion_tokens)),
                Some(Event::Error { status, message }) => return error(ApiError { status, code: if status == 400 { "invalid_request_error" } else { "engine_error" }, message }),
                None => return error(ApiError { status: 500, code: "engine_error", message: "The model stopped without a reply.".into() }),
            }
        }
    }

    // Streaming: wait for the first event so load or prompt errors still get a
    // real status code instead of a broken 200 stream.
    let first = match rx.recv().await {
        Some(Event::Error { status, message }) => return error(ApiError { status, code: if status == 400 { "invalid_request_error" } else { "engine_error" }, message }),
        None => return error(ApiError { status: 500, code: "engine_error", message: "The model stopped without a reply.".into() }),
        Some(ev) => ev,
    };
    let include_usage = parsed.include_usage;
    let mut sent_role = false;
    // Thinking goes to delta.reasoning_content (chat) or is dropped (completions).
    let mut split = ThinkSplit::new();
    let mut render = move |ev: Event| -> (String, bool) {
        match ev {
            Event::Text(t) => (openai::part_chunks(kind, &id, &model, created, &split.push(&t), &mut sent_role), false),
            Event::Done { finish, prompt_tokens, completion_tokens } => {
                let mut s = openai::part_chunks(kind, &id, &model, created, &split.finish(), &mut sent_role);
                let first = !std::mem::replace(&mut sent_role, true);
                s.push_str(&openai::chunk(kind, &id, &model, created, None, first && kind == Kind::Chat, Some(finish)));
                if include_usage { s.push_str(&openai::usage_chunk(kind, &id, &model, created, prompt_tokens, completion_tokens)); }
                s.push_str("data: [DONE]\n\n");
                (s, true)
            }
            Event::Error { message, .. } => (format!("data: {}\n\ndata: [DONE]\n\n", json!({"error": {"message": message, "type": "server_error"}})), true),
        }
    };
    let (head, done) = render(first);
    let stream = futures_util::stream::unfold((rx, Some(head), done, render), |(mut rx, pending, mut done, mut render)| async move {
        if let Some(s) = pending.filter(|s| !s.is_empty()) { return Some((s, (rx, None, done, render))); }
        // Skip events that only fed a held tag; never send an empty frame.
        loop {
            if done { return None; }
            let (s, end) = render(rx.recv().await?);
            done = end;
            if !s.is_empty() { return Some((s, (rx, None, done, render))); }
        }
    }).map(|s| Ok::<_, Infallible>(Frame::data(Bytes::from(s))));
    Response::builder().status(StatusCode::OK)
        .header(hyper::header::CONTENT_TYPE, "text/event-stream")
        .header(hyper::header::CACHE_CONTROL, "no-cache")
        .body(BodyExt::boxed(StreamBody::new(stream))).unwrap()
}

async fn embeddings(req: Request<Incoming>, ctx: Arc<Ctx>) -> Response<Body> {
    let body = match read_body(req).await { Ok(b) => b, Err(e) => return error(e) };
    let parsed = match openai::parse_embeddings(&body) { Ok(p) => p, Err(e) => return error(e) };
    let Some(emb) = ctx.routes.embeddings.as_ref().filter(|e| (e.ready)()) else {
        return error(ApiError { status: 404, code: "model_not_found", message: EMBED_MISSING.into() });
    };
    // There is exactly one embedding model, so any model name (the chat
    // model's, "text-embedding-3-small", ...) gets it; the reply names it.
    let _ = parsed.model;
    let shared = ctx.scheduler_tx.shared.clone();
    let Some(permit) = shared.try_admit() else { return busy(&shared) };
    let run = emb.run.clone();
    let model_id = emb.model_id.clone();
    let input = parsed.input;
    let result = tokio::task::spawn_blocking(move || { let _permit = permit; run(&input) }).await;
    match result {
        Ok(Ok(outs)) => json_body(StatusCode::OK, openai::embeddings_response(&model_id, outs, parsed.format)),
        Ok(Err(message)) => error(ApiError { status: 400, code: "embedding_failed", message }),
        Err(_) => error(ApiError { status: 500, code: "embedding_failed", message: "The embedding job stopped.".into() }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime_server::scheduler::tests::Fake;
    use crate::runtime_server::scheduler::{Backend, SchedulerConfig};
    use std::io::{Read, Write};

    pub const TOKEN: &str = "test-token-0123456789abcdef";

    fn server(slots: usize, queue: u32, reply: usize, delay_ms: u64) -> Server {
        server_with(slots, queue, move || Fake::new(slots, reply, Duration::from_millis(delay_ms)), true)
    }

    fn server_with(slots: usize, queue: u32, fake: impl Fn() -> Fake + Send + 'static, embed_ready: bool) -> Server {
        let loader: scheduler::Loader = Box::new(move || Ok(Box::new(fake()) as Box<dyn Backend>));
        let emb: EmbedFn = Arc::new(|texts: &[String]| Ok(texts.iter().map(|t| openai::EmbedOut {
            vector: vec![t.len() as f32, 1.0], tokens: t.len().min(512) as u32, truncated: t.len() > 512 }).collect()));
        let ready: ReadyFn = Arc::new(move || embed_ready);
        serve(0, Routes { token: TOKEN.into(), model_id: "tiny".into(), embeddings: Some(Embeddings { model_id: "embed".into(), run: emb, ready }) },
              SchedulerConfig { idle_unload: None, queue: Some(queue), slots_hint: slots as u32 }, loader).unwrap()
    }

    fn sse_json(body: &str) -> Vec<Value> {
        body.split("data: ").skip(1).map(|l| l.lines().next().unwrap_or("").trim()).filter(|l| l.starts_with('{')).map(|l| serde_json::from_str(l).unwrap()).collect()
    }

    #[test]
    fn thinking_never_leaks_into_content() {
        let reply = "<think>\nThe user says hi.\n</think>\n\nHello there";
        let srv = server_with(1, 2, move || Fake::scripted(1, reply), true);
        let (code, body) = call(srv.port, "POST", "/v1/chat/completions", Some(TOKEN), Some(r#"{"messages":[{"role":"user","content":"hi"}]}"#), "");
        assert_eq!(code, 200, "{body}");
        let json: Value = serde_json::from_str(body.split("\r\n\r\n").nth(1).unwrap()).unwrap();
        assert_eq!(json["choices"][0]["message"]["content"], "Hello there");
        assert_eq!(json["choices"][0]["message"]["reasoning_content"], "The user says hi.");
        // Streaming: one byte per token, so every tag is split across chunks.
        let (code, body) = call(srv.port, "POST", "/v1/chat/completions", Some(TOKEN), Some(r#"{"messages":[{"role":"user","content":"hi"}],"stream":true}"#), "");
        assert_eq!(code, 200);
        let chunks = sse_json(&body);
        let field = |name: &str| chunks.iter().filter_map(|c| c["choices"][0]["delta"][name].as_str()).collect::<String>();
        assert_eq!(field("content"), "Hello there", "{body}");
        assert_eq!(field("reasoning_content"), "The user says hi.", "{body}");
        assert!(!body.contains("think>"), "{body}");
        assert_eq!(chunks.iter().filter(|c| c["choices"][0]["delta"]["role"] == "assistant").count(), 1);
        // Completions: thinking is dropped from text.
        let (code, body) = call(srv.port, "POST", "/v1/completions", Some(TOKEN), Some(r#"{"prompt":"x","max_tokens":200}"#), "");
        assert_eq!(code, 200);
        assert!(body.contains(r#""text":"Hello there""#), "{body}");
    }

    #[test]
    fn template_opened_thinking_is_split_while_streaming() {
        // The prompt ends with an open think block; the reply only closes it.
        let srv = server_with(1, 2, || Fake::scripted(1, "Adding.</think>\n\n4"), true);
        let (code, body) = call(srv.port, "POST", "/v1/chat/completions", Some(TOKEN), Some(r#"{"messages":[{"role":"user","content":"2+2 <think>\n"}],"stream":true}"#), "");
        assert_eq!(code, 200);
        let chunks = sse_json(&body);
        let field = |name: &str| chunks.iter().filter_map(|c| c["choices"][0]["delta"][name].as_str()).collect::<String>();
        assert_eq!(field("content"), "4", "{body}");
        assert_eq!(field("reasoning_content"), "Adding.", "{body}");
    }

    #[test]
    fn embeddings_accept_sdk_defaults_and_any_model_name() {
        let srv = server(1, 2, 1, 0);
        let (code, body) = call(srv.port, "POST", "/v1/embeddings", Some(TOKEN), Some(r#"{"model":"text-embedding-3-small","input":"ab","encoding_format":"base64"}"#), "");
        assert_eq!(code, 200, "{body}");
        let json: Value = serde_json::from_str(body.split("\r\n\r\n").nth(1).unwrap()).unwrap();
        assert_eq!(json["model"], "embed", "the reply names the real model");
        use base64::Engine as _;
        let bytes = base64::engine::general_purpose::STANDARD.decode(json["data"][0]["embedding"].as_str().unwrap()).unwrap();
        assert_eq!(bytes, [2.0f32.to_le_bytes(), 1.0f32.to_le_bytes()].concat());
        let long = "x".repeat(600);
        let (code, body) = call(srv.port, "POST", "/v1/embeddings", Some(TOKEN), Some(&format!(r#"{{"model":"tiny","input":["a","{long}"]}}"#)), "");
        assert_eq!(code, 200, "{body}");
        assert!(body.contains(r#""truncated_inputs":[1]"#) && body.contains(r#""prompt_tokens":513"#), "{body}");
    }

    #[test]
    fn missing_embedding_model_says_what_to_download() {
        let srv = server_with(1, 2, || Fake::new(1, 1, Duration::ZERO), false);
        let (code, body) = call(srv.port, "POST", "/v1/embeddings", Some(TOKEN), Some(r#"{"input":"a"}"#), "");
        assert_eq!(code, 404);
        assert!(body.contains("In Tug, attach a file to a chat to download the file search model"), "{body}");
        assert!(!body.contains('\u{2014}'), "no em dashes");
        let (_, models) = call(srv.port, "GET", "/v1/models", Some(TOKEN), None, "");
        assert!(!models.contains(r#""id":"embed""#), "{models}");
    }

    /// Minimal HTTP/1.1 client: (status, headers+body text).
    pub fn call(port: u16, method: &str, path: &str, token: Option<&str>, body: Option<&str>, extra: &str) -> (u16, String) {
        let mut s = std::net::TcpStream::connect((LOOPBACK, port)).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(60))).unwrap();
        let auth = token.map(|t| format!("Authorization: Bearer {t}\r\n")).unwrap_or_default();
        let body = body.unwrap_or("");
        write!(s, "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n{auth}{extra}Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
        let mut out = String::new();
        s.read_to_string(&mut out).unwrap();
        let status = out.split(' ').nth(1).and_then(|c| c.parse().ok()).unwrap_or(0);
        (status, out)
    }

    #[test]
    fn token_and_host_are_required() {
        let srv = server(1, 1, 2, 0);
        assert_eq!(call(srv.port, "GET", "/v1/models", None, None, "").0, 401);
        assert_eq!(call(srv.port, "GET", "/v1/models", Some("wrong-token-wrong-token"), None, "").0, 401);
        assert_eq!(call(srv.port, "GET", "/v1/models", Some(TOKEN), None, "Origin: http://evil.example\r\n").0, 403);
        let mut s = std::net::TcpStream::connect((LOOPBACK, srv.port)).unwrap();
        write!(s, "GET /v1/models HTTP/1.1\r\nHost: evil.example\r\nAuthorization: Bearer {TOKEN}\r\nConnection: close\r\n\r\n").unwrap();
        let mut out = String::new();
        s.read_to_string(&mut out).unwrap();
        assert!(out.starts_with("HTTP/1.1 403"), "{out}");
        let (code, body) = call(srv.port, "GET", "/v1/models", Some(TOKEN), None, "");
        assert_eq!(code, 200);
        assert!(body.contains(r#""id":"tiny""#) && body.contains(r#""id":"embed""#));
        assert_eq!(call(srv.port, "GET", "/nope", Some(TOKEN), None, "").0, 404);
        assert_eq!(call(srv.port, "GET", "/v1/chat/completions", Some(TOKEN), None, "").0, 405);
    }

    #[test]
    fn binds_loopback_only() {
        let srv = server(1, 1, 1, 0);
        assert!(std::net::TcpStream::connect(("127.0.0.1", srv.port)).is_ok());
        // Not reachable on another local address of this machine.
        if let Ok(ifs) = std::net::UdpSocket::bind("0.0.0.0:0").and_then(|s| { s.connect("10.255.255.255:9")?; s.local_addr() }) {
            if !ifs.ip().is_loopback() && !ifs.ip().is_unspecified() {
                assert!(std::net::TcpStream::connect_timeout(&SocketAddr::new(ifs.ip(), srv.port), Duration::from_millis(300)).is_err());
            }
        }
    }

    #[test]
    fn chat_stream_and_completion_round_trip() {
        let srv = server(2, 2, 3, 0);
        let (code, body) = call(srv.port, "POST", "/v1/chat/completions", Some(TOKEN), Some(r#"{"model":"tiny","messages":[{"role":"user","content":"hi"}]}"#), "");
        assert_eq!(code, 200, "{body}");
        assert!(body.contains(r#""content":"abc""#) && body.contains(r#""finish_reason":"stop""#), "{body}");
        let (code, body) = call(srv.port, "POST", "/v1/chat/completions", Some(TOKEN), Some(r#"{"messages":[{"role":"user","content":"hi"}],"stream":true,"stream_options":{"include_usage":true}}"#), "");
        assert_eq!(code, 200);
        assert!(body.contains("text/event-stream") && body.contains(r#""role":"assistant""#) && body.contains("data: [DONE]") && body.contains(r#""total_tokens""#), "{body}");
        let (code, body) = call(srv.port, "POST", "/v1/completions", Some(TOKEN), Some(r#"{"model":"tiny","prompt":"Once","max_tokens":2}"#), "");
        assert_eq!(code, 200);
        assert!(body.contains(r#""text":"ab""#) && body.contains(r#""finish_reason":"length""#), "{body}");
        let (code, body) = call(srv.port, "POST", "/v1/chat/completions", Some(TOKEN), Some(r#"{"model":"gpt-4o","messages":[{"role":"user","content":"hi"}]}"#), "");
        assert_eq!(code, 404);
        assert!(body.contains("model_not_found"));
        let (code, body) = call(srv.port, "POST", "/v1/embeddings", Some(TOKEN), Some(r#"{"model":"embed","input":["ab","abc"]}"#), "");
        assert_eq!(code, 200);
        assert!(body.contains(r#""embedding":[2.0,1.0]"#) && body.contains(r#""index":1"#), "{body}");
        let (code, body) = call(srv.port, "GET", "/health", Some(TOKEN), None, "");
        assert_eq!(code, 200);
        assert!(body.contains(r#""status":"ok""#));
        let (code, body) = call(srv.port, "GET", "/slots", Some(TOKEN), None, "");
        assert_eq!(code, 200);
        assert!(body.contains(r#""capacity":4"#) && body.contains(r#""served":3"#), "{body}");
    }

    #[test]
    fn full_queue_answers_503_with_retry_after() {
        // 2 slots + 2 waiting = 4 admitted; replies are slow so all are held.
        let srv = server(2, 2, 200, 5);
        let port = srv.port;
        let barrier = Arc::new(std::sync::Barrier::new(8));
        let handles: Vec<_> = (0..8).map(|_| {
            let b = barrier.clone();
            std::thread::spawn(move || { b.wait(); call(port, "POST", "/v1/chat/completions", Some(TOKEN), Some(r#"{"messages":[{"role":"user","content":"go"}]}"#), "") })
        }).collect();
        let results: Vec<_> = handles.into_iter().map(|h| h.join().unwrap()).collect();
        let ok = results.iter().filter(|r| r.0 == 200).count();
        let busy: Vec<_> = results.iter().filter(|r| r.0 == 503).collect();
        assert_eq!(ok + busy.len(), 8, "{results:?}");
        assert_eq!(ok, 4, "exactly slots + waiting room were admitted");
        assert!(busy.iter().all(|r| r.1.to_ascii_lowercase().contains("retry-after: ") && r.1.contains("server_busy")));
    }
}

//! Hugging Bay Runtime: one loaded model shared by many local agents through
//! an OpenAI-compatible server on 127.0.0.1.
//!
//! Design (see docs/runtime-server.md):
//! - In-process llama.cpp (the same `llama-cpp-2` build, Metal on macOS and the
//!   measured CPU/GPU choice elsewhere) with a continuous-batching scheduler
//!   over N sequences, instead of bundling upstream `llama-server`.
//! - It runs in a child process of the app (`--hb-runtime`), so a native abort
//!   or out-of-memory in a busy server never takes the app window down, and
//!   idle unload gives every byte back.
//! - Rules: 127.0.0.1 only (no LAN option), a bearer token on every route,
//!   off by default, prompts and replies are never logged or sent anywhere,
//!   and only structurally valid, fingerprinted GGUF chat files are served.

pub mod http;
pub mod openai;
pub mod reasoning;
pub mod scheduler;
pub mod stop;
pub mod threads;
#[cfg(feature = "llama-engine")]
pub mod llama_backend;

use serde::{Deserialize, Serialize};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub const DEFAULT_PORT: u16 = 11435;
pub const DEFAULT_SLOT_CTX: u32 = 4096;
pub const DEFAULT_IDLE_MINUTES: u32 = 10;
pub const DEFAULT_MAX_CONCURRENT: u32 = 8;
pub const MAX_SLOTS: u32 = 8;
/// Default parallel slots when generation shares CPU cores or a GPU without
/// fast batching (Vulkan/DirectML, often integrated).
pub const CPU_SLOTS: u32 = 2;

fn default_max_concurrent() -> u32 { DEFAULT_MAX_CONCURRENT }
pub const CHILD_ARG: &str = "--hb-runtime";
pub const SETTINGS_FILE: &str = "runtime-server.json";
pub const EMBED_MODEL_ID: &str = "hb-file-search-embedding";

// ------------------------------------------------------------------ planning

#[derive(Debug, Clone)]
pub struct SlotPlanInput {
    pub memory_bytes: u64,
    pub model_bytes: u64,
    pub kv_bytes_per_token: u64,
    pub slot_ctx: u32,
    /// A GPU that batches well (Metal or CUDA).
    pub gpu: bool,
}

/// Slots that fit in memory: this server may use about 60% of RAM (the OS,
/// the app and possibly a chat model need the rest). The weights and ~0.5 GiB
/// of compute buffers come first; each slot then costs its KV cache.
pub fn memory_slots(i: &SlotPlanInput) -> u32 {
    const RESERVE: u64 = 512 * 1024 * 1024;
    let budget = i.memory_bytes / 10 * 6;
    let headroom = budget.saturating_sub(i.model_bytes + RESERVE);
    let per_slot = i.kv_bytes_per_token.saturating_mul(u64::from(i.slot_ctx)).max(1);
    ((headroom / per_slot).min(u64::from(MAX_SLOTS)) as u32).max(1)
}

/// Default parallel slots. Metal/CUDA batching scales well up to 8. On the
/// CPU (and Vulkan/DirectML GPUs) every extra stream splits the same cores and
/// memory bandwidth and reserves another full KV cache, so one client got a
/// fraction of chat speed; the default is 2 there.
pub fn plan_slots(i: &SlotPlanInput) -> u32 {
    memory_slots(i).min(if i.gpu { MAX_SLOTS } else { CPU_SLOTS })
}

/// Slots to load: a concurrency the user chose explicitly (Settings or
/// `HB_RUNTIME_SLOTS`) is honoured up to what fits in memory; otherwise the
/// default plan caps it.
pub fn choose_slots(requested: Option<u32>, explicit: bool, i: &SlotPlanInput) -> u32 {
    match requested {
        Some(r) if explicit => r.clamp(1, MAX_SLOTS).min(memory_slots(i)),
        Some(r) => r.max(1).min(plan_slots(i)),
        None => plan_slots(i),
    }
}

fn env_u32(name: &str) -> Option<u32> { std::env::var(name).ok().and_then(|v| v.trim().parse().ok()).filter(|v| *v > 0) }

/// The id clients send as `model`: the file name without `.gguf`, lowercased.
pub fn api_model_id(path: &str) -> String {
    let stem = Path::new(path).file_stem().and_then(|s| s.to_str()).unwrap_or("local-model");
    stem.to_ascii_lowercase().chars().map(|c| if c.is_ascii_alphanumeric() || "._-".contains(c) { c } else { '-' }).collect()
}

pub fn new_token() -> String {
    let mut buf = [0u8; 24];
    getrandom::getrandom(&mut buf).expect("random token");
    format!("hb-local-{}", hex::encode(buf))
}

// ------------------------------------------------------------------ server

/// Everything the server process needs. Sent to the child on stdin (never on
/// the command line, where other processes could read the token).
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServeConfig {
    pub port: u16,
    pub token: String,
    pub model_path: String,
    #[serde(default)]
    pub model_sha256: Option<String>,
    pub model_id: String,
    #[serde(default)]
    pub embed_path: Option<String>,
    #[serde(default)]
    pub slots: Option<u32>,
    /// `slots` was chosen by the user (not the default), so the CPU default
    /// cap does not apply.
    #[serde(default)]
    pub slots_explicit: bool,
    #[serde(default)]
    pub queue: Option<u32>,
    pub slot_ctx: u32,
    pub idle_secs: u64,
    #[serde(default)]
    pub data_dir: Option<String>,
}

impl std::fmt::Debug for ServeConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ServeConfig").field("port", &self.port).field("token", &"[redacted]")
            .field("model_id", &self.model_id).field("slots", &self.slots).finish()
    }
}

/// Start serving `cfg` in this process. The model loads on the first request.
pub fn start(cfg: &ServeConfig) -> Result<http::Server, String> {
    let loader = make_loader(cfg)?;
    let embeddings = cfg.embed_path.as_ref().and_then(|p| embed_route(Path::new(p)));
    let slots_hint = cfg.slots.unwrap_or(DEFAULT_MAX_CONCURRENT);
    http::serve(
        cfg.port,
        http::Routes { token: cfg.token.clone(), model_id: cfg.model_id.clone(), embeddings },
        scheduler::SchedulerConfig {
            idle_unload: (cfg.idle_secs > 0).then(|| Duration::from_secs(cfg.idle_secs)),
            queue: cfg.queue,
            slots_hint,
        },
        loader,
    )
}

#[cfg(feature = "llama-engine")]
fn make_loader(cfg: &ServeConfig) -> Result<scheduler::Loader, String> {
    if !Path::new(&cfg.model_path).is_file() { return Err("The model file is not on this computer any more.".into()); }
    let opts = llama_backend::LoadOptions { path: cfg.model_path.clone(), slot_ctx: cfg.slot_ctx, slots: cfg.slots, slots_explicit: cfg.slots_explicit };
    let expected = cfg.model_sha256.clone();
    Ok(Box::new(move || {
        // An import's recorded hash establishes local file identity, not
        // catalog provenance. Recheck before every native load, including
        // after idle unload; status polling never hashes multi-GB files.
        verify_model_identity(Path::new(&opts.path), expected.as_deref())?;
        llama_backend::LlamaSlots::load(&opts).map(|b| Box::new(b) as Box<dyn scheduler::Backend>)
    }))
}

/// (path, length, modified time, verified sha256) of the last file that passed.
type IdentityStamp = (PathBuf, u64, Option<std::time::SystemTime>, String);
static VERIFIED: Mutex<Option<IdentityStamp>> = Mutex::new(None);

fn verify_model_identity(path: &Path, expected: Option<&str>) -> Result<(), String> {
    let Some(expected) = expected else { return Ok(()) };
    // Reloads after idle unload skip the multi-GB rehash while the file's
    // length and modified time are unchanged since it last passed here.
    let stamp = std::fs::metadata(path).ok().map(|m| (path.to_path_buf(), m.len(), m.modified().ok()));
    if let (Some((p, len, mtime)), Ok(cache)) = (&stamp, VERIFIED.lock()) {
        if cache.as_ref().is_some_and(|(cp, cl, cm, sha)| cp == p && cl == len && cm == mtime && mtime.is_some() && sha.eq_ignore_ascii_case(expected)) {
            return Ok(());
        }
    }
    let (actual, _) = crate::verify::sha256_file(path, |_, _| {}).map_err(|_| "The model file could not be checked. Import it again.")?;
    if !actual.eq_ignore_ascii_case(expected) { return Err("The model file changed since it was added. Import or download it again before serving it.".into()); }
    if let (Some((p, len, mtime)), Ok(mut cache)) = (stamp, VERIFIED.lock()) { *cache = Some((p, len, mtime, actual)); }
    Ok(())
}

#[cfg(not(feature = "llama-engine"))]
fn make_loader(_: &ServeConfig) -> Result<scheduler::Loader, String> {
    Err("This build does not include the local engine.".into())
}

/// The app's file-search embedding model, served only after its pinned SHA-256
/// check passes (done once, on first use). The route exists even before the
/// model is downloaded: requests then get a clear message, and a later
/// download works without restarting the server.
#[cfg(feature = "llama-engine")]
fn embed_route(path: &Path) -> Option<http::Embeddings> {
    use crate::file_chat::embedding::Embedder;
    let data = path.parent()?.parent()?.to_path_buf();
    let model_file = path.to_path_buf();
    let cell: Arc<Mutex<Option<Embedder>>> = Arc::new(Mutex::new(None));
    let run: http::EmbedFn = Arc::new(move |texts: &[String]| {
        let cancel = std::sync::atomic::AtomicBool::new(false);
        let mut guard = cell.lock().map_err(|_| "embedding model unavailable".to_string())?;
        if guard.is_none() { *guard = Some(Embedder::load(&data, &cancel)?); }
        let e = guard.as_ref().unwrap();
        texts.iter().map(|t| e.embed_api(t, &cancel).map(|(vector, tokens, truncated)| openai::EmbedOut { vector, tokens, truncated })).collect()
    });
    Some(http::Embeddings { model_id: EMBED_MODEL_ID.into(), run, ready: Arc::new(move || model_file.is_file()) })
}

#[cfg(not(feature = "llama-engine"))]
fn embed_route(_: &Path) -> Option<http::Embeddings> { None }

/// Live numbers the child reports to the app once a second.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Live {
    pub state: String,
    pub active: u32,
    pub processing: u32,
    pub slots: u32,
    pub served: u64,
    pub tokens_generated: u64,
    #[serde(default)]
    pub error: Option<String>,
}

fn live(shared: &scheduler::Shared) -> Live {
    use std::sync::atomic::Ordering::*;
    Live {
        state: shared.state().as_str().into(),
        active: shared.in_flight.load(SeqCst),
        processing: shared.active.load(SeqCst),
        slots: shared.slots_planned.load(SeqCst),
        served: shared.served.load(Relaxed),
        tokens_generated: shared.tokens_out.load(Relaxed),
        error: if shared.state() == scheduler::ModelState::Failed { shared.last_error.lock().unwrap().clone() } else { None },
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "camelCase")]
enum ChildLine {
    Ready { port: u16 },
    Status { live: Live },
    Failed { reason: String },
}

/// Entry point of the `--hb-runtime` child process. Reads one JSON config line
/// on stdin, serves until stdin closes (the app quit or turned it off).
pub fn child_main() -> i32 {
    let mut stdin = BufReader::new(std::io::stdin());
    let mut line = String::new();
    if stdin.read_line(&mut line).is_err() { return 2; }
    let out = Arc::new(Mutex::new(std::io::stdout()));
    let say = |l: &ChildLine| {
        let mut o = out.lock().unwrap();
        let _ = writeln!(o, "{}", serde_json::to_string(l).unwrap_or_default());
        let _ = o.flush();
    };
    let cfg: ServeConfig = match serde_json::from_str(line.trim()) {
        Ok(c) => c,
        Err(_) => { say(&ChildLine::Failed { reason: "bad config".into() }); return 2; }
    };
    if let Some(dir) = &cfg.data_dir { crate::engine::backend_choice::set_cache_dir(PathBuf::from(dir)); }
    let mut server = match start(&cfg) {
        Ok(s) => s,
        Err(reason) => { say(&ChildLine::Failed { reason }); return 1; }
    };
    say(&ChildLine::Ready { port: server.port });
    // Stdin EOF = the app is gone or asked us to stop.
    let (eof_tx, eof_rx) = std::sync::mpsc::channel::<()>();
    std::thread::spawn(move || { let mut sink = String::new(); while matches!(stdin.read_line(&mut sink), Ok(n) if n > 0) { sink.clear(); } let _ = eof_tx.send(()); });
    let mut last = Live::default();
    loop {
        match eof_rx.recv_timeout(Duration::from_millis(500)) {
            Ok(()) | Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
        }
        let now = live(&server.shared);
        if now != last { say(&ChildLine::Status { live: now.clone() }); last = now; }
    }
    server.stop();
    0
}

// ------------------------------------------------------------------ app side

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Settings {
    pub enabled: bool,
    pub port: u16,
    pub token: Option<String>,
    /// Library row id of the model to serve.
    pub model_id: Option<String>,
    pub idle_minutes: u32,
    /// Parallel in-flight chat requests for local agent swarms (capped by memory at load).
    #[serde(default = "default_max_concurrent")]
    pub max_concurrent: u32,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            enabled: false,
            port: DEFAULT_PORT,
            token: None,
            model_id: None,
            idle_minutes: DEFAULT_IDLE_MINUTES,
            max_concurrent: DEFAULT_MAX_CONCURRENT,
        }
    }
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ServableModel {
    pub id: String,
    pub name: String,
    pub api_id: String,
    pub source: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    pub enabled: bool,
    /// off | starting | running | error
    pub phase: String,
    pub port: u16,
    pub base_url: Option<String>,
    pub token: Option<String>,
    pub model: Option<ServableModel>,
    pub models: Vec<ServableModel>,
    pub embeddings: bool,
    pub live: Live,
    pub error: Option<String>,
    pub max_concurrent: u32,
    pub max_concurrent_cap: u32,
}

fn admitted(row: &crate::store::ModelRow) -> bool {
    let fingerprinted_import = !row.app_managed && row.sha256.as_ref().is_some_and(|hash|
        hash.len() == 64 && hash.bytes().all(|byte| byte.is_ascii_hexdigit()));
    !row.scan_flagged && row.import_check.as_deref() != Some("mismatched")
        && (row.app_managed && row.checked || fingerprinted_import)
        && !row.expected_sha256.as_ref().zip(row.sha256.as_ref()).is_some_and(|(expected, actual)| !expected.eq_ignore_ascii_case(actual))
}

/// Checked downloads and explicitly imported, fingerprinted chat files.
pub fn servable_models(store: &crate::store::Store) -> Vec<(ServableModel, String)> {
    let Ok(lib) = store.load_library() else { return vec![] };
    lib.models.into_iter()
        .filter(|m| admitted(m) && m.path.to_ascii_lowercase().ends_with(".gguf") && Path::new(&m.path).is_file())
        .filter(|m| crate::engine::model_format::validate_chat_file(Path::new(&m.path)).is_ok())
        .map(|m| (ServableModel { api_id: api_model_id(&m.path), id: m.id, name: m.name,
            source: if m.app_managed { "checked-download" } else { "local-import" }.into() }, m.path))
        .collect()
}

struct Proc {
    child: Child,
    _stdin: ChildStdin,
}

impl Drop for Proc {
    fn drop(&mut self) {
        // Closing stdin asks the child to stop; kill if it lingers.
        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        while std::time::Instant::now() < deadline {
            if matches!(self.child.try_wait(), Ok(Some(_))) { return; }
            std::thread::sleep(Duration::from_millis(50));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[derive(Default)]
struct LiveState {
    phase: String,
    model_id: Option<String>,
    live: Live,
    error: Option<String>,
    generation: u64,
}

#[derive(Clone)]
pub struct Manager {
    data: PathBuf,
    store: crate::store::Store,
    settings: Arc<Mutex<Settings>>,
    proc: Arc<Mutex<Option<Proc>>>,
    state: Arc<Mutex<LiveState>>,
}

impl Manager {
    pub fn new(data: PathBuf, store: crate::store::Store) -> Self {
        let settings = std::fs::read(data.join(SETTINGS_FILE)).ok()
            .and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        Manager { data, store, settings: Arc::new(Mutex::new(settings)), proc: Arc::default(), state: Arc::new(Mutex::new(LiveState { phase: "off".into(), ..Default::default() })) }
    }

    fn save(&self, s: &Settings) -> Result<(), String> {
        crate::prefs::write_atomic(&self.data.join(SETTINGS_FILE), s).map_err(|e| e.to_string())
    }

    pub fn settings(&self) -> Settings { self.settings.lock().unwrap().clone() }

    fn pick_model(&self, s: &Settings) -> Option<(ServableModel, String)> {
        let all = servable_models(&self.store);
        s.model_id.as_ref().and_then(|id| all.iter().find(|(m, _)| &m.id == id).cloned()).or_else(|| all.into_iter().next())
    }

    pub fn status(&self) -> Status {
        let s = self.settings();
        let st = self.state.lock().unwrap();
        let models: Vec<ServableModel> = servable_models(&self.store).into_iter().map(|(m, _)| m).collect();
        let model = s.model_id.as_ref().and_then(|id| models.iter().find(|m| &m.id == id).cloned()).or_else(|| models.first().cloned());
        let running = st.phase == "running";
        let max_concurrent = s.max_concurrent.clamp(1, MAX_SLOTS);
        Status {
            enabled: s.enabled,
            phase: if s.enabled { st.phase.clone() } else { "off".into() },
            port: s.port,
            base_url: running.then(|| format!("http://{}:{}/v1", http::LOOPBACK, s.port)),
            token: if s.enabled { s.token.clone() } else { None },
            model,
            models,
            embeddings: crate::file_chat::embedding::model_path(&self.data).is_file(),
            live: if running { st.live.clone() } else { Live::default() },
            error: if s.enabled { st.error.clone() } else { None },
            max_concurrent,
            max_concurrent_cap: MAX_SLOTS,
        }
    }

    pub fn update(&self, f: impl FnOnce(&mut Settings)) -> Result<Status, String> {
        let next = { let mut s = self.settings.lock().unwrap(); f(&mut s); if s.enabled && s.token.as_deref().map_or(true, |t| t.len() < 16) { s.token = Some(new_token()); } s.clone() };
        self.save(&next)?;
        self.restart();
        Ok(self.status())
    }

    /// Start (or restart) the child to match the settings; stop it when off.
    pub fn restart(&self) {
        self.stop();
        let s = self.settings();
        if !s.enabled { return; }
        let Some((model, path)) = self.pick_model(&s) else {
            let mut st = self.state.lock().unwrap();
            st.phase = "error".into();
            st.error = Some("Add a GGUF chat model in Library or download a checked model first.".into());
            return;
        };
        let model_sha256 = self.store.load_library().ok().and_then(|lib| lib.models.into_iter().find(|row| row.id == model.id)).and_then(|row| row.sha256);
        if model.source == "local-import" && model_sha256.is_none() {
            let mut st = self.state.lock().unwrap();
            st.phase = "error".into();
            st.error = Some("The imported model identity changed. Import the model again before starting the API.".into());
            return;
        }
        let embed = crate::file_chat::embedding::model_path(&self.data);
        let cfg = ServeConfig {
            port: s.port,
            token: s.token.clone().unwrap_or_default(),
            model_path: path,
            model_sha256,
            model_id: model.api_id.clone(),
            embed_path: Some(embed.to_string_lossy().into_owned()),
            slots: env_u32("HB_RUNTIME_SLOTS").or(Some(s.max_concurrent.clamp(1, MAX_SLOTS))),
            // Settings default (8) is not a user choice; CPU machines then get CPU_SLOTS.
            slots_explicit: env_u32("HB_RUNTIME_SLOTS").is_some() || s.max_concurrent != DEFAULT_MAX_CONCURRENT,
            queue: env_u32("HB_RUNTIME_QUEUE"),
            slot_ctx: env_u32("HB_RUNTIME_CTX").unwrap_or(DEFAULT_SLOT_CTX),
            idle_secs: u64::from(s.idle_minutes) * 60,
            data_dir: Some(self.data.to_string_lossy().into_owned()),
        };
        let generation = { let mut st = self.state.lock().unwrap(); st.generation += 1; st.phase = "starting".into(); st.model_id = Some(model.id.clone()); st.error = None; st.live = Live::default(); st.generation };
        match self.spawn(&cfg, generation) {
            Ok(p) => *self.proc.lock().unwrap() = Some(p),
            Err(e) => { let mut st = self.state.lock().unwrap(); st.phase = "error".into(); st.error = Some(e); }
        }
    }

    fn spawn(&self, cfg: &ServeConfig, generation: u64) -> Result<Proc, String> {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let mut child = Command::new(exe).arg(CHILD_ARG)
            .stdin(Stdio::piped()).stdout(Stdio::piped())
            // Native logs can carry model text; keep them out of app logs.
            .stderr(Stdio::null())
            .spawn().map_err(|_| "Could not start the local server.".to_string())?;
        let mut stdin = child.stdin.take().ok_or("no stdin")?;
        let stdout = child.stdout.take().ok_or("no stdout")?;
        writeln!(stdin, "{}", serde_json::to_string(cfg).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
        stdin.flush().map_err(|e| e.to_string())?;
        let state = self.state.clone();
        std::thread::Builder::new().name("hb-runtime-watch".into()).spawn(move || {
            let reader = BufReader::new(stdout);
            for line in reader.lines() {
                let Ok(line) = line else { break };
                let Ok(msg) = serde_json::from_str::<ChildLine>(&line) else { continue };
                let mut st = state.lock().unwrap();
                if st.generation != generation { return; }
                match msg {
                    ChildLine::Ready { .. } => { st.phase = "running".into(); st.error = None; }
                    ChildLine::Status { live } => { st.error = live.error.clone(); st.live = live; }
                    ChildLine::Failed { reason } => { st.phase = "error".into(); st.error = Some(reason); }
                }
            }
            let mut st = state.lock().unwrap();
            if st.generation == generation && st.phase != "error" {
                st.phase = "error".into();
                st.error = Some("The local server stopped unexpectedly. Turn it off and on to start it again.".into());
            }
        }).map_err(|e| e.to_string())?;
        Ok(Proc { child, _stdin: stdin })
    }

    /// The actual child generation and library identity, independent of a desired Settings selection.
    pub(crate) fn binding(&self) -> Option<(u64, String)> {
        let st = self.state.lock().unwrap();
        (st.phase == "running").then(|| st.model_id.clone().map(|id| (st.generation, id))).flatten()
    }

    pub fn stop(&self) {
        { let mut st = self.state.lock().unwrap(); st.generation += 1; st.phase = "off".into(); st.model_id = None; st.live = Live::default(); }
        let p = self.proc.lock().unwrap().take();
        drop(p);
    }

    pub fn ensure_from_settings(&self) { if self.settings().enabled { self.restart(); } }
}

// ------------------------------------------------------------------ commands

fn manager(app: &tauri::AppHandle) -> Result<tauri::State<'_, Manager>, String> {
    use tauri::Manager as _;
    app.try_state::<Manager>().ok_or_else(|| "The local server is not ready yet.".to_string())
}

#[tauri::command]
pub fn runtime_server_status(app: tauri::AppHandle) -> Result<Status, String> { Ok(manager(&app)?.status()) }

#[tauri::command]
pub async fn runtime_server_set_enabled(app: tauri::AppHandle, enabled: bool) -> Result<Status, String> {
    use tauri::Manager as _;
    // One local server at a time: the older single-request API steps aside.
    if enabled {
        if let Some(state) = app.try_state::<crate::commands::AppState>() {
            if state.local_api.status().enabled { let _ = state.local_api.set_enabled(false); }
        }
    }
    let m = manager(&app)?.inner().clone();
    tauri::async_runtime::spawn_blocking(move || m.update(|s| s.enabled = enabled)).await.map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn runtime_server_set_model(app: tauri::AppHandle, model_id: String) -> Result<Status, String> {
    let m = manager(&app)?.inner().clone();
    if !servable_models(&m.store).iter().any(|(s, _)| s.id == model_id) {
        return Err("That model is not an eligible local GGUF chat file. Check it in Library.".into());
    }
    tauri::async_runtime::spawn_blocking(move || m.update(|s| s.model_id = Some(model_id))).await.map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn runtime_server_set_port(app: tauri::AppHandle, port: u16) -> Result<Status, String> {
    if port < 1024 { return Err("Pick a port from 1024 to 65535.".into()); }
    let m = manager(&app)?.inner().clone();
    tauri::async_runtime::spawn_blocking(move || m.update(|s| s.port = port)).await.map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn runtime_server_new_token(app: tauri::AppHandle) -> Result<Status, String> {
    let m = manager(&app)?.inner().clone();
    tauri::async_runtime::spawn_blocking(move || m.update(|s| s.token = Some(new_token()))).await.map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn runtime_server_set_max_concurrent(app: tauri::AppHandle, max_concurrent: u32) -> Result<Status, String> {
    if max_concurrent < 1 || max_concurrent > MAX_SLOTS {
        return Err(format!("Choose a swarm concurrency from 1 to {MAX_SLOTS}."));
    }
    let m = manager(&app)?.inner().clone();
    tauri::async_runtime::spawn_blocking(move || m.update(|s| s.max_concurrent = max_concurrent)).await.map_err(|e| e.to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;
    const GIB: u64 = 1024 * 1024 * 1024;

    fn imported(path: &Path) -> crate::store::ModelRow {
        crate::store::ModelRow { id: "imported".into(), name: "Local chat file".into(), path: path.to_string_lossy().into_owned(),
            added_at: String::new(), checked: false, app_managed: false, purpose: String::new(), license_label: None,
            scan_flagged: false, sha256: Some(crate::verify::sha256_file(path, |_, _| {}).unwrap().0), expected_sha256: None, import_check: None }
    }

    #[test]
    fn imported_api_admission_keeps_provenance_and_rejects_mismatches() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("local.gguf");
        let mut bytes = b"GGUF".to_vec(); bytes.extend(3u32.to_le_bytes()); bytes.extend(1u64.to_le_bytes()); bytes.extend(0u64.to_le_bytes());
        bytes.extend(1u64.to_le_bytes()); bytes.push(b'w'); bytes.extend(1u32.to_le_bytes()); bytes.extend(8u64.to_le_bytes());
        bytes.extend(0u32.to_le_bytes()); bytes.extend(0u64.to_le_bytes()); bytes.resize(96, 0);
        std::fs::write(&path, bytes).unwrap();
        let store = crate::store::Store::new(dir.path().join("data"));
        let row = imported(&path);
        store.add_model(row.clone()).unwrap();
        let models = servable_models(&store);
        assert_eq!(models.len(), 1);
        assert_eq!(models[0].0.source, "local-import");
        assert!(!store.load_library().unwrap().models[0].checked, "local identity is not publisher verification");
        for changed in [crate::store::ModelRow { scan_flagged: true, ..row.clone() },
            crate::store::ModelRow { import_check: Some("mismatched".into()), ..row.clone() },
            crate::store::ModelRow { expected_sha256: Some("a".repeat(64)), ..row.clone() },
            crate::store::ModelRow { sha256: None, ..row.clone() },
            crate::store::ModelRow { checked: true, sha256: None, ..row.clone() },
            crate::store::ModelRow { app_managed: true, ..row.clone() }] { assert!(!admitted(&changed)); }
        std::fs::write(&path, b"not a model").unwrap();
        assert!(servable_models(&store).is_empty(), "malformed replacement is not listed");
        assert!(verify_model_identity(&path, row.sha256.as_deref()).is_err(), "changed bytes cannot load");
    }

    #[test]
    fn slots_follow_memory_and_backend() {
        // Qwen2.5 0.5B on a 16 GiB Mac: tiny KV, capped at 8.
        let small = SlotPlanInput { memory_bytes: 16 * GIB, model_bytes: GIB / 2, kv_bytes_per_token: 12_288, slot_ctx: 4096, gpu: true };
        assert_eq!(plan_slots(&small), 8);
        // An 8B Q4 (4.9 GB, 128 KiB/token) on 16 GiB: 9.6 GB budget leaves room for 8.
        let mid = SlotPlanInput { memory_bytes: 16 * GIB, model_bytes: 4_900_000_000, kv_bytes_per_token: 131_072, slot_ctx: 4096, gpu: true };
        assert_eq!(plan_slots(&mid), 8);
        // The same model on 8 GiB: weights eat the budget, one slot.
        assert_eq!(plan_slots(&SlotPlanInput { memory_bytes: 8 * GIB, ..mid.clone() }), 1);
        // A big KV per token on 16 GiB limits slots by memory.
        let wide = SlotPlanInput { memory_bytes: 16 * GIB, model_bytes: 4 * GIB, kv_bytes_per_token: 512 * 1024, slot_ctx: 4096, gpu: true };
        assert_eq!(plan_slots(&wide), 2);
        // CPU (and Vulkan/DirectML) default to 2: more streams split the
        // same cores, so each client ran at a fraction of chat speed.
        let cpu = SlotPlanInput { gpu: false, ..small.clone() };
        assert_eq!(plan_slots(&cpu), CPU_SLOTS);
        assert_eq!(choose_slots(Some(8), false, &cpu), 2, "the Settings default is not a user choice");
        assert_eq!(choose_slots(None, false, &cpu), 2);
        // A concurrency the user picked is honoured up to what fits in memory.
        assert_eq!(choose_slots(Some(6), true, &cpu), 6);
        assert_eq!(choose_slots(Some(8), true, &SlotPlanInput { memory_bytes: 8 * GIB, ..mid.clone() }), 1);
        assert_eq!(choose_slots(Some(3), false, &small), 3);
        assert_eq!(choose_slots(Some(1), false, &cpu), 1);
    }

    #[test]
    fn identity_check_is_cached_until_the_file_changes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("m.gguf");
        std::fs::write(&path, b"weights v1").unwrap();
        let sha = crate::verify::sha256_file(&path, |_, _| {}).unwrap().0;
        assert!(verify_model_identity(&path, Some(&sha)).is_ok());
        assert!(VERIFIED.lock().unwrap().as_ref().is_some_and(|(p, ..)| p == &path), "a pass is remembered");
        assert!(verify_model_identity(&path, Some(&sha)).is_ok());
        std::fs::write(&path, b"weights v2 longer").unwrap();
        assert!(verify_model_identity(&path, Some(&sha)).is_err(), "changed bytes are rehashed and refused");
        assert!(verify_model_identity(&path, Some(&"0".repeat(64))).is_err());
    }

    #[test]
    fn model_ids_and_tokens() {
        assert_eq!(api_model_id("/x/Models/Qwen2.5-0.5B-Instruct-Q4_K_M.gguf"), "qwen2.5-0.5b-instruct-q4_k_m");
        assert_eq!(api_model_id("/x/my model (1).gguf"), "my-model--1-");
        let t = new_token();
        assert!(t.starts_with("hb-local-") && t.len() == 9 + 48);
        assert_ne!(t, new_token());
    }

    #[test]
    fn config_debug_never_shows_the_token() {
        let cfg = ServeConfig { port: 1, token: "secret-token-value-123".into(), model_path: "p".into(), model_sha256: None, model_id: "m".into(), embed_path: None, slots: None, slots_explicit: false, queue: None, slot_ctx: 1, idle_secs: 0, data_dir: None };
        assert!(!format!("{cfg:?}").contains("secret"));
    }

    #[test]
    fn settings_default_off_and_persist_with_a_token() {
        let dir = tempfile::tempdir().unwrap();
        let m = Manager::new(dir.path().to_path_buf(), crate::store::Store::new(dir.path()));
        assert_eq!(m.settings(), Settings::default());
        assert!(!m.settings().enabled);
        assert_eq!(m.settings().max_concurrent, 8);
        let legacy: Settings = serde_json::from_str(r#"{"enabled":false,"port":11435,"token":null,"model_id":null,"idle_minutes":10}"#).unwrap();
        assert_eq!(legacy.max_concurrent, 8);
        let st = m.status();
        assert_eq!((st.phase.as_str(), st.port, st.token.is_none()), ("off", DEFAULT_PORT, true));
        // Turning it on with no checked model: a token is made and the error is plain.
        let st = m.update(|s| s.enabled = true).unwrap();
        assert!(st.token.as_deref().is_some_and(|t| t.starts_with("hb-local-")));
        assert_eq!(st.phase, "error");
        assert!(st.error.unwrap().contains("Add a GGUF chat model"));
        let again = Manager::new(dir.path().to_path_buf(), crate::store::Store::new(dir.path()));
        assert!(again.settings().enabled);
        assert_eq!(again.settings().token, m.settings().token);
        m.update(|s| { s.enabled = false; s.max_concurrent = 3; }).unwrap();
        let saved = Manager::new(dir.path().to_path_buf(), crate::store::Store::new(dir.path()));
        assert_eq!(saved.settings().max_concurrent, 3);
        assert!(m.status().token.is_none());
    }
}

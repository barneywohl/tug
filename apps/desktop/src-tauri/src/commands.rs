//! Tauri commands — one file, one `AppState`, for every surface:
//!   W2 (Discover / detail / download) · W5 (Settings) · W4 (library / answers /
//!   downloads) · W3 (chat / engine).
//! Thin: every rule lives in the modules; this file binds them to the window
//! and to the real app-data directory. Nothing here invents a number, a state,
//! or a check result.

use crate::capability::{self, InstalledRuntime, PlannerFitRow};
use crate::catalog::{self, Catalog, ServeCheck};
use crate::crash_report::{self, CrashEntry, CrashKind, CrashLog};
use crate::disk;
use crate::download::{Diagnosis, DlState, DownloadManager, Job, ReadyHook, StartRequest};
use crate::egress::{EgressEntry, EgressKind};
use crate::engine::runtime::EngineRuntime;
use crate::engine::{self, EngineEvent, EngineSink, EngineStatus, GenMessage, GenerateRequest, LoadRequest};
use crate::fit::{self, Fit};
use crate::mover::{self, MoveFailCause, MoveProgress, MoveReport};
use crate::net::Net;
use crate::paths::{display_location_name, Dirs};
use crate::prefs::{LastCheck, Prefs, PrefsError, PrefsStore, Snooze};
use crate::rebuild::{self, LibraryHealth};
use crate::store::{
    new_id, now_iso, AnswerRecord, Chat, ChatMessage, Chats, DeletedItem, Library, ModelRow, SaveAnswerInput, Store,
    StoreError,
};
use crate::updates::{self, CheckError, CheckOutcome};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

/// B-chat-session: history that fits the loaded context, system prompt always kept.
#[path = "chat_context.rs"]
pub mod chat_context;
use tauri::{AppHandle, Emitter, Manager, State};

pub const ENGINE_EVENT: &str = "engine://event";

pub struct AppState {
    // W2 / W5
    pub dirs: Dirs,
    pub net: Net,
    pub prefs: PrefsStore,
    pub downloads: DownloadManager,
    pub catalog_requests: catalog::SearchRequests,
    pub file_jobs: crate::file_chat::Jobs,
    pub models_gate: Arc<tokio::sync::Mutex<()>>,
    pub presets_gate: Mutex<()>,
    pub move_cancel: Arc<AtomicBool>,
    pub mlx_cancel: Arc<AtomicBool>,
    pub move_strikes: Arc<AtomicU32>,
    pub os_family: String,
    pub bundle_version: String,
    /// G3-U1: the site's download page, from tauri.conf.json
    /// `plugins.huggingBay.downloadPageUrl` — supplied by the team at ship,
    /// never hardcoded here, never guessed. None → the button does not render.
    pub download_page_url: Option<String>,
    pub crash_log: CrashLog,
    // W4 / W3
    pub store: Store,
    pub runtime: Arc<Mutex<Option<EngineRuntime>>>,
    pub local_api: crate::local_api::LocalApiManager,
    /// The daily update check in flight (never two at once).
    pub auto_check_running: Arc<AtomicBool>,
}

impl AppState {
    /// The ONE models dir (prefs `downloads_dir`, default `<data>/models`).
    pub fn models_dir(&self) -> PathBuf {
        self.prefs
            .read()
            .downloads_dir
            .map(PathBuf::from)
            .unwrap_or_else(|| self.dirs.default_models_dir())
    }

    /// The ONE engine-loaded truth: the engine runtime's own flag (O-P14 seam).
    /// The move guard and the delete-forever guard read this; nothing sets it
    /// from outside the engine.
    pub fn engine_loaded(&self) -> bool {
        self.runtime.lock().unwrap().as_ref().map(|r| r.has_model_or_load()).unwrap_or(false)
    }

    /// The loaded model's library id, when one is loaded.
    pub fn loaded_model_id(&self) -> Option<String> {
        let g = self.runtime.lock().unwrap();
        let rt = g.as_ref()?;
        if !rt.is_loaded() {
            return None;
        }
        rt.status().model_id
    }
}

/// Forwards engine events to the window.
pub struct WindowSink(pub AppHandle);

impl EngineSink for WindowSink {
    fn emit(&self, event: EngineEvent) {
        let _ = self.0.emit(ENGINE_EVENT, event);
    }
}

pub fn build_engine() -> Box<dyn crate::engine::Engine> {
    #[cfg(feature = "llama-engine")]
    {


        Box::new(crate::engine::llama::LlamaEngine::new())
    }
    #[cfg(not(feature = "llama-engine"))]
    {
        Box::new(crate::engine::not_wired::NotWiredEngine::new())
    }
}

pub fn data_dir(app: &AppHandle) -> std::path::PathBuf {
    app.path()
        .app_data_dir()
        .unwrap_or_else(|_| std::env::temp_dir().join("hugging-bay-desktop"))
}

/// Seam: a download whose REAL SHA-256 check matched becomes a library row
/// (`checked: true`, app-managed). Returns the row id for the job.
pub fn ready_hook(store: Store) -> ReadyHook {
    Arc::new(move |job: &Job| {
        // An imported file (`Check it`): record the REAL verdict on its row —
        // Ready = matched, Mismatch = doesn't match. Nothing else changes.
        if !job.managed {
            if let (Some(id), Some(check)) = (job.library_model_id.as_deref(), job.check.as_ref()) {
                let matched = job.state == DlState::Ready && check.verdict == crate::verify::Verdict::Matched;
                let mismatched = job.state == DlState::Mismatch;
                if matched || mismatched {
                    let _ = store.set_import_check(id, matched, check.actual_sha256.clone());
                    if matched && !job.program_id.is_empty() {
                        let _ = store.rename_model(id, &job.name);
                    }
                }
            }
            return job.library_model_id.clone();
        }
        if job.state != DlState::Ready {
            return job.library_model_id.clone();
        }
        let lib = store.load_library().ok()?;
        // D2-redownload P1-1: one file, one row. A file kept in Recently deleted
        // is put back under its own id. An id the job remembers is reused only
        // when no other row (live or in Recently deleted) has it.
        let trashed: Vec<&ModelRow> = lib.deleted.iter().filter_map(|d| match d { DeletedItem::Model { item, .. } => Some(item), _ => None }).collect();
        let id = lib
            .models
            .iter()
            .find(|m| m.path == job.final_path)
            .map(|m| m.id.clone())
            .or_else(|| trashed.iter().find(|m| m.path == job.final_path).map(|m| m.id.clone()))
            .or_else(|| job.library_model_id.clone().filter(|id| !lib.models.iter().any(|m| &m.id == id) && !trashed.iter().any(|m| &m.id == id)))
            .unwrap_or_else(new_id);
        let purpose = lib.models.iter().chain(trashed.iter().copied()).find(|m| m.id == id).map(|m| m.purpose.clone()).unwrap_or_default();
        let check = job.check.as_ref();
        let row = ModelRow {
            id: id.clone(),
            name: job.name.clone(),
            path: job.final_path.clone(),
            added_at: now_iso(),
            checked: check.is_some_and(|check| check.verdict == crate::verify::Verdict::Matched),
            app_managed: true,
            purpose,
            license_label: job.license_label.clone(),
            scan_flagged: job.scan_flagged,
            sha256: check.and_then(|check| check.actual_sha256.clone()),
            expected_sha256: check.and_then(|check| check.expected_sha256.clone()),
            import_check: None,
        };
        store.add_model_putting_back(row).ok()?;
        Some(id)
    })
}

fn now_epoch() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

// ------------------------------------------------------------ machine

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MachineMemory {
    pub bytes: u64,
    pub gb: u32,
    pub label: String,
    pub os_family: String,
}

#[tauri::command]
pub fn machine_memory(state: State<'_, AppState>) -> MachineMemory {
    let mut sys = sysinfo::System::new();
    sys.refresh_memory();
    let bytes = sys.total_memory();
    MachineMemory {
        bytes,
        gb: crate::probe::bytes_to_gb(bytes),
        label: crate::probe::machine_label_for(&state.os_family),
        os_family: state.os_family.clone(),
    }
}

// ------------------------------------------------------------ catalog

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogView {
    pub catalog: Option<Catalog>,
    /// "fresh" | "cached" | "none"
    pub source: String,
    pub stale: bool,
    pub offline: bool,
    pub error: Option<String>,
}

#[tauri::command]
pub async fn catalog_search_page(state: State<'_, AppState>, query: String, mode: String, cursor: u64) -> Result<serde_json::Value, String> {
    state.catalog_requests.latest(async {
        match catalog::search_page(&state.net, &query, &mode, cursor).await {
            Ok(page) => {
                let page = catalog::recover_search_page(&state.dirs.data, &query, &mode, cursor, page);
                catalog::save_search_page(&state.dirs.data, &query, &mode, cursor, &page);
                Ok(page)
            }
            Err(error) => {
                let mut saved = catalog::saved_search_page(&state.dirs.data, &query, &mode, cursor).ok_or_else(|| crate::net::NetError::Other(error.to_string()))?;
                // A saved fallback must retain the live server's minimum wait too.
                if let Some(seconds) = error.to_string().split("retryAfterSeconds=").nth(1).and_then(|s| s.parse::<f64>().ok()) {
                    saved["retryAfterSeconds"] = serde_json::json!(seconds);
                }
                Ok(saved)
            },
        }
    }).await.map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn catalog_resolve_repo(state: State<'_, AppState>, repo: String) -> Result<String, String> {
    state.catalog_requests.latest(catalog::resolve_repo(&state.net, &repo)).await.map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn artifact_access(state: State<'_, AppState>, artifact_id: String) -> Result<serde_json::Value, String> {
    catalog::artifact_access(&state.net, &artifact_id).await.map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn catalog_load(state: State<'_, AppState>, query: Option<String>, force: bool) -> Result<CatalogView, String> {
    let file = state.dirs.catalog_file();
    let cached: Option<Catalog> = std::fs::read_to_string(&file).ok().and_then(|s| catalog::parse_cached_catalog(&s, now_epoch()).ok());
    let now = now_epoch();
    let want_query = query.clone().filter(|q| !q.trim().is_empty());

    // A fresh-enough unfiltered cache is used without a request (never silently stale).
    if !force && want_query.is_none() {
        if let Some(c) = &cached {
            if c.query.is_none() && !catalog::is_stale(c.fetched_at_epoch, now) {
                return Ok(CatalogView { catalog: Some(first_seen(&state, with_fit(c.clone()), now, false)), source: "cached".into(), stale: false, offline: false, error: None });
            }
        }
    }
    match catalog::fetch_catalog(&state.net, want_query.as_deref()).await {
        Ok(c) => {
            if want_query.is_none() {
                let _ = crate::prefs::write_atomic(&file, &c);
            }
            let stale = c.stale;
            Ok(CatalogView { catalog: Some(first_seen(&state, with_fit(c), now, true)), source: "fresh".into(), stale, offline: false, error: None })
        }
        Err(e) => {
            let offline = !state.net.origin_reachable(&catalog::base_url()).await;
            let stale = cached.as_ref().map(|c| catalog::is_stale(c.fetched_at_epoch, now)).unwrap_or(false);
            Ok(CatalogView {
                source: if cached.is_some() { "cached".into() } else { "none".into() },
                catalog: cached.filter(|c| c.query.is_none()).map(|c| first_seen(&state, with_fit(c), now, false)),
                stale,
                offline,
                error: Some(e.to_string()),
            })
        }
    }
}

/// BHD-DESK-LW-1 — attach each program's first-seen epoch from the local store;
/// a FRESH answer (`record`) adds ids this install has never seen, at `now`.
fn first_seen(state: &AppState, mut c: Catalog, now: u64, record: bool) -> Catalog {
    let file = state.dirs.catalog_first_seen_file();
    let mut store: std::collections::BTreeMap<String, u64> =
        std::fs::read_to_string(&file).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
    if catalog::attach_first_seen(&mut store, &mut c.programs, now, record) {
        let _ = crate::prefs::write_atomic(&file, &store);
    }
    c
}

/// Read the saved unfiltered list without a request, including a visibly stale list.
#[tauri::command]
pub fn catalog_cached(state: State<'_, AppState>) -> Option<Catalog> {
    let now = now_epoch();
    let c = catalog::saved_catalog(cached_catalog(&state)?, now)?;
    Some(first_seen(&state, with_fit(c), now, false))
}

/// ONE fit rule (§5.1): every catalog row carries the fit `fit.rs` computed
/// for its default file at this call, against memory measured now.
fn with_fit(mut c: Catalog) -> Catalog {
    let machine = fit::machine_memory_bytes();
    for p in c.programs.iter_mut() {
        p.fit = Some(fit::fit_for(p.file_size_bytes, machine));
    }
    c
}

/// The cached catalog (no request). Used to look a fingerprint up for an
/// unwatched file.
fn cached_catalog(state: &AppState) -> Option<Catalog> {
    std::fs::read_to_string(state.dirs.catalog_file()).ok().and_then(|s| catalog::parse_cached_catalog(&s, now_epoch()).ok())
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct ServePhase {
    artifact_id: String,
    phase: String,
}

/// The one signed answer (GET /api/v1/answer) plus the published answer key.
/// The WebView verifies the Ed25519 signature; this only fetches both.
/// NV-5. Emits `serve://phase` as each REAL step completes (C-A4).
#[tauri::command]
pub async fn serve_check(app: AppHandle, state: State<'_, AppState>, artifact_id: String) -> Result<ServeCheck, String> {
    let id = artifact_id.clone();
    let mut check = catalog::serve_check(&state.net, &artifact_id, |phase| {
        let _ = app.emit("serve://phase", ServePhase { artifact_id: id.clone(), phase: phase.to_string() });
    })
    .await
    .map_err(|e| e.to_string())?;
    // ONE fit rule: every file in the plan carries its fit from `fit.rs`.
    let machine = fit::machine_memory_bytes();
    for f in check.files.iter_mut() {
        f.fit = Some(fit::fit_for(Some(f.size_bytes), machine));
    }
    if let Some(d) = check.default_file.as_mut() {
        d.fit = Some(fit::fit_for(Some(d.size_bytes), machine));
    }
    if let Some(mut cached) = cached_catalog(&state) {
        if let Some(row) = cached.programs.iter_mut().find(|p| p.id == artifact_id) {
            row.sample_files = check.files.clone();
            let _ = crate::prefs::write_atomic(&state.dirs.catalog_file(), &cached);
        }
    }
    Ok(check)
}

// ------------------------------------------------------------ disk

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Preflight {
    pub free_bytes: u64,
    pub total_bytes: u64,
    pub ok: bool,
    pub plenty: bool,
    pub location_name: String,
}

#[tauri::command]
pub fn disk_preflight(state: State<'_, AppState>, size_bytes: u64) -> Result<Preflight, String> {
    let dir = state.models_dir();
    let s = disk::space_for(&dir).map_err(|e| e.to_string())?;
    Ok(Preflight {
        free_bytes: s.free_bytes,
        total_bytes: s.total_bytes,
        ok: disk::preflight_ok(size_bytes, s.free_bytes),
        plenty: disk::plenty_of_room(size_bytes, s.free_bytes),
        location_name: display_location_name(&dir, &state.os_family),
    })
}

// ------------------------------------------------------------ downloads

#[tauri::command]
pub fn download_start(state: State<'_, AppState>, req: StartRequest) -> Result<Job, String> {
    let _files = state.models_gate.try_lock().map_err(|_| "Wait for the storage operation to finish.")?;
    if req.url.trim().is_empty() {
        // The serve decision was not READY: there is no URL and nothing starts.
        return Err("no_download_url".into());
    }
    // https only (plain http only to this Mac's own loopback fixture origin).
    if !crate::net::url_allowed(req.url.trim()) {
        return Err("download_url_not_https".into());
    }
    // The space check needs a published size. Unknown sizes download as they did before the Storage
    // manager was on by default (0.2.74); a known size still needs its size plus 10% free.
    if let (true, Some(size)) = (state.prefs.read().desktop_storage_manager, req.expected_size) {
        let free = disk::space_for(&state.models_dir()).map_err(|e| e.to_string())?.free_bytes;
        if !disk::preflight_ok(size, free) {
            return Err(format!("Not enough free space. This download needs {} plus 10% headroom; {} is free. Open Settings > Storage to make room.", disk::fmt_gb(size), disk::fmt_gb(free)));
        }
    }
    Ok(state.downloads.start(req))
}

#[tauri::command]
pub fn download_list(state: State<'_, AppState>) -> Vec<Job> {
    state.downloads.list()
}

#[tauri::command]
pub fn download_pause(state: State<'_, AppState>, id: String) {
    state.downloads.pause(&id);
}

#[tauri::command]
pub fn download_resume(state: State<'_, AppState>, id: String) -> Option<Job> {
    let _files = state.models_gate.try_lock().ok()?;
    state.downloads.resume(&id)
}

#[tauri::command]
pub fn download_cancel(state: State<'_, AppState>, id: String) {
    state.downloads.cancel(&id);
}

#[tauri::command]
pub fn download_delete(state: State<'_, AppState>, id: String) -> bool {
    let Ok(_files) = state.models_gate.try_lock() else { return false; };
    state.downloads.delete(&id)
}

#[tauri::command]
pub fn download_restart_fresh(state: State<'_, AppState>, id: String) -> Option<Job> {
    let _files = state.models_gate.try_lock().ok()?;
    state.downloads.restart_fresh(&id)
}

#[tauri::command]
pub fn download_recheck(state: State<'_, AppState>, id: String) -> Option<Job> {
    let _files = state.models_gate.try_lock().ok()?;
    state.downloads.recheck(&id)
}

#[tauri::command]
pub async fn download_diagnose(state: State<'_, AppState>, id: String) -> Result<Option<Diagnosis>, String> {
    Ok(state.downloads.diagnose(&id).await)
}

// ------------------------------------------------------------ prefs / settings

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SettingsView {
    pub prefs: Prefs,
    pub bundle_version: String,
    /// L-W5-2 value: `This Mac` / the drive's own name — never a path.
    pub downloads_location_name: String,
    pub downloads_free_bytes: u64,
    pub downloads_total_bytes: u64,
    /// Measured at render: bytes of downloaded programs.
    pub programs_bytes: u64,
    pub programs_count: u32,
    /// P0-S3: true ONLY when a real check matched this bundle version.
    pub up_to_date: bool,
    pub last_check_at: Option<String>,
    pub engine_loaded: bool,
    /// A download is moving bytes right now: moving the folder would copy and
    /// delete a `.part` file that is still being written. Refused until it ends.
    #[serde(default)]
    pub download_active: bool,
    pub os_family: String,
    pub machine_label: String,
}

fn measure_programs(dir: &Path) -> (u64, u32) {
    let mut bytes = 0u64;
    let mut n = 0u32;
    if let Ok(rd) = std::fs::read_dir(dir) {
        for e in rd.flatten() {
            if let Ok(md) = e.metadata() {
                if md.is_file() {
                    bytes += md.len();
                    if e.file_name().to_string_lossy().to_lowercase().ends_with(".gguf") {
                        n += 1;
                    }
                }
            }
        }
    }
    (bytes, n)
}

#[tauri::command]
pub fn settings_view(state: State<'_, AppState>) -> SettingsView {
    let mut prefs = state.prefs.read();
    // A saved AppImage check must not offer installation after the person
    // switches to a Debian/RPM package of the same version.
    if let Some(check) = prefs.last_successful_check.as_mut() {
        check.installable &= updates::release_flags().signed_updater && updates::runtime_install_supported();
    }
    let dir = state.models_dir();
    let space = disk::space_for(&dir).unwrap_or(disk::DiskSpace { free_bytes: 0, total_bytes: 0 });
    let (programs_bytes, programs_count) = measure_programs(&dir);
    let up_to_date = prefs
        .last_successful_check
        .as_ref()
        .map(|c| c.version == state.bundle_version && c.newest.as_deref().map(|n| updates::compare_versions(n, &state.bundle_version) != std::cmp::Ordering::Greater).unwrap_or(false))
        .unwrap_or(false);
    SettingsView {
        last_check_at: prefs.last_successful_check.as_ref().map(|c| c.at.clone()),
        prefs,
        bundle_version: state.bundle_version.clone(),
        downloads_location_name: display_location_name(&dir, &state.os_family),
        downloads_free_bytes: space.free_bytes,
        downloads_total_bytes: space.total_bytes,
        programs_bytes,
        programs_count,
        up_to_date,
        engine_loaded: state.engine_loaded(),
        download_active: state.downloads.any_active(),
        os_family: state.os_family.clone(),
        machine_label: crate::probe::machine_label_for(&state.os_family),
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WriteNotApplied {
    pub attempted: String,
    pub kept: String,
    pub cause: String,
}

impl From<PrefsError> for WriteNotApplied {
    fn from(e: PrefsError) -> Self {
        match e {
            PrefsError::WriteNotApplied { attempted, kept, cause } => WriteNotApplied { attempted, kept, cause },
        }
    }
}

/// F10-3 radio. Returns the READ-BACK prefs; a failed write returns the
/// attempted + kept labels for N-W5-5.
#[tauri::command]
pub fn prefs_set_desktop_chat_threads(state: State<'_, AppState>, enabled: bool) -> Result<Prefs, WriteNotApplied> {
    state
        .prefs
        .update(("Chat threads", if enabled { "On" } else { "Off" }), |p| {
            p.desktop_chat_threads = enabled;
        })
        .map_err(WriteNotApplied::from)
}

#[tauri::command]
pub fn prefs_set_update_mode(state: State<'_, AppState>, mode: String) -> Result<Prefs, WriteNotApplied> {
    let label = |m: &str| if m == "ask" { "Ask me first" } else { "Install it for me" };
    let current = state.prefs.read().update_mode;
    let mode = if mode == "ask" { "ask".to_string() } else { "auto".to_string() };
    state
        .prefs
        .update((label(&mode), label(&current)), |p| {
            p.update_mode = mode.clone();
            if mode == "ask" && !p.ask_confirm_shown {
                // The GAP-3 confirmation is rendered by the caller once; we
                // record that it has been shown so it never re-renders.
                p.ask_confirm_shown = true;
            }
        })
        .map_err(Into::into)
}

#[tauri::command]
pub fn prefs_set_automatic_update_checks(
    state: State<'_, AppState>, enabled: bool,
) -> Result<Prefs, WriteNotApplied> {
    let changes = if enabled { ("on", "off") } else { ("off", "on") };
    state.prefs.update(changes, |p| p.automatic_update_checks_off = !enabled)
        .map_err(WriteNotApplied::from)
}

#[tauri::command]
pub fn prefs_get(state: State<'_, AppState>) -> Prefs {
    state.prefs.read()
}

#[tauri::command]
pub fn prefs_set_prefer_mlx(state: State<'_, AppState>, enabled: bool) -> Result<Prefs, WriteNotApplied> {
    let kept = if state.prefs.read().prefer_mlx { "On" } else { "Off" };
    state.prefs.update((if enabled { "On" } else { "Off" }, kept), |p| p.prefer_mlx = enabled).map_err(Into::into)
}

#[tauri::command]
pub async fn desktop_mlx_status(state: State<'_, AppState>) -> Result<serde_json::Value, String> {
    let data = state.dirs.data.clone();
    tauri::async_runtime::spawn_blocking(move || crate::engine::selection::availability(&data))
        .await.map_err(|_| "runtime_check_failed".into())
}

#[tauri::command]
pub async fn desktop_local_mlx_plan(state: State<'_, AppState>, artifact_id: String, repo: String, context_tokens: u32) -> Result<Option<serde_json::Value>, String> {
    let data = state.dirs.data.clone();
    let prefs = state.prefs.clone();
    let store = state.store.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let Some(row) = crate::engine::selection::registration(&data, &artifact_id)? else { return Ok(None) };
        let library = store.load_library().map_err(|_| "library_unavailable")?;
        if !library.models.iter().any(|m| m.id == artifact_id && Path::new(&m.path) == row.library_path(&data)) {
            return Err("snapshot_not_in_library".into());
        }
        crate::engine::selection::local_plan(&data, &prefs, &artifact_id, &repo, context_tokens)
    }).await.map_err(|_| "runtime_check_failed".to_string())?
}

#[tauri::command]
pub async fn desktop_automatic_model(state: State<'_, AppState>, repo: String) -> Result<serde_json::Value, String> {
    let data = state.dirs.data.clone();
    let enabled = state.prefs.read().automatic_mlx;
    tauri::async_runtime::spawn_blocking(move || crate::engine::automatic::choose(&data, enabled, &repo))
        .await.map_err(|_| "runtime_check_failed".into())
}

#[tauri::command]
pub async fn desktop_mlx_prepare(app: AppHandle, state: State<'_, AppState>, key: String) -> Result<String, String> {
    let _files = state.models_gate.clone().try_lock_owned().map_err(|_| "Wait for the storage operation to finish.")?;
    if state.downloads.any_active() { return Err("Finish or pause the current download first.".into()); }
    let row = crate::engine::automatic::rows().into_iter().find(|r| r.key == key).ok_or("mlx_not_qualified")?;
    if crate::engine::automatic::choose(&state.dirs.data, state.prefs.read().automatic_mlx, &row.mlx_repo)["runtime"] != "mlx" {
        return Err("mlx_not_qualified".into());
    }
    state.mlx_cancel.store(false, std::sync::atomic::Ordering::SeqCst);
    crate::mlx_models::prepare(&state.dirs.data, &state.net, &state.store, &key, &state.mlx_cancel,
        |progress| {
            if progress.get("phase").and_then(serde_json::Value::as_str) == Some("runtime") {
                let _ = app.emit("mlx://runtime", progress);
            } else {
                let _ = app.emit("mlx://download", progress);
            }
        }).await
}

#[tauri::command]
pub fn desktop_mlx_cancel_prepare(state: State<'_, AppState>) {
    state.mlx_cancel.store(true, std::sync::atomic::Ordering::SeqCst);
}

#[tauri::command]
pub fn prefs_set_automatic_mlx(state: State<'_, AppState>, enabled: bool) -> Result<Prefs, WriteNotApplied> {
    let kept = if state.prefs.read().automatic_mlx { "On" } else { "Off" };
    state.prefs.update((if enabled { "On" } else { "Off" }, kept), |p| p.automatic_mlx = enabled).map_err(Into::into)
}

/// Settings > Privacy · share finished downloads (explicit opt-in).
#[tauri::command]
pub fn prefs_set_download_completions(state: State<'_, AppState>, enabled: bool) -> Result<Prefs, WriteNotApplied> {
    let label = |on: bool| if on { "On" } else { "Off" };
    let current = !state.prefs.read().download_completions_off;
    state.prefs.update((label(enabled), label(current)), |p| { p.download_completions_off = !enabled; p.download_completions_choice_made = true; }).map_err(Into::into)
}

#[tauri::command]
pub fn prefs_set_crash_reports_enabled(state: State<'_, AppState>, enabled: bool) -> Result<Prefs, WriteNotApplied> {
    let current = state.prefs.read().crash_reports_enabled;
    let label = |on: bool| if on { "On" } else { "Off" };
    state
        .prefs
        .update((label(enabled), label(current)), |p| {
            p.crash_reports_enabled = enabled;
        })
        .map_err(Into::into)
}

#[tauri::command]
pub fn crash_report_list(state: State<'_, AppState>) -> Vec<CrashEntry> {
    state.crash_log.read_all()
}

#[tauri::command]
pub fn crash_report_preview(state: State<'_, AppState>, id: String) -> Result<serde_json::Value, String> {
    let payload = state
        .crash_log
        .preview_payload(&id, &state.bundle_version, &state.os_family)?;
    serde_json::to_value(payload).map_err(|e| e.to_string())
}



#[tauri::command]
pub fn crash_report_capture_js(state: State<'_, AppState>, message: String, stack: String) -> Result<CrashEntry, String> {
    state
        .crash_log
        .record(CrashKind::JsError, message, stack, "")
}

/// Settings > More · menu bar quick ask (default off).
#[tauri::command]
pub fn prefs_set_menu_bar_quick_ask(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    enabled: bool,
) -> Result<Prefs, WriteNotApplied> {
    let label = |on: bool| if on { "On" } else { "Off" };
    let current = state.prefs.read().menu_bar_quick_ask;
    if let Err(cause) = crate::quick_ask::sync(&app, enabled) {
        if enabled != current { let _ = crate::quick_ask::sync(&app, current); }
        return Err(WriteNotApplied { attempted: label(enabled).into(), kept: label(crate::quick_ask::registered(&app)).into(), cause });
    }
    if current == enabled { return Ok(state.prefs.read()); }
    match state.prefs.update((label(enabled), label(current)), |p| p.menu_bar_quick_ask = enabled) {
        Ok(prefs) => Ok(prefs),
        Err(error) => {
            let _ = crate::quick_ask::sync(&app, current);
            Err(error.into())
        }
    }
}

#[tauri::command]
pub fn quick_ask_show(app: tauri::AppHandle) -> Result<(), String> {
    crate::quick_ask::show(&app)
}

// ------------------------------------------------------------ updates

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateCheckView {
    pub outcome: Option<CheckOutcome>,
    pub error: Option<CheckError>,
    pub checked_at: Option<String>,
    /// F9-A renders only when a real in-app installer exists (never in this build).
    pub banner_available: bool,
    /// G3-U1: where the new version can be downloaded — the feed's `url`, else
    /// the configured download page. None → no button (held, not faked).
    pub download_url: Option<String>,
}

async fn run_check(state: &AppState) -> UpdateCheckView {
    let result = updates::check(&state.net, &state.bundle_version).await;
    let checked_at = crate::egress::now_rfc3339();
    match result {
        Ok(outcome) => {
            let newest = match &outcome {
                CheckOutcome::UpToDate { newest } => newest.clone(),
                CheckOutcome::Available { feed } => feed.version.clone(),
            };
            let installable = matches!(&outcome, CheckOutcome::Available { feed } if feed.installable);
            let download_url = match &outcome {
                CheckOutcome::Available { feed } => feed.url.clone().or_else(|| state.download_page_url.clone()),
                CheckOutcome::UpToDate { .. } => None,
            };
            let _ = state.prefs.update(("update check", "update check"), |p| {
                p.last_successful_check = Some(LastCheck { at: checked_at.clone(), version: state.bundle_version.clone(), newest: Some(newest.clone()), download_url: download_url.clone(), installable });
                p.last_auto_check_at = now_epoch();
            });
            let snoozed = state
                .prefs
                .read()
                .update_snooze
                .map(|s| s.version == newest && (s.count >= 2 || s.until > now_epoch()))
                .unwrap_or(false);
            UpdateCheckView {
                banner_available: !snoozed && matches!(outcome, CheckOutcome::Available { .. }),
                outcome: Some(outcome),
                error: None,
                checked_at: Some(checked_at),
                download_url,
            }
        }
        Err(e) => {
            let _ = state.prefs.update(("update check", "update check"), |p| p.last_auto_check_at = now_epoch());
            UpdateCheckView { outcome: None, error: Some(e), checked_at: None, banner_available: false, download_url: None }
        }
    }
}

/// `Check for updates now` (D18: an action, not a preference; failure is said).
#[tauri::command]
pub async fn update_check(
    app: AppHandle, state: State<'_, AppState>, background: Option<bool>,
) -> Result<UpdateCheckView, String> {
    if crate::community_endpoints::update_feed().is_none() {
        return Err("Community update feed is unavailable.".to_string());
    }
    if background == Some(true) && state.prefs.read().automatic_update_checks_off {
        return Err("automatic_update_checks_off".into());
    }
    crate::install_location::require_installed()?;
    updates::require_stable_channel(&app.config().identifier)?;
    Ok(run_check(&state).await)
}

/// The once-a-day silent check (L-W5-42 "once a day"). Returns None when it is
/// not due or one is already running. The UI calls it only from inside the app
/// shell (after first run — never during the machine check); the 24 h rule and
/// the persisted last-check time live HERE, so however often the UI asks, the
/// network sees at most one automatic check a day. It is the same request as
/// `Check for updates now`, journaled as the update-check kind; a manual check
/// also resets the clock (`run_check` writes `last_auto_check_at`).
#[tauri::command]
pub async fn update_auto_check(app: AppHandle, state: State<'_, AppState>) -> Result<Option<UpdateCheckView>, String> {
    if crate::install_location::require_installed().is_err() || updates::require_stable_channel(&app.config().identifier).is_err() { return Ok(None); }
    // No feed yet: no automatic request at all (see updates::auto_check_enabled).
    if crate::community_endpoints::update_feed().is_none() || !updates::auto_check_enabled(updates::release_flags()) {
        return Ok(None);
    }
    let prefs = state.prefs.read();
    if prefs.automatic_update_checks_off || !updates::auto_check_due(prefs.last_auto_check_at, now_epoch()) {
        return Ok(None);
    }
    // One at a time: a second caller while a check is in flight is not due.
    if state.auto_check_running.swap(true, Ordering::SeqCst) {
        return Ok(None);
    }
    let view = run_check(&state).await;
    state.auto_check_running.store(false, Ordering::SeqCst);
    Ok(Some(view))
}

// ------------------------------------------------------ signed in-app update

pub const UPDATE_PROGRESS_EVENT: &str = "update://progress";

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateProgress {
    pub downloaded: u64,
    pub total: Option<u64>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase", tag = "kind")]
pub enum UpdateInstallOutcome {
    /// The feed has nothing newer than this bundle (nothing was downloaded).
    UpToDate,
    /// The minisign-verified update is installed; it takes effect on restart
    /// (`update_restart`, only when the person asks).
    Installed { version: String },
    Deferred,
}

// The installed candidate belongs to this native process, not a mounted view.
static INSTALLED_UPDATE: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);
static INSTALLING_UPDATE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
struct UpdateInstallGuard;
impl UpdateInstallGuard {
    fn acquire() -> Result<Self, String> {
        INSTALLING_UPDATE.compare_exchange(false, true, std::sync::atomic::Ordering::SeqCst, std::sync::atomic::Ordering::SeqCst)
            .map(|_| Self).map_err(|_| "An update is already being installed.".into())
    }
}
impl Drop for UpdateInstallGuard {
    fn drop(&mut self) { INSTALLING_UPDATE.store(false, std::sync::atomic::Ordering::SeqCst); }
}

#[tauri::command]
pub fn update_install_status() -> Result<Option<String>, String> {
    INSTALLED_UPDATE.lock().map(|v| v.clone()).map_err(|_| "Update status is unavailable.".into())
}

/// The signed in-app install (P0-1). REFUSES unless `release-flags.json`
/// `signedUpdater` is true and the authenticated feed is explicitly installable.
///
/// Egress honesty: tauri-plugin-updater makes its own two requests (the feed,
/// then the `.app.tar.gz`). Both are journaled HERE, before the bytes leave,
/// under the existing kinds (`update-check`, `download`), to the same feed host
/// every other update check uses (`HB_UPDATE_FEED` honoured). The webview is
/// never granted `updater:*`, so nothing can reach the plugin around this.
/// The archive is verified against the public key in tauri.conf.json before
/// anything on disk changes; a bad signature installs nothing.
#[tauri::command]
pub async fn update_install(app: AppHandle, state: State<'_, AppState>) -> Result<UpdateInstallOutcome, String> {
    use tauri_plugin_updater::UpdaterExt;
    crate::install_location::require_installed()?;
    updates::require_stable_channel(&app.config().identifier)?;
    let _install_guard = UpdateInstallGuard::acquire()?;
    if let Some(version) = update_install_status()? { return Ok(UpdateInstallOutcome::Installed { version }); }
    if !updates::release_flags().signed_updater {
        return Err("signed_updater_off".into());
    }
    if !updates::runtime_install_supported() { return Err("Download the update from huggingbay.xyz/desktop for this package.".into()); }
    let feed = updates::feed_url();
    let verified_feed = updates::authenticated_feed(&state.net, &feed, &state.bundle_version).await?;
    updates::require_installable_feed(&verified_feed)?;
    let feed_url: tauri::Url = feed.parse().map_err(|e| format!("feed url: {e}"))?;
    let host = feed_url.host_str().unwrap_or("unknown host").to_string();
    let updater = app
        .updater_builder()
        .endpoints(vec![feed_url])
        .map_err(|e| e.to_string())?
        .header("User-Agent", crate::net::USER_AGENT)
        .map_err(|e| e.to_string())?
        .timeout(std::time::Duration::from_secs(30));

    let updater = updater
        .build()
        .map_err(|e| e.to_string())?;
    state.net.journal().append(&host, EgressKind::UpdateCheck, &state.bundle_version)
        .map_err(|_| "Could not record the network request. Check app storage and try again.".to_string())?;
    let Some(update) = updater.check().await.map_err(|e| e.to_string())? else {
        return Ok(UpdateInstallOutcome::UpToDate);
    };
    updates::bind_authenticated_feed(&verified_feed, &update.raw_json, update.download_url.as_str())?;
    let dl_host = reqwest::Url::parse(update.download_url.as_str())
        .ok()
        .and_then(|u| u.host_str().map(String::from))
        .unwrap_or_else(|| "unknown host".into());
    state.net.journal().append(&dl_host, EgressKind::Download, &updates::update_download_detail(&update.version))
        .map_err(|_| "Could not record the network request. Check app storage and try again.".to_string())?;
    let emitter = app.clone();
    let mut downloaded: u64 = 0;
    let bytes = update
        .download(
            move |chunk, total| {
                downloaded += chunk as u64;
                let _ = emitter.emit(UPDATE_PROGRESS_EVENT, UpdateProgress { downloaded, total });
            },
            || {},
        )
        .await
        .map_err(|e| e.to_string())?;
    updates::verify_package(&bytes, &update.signature)?;
    // Recheck at the destructive boundary, after download/verification. The
    // native gate pauses new sends before counting and defaults to Keep working.
    let gate_app = app.clone();
    let gate = tauri::async_runtime::spawn_blocking(move || crate::work_guard::confirm(&gate_app, "Installing the update", "Install and stop tasks"))
        .await.map_err(|_| "Could not check running work. Nothing was installed.")??;
    let Some(gate) = gate else { return Ok(UpdateInstallOutcome::Deferred); };
    // NSIS hands off and exits the process inside update.install, so all
    // app-owned work must be stopped and the session saved before that call.
    #[cfg(target_os = "windows")]
    crate::shutdown_app(&app)?;
    update.install(bytes).map_err(|e| {
        #[cfg(target_os = "macos")]
        if let tauri_plugin_updater::Error::Io(io) = &e {
            if let Some(handoff) = mac_installer_handoff(io) {
                return handoff.to_owned();
            }
        }
        e.to_string()
    })?;
    *INSTALLED_UPDATE.lock().map_err(|_| "Update installed, but its status could not be saved.".to_string())? = Some(update.version.clone());
    gate.commit();
    Ok(UpdateInstallOutcome::Installed { version: update.version.clone() })
}

#[cfg(target_os = "macos")]
fn mac_installer_handoff(error: &std::io::Error) -> Option<&'static str> {
    // EPERM, EACCES, EXDEV, EROFS, ENOTSUP and EOPNOTSUPP on Darwin.
    if matches!(error.raw_os_error(), Some(1 | 13 | 18 | 30 | 45 | 102)) {
        Some("mac_update_installer")
    } else {
        None
    }
}

/// Restart into the installed update — only when the person taps it; refuses
/// with the same gate as `update_install`.
#[tauri::command]
pub async fn update_restart(app: AppHandle) -> Result<(), String> {
    if !updates::release_flags().signed_updater {
        return Err("signed_updater_off".into());
    }
    // `app.restart()` replaces the process without a reliable `RunEvent::Exit`
    // on macOS, so mark the session clean here (same path as Quit) before relaunch.
    tauri::async_runtime::spawn_blocking(move || {
        let Some(gate) = crate::work_guard::confirm(&app, "Restarting", "Restart and stop tasks")? else { return Ok(()); };
        crate::shutdown_app(&app)?;
        gate.commit();
        crate::work_guard::approve_exit();
        app.restart()
    }).await.map_err(|_| "Hugging Bay could not restart.")?
}

/// Dismiss is permanent for this version. A newer version can show one line.
#[tauri::command]
pub fn update_snooze(state: State<'_, AppState>, version: String) -> Result<Prefs, WriteNotApplied> {
    state
        .prefs
        .update(("Not now", "Not now"), |p| {
            p.update_snooze = Some(Snooze { version: version.clone(), until: 0, count: 2 });
        })
        .map_err(Into::into)
}

// ------------------------------------------------------------ move downloads

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PickedFolder {
    pub path: String,
    pub display_name: String,
    pub free_bytes: u64,
}

/// Opens the native folder picker (a sheet, not a modal of ours). None = cancelled.
#[tauri::command]
pub async fn move_pick_folder(app: AppHandle, state: State<'_, AppState>) -> Result<Option<PickedFolder>, String> {
    use tauri_plugin_dialog::DialogExt;
    let os = state.os_family.clone();
    let picked = tokio::task::spawn_blocking(move || {
        let picker = app.dialog().file().set_title("Choose where downloads live");
        #[cfg(target_os = "linux")]
        let picker = match crate::paths::linux_downloads_dir() { Some(p) => picker.set_directory(p), None => picker };
        #[cfg(target_os = "windows")]
        let picker = match app.path().download_dir() { Ok(p) => picker.set_directory(p), Err(_) => picker };
        picker.blocking_pick_folder()
    })
        .await
        .map_err(|e| e.to_string())?;
    let Some(fp) = picked else { return Ok(None) };
    let path = fp.into_path().map_err(|e| e.to_string())?;
    let free = disk::space_for(&path).map(|s| s.free_bytes).unwrap_or(0);
    Ok(Some(PickedFolder { display_name: display_location_name(&path, &os), path: path.to_string_lossy().to_string(), free_bytes: free }))
}

/// Save a locally rendered PNG (Teach report card, Tug's day share card) through the native save panel.
/// `title` names what is being saved ("Tug's day"); it defaults to the Teach report card.
/// Tug 0.2.116 (C2-export): async and off the main thread, through the shared native save.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase", tag = "kind")]
pub enum MoveError {
    /// L-W5-10: a model is loaded.
    Guard,
    /// A download is in progress (connecting / getting / checking).
    DownloadActive,
    Failed {
        cause: MoveFailCause,
        strikes: u32,
        /// F12 rule 5: on the third strike, what the destination preflight says.
        diagnosis: Option<MoveFailCause>,
        need_bytes: u64,
    },
}

/// Atomic copy-verify-delete. Emits `move://progress`.
#[tauri::command]
pub async fn move_downloads(app: AppHandle, state: State<'_, AppState>, dest: String) -> Result<MoveReport, MoveError> {
    let failure = |detail: String| MoveError::Failed { cause: MoveFailCause::Interrupted { detail }, strikes: 0, diagnosis: None, need_bytes: 0 };
    let _files = state.models_gate.clone().try_lock_owned().map_err(|_| failure("Another storage operation is in progress.".into()))?;
    let maintenance = engine::runtime::begin_runtime_file_maintenance(&state.runtime).map_err(|_| MoveError::Guard)?;
    if state.downloads.any_active() { return Err(MoveError::DownloadActive); }

    let src = state.models_dir();
    let dest_path = crate::win_paths::extended_path(&PathBuf::from(&dest).join("Hugging Bay"));
    if !Path::new(&dest).is_absolute() { return Err(failure("Choose an absolute folder path.".into())); }
    let cancel = state.move_cancel.clone();
    cancel.store(false, Ordering::SeqCst);
    let app2 = app.clone();
    let store = state.store.clone();
    let downloads = state.downloads.clone();
    let prefs = state.prefs.clone();
    let old = src.clone();
    let new = dest_path.clone();
    let result = tokio::task::spawn_blocking(move || {
        // Keep all entry points blocked even if the IPC future is cancelled.
        let (_files, _maintenance) = (_files, maintenance);
        mover::move_dir_with_commit(&src, &dest_path, &cancel, |p: MoveProgress| {
            let _ = app2.emit("move://progress", p);
        }, || {
            store.set_models_dir(new.clone()).map_err(|e| e.to_string())?;
            let commit = downloads.try_set_models_dir(new.clone()).map_err(|e| e.to_string()).and_then(|_| {
                prefs.update(("new models folder", "current models folder"), |p| p.downloads_dir = Some(new.to_string_lossy().into())).map(|_| ()).map_err(|e| e.to_string())
            });
            if let Err(error) = commit {
                // Source copies still exist. Report rollback errors explicitly;
                // the mover also keeps verified destination copies for recovery.
                let a = store.set_models_dir(old.clone());
                let b = downloads.try_set_models_dir(old);
                return Err(format!("Folder setting could not be saved: {error}. Restoring paths: library={a:?}, downloads={b:?}. Original files are kept."));
            }
            Ok(())
        })
    }).await.map_err(|e| failure(e.to_string()))?;
    result.map_err(|cause| MoveError::Failed { cause, strikes: 0, diagnosis: None, need_bytes: 0 })
}

#[tauri::command]
pub fn move_cancel(state: State<'_, AppState>) {
    state.move_cancel.store(true, Ordering::SeqCst);
}

// ------------------------------------------------------------ privacy

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EgressView {
    pub entries: Vec<EgressEntry>,
    /// The distinct kinds this install has actually sent (from the journal).
    pub kinds: Vec<EgressKind>,
    /// The closed vocabulary the network layer can journal at all — the G2-1
    /// sentence and the G2-2 rows are generated from this set (egress.rs).
    pub kinds_known: Vec<EgressKind>,
    pub bundle_version: String,
}

#[tauri::command]
pub fn egress_view(state: State<'_, AppState>) -> EgressView {
    let j = state.net.journal();
    EgressView { entries: j.read_all(), kinds: j.kinds(), kinds_known: EgressKind::ALL.to_vec(), bundle_version: state.bundle_version.clone() }
}

#[tauri::command]
pub async fn chat_egress(state: State<'_, AppState>, chat_id: String) -> Result<crate::egress::ChatMeter, String> {
    let journal = state.net.journal().clone();
    let data = state.dirs.data.clone();
    tauri::async_runtime::spawn_blocking(move || journal.chat_meter(&data, &chat_id)).await
        .map_err(|_| "Could not read the local request log.".to_string())
}

// ------------------------------------------------------------ library health (corrupt DB)

#[tauri::command]
pub fn library_health(state: State<'_, AppState>) -> LibraryHealth {
    rebuild::library_health(&state.dirs.library_file())
}

#[tauri::command]
pub fn library_repair(state: State<'_, AppState>) -> Result<usize, String> {
    let _files = state.models_gate.try_lock().map_err(|_| "Wait for the storage operation to finish.")?;
    rebuild::try_repair(&state.dirs.library_file())
}

#[tauri::command]
pub fn library_rebuild(state: State<'_, AppState>) -> Result<usize, String> {
    let _files = state.models_gate.try_lock().map_err(|_| "Wait for the storage operation to finish.")?;
    rebuild::rebuild(&state.dirs.library_file(), &state.models_dir()).map_err(|e| e.to_string())
}

// ------------------------------------------------------------ about

#[tauri::command]
pub fn reveal_downloads(app: AppHandle, state: State<'_, AppState>) -> Result<(), String> {
    use tauri_plugin_opener::OpenerExt;
    let dir = state.models_dir();
    let _ = std::fs::create_dir_all(&dir);
    app.opener().reveal_item_in_dir(&dir).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn open_url(app: AppHandle, url: String) -> Result<(), String> {
    use tauri_plugin_opener::OpenerExt;
    // Only web pages go to the browser: never file://, custom schemes, or plain
    // http to a real host (the update feed's `url` reaches here too).
    if !crate::net::url_allowed(&url) {
        return Err("url_not_allowed".into());
    }
    app.opener().open_url(url, None::<&str>).map_err(|e| e.to_string())
}

// ===================================================================== W4 (library / answers / downloads) · W3 (chat / engine)

fn err(e: StoreError) -> String {
    e.to_string()
}

// ---------------------------------------------------------------- library

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MeasuredModel {
    #[serde(flatten)]
    pub row: ModelRow,
    /// Measured at this call. None = unmeasurable.
    pub size_bytes: Option<u64>,
    pub fit: Fit,
    /// A candidate for chat navigation, not proof that the engine can load it.
    pub chat_candidate: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LibraryView {
    pub models: Vec<MeasuredModel>,
    pub answers: Vec<AnswerRecord>,
    pub deleted: Vec<DeletedItem>,
    /// Sum of the measured model sizes (the meter's `{used}`).
    pub used_bytes: u64,
    /// Total size of the volume the library lives on (the meter's `{total}`).
    pub total_bytes: u64,
    pub available_bytes: u64,
    pub machine_bytes: u64,
    /// True when the list could not be read but app-managed bytes exist on disk
    /// (gates the W4 error-state reassurance line).
    pub bytes_on_disk: bool,
}

fn volume_for(dir: &std::path::Path) -> (u64, u64) {
    let disks = sysinfo::Disks::new_with_refreshed_list();
    let mut best: Option<(usize, u64, u64)> = None;
    for d in disks.list() {
        let mp = d.mount_point();
        if dir.starts_with(mp) {
            let depth = mp.components().count();
            if best.map(|b| depth > b.0).unwrap_or(true) {
                best = Some((depth, d.total_space(), d.available_space()));
            }
        }
    }
    best.map(|b| (b.1, b.2)).unwrap_or((0, 0))
}

fn view(store: &Store) -> Result<LibraryView, String> {
    let lib = store.load_library().map_err(err)?;
    Ok(view_of(store, lib))
}

fn view_of(store: &Store, lib: Library) -> LibraryView {
    let sizes = store.measure_models(&lib.models);
    let machine_bytes = fit::machine_memory_bytes();
    let used: u64 = sizes.iter().flatten().sum();
    let (total, avail) = volume_for(store.dir());
    let models = lib
        .models
        .into_iter()
        .zip(sizes)
        .map(|(row, size)| MeasuredModel {
            fit: fit::fit_for(size, machine_bytes),
            chat_candidate: engine::selection::chat_candidate(store.dir(), &row.id, std::path::Path::new(&row.path)),
            row,
            size_bytes: size,
        })
        .collect();
    LibraryView {
        models,
        answers: lib.answers,
        deleted: lib.deleted,
        used_bytes: used,
        total_bytes: total,
        available_bytes: avail,
        machine_bytes,
        bytes_on_disk: store.app_managed_bytes_on_disk(),
    }
}

#[tauri::command]
pub async fn library_get(state: State<'_, AppState>) -> Result<LibraryView, String> {
    let store = state.store.clone();
    tauri::async_runtime::spawn_blocking(move || {

        let result = view(&store).map_err(|e| {
            // The error state may only reassure when bytes really are there.
            format!("{e}|bytes_on_disk={}", store.app_managed_bytes_on_disk())
        });

        result
    }).await.map_err(|e| e.to_string())?
}

/// L9 door: a file the user already has. The app did not download it, so it
/// gets an `unwatched` download row (no rail) and an unchecked model row. Its
/// SHA-256 is computed here, on this Mac, and shown; whether it MATCHES a
/// published fingerprint is only said after `Check it` really compared it.
#[tauri::command]
pub async fn library_import_file(state: State<'_, AppState>, path: String, name: Option<String>) -> Result<LibraryView, String> {
    let _files = state.models_gate.try_lock().map_err(|_| "Wait for the storage operation to finish.")?;
    let p = Path::new(&path);
    if !p.is_file() {
        return Err("not a file".into());
    }
    let hash_path = p.to_path_buf();
    let sha256 = tokio::task::spawn_blocking(move || crate::verify::sha256_file(&hash_path, |_, _| {}).ok().map(|(hash, _)| hash))
        .await.map_err(|e| e.to_string())?;
    let (_, library) = add_imported_model(&state, p, name, sha256)?;
    Ok(view_of(&state.store, library))
}

#[tauri::command]
pub async fn library_import_external(state: State<'_, AppState>, path: String, name: String) -> Result<String, String> {
    let _files = state.models_gate.try_lock().map_err(|_| "Wait for the storage operation to finish.")?;
    let hash_path = PathBuf::from(&path);
    let library = state.store.load_library().map_err(err)?;
    let (hash, duplicate) = tokio::task::spawn_blocking(move || {
        let hash = crate::model_storage::verify_external_file(&hash_path, &crate::model_storage::external_roots())?;
        let duplicate = library.models.into_iter().find(|row|
            row.sha256.as_ref() == Some(&hash)
                && !row.scan_flagged && row.import_check.as_deref() != Some("mismatched")
                && (Path::new(&row.path) == hash_path || crate::verify::sha256_file(Path::new(&row.path), |_, _| {})
                    .ok().is_some_and(|(actual, _)| actual == hash))
        );
        Ok::<_, String>((hash, duplicate.map(|row| row.id)))
    }).await.map_err(|e| e.to_string())??;
    if let Some(id) = duplicate { return Ok(id); }
    let (id, _) = add_imported_model(&state, Path::new(&path), Some(name), Some(hash))?;
    Ok(id)
}

fn add_imported_model(state: &AppState, path: &Path, name: Option<String>, sha256: Option<String>) -> Result<(String, Library), String> {
    let display = crate::diagnostics::redact_tug_text(&name.unwrap_or_else(|| {
        path.file_stem().map(|stem| stem.to_string_lossy().into_owned()).unwrap_or_else(|| "Model".into())
    }));
    let id = new_id();
    let row = ModelRow {
        id: id.clone(), name: display.clone(), path: path.to_string_lossy().into_owned(), added_at: now_iso(),
        checked: false, app_managed: false, purpose: String::new(), license_label: None,
        scan_flagged: false, sha256: sha256.clone(), expected_sha256: sha256, import_check: None,
    };
    let library = state.store.add_model(row).map_err(err)?;
    state.downloads.add_unwatched(&display, path, Some(id.clone()));
    Ok((id, library))
}

#[tauri::command]
pub fn library_rename(state: State<AppState>, id: String, name: String) -> Result<LibraryView, String> {
    let _files = state.models_gate.try_lock().map_err(|_| "Wait for the storage operation to finish.")?;
    if name.trim().is_empty() {
        return Err("empty name".into());
    }
    let lib = state.store.rename_model(&id, &name).map_err(err)?;
    Ok(view_of(&state.store, lib))
}

/// Library file commands run off the main thread: a stop can take seconds and
/// view_of reads GGUF headers, and neither may freeze the window.
async fn library_blocking(state: &State<'_, AppState>, f: impl FnOnce(&Store, &Mutex<Option<EngineRuntime>>) -> Result<Library, String> + Send + 'static) -> Result<LibraryView, String> {
    let gate = state.models_gate.clone();
    let store = state.store.clone();
    let runtime = state.runtime.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let _files = gate.try_lock_owned().map_err(|_| "Wait for the storage operation to finish.")?;
        let lib = f(&store, &runtime)?;
        Ok(view_of(&store, lib))
    }).await.map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn library_delete(state: State<'_, AppState>, id: String) -> Result<LibraryView, String> {
    // The download record is kept so Put back still finds it. The renderer hides
    // a finished record whose live row is gone (D2-redownload P2-4), and a new
    // download of the same file puts this row back (ready_hook).
    library_blocking(&state, move |store, runtime| {
        // Delete stops first: a running model is unloaded (and waited for) before
        // its row moves to Recently deleted. The bytes stay until Delete forever.
        crate::engine::runtime::unload_target_and_wait(runtime, &id, crate::engine::runtime::UNLOAD_WAIT)?;
        store.delete_to_recently_deleted(&id).map_err(err)
    }).await
}

#[tauri::command]
pub async fn library_put_back(state: State<'_, AppState>, id: String) -> Result<LibraryView, String> {
    library_blocking(&state, move |store, _| store.put_back(&id).map_err(err)).await
}

#[tauri::command]
pub async fn library_delete_forever(state: State<'_, AppState>, id: String) -> Result<LibraryView, String> {
    let model = id.clone();
    let view = library_blocking(&state, move |store, runtime| {
        // O-P14 guard: never remove bytes while the engine may use them. The target
        // model is stopped first; another running model returns `model_loaded`.
        let _maintenance = crate::engine::runtime::begin_file_maintenance_for_delete(runtime, &id, crate::engine::runtime::UNLOAD_WAIT)?;
        store.delete_forever(&id).map_err(err)
    }).await?;
    state.downloads.forget_deleted_model(&model);
    Ok(view)
}

// ---------------------------------------------------------------- answers

/// AnswerRecord v1 producer — write-before-confirm.
#[tauri::command]
pub fn answers_save(state: State<AppState>, input: SaveAnswerInput) -> Result<AnswerRecord, String> {
    let _files = state.models_gate.try_lock().map_err(|_| "Wait for the storage operation to finish.")?;
    state.store.save_answer(input).map_err(err)
}

// -------------------------------------------------------------- downloads

/// Imported files use the same local-first, duplicate-safe matcher as opened files.
/// Only a confirmed catalog SHA can arm the verification and record its identity.
#[tauri::command]
pub async fn downloads_check(state: State<'_, AppState>, id: String) -> Result<Option<Job>, String> {
    let job = state.downloads.get(&id).ok_or_else(|| "not found".to_string())?;
    if job.managed || !matches!(job.state, DlState::Unwatched | DlState::CheckUnavailable | DlState::Mismatch | DlState::CheckFailed) {
        return Ok(Some(job));
    }
    let path = std::path::PathBuf::from(&job.final_path);
    let sha = tokio::task::spawn_blocking(move || crate::verify::sha256_file(&path, |_, _| {}).map(|(h, _)| h))
        .await.map_err(|_| "This file couldn’t be checked.")?.map_err(|_| "This file can’t be read.")?;
    let cached = cached_catalog(&state).map(|c| c.programs).unwrap_or_default();
    let result = crate::open_file::match_catalog(&job.file_name, &sha, &cached,
        |stem| { let net = state.net.clone(); async move { catalog::fetch_catalog(&net, Some(&stem)).await.map(|c| c.programs).map_err(crate::open_file::LookupError::from) } },
        |artifact_id| { let net = state.net.clone(); async move { catalog::serve_check(&net, &artifact_id, |_| {}).await.map_err(crate::open_file::LookupError::from) } },
    ).await;
    Ok(match result {
        crate::open_file::CatalogMatch::Matched { program, license_label } => {
            state.downloads.check_matched_import(&id, &program.id, &crate::open_file::identity(&program), license_label, sha)
        }
        _ => state.downloads.check_unwatched(&id, None),
    })
}

/// Remove a row from the list. Bytes: only an app-managed, unfinished job's
/// (`download.rs::delete`); an unwatched import's file is never touched.
#[tauri::command]
pub fn downloads_remove(state: State<AppState>, id: String) -> bool {
    let Ok(_files) = state.models_gate.try_lock() else { return false; };
    state.downloads.delete(&id)
}

#[tauri::command]
pub fn reveal_path(path: String) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    {
        // An absolute path only: a value starting with "-" would be read by
        // `open` as an option. No shell is involved (argv only).
        if !std::path::Path::new(&path).is_absolute() {
            return Err("path_not_absolute".into());
        }
        std::process::Command::new("open")
            .arg("-R")
            .arg(&path)
            .spawn()
            .map_err(|e| e.to_string())?;
        Ok(())
    }
    #[cfg(target_os = "linux")]
    {
        let p = std::path::Path::new(&path);
        if !p.is_absolute() { return Err("path_not_absolute".into()); }
        let dir = if p.is_dir() { p } else { p.parent().ok_or("path_has_no_parent")? };
        std::process::Command::new("xdg-open").arg(dir).spawn().map_err(|e| e.to_string())?;
        Ok(())
    }
    #[cfg(target_os = "windows")]
    {
        if !std::path::Path::new(&path).is_absolute() { return Err("path_not_absolute".into()); }
        std::process::Command::new("explorer.exe").arg(format!("/select,{path}")).spawn().map_err(|e| e.to_string())?;
        Ok(())
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
    {
        let _ = path;
        Err("reveal not supported on this OS".into())
    }
}

// ------------------------------------------------------------------ chats

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatsView {
    pub chats: Vec<Chat>,
    pub drafts: std::collections::BTreeMap<String, String>,
    pub session: crate::store::Session,
    /// True when the previous run did not shut down cleanly (L-W3-28 banner).
    pub unexpected_close: bool,
    /// Chats that were mid-answer when the app closed (L-W3-27 card).
    pub interrupted_chat_ids: Vec<String>,
}

fn chats_view(all: Chats, unexpected_close: bool) -> ChatsView {
    let interrupted = all
        .chats
        .values()
        .filter(|c| unexpected_close && c.generating)
        .map(|c| c.id.clone())
        .collect();
    let mut chats: Vec<Chat> = all.chats.into_values().collect();
    chats.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
    ChatsView {
        chats,
        drafts: all.drafts,
        session: all.session,
        unexpected_close,
        interrupted_chat_ids: interrupted,
    }
}

#[cfg(test)]
mod chat_launch_tests {
    use super::*;

    #[test]
    fn current_generation_is_interrupted_only_after_an_unclean_relaunch() {
        let mut all = Chats::default();
        let chat: Chat = serde_json::from_value(serde_json::json!({
            "id":"c", "modelId":"m", "modelName":"M", "messages":[],
            "createdAt":"2026-10-18T00:00:00Z", "updatedAt":"2026-10-18T00:00:00Z",
            "generating":true
        })).unwrap();
        all.chats.insert(chat.id.clone(), chat);
        assert!(chats_view(all.clone(), false).interrupted_chat_ids.is_empty());
        assert_eq!(chats_view(all, true).interrupted_chat_ids, vec!["c"]);
    }

    fn send_input(chat_id: Option<&str>, model: &str, regenerate: Option<&str>) -> SendInput {
        SendInput { starter_task: false, chat_id: chat_id.map(str::to_owned), model_id: model.into(), model_name: model.to_uppercase(),
            text: "hi".into(), regenerate_message_id: regenerate.map(str::to_owned), file_job_id: None, edit_message_id: None, file_scope: None }
    }

    fn chat_with(model: &str, messages: usize) -> Chat {
        serde_json::from_value(serde_json::json!({
            "id":"c", "modelId":model, "modelName":model, "systemPrompt":"qwen3 mode",
            "messages": (0..messages).map(|i| serde_json::json!({"id":format!("m{i}"),"role":if i % 2 == 1 {"assistant"} else {"user"},"text":"x","complete":true,"stopped":false})).collect::<Vec<_>>(),
            "createdAt":"2026-10-18T00:00:00Z", "updatedAt":"2026-10-18T00:00:00Z", "generating":false
        })).unwrap()
    }

    #[test]
    fn switching_models_preserves_reply_provenance_and_persists_it() {
        let legacy = chat_with("original", 2);
        assert!(legacy.messages[1].model_id.is_none());
        let switched = chat_for_send(Some(legacy), &send_input(Some("c"), "second", None)).unwrap();
        assert_eq!(switched.model_id, "second");
        assert_eq!(switched.messages[1].model_id.as_deref(), Some("original"));
        assert_eq!(switched.messages[1].model_name.as_deref(), Some("original"));
        assert!(switched.messages[0].model_id.is_none(), "User messages have no model attribution");
        let json = serde_json::to_vec(&switched).unwrap();
        let restored: Chat = serde_json::from_slice(&json).unwrap();
        let switched_again = chat_for_send(Some(restored), &send_input(Some("c"), "third", None)).unwrap();
        assert_eq!(switched_again.messages[1].model_id.as_deref(), Some("original"));
        assert_eq!(switched_again.messages[1].model_name.as_deref(), Some("original"));
    }

    #[test]
    fn switching_model_preserves_the_chat_history_and_system_prompt() {
        let same = chat_for_send(Some(chat_with("qwen3", 2)), &send_input(Some("c"), "qwen3", None)).unwrap();
        assert_eq!((same.id.as_str(), same.messages.len()), ("c", 2));
        let other = chat_for_send(Some(chat_with("qwen3", 2)), &send_input(Some("c"), "qwen25", None)).unwrap();
        assert_eq!(other.id, "c");
        assert_eq!(other.messages.len(), 2);
        assert_eq!(other.model_id, "qwen25");
        assert_eq!(other.system_prompt.as_deref(), Some("qwen3 mode"));
        assert_eq!(chat_for_send(Some(chat_with("qwen3", 2)), &send_input(Some("c"), "qwen25", Some("m1"))).unwrap().id, "c");
        let empty = chat_for_send(Some(chat_with("qwen3", 0)), &send_input(Some("c"), "qwen25", None)).unwrap();
        assert_eq!((empty.id.as_str(), empty.model_id.as_str()), ("c", "qwen25"));
        // A failed first load never answered: the recovery model retries the same question in place.
        let mut failed = chat_with("bad", 2);
        failed.messages[1].text.clear();
        failed.messages[1].complete = false;
        let retried = chat_for_send(Some(failed), &send_input(Some("c"), "qwen25", Some("m1"))).unwrap();
        assert_eq!((retried.id.as_str(), retried.model_id.as_str(), retried.messages.len()), ("c", "qwen25", 2));
        assert!(chat_for_send(None, &send_input(None, "qwen25", None)).unwrap().messages.is_empty());
    }
}

/// May be called after first-chat handoff or route remount. Only the first
/// native-process call detects an unclean previous session.
#[tauri::command]
pub fn chats_launch(state: State<AppState>) -> Result<ChatsView, String> {
    let (all, unexpected) = state.store.begin_chat_session().map_err(err)?;
    if unexpected {
        crash_report::maybe_log_unclean_shutdown(&state.crash_log);
    }
    Ok(chats_view(all, unexpected))
}

#[tauri::command]
pub fn chats_get(state: State<AppState>) -> Result<ChatsView, String> {
    let all = state.store.load_chats().map_err(err)?;
    Ok(chats_view(all, false))
}

#[tauri::command]
pub fn session_exit(app: tauri::AppHandle) -> Result<(), String> {
    crate::shutdown_app(&app)
}

#[tauri::command]
pub fn session_mark_relaunch_seen(state: State<AppState>, chat_id: Option<String>) -> Result<(), String> {
    // Clear the mid-answer flag so the L-W3-27 card renders once.
    if let Some(id) = chat_id {
        if let Some(mut c) = state.store.get_chat(&id).map_err(err)? {
            c.generating = false;
            state.store.flush_chat(&c).map_err(err)?;
        }
    }
    Ok(())
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SendInput {
    #[serde(default)]
    pub starter_task: bool,
    pub chat_id: Option<String>,
    pub model_id: String,
    pub model_name: String,
    pub text: String,
    /// L-W3-13 `Try again`: regenerate the given assistant message in place
    /// (same model, same prompt, from the beginning) instead of appending.
    pub regenerate_message_id: Option<String>,
    #[serde(default)]
    pub file_job_id: Option<String>,
    /// Replace a user turn and discard replies that depended on its old text.
    #[serde(default)]
    pub edit_message_id: Option<String>,
    /// 0.2.117 (external review #6): @mentions naming the files this message is for. They narrow retrieval and
    /// images only; the saved user turn and the model prompt keep the text exactly as typed.
    #[serde(default)]
    pub file_scope: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SendOutput {
    pub chat: Chat,
    pub message_id: String,
    pub notice: Option<String>,
}

/// A conversation keeps its history and attachments when its model changes.
/// The native model id changes only when a message is sent with the loaded model.
fn chat_for_send(existing: Option<Chat>, input: &SendInput) -> Result<Chat, String> {
    let fresh = || Chat { tug: false, local_only: false,
        id: new_id(),
        model_id: input.model_id.clone(),
        model_name: input.model_name.clone(),
        messages: vec![],
        created_at: now_iso(),
        updated_at: now_iso(),
        generating: false,
        system_prompt: None,
        title: None,
    };
    match existing {
        None => Ok(fresh()),
        Some(mut chat) => {
            // Before changing the thread selection, bind legacy replies to the
            // model that actually produced them. Existing provenance wins.
            for message in chat.messages.iter_mut().filter(|m| m.role == "assistant") {
                if message.model_id.is_none() { message.model_id = Some(chat.model_id.clone()); }
                if message.model_name.is_none() { message.model_name = Some(chat.model_name.clone()); }
            }
            chat.model_id = input.model_id.clone();
            chat.model_name = input.model_name.clone();
            Ok(chat)
        }
    }
}

/// Send a message: the user turn and an empty assistant turn are flushed to
/// disk (generating=true) BEFORE the engine starts, so a crash mid-answer is
/// visible at relaunch (L-W3-27). Then the COMPLETE history goes to the engine.
#[tauri::command]
pub async fn chat_send(app: AppHandle, state: State<'_, AppState>, input: SendInput) -> Result<SendOutput, String> {
    if input.starter_task && option_env!("HUGGING_BAY_STARTER_TASKS") != Some("1") { return Err("starter_tasks_disabled".into()); }
    let existing = input.chat_id.as_deref().map(|id| state.store.get_chat(id).map_err(err)).transpose()?.flatten();
    if crate::diagnostics::redact_tug_text(&input.text) != input.text {
        return Err("Tug removed a password or other secret.".into());
    }
    let (query, _) = crate::file_chat::commands::query_and_history(existing.as_ref(), &input)?;
    let (has_attachments, mut images, explicit_image) = if let Some(id) = input.chat_id.clone() {
        let data = state.dirs.data.clone();
        tauri::async_runtime::spawn_blocking(move || -> Result<_, String> {
            let index = crate::file_chat::read(&data, &id)?;
            let selected = crate::file_chat::mentioned_documents(&index, &query);
            let explicit = index.documents.iter().any(|doc| doc.image_base64.is_some() && selected.contains(&doc.id));
            Ok((!index.documents.is_empty(), crate::file_chat::images_for_query(&data, &id, &query)?, explicit))
        }).await.map_err(|_| "Could not read local attachments.".to_owned())??
    } else { (false, vec![], false) };
    let mut notice = None;
    if !images.is_empty() {
        let capable = input.model_id.starts_with("ollama:") && engine::ollama::local_details(&engine::ollama::details(&input.model_id).await?)?;
        notice = crate::file_chat::image_model_notice(explicit_image, capable)?;
        if notice.is_some() { images.clear(); }
    }
    let local_only = has_attachments || existing.as_ref().is_some_and(|c| c.local_only);
    let citations = crate::file_chat::commands::retrieve_for_send(&app, &state, &input, !images.is_empty()).await?;
    let rt_guard = state.runtime.lock().unwrap();
    let rt = rt_guard.as_ref().ok_or("no runtime")?;
    if !rt.is_loaded() || rt.status().model_id.as_deref() != Some(input.model_id.as_str()) {
        return Err("no_model_running".into());
    }
    let mut chat = chat_for_send(existing, &input)?;
    if let Some(edit) = input.edit_message_id.as_deref() {
        if input.regenerate_message_id.is_some() { return Err("Choose edit or regenerate, not both.".into()); }
        let index = chat.messages.iter().position(|m| m.id == edit && m.role == "user")
            .ok_or("The message to edit no longer exists.")?;
        chat.messages.truncate(index);
    }
    // Existing conversations without a marker remain unmeasured. Never
    // present an old chat's unknown history as a fresh zero.
    if chat.messages.is_empty() {
        let _ = state.net.journal().begin_chat(&state.dirs.data, &chat.id);
    }

    let message_id = if let Some(rid) = input.regenerate_message_id.as_deref() {
        let idx = chat.messages.iter().position(|m| m.id == rid && m.role == "assistant").ok_or("Reply not found.")?;
        chat.messages.truncate(idx + 1);
        let m = &mut chat.messages[idx];
        m.text.clear();
        m.citations = citations.clone();
        m.complete = false;
        m.stopped = false;
        m.length_limited = false;
        rid.to_string()
    } else {
        chat.messages.push(ChatMessage { model_id: None, model_name: None, citations: vec![],
            id: new_id(),
            role: "user".into(),
            text: input.text.clone(),
            complete: true,
            length_limited: false, stopped: false,
        });
        let id = new_id();
        chat.messages.push(ChatMessage { model_id: None, model_name: None, citations: vec![],
            id: id.clone(),
            role: "assistant".into(),
            text: String::new(),
            complete: false,
            length_limited: false, stopped: false,
        });
        id
    };
    if let Some(m) = chat.messages.iter_mut().find(|m| m.id == message_id) {
        m.citations = citations.clone();
        // Both a newly created answer and a regenerated answer use the model
        // selected for this send; prior answers keep their own provenance.
        m.model_id = Some(input.model_id.clone());
        m.model_name = Some(input.model_name.clone());
    }
    chat.local_only |= local_only || !citations.is_empty();
    chat.generating = true;
    // History up to (not including) the assistant turn being generated.
    let idx = chat.messages.iter().position(|m| m.id == message_id).unwrap_or(chat.messages.len());
    let mut messages: Vec<GenMessage> = chat.messages[..idx]
        .iter()
        .filter(|m| m.complete || m.length_limited || m.role == "user")
        .map(|m| GenMessage { role: m.role.clone(), content: m.text.clone() })
        .collect();
    let chat_system = engine::thinking::chat_system(&input.model_id, &input.model_name, chat.system_prompt.as_deref().unwrap_or(""));
    if let Some(sp) = Some(chat_system.as_str()).map(str::trim).filter(|s| !s.is_empty()) {
        messages.insert(
            0,
            GenMessage {
                role: "system".into(),
                content: sp.to_string(),
            },
        );
    }
    if !citations.is_empty() {
        if let Some(user) = messages.iter_mut().rev().find(|m| m.role == "user") {
            user.content = crate::file_chat::prompt(&user.content, &citations);
        }
    }
    if input.model_id.starts_with("ollama:") {
        engine::ollama::check_context(&messages, images.len())?;
    } else if !input.starter_task {
        // Keep the system prompt and the newest turns that fit the loaded window,
        // with room for the reply. The engine's own fallback drops the system prompt first.
        let (fitted, trimmed) = chat_context::fit_history(messages, rt.status().context_tokens.unwrap_or(4096) as usize);
        messages = fitted;
        if trimmed { chat_context::mark_trimmed(&message_id); }
    }
    state.store.flush_chat(&chat).map_err(err)?;
    let _ = state.store.set_draft(&input.model_id, "");
    rt.generate(GenerateRequest { images: images.into_iter().map(|i| i.data_url.split_once(',').map(|(_,b)| b.to_owned()).unwrap_or_default()).collect(), local_only: chat.local_only || input.starter_task,
        chat_id: chat.id.clone(),
        message_id: message_id.clone(),
        messages,
        max_tokens: if input.starter_task { 160 } else { rt.status().context_tokens.unwrap_or(4096) },
        deterministic: input.starter_task,
    });
    Ok(SendOutput { chat, message_id, notice })
}

#[tauri::command]
pub fn chat_delete(state: State<AppState>, id: String) -> Result<Option<Chat>, String> {
    let _job = state.file_jobs.begin(&format!("delete-{}", new_id()))?;
    state.store.delete_chat(&id).map_err(err)
}

/// Undo restores the kept thread and its native in-memory attachment snapshot.
#[tauri::command]
pub fn chat_restore(state: State<AppState>, chat: Chat) -> Result<(), String> {
    let _job = state.file_jobs.begin(&format!("restore-{}", new_id()))?;
    state.store.restore_chat(&chat).map_err(err)
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatNewInput {
    #[serde(default)]
    pub tug: bool,
    pub model_id: String,
    pub model_name: String,
}

/// Start a new empty thread for this model (desktop chat threads).
#[tauri::command]
pub fn chat_new(state: State<AppState>, input: ChatNewInput) -> Result<Chat, String> {
    let chat = Chat { tug: input.tug, local_only: false,
        id: new_id(),
        model_id: input.model_id,
        model_name: input.model_name,
        messages: vec![],
        created_at: now_iso(),
        updated_at: now_iso(),
        generating: false,
        system_prompt: None,
        title: None,
    };
    state.store.flush_chat(&chat).map_err(err)?;
    Ok(chat)
}

#[tauri::command]
pub fn chat_set_title(state: State<AppState>, chat_id: String, title: String) -> Result<Chat, String> {
    let mut chat = state
        .store
        .get_chat(&chat_id)
        .map_err(err)?
        .ok_or_else(|| "chat not found".to_string())?;
    if title.len() > 120 {
        return Err("Chat name must be under 120 characters.".into());
    }
    let trimmed = title.trim();
    chat.title = if trimmed.is_empty() {
        None
    } else {
        Some(crate::diagnostics::redact_tug_text(trimmed))
    };
    chat.updated_at = now_iso();
    state.store.flush_chat(&chat).map_err(err)?;
    Ok(chat)
}

#[tauri::command]
pub fn chat_set_system_prompt(state: State<AppState>, chat_id: String, system_prompt: String) -> Result<Chat, String> {
    let mut chat = state
        .store
        .get_chat(&chat_id)
        .map_err(err)?
        .ok_or_else(|| "chat not found".to_string())?;
    if system_prompt.len() > 32_768 { return Err("System prompt must be under 32768 bytes.".into()); }
    if chat.generating { return Err("Wait for the reply to finish before changing instructions.".into()); }
    let trimmed = system_prompt.trim();
    chat.system_prompt = if trimmed.is_empty() {
        None
    } else {
        Some(crate::diagnostics::redact_tug_text(trimmed))
    };
    chat.updated_at = now_iso();
    state.store.flush_chat(&chat).map_err(err)?;
    Ok(chat)
}

/// Pretty JSON export of one thread (for save-to-file in the UI).
#[tauri::command]
pub fn chat_export(state: State<AppState>, id: String) -> Result<String, String> {
    let chat = state
        .store
        .get_chat(&id)
        .map_err(err)?
        .ok_or_else(|| "chat not found".to_string())?;
    serde_json::to_string_pretty(&chat).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn draft_set(state: State<AppState>, model_id: String, text: String) -> Result<(), String> {
    state.store.set_draft(&model_id, &text).map_err(err)
}

#[tauri::command]
pub fn session_set_active(state: State<AppState>, model_id: Option<String>, chat_id: Option<String>, first_load_narrated: Option<bool>) -> Result<(), String> {
    state
        .store
        .update_session(|s| {
            if model_id.is_some() {
                s.active_model_id = model_id.clone();
            }
            if chat_id.is_some() {
                s.last_chat_id = chat_id.clone();
            }
            if let Some(v) = first_load_narrated {
                s.first_load_narrated = v;
            }
        })
        .map(|_| ())
        .map_err(err)
}

// ----------------------------------------------------------------- engine

/// One-minute path: the runtime switch the front end reads once before its first paint.
/// On by default from 0.2.62 (engine::apple::ONE_MINUTE_DEFAULT_ON); HB_ONE_MINUTE=0 or Settings turn it off.
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OneMinuteRuntime { pub enabled: bool, pub os_major: Option<u32>, pub setting_on: bool }


#[tauri::command]
pub fn one_minute_runtime(state: State<AppState>) -> OneMinuteRuntime {
    let enabled = engine::apple::one_minute_enabled();
    // The counting events carry the macOS major version only (M1); read it only when the path is on.
    let os_major = if enabled && cfg!(target_os = "macos") {
        std::process::Command::new("/usr/bin/sw_vers").arg("-productVersion").output().ok()
            .and_then(|o| String::from_utf8_lossy(&o.stdout).trim().split('.').next().and_then(|m| m.parse().ok()))
    } else { None };
    OneMinuteRuntime { enabled, os_major, setting_on: !state.prefs.read().desktop_one_minute_off }
}

/// Settings > Advanced: the one-minute off switch. Takes effect the next time the app opens.
#[tauri::command]
pub fn one_minute_set(state: State<AppState>, enabled: bool) -> Result<crate::prefs::Prefs, String> {
    state.prefs.update(("Answer first on this Mac", if enabled { "On" } else { "Off" }), |p| p.desktop_one_minute_off = !enabled).map_err(|e| e.to_string())
}

/// One-minute path: can Apple's on-device model answer here? Off unless HB_ONE_MINUTE=1.
#[tauri::command]
pub async fn apple_llm_availability() -> engine::apple::Availability {
    if !engine::apple::one_minute_enabled() {
        return engine::apple::Availability { available: false, reason: Some("notEnabled".into()), ms: 0 };
    }
    tauri::async_runtime::spawn_blocking(engine::apple::availability).await
        .unwrap_or(engine::apple::Availability { available: false, reason: Some("sidecarFailed".into()), ms: 0 })
}

#[tauri::command]
pub fn engine_load(state: State<AppState>, model_id: String) -> Result<(), String> {
    engine_load_for(&state, model_id)
}

/// `engine_load` for callers that hold `&AppState` (Team runs).
pub fn engine_load_for(state: &AppState, model_id: String) -> Result<(), String> {
    engine_load_with_ticket(state, model_id).map(|_| ())
}

pub(crate) fn engine_load_with_ticket(state: &AppState, model_id: String) -> Result<Option<Arc<AtomicBool>>, String> {
    let _files = state.models_gate.try_lock().map_err(|_| "Wait for the storage operation to finish.")?;
    if model_id == engine::apple::APPLE_MODEL_ID {
        if !engine::apple::one_minute_enabled() { return Err("model not in library".into()); }
        let rt_guard = state.runtime.lock().unwrap();
        let rt = rt_guard.as_ref().ok_or("no runtime")?;
        return Ok(rt.load_owned(LoadRequest { model_name: engine::apple::APPLE_MODEL_NAME.into(), path: model_id.clone(), model_id, expected_sha256: None }));
    }
    if model_id.starts_with("ollama:") {
        engine::ollama::model_name(&model_id)?;
        let rt_guard = state.runtime.lock().unwrap();
        let rt = rt_guard.as_ref().ok_or("no runtime")?;
        return Ok(rt.load_owned(LoadRequest { model_name: model_id.trim_start_matches("ollama:").to_owned(), path:model_id.clone(), model_id, expected_sha256: None, }));
    }
    let lib = state.store.load_library().map_err(err)?;
    let row = lib
        .models
        .iter()
        .find(|m| m.id == model_id)
        .ok_or("model not in library")?;

    let expected_sha256 = crate::model_storage::expected_for_model(&state, row);
    if row.app_managed && expected_sha256.is_none()
        && std::path::Path::new(&row.path).extension().and_then(|s| s.to_str()).is_some_and(|s| s.eq_ignore_ascii_case("gguf")) {
        return Err("Recheck this model in your Library before loading it.".into());
    }
    let rt_guard = state.runtime.lock().unwrap();
    let rt = rt_guard.as_ref().ok_or("no runtime")?;
    // Plan from the Library row's own file, never from a webview-supplied path.
    // The engine takes it by model id at load time; unreadable shape = no plan.
    let _ = crate::engine::run_plan::take_plan(&row.id);
    if let Ok(shape) = crate::engine::model_shape::model_shape(Path::new(&row.path)) {
        let gpu = crate::probe::detect_gpu_libs(crate::probe::detect_os_family());
        let plan = crate::engine::run_plan::plan_for_shape(&crate::engine::run_plan::gated_shape(&shape), &crate::engine::run_plan::machine_input(gpu, Path::new(&row.path), 4));
        crate::engine::run_plan::remember_plan(&row.id, plan);
    }
    Ok(rt.load_owned(LoadRequest {
        model_id: row.id.clone(),
        model_name: row.name.clone(),
        path: row.path.clone(),
        expected_sha256,
    }))
}

/// Team: run one job on this computer's engine. Work served for a paired
/// computer never replaces a model someone has loaded here; the user's own
/// Team work may load the model it needs.


#[tauri::command]
pub fn engine_stop(state: State<AppState>) -> Result<(), String> {
    if let Some(rt) = state.runtime.lock().unwrap().as_ref() {
        rt.stop();
    }
    Ok(())
}

#[tauri::command]
pub fn engine_cancel_load(state: State<AppState>) -> Result<(), String> {
    if let Some(rt) = state.runtime.lock().unwrap().as_ref() {
        rt.cancel_load();
    }
    Ok(())
}

/// Stop: unload and wait until the model is released (or `unload_timeout`).
/// Off the main thread, and the runtime lock is never held across the wait.
#[tauri::command]
pub async fn engine_unload(state: State<'_, AppState>) -> Result<(), String> {
    let runtime = state.runtime.clone();
    tauri::async_runtime::spawn_blocking(move || {
        crate::engine::runtime::unload_runtime_and_wait(&runtime, crate::engine::runtime::UNLOAD_WAIT)
    }).await.map_err(|e| e.to_string())?
}

#[tauri::command]
pub fn engine_status(state: State<AppState>) -> Result<EngineStatus, String> {
    let g = state.runtime.lock().unwrap();
    Ok(g.as_ref().map(|r| r.status()).unwrap_or_else(|| EngineStatus::idle("none")))
}

/// `{fits}` for L-W3-22/24/26, computed live from measured sizes.
#[tauri::command]
pub fn fit_biggest_that_fits(state: State<AppState>, exclude_id: Option<String>) -> Result<Option<String>, String> {
    let lib = state.store.load_library().map_err(err)?;
    let sizes = state.store.measure_models(&lib.models);
    let machine = fit::machine_memory_bytes();
    let rows: Vec<(&str, Option<u64>)> = lib
        .models
        .iter()
        .zip(sizes.iter())
        .filter(|(m, _)| engine::selection::chat_candidate(state.store.dir(), &m.id, std::path::Path::new(&m.path)))
        .map(|(m, s)| (m.id.as_str(), *s))
        .collect();
    Ok(fit::biggest_that_fits(rows, machine, exclude_id.as_deref().unwrap_or("")).map(|s| s.to_string()))
}

/// The ONE fit rule for a size any surface holds (Discover / detail / the
/// picker) — computed by `fit.rs` against memory measured now.
#[tauri::command]
pub fn fit_for_size(size_bytes: Option<u64>) -> Fit {
    fit::fit_for(size_bytes, fit::machine_memory_bytes())
}

/// Installed llama.cpp runtime id, pinned binding version and chat architectures.
#[tauri::command]
pub fn desktop_installed_runtime() -> InstalledRuntime {
    capability::installed_runtime()
}

/// Hash-bound fit rows for a fresh download-plan document at the engine context.
#[tauri::command]
pub fn desktop_fit_rows_for_plan(plan_json: String, context_tokens: Option<u32>) -> Result<Vec<PlannerFitRow>, String> {
    let plan: serde_json::Value = serde_json::from_str(&plan_json).map_err(|e| e.to_string())?;
    let ctx = context_tokens.unwrap_or(capability::ENGINE_CONTEXT_TOKENS);
    Ok(capability::fit_rows_for_plan(&plan, ctx))
}

/// Combined paired-computer memory budget for the run planner tier.


#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RunPlanUi {
    pub fit: Fit,
    pub run_plan: crate::engine::run_plan::RunPlan,
    pub reason: String,
    pub measured_decode_tok_s: Option<f64>,
}

fn build_run_plan_ui(path: &Path, size_bytes: u64, sha256: Option<&str>) -> Result<RunPlanUi, String> {
    // Not downloaded yet, or a header the walker cannot read: size-only shape,
    // which fit_for_shape treats exactly like today's dense rule.
    let size_only = crate::engine::model_shape::ModelShape {
        arch: None,
        layers: 0,
        expert_count: 0,
        expert_used: 0,
        total_bytes: size_bytes,
        expert_bytes: 0,
        shared_bytes: size_bytes,
        active_expert_bytes_per_token: 0,
    };
    let shape = if path.is_file() {
        crate::engine::model_shape::model_shape(path).unwrap_or(size_only)
    } else {
        size_only
    };
    // Release gate: with expert streaming off, MoE files get today's dense rule.
    let shape = crate::engine::run_plan::gated_shape(&shape);
    let gpu = crate::probe::detect_gpu_libs(crate::probe::detect_os_family());
    let machine = crate::engine::run_plan::machine_input(gpu, path, 4);
    // Pooled budget of the paired computers Team may use ("Runs across your
    // computers"); `None` when sharing is off or every computer is switched off.


    let pool: Option<u64> = None;
    let fit = fit::fit_for_shape(Some(&shape), machine.ram_bytes, machine.ssd_mbps, pool);
    let plan = crate::engine::run_plan::plan_for_shape(&shape, &machine);
    let measured = sha256.and_then(|sha| {
        crate::engine::backend_choice::cache_dir().and_then(|dir| {
            let key = crate::engine::backend_choice::speed_receipt_key(
                sha,
                &crate::engine::run_plan::plan_hash(&plan),
            );
            crate::engine::backend_choice::read_speed_receipts(dir).get(&key).map(|r| r.decode_tok_s)
        })
    });
    let reason = fit_reason(&fit, &plan, measured);
    Ok(RunPlanUi { fit, run_plan: plan, reason, measured_decode_tok_s: measured })
}

/// Same words-a-second rule as the band under the headline (src/lib/run-plan.ts).
fn words_a_second(tok_s: f64) -> u64 { (tok_s * 0.75).round().max(1.0) as u64 }
fn fit_reason(fit: &Fit, plan: &crate::engine::run_plan::RunPlan, measured: Option<f64>) -> String {
    match fit.class {
        fit::FitClass::Fits => "Runs on your machine".into(),
        fit::FitClass::Streams => match measured.filter(|m| m.is_finite() && *m > 0.0) {
            Some(tok) => format!("Runs, reading from your disk as it goes. About {} words a second, measured.", words_a_second(tok)),
            None => {
                let (low, high) = (plan.expected.low, plan.expected.high);
                if low > 0.0 && high > 0.0 {
                    format!("Runs, reading from your disk as it goes. About {} to {} words a second, estimated.", words_a_second(low), words_a_second(high))
                } else {
                    "Runs, reading from your disk as it goes. Speed not measured yet.".into()
                }
            }
        },
        fit::FitClass::Cluster => "Runs across your computers, slowly.".into(),
        fit::FitClass::TooBig => "Too big for this machine. Pick a smaller one.".into(),
        fit::FitClass::Tight => "Tight fit. It may be slow.".into(),
        fit::FitClass::Unknown => "Fit unknown".into(),
    }
}

#[tauri::command]
pub fn desktop_run_plan(path: String, file_size_bytes: u64, sha256: Option<String>) -> Result<RunPlanUi, String> {
    build_run_plan_ui(Path::new(&path), file_size_bytes, sha256.as_deref())
}

#[tauri::command]
pub fn desktop_run_plan_apply(model_id: String, path: String, file_size_bytes: u64, sha256: Option<String>) -> Result<RunPlanUi, String> {
    // Preview only: engine_load plans from the Library row's file itself.
    let _ = model_id;
    build_run_plan_ui(Path::new(&path), file_size_bytes, sha256.as_deref())
}

#[tauri::command]
pub fn speed_receipt(sha256: String, plan_hash: String) -> Option<crate::engine::backend_choice::SpeedReceipt> {
    let dir = crate::engine::backend_choice::cache_dir()?;
    let key = crate::engine::backend_choice::speed_receipt_key(&sha256, &plan_hash);
    crate::engine::backend_choice::read_speed_receipts(dir).get(&key).cloned()
}

// ---------------------------------------------------------- local OpenAI API

#[tauri::command]
pub fn local_api_status(state: State<AppState>) -> crate::local_api::LocalApiStatus {
    state.local_api.status()
}

#[tauri::command]
pub fn local_api_set_enabled(state: State<AppState>, enabled: bool) -> Result<crate::local_api::LocalApiStatus, String> {
    state.local_api.set_enabled(enabled)
}

#[cfg(test)]
mod tasks_flows_update_tests {
    use super::*;
    #[test]
    fn tasks_flows_native_install_reservation_and_process_receipt() {
        let first = UpdateInstallGuard::acquire().unwrap();
        assert!(UpdateInstallGuard::acquire().is_err(), "a second install must not enter native staging");
        drop(first);
        let retry = UpdateInstallGuard::acquire().unwrap();
        *INSTALLED_UPDATE.lock().unwrap() = Some("synthetic-installed-version".into());
        assert_eq!(update_install_status().unwrap().as_deref(), Some("synthetic-installed-version"));
        assert_eq!(update_install_status().unwrap().as_deref(), Some("synthetic-installed-version"), "navigation/retry reads must retain the process receipt");
        *INSTALLED_UPDATE.lock().unwrap() = None;
        drop(retry);
    }
}

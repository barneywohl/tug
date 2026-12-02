//! macOS document delivery, local checking, and by-reference Library imports.
use crate::{catalog::{self, Program, ServeCheck}, commands::AppState, fit, store::{self, ModelRow, Store}};
use serde::Serialize;
use std::{collections::{BTreeMap, VecDeque}, future::Future, io::Read, path::{Path, PathBuf}, sync::{atomic::{AtomicBool, Ordering}, Arc, Mutex}, time::SystemTime};
use tauri::{AppHandle, Emitter, Manager, State, Url};

pub const EVENT: &str = "open-file://gguf";
pub const PROGRESS: &str = "open-file://progress";

#[derive(Default)]
pub struct OpenedFiles {
    queue: Mutex<VecDeque<String>>,
    checked: Mutex<BTreeMap<String, CheckedFile>>,
    cancel: Mutex<BTreeMap<String, Arc<AtomicBool>>>,
}
impl OpenedFiles {
    pub fn push(&self, path: &Path) -> bool {
        let Some(path) = accepted_path(path) else { return false };
        let path = path.to_string_lossy().into_owned();
        let mut queue = self.queue.lock().unwrap();
        if !queue.contains(&path) { queue.push_back(path); }
        true
    }
    pub fn drain(&self) -> Vec<String> { self.queue.lock().unwrap().drain(..).collect() }
}

pub fn accepted_path(path: &Path) -> Option<PathBuf> {
    if !path.is_absolute() || !path.extension()?.to_str()?.eq_ignore_ascii_case("gguf") { return None; }
    let open = crate::win_paths::extended_path(path);
    if !open.is_file() {
        return None;
    }
    crate::win_paths::canonical_user_path(&open).ok()
}
pub fn path_from_url(url: &Url) -> Option<PathBuf> {
    if url.scheme() != "file" || url.query().is_some() || url.fragment().is_some() { return None; }
    accepted_path(&url.to_file_path().ok()?)
}
pub fn receive_urls(app: &AppHandle, urls: &[Url]) {
    let files = app.state::<OpenedFiles>();
    let mut received = false;
    for url in urls {
        if let Some(path) = path_from_url(url) { received |= files.push(&path); }
    }
    // The event is a wake-up. Paths stay queued until the renderer drains them.
    if received { let _ = app.emit(EVENT, ()); crate::work_guard::show_main(app); }
}
pub fn gguf_magic(path: &Path) -> bool {
    let mut bytes = [0; 4];
    std::fs::File::open(path).and_then(|mut f| f.read_exact(&mut bytes)).is_ok() && &bytes == b"GGUF"
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FileInfo {
    pub path: String,
    pub name: String,
    pub folder: String,
    pub size_bytes: u64,
    pub fit: fit::Fit,
    pub valid: bool,
    pub library_model_id: Option<String>,
}
pub fn inspect(path: &Path, machine: u64) -> Result<FileInfo, String> {
    let path = accepted_path(path).ok_or("This file can’t be opened.")?;
    let size = std::fs::metadata(&path).map_err(|_| "This file can’t be read.")?.len();
    Ok(FileInfo {
        name: path.file_name().unwrap().to_string_lossy().into_owned(),
        folder: path.parent().unwrap().to_string_lossy().into_owned(),
        size_bytes: size, fit: fit::fit_for(Some(size), machine), valid: gguf_magic(&path),
        path: path.to_string_lossy().into_owned(), library_model_id: None,
    })
}
fn existing_model(store: &Store, path: &str) -> Result<Option<String>, String> {
    Ok(store.load_library().map_err(|e| e.to_string())?.models.iter().find(|m| {
        m.path == path || Path::new(&m.path).canonicalize().ok().as_deref() == Some(Path::new(path))
    }).map(|m| m.id.clone()))
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub enum NoMatchReason { Unknown, Unreachable, NoFingerprint, OtherCopies, LocalOnly }
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum CatalogMatch {
    Matched { program: Program, #[serde(rename = "licenseLabel")] license_label: String },
    Mismatched { program: Program },
    None { reason: NoMatchReason },
}
fn basename(path: &str) -> &str { path.rsplit('/').next().unwrap_or(path) }
fn has_file(p: &Program, name: &str) -> bool {
    p.file_name.as_deref().map(|f| basename(f).eq_ignore_ascii_case(name)).unwrap_or(false)
        || p.sample_files.iter().any(|f| basename(&f.path).eq_ignore_ascii_case(name))
}
pub(crate) fn identity(p: &Program) -> String {
    if p.repo.contains('/') && !p.repo.contains("://") { p.repo.clone() }
    else { format!("{}/{}", p.owner, p.name) }
}
fn has_sha(files: &[catalog::ProgramFile], sha: &str) -> bool {
    files.iter().any(|f| f.sha256.as_deref().map(|s| s.eq_ignore_ascii_case(sha)).unwrap_or(false))
}
fn matched(program: Program, license: Option<String>) -> CatalogMatch {
    let label = license.filter(|s| !s.is_empty()).unwrap_or_else(|| program.license_label.clone());
    CatalogMatch::Matched { program, license_label: if label.is_empty() || label == "No license listed" { "License: unknown".into() } else { label } }
}
fn none(reason: NoMatchReason) -> CatalogMatch { CatalogMatch::None { reason } }
#[derive(Debug)]
pub struct LookupError;
impl From<crate::net::NetError> for LookupError {
    fn from(_: crate::net::NetError) -> Self { Self }
}

/// Automatic matching never sends the hash, and never attributes a mismatch by name.
pub async fn match_catalog<S, SF, P, PF>(name: &str, sha: &str, cached: &[Program], search: S, mut plan: P) -> CatalogMatch
where S: FnOnce(String) -> SF, SF: Future<Output = Result<Vec<Program>, LookupError>>,
      P: FnMut(String) -> PF, PF: Future<Output = Result<ServeCheck, LookupError>> {
    // Cached sample_files are replaced by plan files after a detail check.
    // Match the fingerprint across ALL cached files, even if the file was renamed.
    if let Some(p) = cached.iter().find(|p| has_sha(&p.sample_files, sha)) {
        return matched(p.clone(), None);
    }
    let mut candidates: Vec<_> = cached.iter().filter(|p| has_file(p, name)).cloned().take(3).collect();
    if candidates.is_empty() {
        let stem = Path::new(name).file_stem().unwrap_or_default().to_string_lossy().into_owned();
        match search(stem).await {
            Ok(rows) => candidates = rows.into_iter().filter(|p| has_file(p, name)).take(3).collect(),
            Err(_) => return none(NoMatchReason::Unreachable),
        }
    }
    if candidates.is_empty() { return none(NoMatchReason::Unknown); }
    let mut failed = false;
    let mut missing = false;
    for program in candidates {
        match plan(program.id.clone()).await {
            Ok(check) => {
                if has_sha(&check.files, sha) { return matched(program, check.license_label); }
                if !check.files.iter().any(|f| basename(&f.path).eq_ignore_ascii_case(name) && f.sha256.is_some()) { missing = true; }
            }
            Err(_) => failed = true,
        }
    }
    none(if failed { NoMatchReason::Unreachable } else if missing { NoMatchReason::NoFingerprint } else { NoMatchReason::OtherCopies })
}

/// Only an explicitly chosen model may produce a mismatch.
pub fn match_specific(program: Program, name: &str, sha: &str, check: ServeCheck) -> CatalogMatch {
    let expected = check.files.iter().find(|f| basename(&f.path).eq_ignore_ascii_case(name)).and_then(|f| f.sha256.as_deref());
    match expected {
        Some(hash) if hash.eq_ignore_ascii_case(sha) => matched(program, check.license_label),
        Some(_) => CatalogMatch::Mismatched { program },
        None => none(NoMatchReason::NoFingerprint),
    }
}

pub fn fingerprint_url(sha: &str) -> Result<String, LookupError> {
    if sha.len() != 64 || !sha.bytes().all(|c| c.is_ascii_hexdigit()) { return Err(LookupError); }
    Ok(format!("{}/api/safety?sha256={}", catalog::base_url(), sha.to_lowercase()))
}
/// Consume ONLY artifactId. Server explanations and internal vocabulary never leave Rust.
fn fingerprint_id(json: &str) -> Result<Option<String>, LookupError> {
    let v: serde_json::Value = serde_json::from_str(json).map_err(|_| LookupError)?;
    if v.get("reason").and_then(|s| s.as_str()) == Some("hash_not_in_catalog")
        || v.get("reasonCodes").and_then(|a| a.as_array()).map(|a| a.iter().any(|s| s.as_str() == Some("hash_not_in_catalog"))).unwrap_or(false) { return Ok(None); }
    Ok(v.get("artifactId").and_then(|s| s.as_str()).filter(|s| !s.is_empty()).map(str::to_string))
}
pub async fn lookup_fingerprint<L, LF, P, PF>(sha: &str, cached: &[Program], lookup: L, plan: P) -> CatalogMatch
where L: FnOnce(String) -> LF, LF: Future<Output = Result<Option<String>, LookupError>>,
      P: FnOnce(String) -> PF, PF: Future<Output = Result<ServeCheck, LookupError>> {
    let id = match lookup(sha.to_string()).await {
        Ok(Some(id)) => id,
        Ok(None) => return none(NoMatchReason::Unknown),
        Err(_) => return none(NoMatchReason::Unreachable),
    };
    let check = match plan(id.clone()).await { Ok(c) => c, Err(_) => return none(NoMatchReason::Unreachable) };
    if !has_sha(&check.files, sha) { return none(NoMatchReason::OtherCopies); }
    let program = cached.iter().find(|p| p.id == id).cloned().or(check.program.filter(|p| p.id == id));
    match program { Some(p) => matched(p, check.license_label), None => none(NoMatchReason::Unreachable) }
}

#[derive(Debug, Clone, PartialEq)]
struct Stamp { size: u64, modified: SystemTime }
fn stamp(path: &str) -> Result<Stamp, String> {
    let m = std::fs::metadata(path).map_err(|_| "This file can’t be read.")?;
    Ok(Stamp { size: m.len(), modified: m.modified().map_err(|_| "This file can’t be read.")? })
}
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CheckedFile {
    pub file: FileInfo,
    pub sha256: String,
    pub catalog_match: CatalogMatch,
    #[serde(skip)]
    stamp: Stamp,
}
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct CheckProgress { path: String, percent: u8 }

#[tauri::command]
pub fn opened_files_drain(files: State<'_, OpenedFiles>) -> Vec<String> { files.drain() }

fn queue_picked_file(files: &OpenedFiles, path: Option<PathBuf>) -> Result<bool, String> {
    let Some(path) = path else { return Ok(false); };
    if !files.push(&path) { return Err("Choose a local .gguf model file that can be read.".into()); }
    Ok(true)
}

/// The chooser uses the same queue and checked-file review as an OS file-open.
/// Selecting a file never imports it or starts the engine.
#[tauri::command]
pub async fn opened_file_pick(app: AppHandle) -> Result<bool, String> {
    use tauri_plugin_dialog::DialogExt;
    tauri::async_runtime::spawn_blocking(move || {
        let path = app.dialog().file().set_title("Choose a GGUF model")
            .add_filter("GGUF model", &["gguf"]).blocking_pick_file()
            .map(|file| file.into_path().map_err(|_| "Choose a local .gguf model file.".to_string())).transpose()?;
        let selected = queue_picked_file(&app.state::<OpenedFiles>(), path)?;
        if selected { let _ = app.emit(EVENT, ()); }
        Ok(selected)
    }).await.map_err(|_| "The model file chooser could not open. Try again.".to_string())?
}

#[tauri::command]
pub fn opened_file_info(state: State<'_, AppState>, path: String) -> Result<FileInfo, String> {
    let mut info = inspect(Path::new(&path), fit::machine_memory_bytes())?;
    info.library_model_id = existing_model(&state.store, &info.path)?;
    Ok(info)
}
async fn check_local_file(app: &AppHandle, files: &OpenedFiles, file: FileInfo) -> Result<CheckedFile, String> {
    if !file.valid { return Err("This file isn’t a GGUF model.".into()); }
    let before = stamp(&file.path)?;
    let cancel = Arc::new(AtomicBool::new(false));
    {
        let mut checks = files.cancel.lock().unwrap();
        if checks.contains_key(&file.path) { return Err("This file is already being checked.".into()); }
        checks.insert(file.path.clone(), cancel.clone());
    }
    let hash_path = file.path.clone();
    let emitter_path = hash_path.clone();
    let app = app.clone();
    let mut last_percent = None;
    let hash = tokio::task::spawn_blocking(move || crate::verify::sha256_file_cancellable(Path::new(&hash_path), |done, total| {
        let percent = if total > 0 { (done as u128 * 100 / total as u128).min(100) as u8 } else { 0 };
        if last_percent != Some(percent) {
            last_percent = Some(percent);
            let _ = app.emit(PROGRESS, CheckProgress { path: emitter_path.clone(), percent });
        }
    }, || cancel.load(Ordering::Relaxed))).await;
    files.cancel.lock().unwrap().remove(&file.path);
    let (sha256, _) = hash.map_err(|e| e.to_string())?.map_err(|e| if e.kind() == std::io::ErrorKind::Interrupted { "cancelled".into() } else { "This file can’t be read.".to_string() })?;
    if stamp(&file.path)? != before { return Err("The file changed. Check it again.".into()); }
    Ok(CheckedFile { file, sha256, catalog_match: none(NoMatchReason::LocalOnly), stamp: before })
}

fn remember_checked_file(files: &OpenedFiles, checked: CheckedFile) -> Result<CheckedFile, String> {
    if stamp(&checked.file.path)? != checked.stamp { return Err("The file changed. Check it again.".into()); }
    files.checked.lock().unwrap().insert(checked.file.path.clone(), checked.clone());
    Ok(checked)
}

#[tauri::command]
pub async fn opened_file_check_local(app: AppHandle, state: State<'_, AppState>, files: State<'_, OpenedFiles>, path: String) -> Result<CheckedFile, String> {
    let file = opened_file_info(state, path)?;
    let checked = check_local_file(&app, &files, file).await?;
    remember_checked_file(&files, checked)
}

#[tauri::command]
pub async fn opened_file_check(app: AppHandle, state: State<'_, AppState>, files: State<'_, OpenedFiles>, path: String) -> Result<CheckedFile, String> {
    let file = opened_file_info(state.clone(), path)?;
    let mut checked = check_local_file(&app, &files, file).await?;
    let now = SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let cached = std::fs::read_to_string(state.dirs.catalog_file()).ok()
        .and_then(|s| catalog::parse_cached_catalog(&s, now).ok()).map(|c| c.programs).unwrap_or_default();
    let search_net = state.net.clone();
    let plan_net = state.net.clone();
    checked.catalog_match = match_catalog(&checked.file.name, &checked.sha256, &cached,
        |stem| async move { catalog::fetch_catalog(&search_net, Some(&stem)).await.map(|c| c.programs).map_err(LookupError::from) },
        |id| { let net = plan_net.clone(); async move { catalog::serve_check(&net, &id, |_| {}).await.map_err(LookupError::from) } }).await;
    remember_checked_file(&files, checked)
}
/// This command is called only by the fingerprint button, never by the automatic check.
#[tauri::command]
pub async fn opened_file_lookup(state: State<'_, AppState>, files: State<'_, OpenedFiles>, path: String) -> Result<CheckedFile, String> {
    let mut checked = files.checked.lock().unwrap().get(&path).cloned().ok_or("Check this file first.")?;
    if stamp(&path)? != checked.stamp { return Err("The file changed. Check it again.".into()); }
    let cached = std::fs::read_to_string(state.dirs.catalog_file()).ok()
        .and_then(|s| catalog::parse_cached_catalog(&s, 0).ok()).map(|c| c.programs).unwrap_or_default();
    let net = state.net.clone();
    let plan_net = state.net.clone();
    checked.catalog_match = lookup_fingerprint(&checked.sha256, &cached,
        |sha| async move {
            let url = fingerprint_url(&sha)?;
            let json = net.get_json_text(&url, crate::egress::EgressKind::FingerprintLookup, "", std::time::Duration::from_secs(20)).await.map_err(LookupError::from)?;
            fingerprint_id(&json)
        },
        |id| async move { catalog::serve_check(&plan_net, &id, |_| {}).await.map_err(LookupError::from) }).await;
    if stamp(&path)? != checked.stamp { return Err("The file changed. Check it again.".into()); }
    files.checked.lock().unwrap().insert(path, checked.clone());
    Ok(checked)
}
#[tauri::command]
pub fn opened_file_cancel(files: State<'_, OpenedFiles>, path: String) {
    if let Some(cancel) = files.cancel.lock().unwrap().get(&path) { cancel.store(true, Ordering::Relaxed); }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportResult { pub model_id: String, pub already_present: bool }
pub fn import_checked(store: &Store, checked: &CheckedFile) -> Result<ImportResult, String> {
    if let Some(id) = existing_model(store, &checked.file.path)? { return Ok(ImportResult { model_id: id, already_present: true }); }
    let (program, matched, license) = match &checked.catalog_match {
        CatalogMatch::Matched { program, license_label } => (Some(program), Some(true), Some(license_label.clone())),
        CatalogMatch::Mismatched { program } => (Some(program), Some(false), None),
        CatalogMatch::None { .. } => (None, None, None),
    };
    let id = store::new_id();
    store.add_model(ModelRow {
        id: id.clone(), name: program.map(identity).unwrap_or_else(|| checked.file.name.trim_end_matches(".gguf").to_string()),
        path: checked.file.path.clone(), added_at: store::now_iso(), checked: false, app_managed: false,
        purpose: program.map(|p| p.purpose.clone()).unwrap_or_default(), license_label: license, scan_flagged: false,
        sha256: Some(checked.sha256.clone()), expected_sha256: Some(checked.sha256.clone()), import_check: None,
    }).map_err(|e| e.to_string())?;
    if let Some(matched) = matched { store.set_import_check(&id, matched, Some(checked.sha256.clone())).map_err(|e| e.to_string())?; }
    Ok(ImportResult { model_id: id, already_present: false })
}
fn checked_for_import(files: &OpenedFiles, path: &Path, machine: u64, run: bool) -> Result<CheckedFile, String> {
    // Checks are keyed by inspect's canonical path. On Windows that includes
    // the verbatim drive prefix even when the caller supplied a normal path.
    let info = inspect(path, machine)?;
    let checked = files.checked.lock().unwrap().get(&info.path).cloned().ok_or("Check this file first.")?;
    if !info.valid || stamp(&info.path)? != checked.stamp { return Err("The file changed. Check it again.".into()); }
    if run && info.fit.class != fit::FitClass::Fits {
        return Err(crate::win_paths::fit_refusal_message(crate::probe::detect_os_family()));
    }
    Ok(checked)
}
#[tauri::command]
pub fn opened_file_import(state: State<'_, AppState>, files: State<'_, OpenedFiles>, path: String, run: bool) -> Result<ImportResult, String> {
    let checked = checked_for_import(&files, Path::new(&path), fit::machine_memory_bytes(), run)?;
    let result = import_checked(&state.store, &checked)?;
    if !result.already_present {
        state.downloads.add_unwatched(&checked.file.name, Path::new(&checked.file.path), Some(result.model_id.clone()));
    }
    Ok(result)
}



#[cfg(test)]
mod tests {
    use super::*;
    const HASH: &str = "f940ecb90d7c4b426b73f83aad3eb8d8603a8b4ea7c4f326b63a17f941fb1adc";
    fn candidate() -> Program {
        catalog::parse_catalog(r#"{"rows":[{"id":"a","owner":"owner","name":"model","repo":"owner/model","sampleFiles":[{"path":"default-Q4_K_M.gguf","format":"gguf","sizeBytes":4},{"path":"nested/model.gguf","format":"gguf","sizeBytes":4}]}]}"#).unwrap().1.remove(0)
    }
    fn plan(sha: &str) -> ServeCheck {
        catalog::parse_download_plan(&serde_json::json!({"serve":{"downloadReady":true},"files":[{"path":"nested/model.gguf","format":"gguf","sizeBytes":4,"sha256":sha}]}).to_string()).unwrap()
    }
    #[test]
    fn file_url_decode_filter_and_magic() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("a space ü.GGUF");
        std::fs::write(&p, b"GGUFpayload").unwrap();
        let url = Url::from_file_path(&p).unwrap();
        assert!(url.as_str().contains("%20"));
        assert_eq!(path_from_url(&url), Some(p.canonicalize().unwrap()));
        assert!(gguf_magic(&p));
        let info = inspect(&p, 1000).unwrap();
        assert!(info.valid);
        assert_eq!(info.fit.class, fit::FitClass::Fits);
        std::fs::write(&p, b"not GGUF").unwrap();
        assert!(!gguf_magic(&p));
        assert!(!inspect(&p, 1000).unwrap().valid);
        assert!(path_from_url(&Url::parse("https://example.com/model.gguf").unwrap()).is_none());
        assert!(path_from_url(&Url::parse("file://example.com/model.gguf").unwrap()).is_none());
        let txt = dir.path().join("model.txt");
        std::fs::write(&txt, b"GGUF").unwrap();
        assert!(accepted_path(&txt).is_none());
        assert!(accepted_path(dir.path()).is_none());
        assert!(accepted_path(Path::new("relative.gguf")).is_none());
        assert!(accepted_path(&dir.path().join("missing.gguf")).is_none());
        std::fs::write(&p, b"GG").unwrap();
        assert!(!gguf_magic(&p));
    }
    #[test]
    fn queue_keeps_cold_launch_files_and_drains_once_in_order() {
        let dir = tempfile::tempdir().unwrap();
        let files = OpenedFiles::default();
        let a = dir.path().join("a.gguf");
        let b = dir.path().join("b.GGUF");
        for p in [&a, &b] { std::fs::write(p, b"GGUF").unwrap(); }
        assert!(files.push(&a));
        assert!(files.push(&b));
        assert!(files.push(&a));
        assert_eq!(files.drain(), vec![a.canonicalize().unwrap().to_string_lossy().to_string(), b.canonicalize().unwrap().to_string_lossy().to_string()]);
        assert!(files.drain().is_empty());
        assert!(files.push(&b));
        assert_eq!(files.drain().len(), 1);
    }
    #[test]
    fn picker_cancel_preserves_queue_and_selection_requires_existing_local_gguf() {
        let dir = tempfile::tempdir().unwrap();
        let files = OpenedFiles::default();
        let path = dir.path().join("selected model.GGUF");
        std::fs::write(&path, b"GGUFpayload").unwrap();
        assert!(queue_picked_file(&files, Some(path.clone())).unwrap());
        assert!(!queue_picked_file(&files, None).unwrap());
        assert!(queue_picked_file(&files, Some(dir.path().join("missing.gguf"))).is_err());
        let other = dir.path().join("model.txt");
        std::fs::write(&other, b"GGUFpayload").unwrap();
        assert!(queue_picked_file(&files, Some(other)).is_err());
        assert_eq!(files.drain(), vec![path.canonicalize().unwrap().to_string_lossy().to_string()]);
        // A renamed invalid file can be reviewed, but the unchanged magic check
        // must still refuse it before import or Run.
        std::fs::write(&path, b"not a model").unwrap();
        assert!(queue_picked_file(&files, Some(path.clone())).unwrap());
        assert!(!inspect(&path, 1000).unwrap().valid);
        assert!(files.checked.lock().unwrap().is_empty());
    }
    #[tokio::test]
    async fn cached_fingerprint_matches_renamed_files_without_network() {
        let mut p = candidate(); p.sample_files = plan(HASH).files;
        assert!(matches!(match_catalog("renamed.gguf", HASH, &[p], |_| async { panic!("no search") }, |_| async { panic!("no plan") }).await, CatalogMatch::Matched { .. }));
    }
    #[tokio::test]
    async fn duplicate_basename_checks_later_candidate_and_limits_to_three() {
        let rows: Vec<_> = (0..5).map(|i| { let mut p = candidate(); p.id = i.to_string(); p }).collect();
        let calls = Mutex::new(Vec::new());
        let result = match_catalog("model.gguf", HASH, &rows, |_| async { panic!() }, |id| {
            calls.lock().unwrap().push(id.clone());
            async move { let sha = if id == "2" { HASH.to_string() } else { "a".repeat(64) }; Ok(plan(&sha)) }
        }).await;
        assert!(matches!(result, CatalogMatch::Matched { program, .. } if program.id == "2"));
        assert_eq!(*calls.lock().unwrap(), vec!["0", "1", "2"]);
        let different = match_catalog("model.gguf", HASH, &rows, |_| async { panic!() }, |_| async { Ok(plan(&"a".repeat(64))) }).await;
        assert!(matches!(different, CatalogMatch::None { reason: NoMatchReason::OtherCopies }));
        let dir = tempfile::tempdir().unwrap(); let path = dir.path().join("model.gguf"); std::fs::write(&path, b"GGUF").unwrap();
        let checked = CheckedFile { file: inspect(&path, 100).unwrap(), sha256: HASH.into(), catalog_match: different, stamp: stamp(path.to_str().unwrap()).unwrap() };
        let store = Store::new(dir.path().to_path_buf());
        import_checked(&store, &checked).unwrap();
        let model = &store.load_library().unwrap().models[0];
        assert_eq!(model.import_check, None); assert_eq!(model.name, "model");
    }
    #[tokio::test]
    async fn search_failure_missing_fingerprint_and_specific_mismatch_are_distinct() {
        let none = match_catalog("model.gguf", HASH, &[], |_| async { Ok(vec![]) }, |_| async { panic!() }).await;
        assert!(matches!(none, CatalogMatch::None { reason: NoMatchReason::Unknown }));
        let offline = match_catalog("model.gguf", HASH, &[], |_| async { Err(LookupError) }, |_| async { panic!() }).await;
        assert!(matches!(offline, CatalogMatch::None { reason: NoMatchReason::Unreachable }));
        let no_sha = match_catalog("model.gguf", HASH, &[candidate()], |_| async { panic!() }, |_| async { Ok(plan("")) }).await;
        assert!(matches!(no_sha, CatalogMatch::None { reason: NoMatchReason::NoFingerprint }));
        assert!(matches!(match_specific(candidate(), "model.gguf", HASH, plan(&"a".repeat(64))), CatalogMatch::Mismatched { .. }));
    }
    #[tokio::test]
    async fn fingerprint_found_unknown_offline_and_unconfirmed() {
        assert_eq!(fingerprint_id(r#"{"artifactId":"a","reason":"internal words"}"#).unwrap(), Some("a".into()));
        assert_eq!(fingerprint_id(r#"{"reason":"hash_not_in_catalog"}"#).unwrap(), None);
        let found = lookup_fingerprint(HASH, &[candidate()], |sha| async move { assert_eq!(sha, HASH); Ok(Some("a".into())) }, |id| async move { assert_eq!(id, "a"); Ok(plan(HASH)) }).await;
        assert!(matches!(found, CatalogMatch::Matched { .. }));
        let live_plan = catalog::parse_download_plan(&serde_json::json!({"artifactId":"a","artifact":{"id":"a","repo":"enacimie/Qwen3-0.6B-Q4_K_M-GGUF","license":"apache-2.0"},"serve":{},"files":[{"path":"model.gguf","sha256":HASH}]}).to_string()).unwrap();
        let without_cache = lookup_fingerprint(HASH, &[], |_| async { Ok(Some("a".into())) }, |_| async { Ok(live_plan) }).await;
        assert!(matches!(without_cache, CatalogMatch::Matched { program, .. } if identity(&program) == "enacimie/Qwen3-0.6B-Q4_K_M-GGUF"));
        let unknown = lookup_fingerprint(HASH, &[], |_| async { Ok(None) }, |_| async { panic!("no plan for unknown hash") }).await;
        assert!(matches!(unknown, CatalogMatch::None { reason: NoMatchReason::Unknown }));
        let offline = lookup_fingerprint(HASH, &[], |_| async { Err(LookupError) }, |_| async { panic!() }).await;
        assert!(matches!(offline, CatalogMatch::None { reason: NoMatchReason::Unreachable }));
        let wrong = lookup_fingerprint(HASH, &[candidate()], |_| async { Ok(Some("a".into())) }, |_| async { Ok(plan(&"a".repeat(64))) }).await;
        assert!(matches!(wrong, CatalogMatch::None { reason: NoMatchReason::OtherCopies }));
        let url = fingerprint_url(HASH).unwrap();
        assert!(url.ends_with(&format!("/api/safety?sha256={HASH}")));
        assert!(!url.contains("name=")); assert!(!url.contains("path="));
        assert!(fingerprint_url("../secret").is_err());
    }
    #[tokio::test]
    async fn matching_requests_send_only_the_filename_stem_and_catalog_id() {
        let dir = "/Users/person/private/folder";
        let urls = Mutex::new(Vec::new());
        let result = match_catalog("model.gguf", HASH, &[], |stem| {
            assert_eq!(stem, "model");
            urls.lock().unwrap().push(catalog::catalog_url(Some(&stem)));
            async { Ok(vec![candidate()]) }
        }, |id| {
            assert_eq!(id, "a");
            urls.lock().unwrap().push(catalog::plan_url(&id));
            async { Ok(plan(HASH)) }
        }).await;
        assert!(matches!(result, CatalogMatch::Matched { .. }));
        let urls = urls.lock().unwrap();
        assert_eq!(urls.len(), 2);
        for url in urls.iter() {
            assert!(!url.contains(HASH));
            assert!(!url.contains(dir));
            assert!(!url.contains(&catalog::urlencode(dir)));
        }
    }
    #[test]
    fn imports_record_local_hash_and_shared_verdict_without_copying_or_duplicates() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("model.gguf");
        std::fs::write(&path, b"GGUF").unwrap();
        for outcome in [CatalogMatch::Matched { program: candidate(), license_label: "License: MIT".into() }, CatalogMatch::Mismatched { program: candidate() }, CatalogMatch::None { reason: NoMatchReason::Unreachable }] {
            let data = tempfile::tempdir().unwrap();
            let store = Store::new(data.path().to_path_buf());
            let checked = CheckedFile { file: inspect(&path, 1000).unwrap(), sha256: HASH.into(), catalog_match: outcome.clone(), stamp: stamp(path.to_str().unwrap()).unwrap() };
            let first = import_checked(&store, &checked).unwrap();
            let second = import_checked(&store, &checked).unwrap();
            assert!(!first.already_present);
            assert!(second.already_present);
            assert_eq!(first.model_id, second.model_id);
            let lib = store.load_library().unwrap();
            assert_eq!(lib.models.len(), 1);
            assert_eq!(lib.models[0].path, path.canonicalize().unwrap().to_str().unwrap());
            assert!(!lib.models[0].app_managed);
            assert_eq!(lib.models[0].sha256.as_deref(), Some(HASH));
            assert_eq!(lib.models[0].import_check.as_deref(), match outcome { CatalogMatch::Matched { .. } => Some("matched"), CatalogMatch::Mismatched { .. } => Some("mismatched"), _ => None });
            assert_eq!(std::fs::read(&path).unwrap(), b"GGUF");
        }
    }
    fn remember_check(files: &OpenedFiles, path: &Path) -> CheckedFile {
        let file = inspect(path, 1000).unwrap();
        let checked = CheckedFile { stamp: stamp(&file.path).unwrap(), file, sha256: HASH.into(),
            catalog_match: CatalogMatch::Matched { program: candidate(), license_label: "License: MIT".into() } };
        files.checked.lock().unwrap().insert(checked.file.path.clone(), checked.clone());
        checked
    }
    #[test]
    fn import_looks_up_the_same_canonical_path_as_the_check() {
        let dir = tempfile::tempdir().unwrap();
        let files = OpenedFiles::default();
        let path = dir.path().join("model.gguf");
        std::fs::write(&path, b"GGUF").unwrap();
        let checked = remember_check(&files, &path);
        // A normal Windows path lacks the canonical \\?\ prefix; the parent
        // traversal is a distinct spelling on Unix too. Both use one check.
        std::fs::create_dir(dir.path().join("subdir")).unwrap();
        let alias = dir.path().join("subdir").join("..").join("model.gguf");
        for input in [path.as_path(), alias.as_path(), Path::new(&checked.file.path)] {
            let imported = checked_for_import(&files, input, 1000, false).unwrap();
            assert_eq!(imported.file.path, checked.file.path);
            assert_eq!(imported.stamp, checked.stamp);
        }
    }
    #[test]
    fn import_rejects_an_unchecked_path_and_a_file_changed_after_check() {
        let dir = tempfile::tempdir().unwrap();
        let files = OpenedFiles::default();
        let path = dir.path().join("model.gguf");
        let other = dir.path().join("other.gguf");
        for p in [&path, &other] { std::fs::write(p, b"GGUF").unwrap(); }
        remember_check(&files, &path);
        assert_eq!(checked_for_import(&files, &other, 1000, false).unwrap_err(), "Check this file first.");
        std::fs::write(&path, b"GGUFchanged").unwrap();
        assert_eq!(checked_for_import(&files, &path, 1000, false).unwrap_err(), "The file changed. Check it again.");
    }
    #[test]
    fn canonical_import_keeps_the_run_fit_guard() {
        let dir = tempfile::tempdir().unwrap();
        let files = OpenedFiles::default();
        let path = dir.path().join("model.gguf");
        std::fs::write(&path, b"GGUF").unwrap();
        remember_check(&files, &path);
        assert!(checked_for_import(&files, &path, 1, false).is_ok());
        assert_eq!(
            checked_for_import(&files, &path, 1, true).unwrap_err(),
            crate::win_paths::fit_refusal_message(crate::probe::detect_os_family())
        );
    }
    #[cfg(unix)]
    #[test]
    fn import_does_not_reuse_a_check_after_a_symlink_is_retargeted() {
        let dir = tempfile::tempdir().unwrap();
        let files = OpenedFiles::default();
        let path = dir.path().join("model.gguf");
        let other = dir.path().join("other.gguf");
        let alias = dir.path().join("alias.gguf");
        for p in [&path, &other] { std::fs::write(p, b"GGUF").unwrap(); }
        std::os::unix::fs::symlink(&path, &alias).unwrap();
        remember_check(&files, &alias);
        assert!(checked_for_import(&files, &alias, 1000, false).is_ok());
        std::fs::remove_file(&alias).unwrap();
        std::os::unix::fs::symlink(&other, &alias).unwrap();
        assert_eq!(checked_for_import(&files, &alias, 1000, false).unwrap_err(), "Check this file first.");
    }
    #[test]
    fn local_hash_has_real_progress_and_can_be_cancelled() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("model.gguf");
        std::fs::write(&p, [b"GGUF".as_slice(), &vec![0; 2_000_000]].concat()).unwrap();
        let mut ticks = Vec::new();
        let (_, bytes) = crate::verify::sha256_file(&p, |done, total| ticks.push((done, total))).unwrap();
        assert!(ticks.len() > 1);
        assert_eq!(ticks.last(), Some(&(bytes, bytes)));
        assert_eq!(crate::verify::sha256_file_cancellable(&p, |_, _| {}, || true).unwrap_err().kind(), std::io::ErrorKind::Interrupted);
    }
}

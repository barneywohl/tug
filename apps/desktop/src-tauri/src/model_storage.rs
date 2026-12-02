//! Opt-in “My models” storage: measured sizes, delete, re-verify SHA-256, and
//! discovering GGUF files in other apps’ folders (LM Studio, Ollama).

use crate::commands::AppState;
use crate::prefs::Prefs;
use crate::store::{DeletedItem, ModelRow, Store};
use crate::verify::{check_file, CheckResult, Verdict};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tauri::State;

const MAX_SCAN_FILES: usize = 64;
const MAX_SCAN_DEPTH: u32 = 4;

pub fn feature_enabled(prefs: &Prefs) -> bool {
    prefs.desktop_my_models_storage
}

fn require(prefs: &Prefs) -> Result<(), String> {
    if feature_enabled(prefs) {
        Ok(())
    } else {
        Err("Turn on My models storage under Settings → Advanced → More.".into())
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StoredModelRow {
    pub id: String,
    pub name: String,
    pub bytes: Option<u64>,
    pub checked: bool,
    pub app_managed: bool,
    pub can_delete: bool,
    pub sha256: Option<String>,
    pub expected_sha256: Option<String>,
    pub path: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExternalRoot {
    pub label: String,
    pub path: String,
    pub exists: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExternalCandidate {
    pub path: String,
    pub label: String,
    pub size_bytes: u64,
    /// Known without hashing when the filename carries it (Ollama blobs).
    pub sha256: Option<String>,
    pub matches_model_id: Option<String>,
    pub matches_name: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MyModelsView {
    pub models_dir: String,
    pub used_bytes: u64,
    pub free_bytes: u64,
    pub total_bytes: u64,
    pub models: Vec<StoredModelRow>,
    pub busy: bool,
    pub external_roots: Vec<ExternalRoot>,
    pub external_candidates: Vec<ExternalCandidate>,
}

/// Reject symlinks at every level under the managed models root.
pub fn managed_file(path: &Path, root: &Path) -> bool {
    let Ok(rel) = path.strip_prefix(root) else {
        return false;
    };
    if rel.as_os_str().is_empty() || rel.components().any(|c| !matches!(c, std::path::Component::Normal(_))) {
        return false;
    }
    let Ok(root_meta) = fs::symlink_metadata(root) else {
        return false;
    };
    if root_meta.file_type().is_symlink() || !root_meta.is_dir() {
        return false;
    }
    let mut cur = root.to_path_buf();
    for part in rel.components() {
        cur.push(part);
        if fs::symlink_metadata(&cur)
            .map(|m| m.file_type().is_symlink())
            .unwrap_or(true)
        {
            return false;
        }
    }
    fs::symlink_metadata(path).is_ok_and(|m| m.is_file())
}

pub fn folder_bytes(root: &Path) -> Result<u64, String> {
    if !root.exists() {
        return Ok(0);
    }
    let mut bytes = 0u64;
    for entry in fs::read_dir(root).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        let meta = fs::symlink_metadata(entry.path()).map_err(|e| e.to_string())?;
        if meta.file_type().is_symlink() {
            continue;
        }
        let size = if meta.is_dir() {
            folder_bytes(&entry.path())?
        } else if meta.is_file() {
            meta.len()
        } else {
            0
        };
        bytes = bytes.checked_add(size).ok_or("Folder size is too large.")?;
    }
    Ok(bytes)
}

fn measured_file_bytes(path: &Path) -> Option<u64> {
    fs::metadata(path).ok().filter(|m| m.is_file()).map(|m| m.len())
}

pub(crate) fn expected_for_model(state: &AppState, row: &ModelRow) -> Option<String> {
    if let Some(sha) = row.expected_sha256.clone() {
        return Some(sha);
    }
    let download_sha = state
        .downloads
        .list()
        .iter()
        .find(|j| j.library_model_id.as_deref() == Some(&row.id) || j.final_path == row.path)
        .and_then(|j| j.expected_sha256.clone());
    download_sha.or_else(|| {
        // Old imported rows saved their initial observed hash as the only
        // fingerprint. For legacy managed rows, use the observed hash only
        // when it came from a previously matched check.
        ((!row.app_managed && row.import_check.as_deref() != Some("mismatched")) || row.checked)
            .then(|| row.sha256.clone())
            .flatten()
    })
}

fn snapshot(state: &AppState) -> Result<MyModelsView, String> {
    let root = state.models_dir();
    let lib = state.store.load_library().map_err(|e| e.to_string())?;
    let busy = state.engine_loaded() || state.downloads.any_active() || state.models_gate.try_lock().is_err();
    let space = crate::disk::space_for(&root).map_err(|e| e.to_string())?;
    let used = folder_bytes(&root)?;

    let rows = lib
        .models
        .iter()
        .chain(lib.deleted.iter().filter_map(|d| match d {
            DeletedItem::Model { item, .. } => Some(item),
            _ => None,
        }));

    let models: Vec<StoredModelRow> = rows
        .map(|m| {
            let safe = m.app_managed && managed_file(Path::new(&m.path), &root);
            let bytes = measured_file_bytes(Path::new(&m.path));
            StoredModelRow {
                id: m.id.clone(),
                name: m.name.clone(),
                bytes,
                checked: m.checked,
                app_managed: m.app_managed,
                can_delete: safe && !busy,
                sha256: m.sha256.clone(),
                expected_sha256: expected_for_model(state, m),
                path: m.path.clone(),
            }
        })
        .collect();

    let external_roots = external_roots();
    let external_candidates = scan_external(&external_roots, &models);

    Ok(MyModelsView {
        models_dir: root.to_string_lossy().into(),
        used_bytes: used,
        free_bytes: space.free_bytes,
        total_bytes: space.total_bytes,
        models,
        busy,
        external_roots,
        external_candidates,
    })
}

fn home_dir() -> Option<PathBuf> {
    let variable = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    std::env::var_os(variable).map(PathBuf::from).filter(|p| p.is_dir())
}

pub fn external_roots() -> Vec<ExternalRoot> {
    external_roots_at(
        home_dir().as_deref(),
        std::env::var_os("OLLAMA_MODELS").as_deref(),
        std::env::var_os("LM_STUDIO_MODELS").as_deref(),
    )
}

fn external_roots_at(home: Option<&Path>, ollama_models: Option<&std::ffi::OsStr>, lm_studio_models: Option<&std::ffi::OsStr>) -> Vec<ExternalRoot> {
    let mut roots = Vec::new();
    let mut push = |label: &str, path: PathBuf| {
        roots.push(ExternalRoot {
            label: label.to_string(),
            path: path.to_string_lossy().into(),
            exists: path.is_dir(),
        });
    };
    if let Some(home) = home {
        push("Ollama", home.join(".ollama/models/blobs"));
        push("LM Studio (cache)", home.join(".cache/lm-studio/models"));
        push("LM Studio", home.join(".lmstudio/models"));
    }
    if let Some(ollama) = ollama_models.filter(|p| !p.is_empty()) {
        push("Ollama (OLLAMA_MODELS)", PathBuf::from(ollama));
    }
    if let Some(lm) = lm_studio_models.filter(|p| !p.is_empty()) {
        push("LM Studio (LM_STUDIO_MODELS)", PathBuf::from(lm));
    }
    roots
}

pub(crate) fn ollama_blob_hash(name: &str) -> Option<String> {
    let lower = name.to_ascii_lowercase();
    let hex = lower.strip_prefix("sha256-")?;
    if hex.len() == 64 && hex.chars().all(|c| c.is_ascii_hexdigit()) {
        Some(hex.to_string())
    } else {
        None
    }
}

fn scan_dir(
    dir: &Path,
    label: &str,
    depth: u32,
    out: &mut Vec<ExternalCandidate>,
    seen: &mut HashSet<PathBuf>,
    models: &[StoredModelRow],
) {
    if depth > MAX_SCAN_DEPTH || out.len() >= MAX_SCAN_FILES || !dir.is_dir() {
        return;
    }
    let entries = match fs::read_dir(dir) {
        Ok(e) => e,
        Err(_) => return,
    };
    for entry in entries.flatten() {
        if out.len() >= MAX_SCAN_FILES {
            break;
        }
        let path = entry.path();
        if seen.contains(&path) {
            continue;
        }
        let meta = match fs::symlink_metadata(&path) {
            Ok(m) => m,
            Err(_) => continue,
        };
        if meta.file_type().is_symlink() {
            continue;
        }
        seen.insert(path.clone());
        if meta.is_dir() {
            scan_dir(&path, label, depth + 1, out, seen, models);
            continue;
        }
        if !meta.is_file() {
            continue;
        }
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        let lower = name.to_ascii_lowercase();
        let is_gguf = lower.ends_with(".gguf");
        let blob_hash = ollama_blob_hash(name);
        if !is_gguf && blob_hash.is_none() {
            continue;
        }
        let size_bytes = meta.len();
        let sha256 = blob_hash;
        let (matches_model_id, matches_name) = match_models(models, sha256.as_deref(), &path);
        out.push(ExternalCandidate {
            path: path.to_string_lossy().into(),
            label: label.to_string(),
            size_bytes,
            sha256,
            matches_model_id,
            matches_name,
        });
    }
}

fn match_models(
    models: &[StoredModelRow],
    sha256: Option<&str>,
    path: &Path,
) -> (Option<String>, Option<String>) {
    if let Some(hex) = sha256 {
        for m in models {
            if m.expected_sha256.as_deref() == Some(hex) || m.sha256.as_deref() == Some(hex) {
                return (Some(m.id.clone()), Some(m.name.clone()));
            }
        }
    }
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("").to_ascii_lowercase();
    for m in models {
        let file = Path::new(&m.path).file_name().and_then(|s| s.to_str()).unwrap_or("").to_ascii_lowercase();
        if !stem.is_empty() && (stem == file.trim_end_matches(".gguf") || file.contains(&stem)) {
            return (Some(m.id.clone()), Some(m.name.clone()));
        }
    }
    (None, None)
}

pub fn scan_external(roots: &[ExternalRoot], models: &[StoredModelRow]) -> Vec<ExternalCandidate> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for root in roots {
        if !root.exists {
            continue;
        }
        scan_dir(Path::new(&root.path), &root.label, 0, &mut out, &mut seen, models);
    }
    out
}

pub fn delete_managed_file(store: &Store, root: &Path, id: &str) -> Result<(), String> {
    delete_managed_file_with(store, root, id, |target| target.remove())
}

fn delete_managed_file_with(
    store: &Store,
    root: &Path,
    id: &str,
    remove_file: impl FnOnce(crate::model_delete::Prepared) -> std::io::Result<()>,
) -> Result<(), String> {
    let before = store.load_library().map_err(|e| e.to_string())?;
    let row: &ModelRow = before
        .models
        .iter()
        .find(|m| m.id == id)
        .or_else(|| {
            before.deleted.iter().find_map(|d| match d {
                DeletedItem::Model { item, .. } if item.id == id => Some(item),
                _ => None,
            })
        })
        .ok_or("Model not found.")?;
    if !row.app_managed || !managed_file(Path::new(&row.path), &root) {
        return Err("Only model files in your Hugging Bay models folder can be deleted here.".into());
    }
    if before.models.iter().any(|m| m.id != id && m.path == row.path)
        || before
            .deleted
            .iter()
            .any(|d| matches!(d, DeletedItem::Model { item, .. } if item.id != id && item.path == row.path))
    {
        return Err("Another library entry uses this file. Remove the duplicate first.".into());
    }
    let target=crate::model_delete::Prepared::new(root,Path::new(&row.path)).map_err(|e|e.to_string())?;
    let mut after = before.clone();
    after.models.retain(|m| m.id != id);
    after.deleted.retain(|d| d.id() != id);
    store.save_library(&after).map_err(|e| e.to_string())?;
    if let Err(error) = remove_file(target) {
        store.save_library(&before).map_err(|rollback| format!("{error}; restoring the list failed: {rollback}"))?;
        return Err(error.to_string());
    }
    Ok(())
}

/// Run deletion through the same native model-operation gate used by load,
/// download, and move commands. This is the authoritative guard; the UI's
/// disabled button is only a convenience.
fn with_delete_guard<T>(
    gate: &Arc<tokio::sync::Mutex<()>>,
    id: &str,
    read_state: impl FnOnce() -> (bool, bool, Option<String>),
    operation: impl FnOnce() -> Result<T, String>,
) -> Result<T, String> {
    let _files = gate
        .clone()
        .try_lock_owned()
        .map_err(|_| "Wait for the storage operation to finish.")?;
    // Read only after acquiring the operation gate. A completed competing
    // load/download must not leave stale, pre-lock booleans authorizing delete.
    let (engine_loaded,downloads_active,loaded_model_id)=read_state();
    if engine_loaded || downloads_active {
        return Err("Unload the model and finish or cancel downloads first.".into());
    }
    if loaded_model_id.as_deref() == Some(id) {
        return Err("Unload this model before deleting its file.".into());
    }
    operation()
}

fn reverify_and_record(store: &Store, row: &ModelRow, root: &Path, expected: Option<&str>) -> Result<CheckResult, String> {
    let path = PathBuf::from(&row.path);
    if !path.is_file() {
        let result = check_file(&path, expected, |_, _| {});
        record_reverify_result(store, row, &result)?;
        return Err("This file is missing on disk.".into());
    }
    if row.app_managed && !managed_file(&path, root) {
        return Err("Only model files in your Hugging Bay models folder can be checked as managed files.".into());
    }

    let result = check_file(&path, expected, |_, _| {});
    record_reverify_result(store, row, &result)?;
    Ok(result)
}

fn record_reverify_result(store: &Store, row: &ModelRow, result: &CheckResult) -> Result<(), String> {
    let actual = result.actual_sha256.clone();
    if row.app_managed {
        store
            .set_managed_check(
                &row.id,
                result.verdict == Verdict::Matched,
                result.expected_sha256.clone(),
                actual,
            )
            .map_err(|e| e.to_string())?;
    } else {
        store
            .set_import_storage_check(
                &row.id,
                result.verdict == Verdict::Matched,
                result.expected_sha256.clone(),
                actual,
            )
            .map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn link_into_models_dir(source: &Path, dest: &Path) -> Result<(), String> {
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    if dest.exists() {
        return Err("That file name is already in your models folder.".into());
    }
    if fs::hard_link(source, dest).is_ok() {
        return Ok(());
    }
    Err("Could not link the file into your models folder. Move or copy it yourself.".into())
}

/// Scan existing local model folders without contacting either provider.
#[tauri::command]
pub async fn one_minute_found_files(state: State<'_, AppState>) -> Result<Vec<ExternalCandidate>, String> {
    if !crate::engine::apple::one_minute_enabled() { return Ok(Vec::new()); }
    let models = state.store.load_library().map_err(|e| e.to_string())?.models;
    tokio::task::spawn_blocking(move || {
        let mut candidates = scan_external(&external_roots(), &[]);
        candidates.retain(|candidate| !models.iter().any(|row| row.path == candidate.path)
            && is_gguf_file(Path::new(&candidate.path)));
        Ok(candidates)
    }).await.map_err(|e| e.to_string())?
}

pub(crate) fn is_gguf_file(path: &Path) -> bool {
    use std::io::Read;
    let mut magic = [0_u8; 4];
    fs::File::open(path).and_then(|mut file| file.read_exact(&mut magic)).is_ok() && &magic == b"GGUF"
}

/// Re-enumerate the external folders at consent time. Ollama's blob name
/// supplies an expected digest. For LM Studio we record the observed digest
/// and use it for subsequent loads, without claiming publisher verification.
pub(crate) fn verify_external_file(path: &Path, roots: &[ExternalRoot]) -> Result<String, String> {
    let candidates = scan_external(roots, &[]);
    let candidate = candidates.iter()
        .find(|candidate| Path::new(&candidate.path) == path)
        .ok_or("This model is no longer in a local model folder.")?;
    let mut file = crate::paths::open_owned(path, false, false).map_err(|_| "Could not read the local model.")?;
    crate::engine::model_format::validate_chat_handle(&file)?;
    let (hash, _) = crate::verify::cached_sha256_handle(&mut file, None, None, false, |_, _| {}, || false)
        .map_err(|_| "Could not verify the local model.")?;
    if candidate.sha256.as_ref().is_some_and(|expected| expected != &hash) {
        return Err("The local model’s fingerprint does not match its Ollama blob name.".into());
    }
    Ok(hash)
}

#[tauri::command]
pub fn my_models_feature_set(state: State<'_, AppState>, enabled: bool) -> Result<Prefs, String> {
    state
        .prefs
        .update(("My models storage", "Off"), |p| p.desktop_my_models_storage = enabled)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn my_models_view(state: State<'_, AppState>) -> Result<MyModelsView, String> {
    require(&state.prefs.read())?;
    snapshot(&state)
}

#[tauri::command]
pub async fn my_models_delete(state: State<'_, AppState>, id: String) -> Result<MyModelsView, String> {
    require(&state.prefs.read())?;
    // Delete stops first: unload this model (off the async runtime, waiting for
    // release) before the guard re-reads state. Another running model is left
    // alone and still refuses below. Skip the stop when downloads would refuse anyway.
    if !state.downloads.any_active() {
        let runtime = state.runtime.clone();
        let target = id.clone();
        tokio::task::spawn_blocking(move || crate::engine::runtime::unload_target_and_wait(&runtime, &target, crate::engine::runtime::UNLOAD_WAIT))
            .await
            .map_err(|e| e.to_string())??;
    }
    with_delete_guard(
        &state.models_gate,
        &id,
        || (state.engine_loaded(),state.downloads.any_active(),state.loaded_model_id()),
        || {
            let root=state.models_dir();
            let _maintenance=crate::engine::runtime::begin_runtime_file_maintenance(&state.runtime).map_err(|_|"Unload the model before deleting files.")?;

            delete_managed_file(&state.store, &root, &id)?;
            state.downloads.forget_deleted_model(&id);
            Ok(())
        },
    )?;
    snapshot(&state)
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReverifyResult {
    pub verdict: String,
    pub view: MyModelsView,
}

#[tauri::command]
pub async fn my_models_reverify(state: State<'_, AppState>, id: String) -> Result<ReverifyResult, String> {
    require(&state.prefs.read())?;
    let files = state
        .models_gate
        .clone()
        .try_lock_owned()
        .map_err(|_| "Wait for the storage operation to finish.")?;
    let lib = state.store.load_library().map_err(|e| e.to_string())?;
    let row = lib
        .models
        .iter()
        .find(|m| m.id == id)
        .cloned()
        .ok_or("Model not found.")?;
    let expected = expected_for_model(&state, &row);
    let store = state.store.clone();
    let root = state.models_dir();
    let (result, _files) = tokio::task::spawn_blocking(move || {
        let result = reverify_and_record(&store, &row, &root, expected.as_deref());
        (result, files)
    })
        .await
        .map_err(|e| e.to_string())?;
    let result = result?;
    let verdict = match result.verdict {
        Verdict::Matched => "matched",
        Verdict::Mismatched => "mismatched",
        Verdict::Failed => "failed",
    };
    drop(_files);
    let view = snapshot(&state)?;
    Ok(ReverifyResult {
        verdict: verdict.to_string(),
        view,
    })
}

#[tauri::command]
pub async fn my_models_adopt_external(state: State<'_, AppState>, model_id: String, source_path: String) -> Result<MyModelsView, String> {
    require(&state.prefs.read())?;
    let files = state
        .models_gate
        .clone()
        .try_lock_owned()
        .map_err(|_| "Wait for the storage operation to finish.")?;
    if state.downloads.any_active() {
        return Err("Finish or cancel active downloads first.".into());
    }
    let source = PathBuf::from(&source_path);
    if !source.is_file() {
        return Err("That path is not a file.".into());
    }
    if fs::symlink_metadata(&source).map(|m| m.file_type().is_symlink()).unwrap_or(true) {
        return Err("Symlinks are not accepted.".into());
    }
    let lib = state.store.load_library().map_err(|e| e.to_string())?;
    let row = lib
        .models
        .iter()
        .find(|m| m.id == model_id)
        .ok_or("Model not found.")?;
    let expected = expected_for_model(&state, row).ok_or("No published fingerprint to check against yet.")?;
    let (hash, _files) = tokio::task::spawn_blocking({
        let source = source.clone();
        move || (crate::verify::sha256_file(&source, |_, _| {}).map(|(h, _)| h), files)
    })
    .await
    .map_err(|e| e.to_string())?;
    let hash = hash.map_err(|_| "Could not read that file.")?;
    if hash != expected {
        return Err("The file’s fingerprint does not match. It was not linked.".into());
    }

    let root = state.models_dir();
    let dest = if row.app_managed {
        let name = source
            .file_name()
            .ok_or("Could not read the file name.")?
            .to_owned();
        let target = root.join(name);
        if Path::new(&row.path) != source.as_path() && !Path::new(&row.path).is_file() {
            link_into_models_dir(&source, &target)?;
            target
        } else if managed_file(&source, &root) {
            source.clone()
        } else {
            link_into_models_dir(&source, &target)?;
            target
        }
    } else {
        source.clone()
    };

    let mut updated = row.clone();
    updated.path = dest.to_string_lossy().into();
    updated.checked = true;
    updated.sha256 = Some(hash);
    updated.expected_sha256 = Some(expected);
    updated.import_check = Some("matched".into());
    state.store.add_model(updated).map_err(|e| e.to_string())?;

    if let Some(job) = state
        .downloads
        .list()
        .iter()
        .find(|j| j.library_model_id.as_deref() == Some(&model_id))
        .map(|j| j.id.clone())
    {
        state.downloads.delete(&job);
    }

    drop(_files);
    snapshot(&state)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::Store;

    fn digest(path: &Path) -> String {
        crate::verify::sha256_file(path, |_, _| {}).unwrap().0
    }

    fn model_record(id: &str, path: &Path, managed: bool, expected: Option<String>) -> ModelRow {
        ModelRow {
            id: id.into(),
            name: "Test model".into(),
            path: path.to_string_lossy().into(),
            added_at: "2026-10-20T00:00:00Z".into(),
            checked: false,
            app_managed: managed,
            purpose: "".into(),
            license_label: None,
            scan_flagged: false,
            sha256: None,
            expected_sha256: expected,
            import_check: None,
        }
    }

    #[test]
    fn folder_size_counts_nested_files() {
        let t = tempfile::tempdir().unwrap();
        fs::create_dir(t.path().join("sub")).unwrap();
        fs::write(t.path().join("a.gguf"), b"123").unwrap();
        fs::write(t.path().join("sub/b.part"), b"45").unwrap();
        assert_eq!(folder_bytes(t.path()).unwrap(), 5);
        assert_eq!(measured_file_bytes(&t.path().join("a.gguf")), Some(3));
        assert_eq!(measured_file_bytes(&t.path().join("missing.gguf")), None);
        let space = crate::disk::space_for(t.path()).unwrap();
        assert!(space.total_bytes > 0);
        assert!(space.free_bytes > 0 && space.free_bytes <= space.total_bytes);
        assert!(fs::metadata(t.path().join("missing.gguf")).is_err());
    }

    #[test]
    fn external_import_checks_blob_hash_and_requires_gguf_without_changing_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let root = ExternalRoot { label: "Fixture".into(), path: dir.path().to_string_lossy().into(), exists: true };
        let lm = dir.path().join("example.gguf");
        let original = crate::engine::model_format::tests::architecture_fixture("qwen2");
        fs::write(&lm, &original).unwrap();
        let hash = verify_external_file(&lm, std::slice::from_ref(&root)).unwrap();
        let ollama = dir.path().join(format!("sha256-{hash}"));
        fs::write(&ollama, &original).unwrap();
        assert_eq!(verify_external_file(&ollama, std::slice::from_ref(&root)).unwrap(), hash);
        assert_eq!(fs::read(&lm).unwrap(), original);
        assert_eq!(fs::read(&ollama).unwrap(), original);
        fs::write(&ollama, crate::engine::model_format::tests::architecture_fixture("qwen3")).unwrap();
        assert!(verify_external_file(&ollama, std::slice::from_ref(&root)).unwrap_err().contains("does not match"));
        fs::write(&lm, b"Not a GGUF").unwrap();
        assert_eq!(verify_external_file(&lm, &[root]).unwrap_err(), crate::engine::model_format::INVALID);
    }

    #[test]
    fn external_import_and_library_reject_an_unsupported_extensionless_chat_blob() {
        let dir = tempfile::tempdir().unwrap();
        let root = ExternalRoot { label: "Ollama".into(), path: dir.path().to_string_lossy().into(), exists: true };
        for (architecture, allowed) in [("qwen2", true), ("t5", false)] {
            let source = dir.path().join("fixture");
            fs::write(&source, crate::engine::model_format::tests::architecture_fixture(architecture)).unwrap();
            let (hash, _) = crate::verify::sha256_file(&source, |_, _| {}).unwrap();
            let blob = dir.path().join(format!("sha256-{hash}"));
            fs::rename(&source, &blob).unwrap();
            let verified = verify_external_file(&blob, std::slice::from_ref(&root));
            assert_eq!(crate::engine::selection::chat_candidate(dir.path(), "fixture", &blob), allowed);
            if allowed {
                assert_eq!(verified.unwrap(), hash);
            } else {
                assert!(verified.unwrap_err().contains("cannot chat"));
            }
        }
    }

    #[test]
    fn scan_matches_gguf_name_and_ollama_blob_hash() {
        let t = tempfile::tempdir().unwrap();
        let h = "b".repeat(64);
        fs::write(t.path().join("harbor.gguf"), b"x").unwrap();
        fs::write(t.path().join(format!("sha256-{h}")), b"x").unwrap();
        let models = vec![StoredModelRow {
            id: "id1".into(),
            name: "Harbor".into(),
            bytes: Some(1),
            checked: false,
            app_managed: true,
            can_delete: true,
            sha256: None,
            expected_sha256: Some(h.clone()),
            path: "/tmp/harbor.gguf".into(),
        }];
        let roots = vec![ExternalRoot {
            label: "Test".into(),
            path: t.path().to_string_lossy().into(),
            exists: true,
        }];
        let found = scan_external(&roots, &models);
        assert_eq!(found.len(), 2);
        assert!(found.iter().all(|f| f.matches_model_id.as_deref() == Some("id1")));
        assert!(found.iter().any(|f| f.sha256.as_deref() == Some(h.as_str())));
        assert!(found.iter().any(|f| f.sha256.is_none() && f.path.ends_with("harbor.gguf")));
    }

    #[test]
    fn temporary_home_names_and_blob_hashes_are_only_hints_until_bytes_match() {
        let home = tempfile::tempdir().unwrap();
        let blobs = home.path().join(".ollama/models/blobs");
        fs::create_dir_all(&blobs).unwrap();
        let gguf = blobs.join("harbor.gguf");
        let expected_file = home.path().join("published.gguf");
        fs::write(&expected_file, b"published tiny bytes").unwrap();
        let expected = digest(&expected_file);
        fs::remove_file(&expected_file).unwrap();
        let blob = blobs.join(format!("sha256-{expected}"));
        let blob_text = blob.to_string_lossy().into_owned();
        let gguf_text = gguf.to_string_lossy().into_owned();
        fs::write(&blob, b"corrupt tiny bytes").unwrap();
        fs::write(&gguf, b"corrupt tiny bytes").unwrap();

        let roots = external_roots_at(Some(home.path()), None, None);
        assert!(roots.iter().any(|r| r.label == "Ollama" && r.exists));
        assert!(roots.iter().filter(|r| r.exists).all(|r| Path::new(&r.path).starts_with(home.path())));
        let row = model_record("fixture", &blob, false, Some(expected.clone()));
        let models = vec![StoredModelRow {
            id: row.id.clone(), name: "Harbor".into(), bytes: Some(fs::metadata(&gguf).unwrap().len()), checked: false,
            app_managed: false, can_delete: false, sha256: None,
            expected_sha256: row.expected_sha256.clone(), path: gguf.to_string_lossy().into(),
        }];
        let candidates = scan_external(&roots, &models);
        assert!(candidates.iter().any(|c| c.path == blob_text && c.matches_model_id.as_deref() == Some("fixture")));
        assert!(candidates.iter().any(|c| c.path == gguf_text && c.matches_model_id.as_deref() == Some("fixture")));
        assert!(!models[0].checked, "a filename or Ollama blob name is not a verification result");

        let store = Store::new(home.path().join("data"));
        store.add_model(row.clone()).unwrap();
        let check = reverify_and_record(&store, &row, &home.path().join("models"), Some(&expected)).unwrap();
        assert_eq!(check.verdict, Verdict::Mismatched);
        let filename_row = model_record("filename", &gguf, false, Some(expected.clone()));
        store.add_model(filename_row.clone()).unwrap();
        assert_eq!(reverify_and_record(&store, &filename_row, &home.path().join("models"), Some(&expected)).unwrap().verdict, Verdict::Mismatched);
        assert!(!store.load_library().unwrap().models.iter().find(|m| m.id == "filename").unwrap().checked);
        let saved = store.load_library().unwrap().models.remove(0);
        let blob_hash = digest(&blob);
        assert!(!saved.checked);
        assert_eq!(saved.expected_sha256.as_deref(), Some(expected.as_str()));
        assert_eq!(saved.sha256.as_deref(), Some(blob_hash.as_str()));
        assert_ne!(saved.expected_sha256, saved.sha256);
    }

    #[test]
    fn ollama_blob_name_parses_hash() {
        let h = "a".repeat(64);
        assert_eq!(ollama_blob_hash(&format!("sha256-{h}")), Some(h));
        assert_eq!(ollama_blob_hash("model.gguf"), None);
    }

    #[test]
    fn mismatch_keeps_expected_and_observed_sha_separate_across_restart() {
        let t = tempfile::tempdir().unwrap();
        let root = t.path().join("models");
        fs::create_dir_all(&root).unwrap();
        let path = root.join("tiny.gguf");
        fs::write(&path, b"changed bytes").unwrap();
        let expected_file = t.path().join("expected.bin");
        fs::write(&expected_file, b"published bytes").unwrap();
        let expected = digest(&expected_file);
        let observed = digest(&path);
        let store_dir = t.path().join("data");
        let store = Store::new(&store_dir);
        let row = model_record("m", &path, true, Some(expected.clone()));
        store.add_model(row.clone()).unwrap();

        let check = reverify_and_record(&store, &row, &root, Some(&expected)).unwrap();
        assert_eq!(check.verdict, Verdict::Mismatched);
        let saved = store.load_library().unwrap().models.remove(0);
        assert!(!saved.checked);
        assert_eq!(saved.expected_sha256.as_deref(), Some(expected.as_str()));
        assert_eq!(saved.sha256.as_deref(), Some(observed.as_str()));

        let restarted = Store::new(&store_dir);
        let after_restart = restarted.load_library().unwrap().models.remove(0);
        assert_eq!(after_restart.expected_sha256.as_deref(), Some(expected.as_str()));
        assert_eq!(after_restart.sha256.as_deref(), Some(observed.as_str()));
        assert_eq!(
            reverify_and_record(&restarted, &after_restart, &root, after_restart.expected_sha256.as_deref()).unwrap().verdict,
            Verdict::Mismatched,
        );
        let verified_again = restarted.load_library().unwrap().models.remove(0);
        assert_eq!(verified_again.expected_sha256.as_deref(), Some(expected.as_str()));
        assert_eq!(verified_again.sha256.as_deref(), Some(observed.as_str()));
    }

    #[test]
    fn missing_and_uncheckable_files_do_not_claim_a_mismatch() {
        let t = tempfile::tempdir().unwrap();
        let root = t.path().join("models");
        fs::create_dir_all(&root).unwrap();
        let store = Store::new(t.path().join("data"));
        let mut missing = model_record("missing", &root.join("missing.gguf"), true, Some("a".repeat(64)));
        missing.checked = true;
        missing.sha256 = Some("b".repeat(64));
        store.add_model(missing.clone()).unwrap();
        assert_eq!(reverify_and_record(&store, &missing, &root, missing.expected_sha256.as_deref()).unwrap_err(), "This file is missing on disk.");
        let saved_missing = store.load_library().unwrap().models.remove(0);
        assert!(!saved_missing.checked);
        assert_eq!(saved_missing.expected_sha256, missing.expected_sha256);
        assert_eq!(saved_missing.sha256, missing.sha256);

        let path = root.join("no-fingerprint.gguf");
        fs::write(&path, b"tiny bytes").unwrap();
        let mut imported = model_record("import", &path, false, None);
        imported.sha256 = Some(digest(&path));
        imported.checked = true;
        imported.import_check = Some("matched".into());
        store.add_model(imported.clone()).unwrap();
        assert_eq!(reverify_and_record(&store, &imported, &root, None).unwrap().verdict, Verdict::Failed);
        let saved = store.load_library().unwrap().models.into_iter().find(|m| m.id == "import").unwrap();
        assert!(!saved.checked);
        assert_eq!(saved.import_check, imported.import_check);
        assert_eq!(saved.sha256, imported.sha256);
    }

    #[cfg(unix)]
    #[test]
    fn symlinks_under_models_dir_are_not_managed() {
        let t = tempfile::tempdir().unwrap();
        let store = Store::new(t.path().join("data"));
        let root = store.models_dir();
        fs::create_dir_all(&root).unwrap();
        let outside = t.path().join("outside.gguf");
        fs::write(&outside, b"x").unwrap();
        let original_hash = digest(&outside);
        let link = root.join("link.gguf");
        std::os::unix::fs::symlink(&outside, &link).unwrap();
        store.add_model(model_record("link", &link, true, None)).unwrap();
        assert!(!managed_file(&link, &root));
        assert!(delete_managed_file(&store, &root, "link").is_err());
        assert!(fs::symlink_metadata(&link).unwrap().file_type().is_symlink());
        assert_eq!(digest(&outside), original_hash);
    }

    fn model(path: &Path, managed: bool) -> ModelRow {
        model_record("m", path, managed, None)
    }

    #[test]
    fn delete_removes_managed_bytes_only() {
        let t = tempfile::tempdir().unwrap();
        let store = Store::new(t.path().join("data"));
        fs::create_dir_all(store.models_dir()).unwrap();
        let path = store.models_dir().join("tiny.gguf");
        fs::write(&path, b"123").unwrap();
        store.add_model(model(&path, true)).unwrap();
        delete_managed_file(&store, &store.models_dir(), "m").unwrap();
        assert!(!path.exists());
        assert!(store.load_library().unwrap().models.is_empty());
    }

    #[test]
    fn imported_files_duplicates_and_path_escapes_are_refused_without_byte_changes() {
        let t = tempfile::tempdir().unwrap();
        let store = Store::new(t.path().join("data"));
        let root = store.models_dir();
        fs::create_dir_all(&root).unwrap();
        let outside = t.path().join("outside.gguf");
        fs::write(&outside, b"external bytes").unwrap();
        let external_hash = digest(&outside);

        store.add_model(model_record("import", &outside, false, None)).unwrap();
        assert!(delete_managed_file(&store, &root, "import").is_err());
        assert_eq!(digest(&outside), external_hash);
        assert_eq!(store.load_library().unwrap().models.len(), 1);

        store.add_model(model_record("escape", &root.join("../outside.gguf"), true, None)).unwrap();
        assert!(delete_managed_file(&store, &root, "escape").is_err());
        assert_eq!(digest(&outside), external_hash);

        let managed = root.join("managed.gguf");
        fs::write(&managed, b"managed bytes").unwrap();
        store.add_model(model_record("managed", &managed, true, None)).unwrap();
        let mut lib = store.load_library().unwrap();
        lib.models.push(model_record("duplicate", &managed, true, None));
        store.save_library(&lib).unwrap();
        assert!(delete_managed_file(&store, &root, "managed").is_err());
        assert_eq!(fs::read(&managed).unwrap(), b"managed bytes");
        assert_eq!(digest(&outside), external_hash);
    }

    #[test]
    fn deleting_a_managed_hardlink_preserves_the_external_original() {
        let t = tempfile::tempdir().unwrap();
        let store = Store::new(t.path().join("data"));
        let root = store.models_dir();
        fs::create_dir_all(&root).unwrap();
        let external = t.path().join("user-owned.gguf");
        let managed = root.join("model.gguf");
        fs::write(&external, b"user file bytes").unwrap();
        fs::hard_link(&external, &managed).unwrap();
        let original_hash = digest(&external);
        store.add_model(model_record("m", &managed, true, None)).unwrap();

        delete_managed_file(&store, &root, "m").unwrap();
        assert!(!managed.exists());
        assert_eq!(fs::read(&external).unwrap(), b"user file bytes");
        assert_eq!(digest(&external), original_hash);
        assert!(store.load_library().unwrap().models.is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn symlinked_root_and_parent_paths_cannot_delete_external_files() {
        let t = tempfile::tempdir().unwrap();
        let store = Store::new(t.path().join("data"));
        let root = store.models_dir();
        fs::create_dir_all(&root).unwrap();
        let outside_dir = t.path().join("outside-dir");
        fs::create_dir(&outside_dir).unwrap();
        let outside = outside_dir.join("model.gguf");
        fs::write(&outside, b"external bytes").unwrap();
        let original_hash = digest(&outside);
        std::os::unix::fs::symlink(&outside_dir, root.join("linked-dir")).unwrap();
        store.add_model(model_record("parent", &root.join("linked-dir/model.gguf"), true, None)).unwrap();
        assert!(delete_managed_file(&store, &root, "parent").is_err());
        assert_eq!(digest(&outside), original_hash);

        let symlink_root = t.path().join("root-link");
        std::os::unix::fs::symlink(&outside_dir, &symlink_root).unwrap();
        store
            .add_model(model_record("root", &symlink_root.join("model.gguf"), true, None))
            .unwrap();
        assert!(!managed_file(&symlink_root.join("model.gguf"), &symlink_root));
        assert!(delete_managed_file(&store, &symlink_root, "root").is_err());
        assert_eq!(digest(&outside), original_hash);
    }

    #[test]
    fn native_delete_guard_refuses_busy_loaded_download_and_racing_operations() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let t = tempfile::tempdir().unwrap();
        let store = Store::new(t.path().join("data"));
        let root = store.models_dir();
        fs::create_dir_all(&root).unwrap();
        let path = root.join("tiny.gguf");
        fs::write(&path, b"lane fixture").unwrap();
        let original_hash = digest(&path);
        store.add_model(model_record("m", &path, true, None)).unwrap();
        let gate = Arc::new(tokio::sync::Mutex::new(()));
        let calls = AtomicUsize::new(0);

        for (engine_loaded, downloads_active, loaded_id) in [
            (true, false, None),
            (false, true, None),
            (false, false, Some("m")),
        ] {
            let result = with_delete_guard(&gate, "m", || (engine_loaded, downloads_active, loaded_id.map(str::to_owned)), || {
                calls.fetch_add(1, Ordering::SeqCst);
                delete_managed_file(&store, &root, "m")
            });
            assert!(result.is_err());
            assert!(path.exists());
            assert_eq!(digest(&path), original_hash);
        }

        let held = gate.clone().try_lock_owned().unwrap();
        let race = with_delete_guard(&gate, "m", || (false, false, None), || {
            calls.fetch_add(1, Ordering::SeqCst);
            delete_managed_file(&store, &root, "m")
        });
        assert!(race.is_err());
        assert!(path.exists());
        assert_eq!(digest(&path), original_hash);
        drop(held);
        assert_eq!(calls.load(Ordering::SeqCst), 0);

        with_delete_guard(&gate, "m", || (false, false, None), || delete_managed_file(&store, &root, "m")).unwrap();
        assert!(!path.exists());
        assert!(store.load_library().unwrap().models.is_empty());
    }

    #[test]
    fn native_delete_observes_a_competing_transition_after_lock_acquisition() {
        use std::sync::atomic::{AtomicBool,Ordering};
        let gate=Arc::new(tokio::sync::Mutex::new(()));
        let busy=Arc::new(AtomicBool::new(false));
        assert!(!busy.load(Ordering::SeqCst)); // The obsolete pre-lock snapshot.
        let other_gate=gate.clone();
        let other_busy=busy.clone();
        std::thread::spawn(move || {
            let _transition=other_gate.try_lock().unwrap();
            other_busy.store(true,Ordering::SeqCst);
        }).join().unwrap();
        let result=with_delete_guard(&gate,"m",|| {
            assert!(gate.try_lock().is_err(),"state sampling must hold the gate");
            (busy.load(Ordering::SeqCst),false,None)
        },|| -> Result<(),String> { panic!("busy state must refuse deletion") });
        assert!(result.is_err());
    }

    #[cfg(unix)]
    #[test]
    fn native_delete_parent_swap_preserves_outside_bytes_and_commits_own_removal() {
        let t=tempfile::tempdir().unwrap();
        let store=Store::new(t.path().join("data"));
        let root=store.models_dir();
        let parent=root.join("nested");
        fs::create_dir_all(&parent).unwrap();
        let path=parent.join("model.gguf");
        fs::write(&path,b"managed bytes").unwrap();
        store.add_model(model_record("m",&path,true,None)).unwrap();
        let outside=tempfile::tempdir().unwrap();
        let sentinel=outside.path().join("model.gguf");
        fs::write(&sentinel,b"outside bytes").unwrap();
        let moved=root.join("moved");
        delete_managed_file_with(&store,&root,"m",|target| {
            fs::rename(&parent,&moved)?;
            std::os::unix::fs::symlink(outside.path(),&parent)?;
            target.remove()
        }).unwrap();
        assert_eq!(fs::read(sentinel).unwrap(),b"outside bytes");
        assert!(!moved.join("model.gguf").exists());
        assert!(store.load_library().unwrap().models.is_empty());
    }

    #[test]
    fn native_delete_rolls_metadata_back_when_file_removal_fails() {
        let t = tempfile::tempdir().unwrap();
        let store = Store::new(t.path().join("data"));
        let root = store.models_dir();
        fs::create_dir_all(&root).unwrap();
        let path = root.join("tiny.gguf");
        fs::write(&path, b"lane fixture").unwrap();
        let original_hash = digest(&path);
        let original_row = model_record("m", &path, true, Some("a".repeat(64)));
        store.add_model(original_row.clone()).unwrap();

        let result = delete_managed_file_with(&store, &root, "m", |_| {
            Err(std::io::Error::new(std::io::ErrorKind::PermissionDenied, "fixture refusal"))
        });

        assert!(result.is_err());
        assert_eq!(fs::read(&path).unwrap(), b"lane fixture");
        assert_eq!(digest(&path), original_hash);
        assert_eq!(store.load_library().unwrap().models, vec![original_row]);
    }

    #[cfg(unix)]
    #[test]
    fn failed_metadata_write_leaves_managed_bytes_and_metadata_intact() {
        if unsafe { libc::geteuid() } == 0 {
            return; // root bypasses directory write permissions; the Linux lane runs this unprivileged.
        }
        use std::os::unix::fs::PermissionsExt;
        let t = tempfile::tempdir().unwrap();
        let store = Store::new(t.path().join("data"));
        let root = store.models_dir();
        fs::create_dir_all(&root).unwrap();
        let path = root.join("tiny.gguf");
        fs::write(&path, b"lane fixture").unwrap();
        store.add_model(model_record("m", &path, true, None)).unwrap();
        let original_hash = digest(&path);
        let metadata_path = store.dir().join("library.json");
        let original_metadata = fs::read(&metadata_path).unwrap();
        fs::set_permissions(store.dir(), fs::Permissions::from_mode(0o555)).unwrap();

        let result = delete_managed_file(&store, &root, "m");
        fs::set_permissions(store.dir(), fs::Permissions::from_mode(0o755)).unwrap();
        assert!(result.is_err());
        assert_eq!(fs::read(&path).unwrap(), b"lane fixture");
        assert_eq!(digest(&path), original_hash);
        assert_eq!(fs::read(metadata_path).unwrap(), original_metadata);
    }

}

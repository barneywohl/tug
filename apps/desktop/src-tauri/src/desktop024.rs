//! Opt-in daily-use tools. No first-run policy or default model selection here.
use crate::{commands::AppState, prefs::Prefs, store::{DeletedItem, ModelRow}};
use serde::{Deserialize, Serialize};
use std::{collections::HashSet, fs, path::Path};
use std::io::{Read, Write};
use tauri::State;

#[tauri::command]
pub fn desktop_feature_set(state: State<'_, AppState>, feature: String, enabled: bool) -> Result<Prefs, String> {
    let _guard = state.models_gate.try_lock().map_err(|_| "Wait for the storage operation to finish.")?;
    if !matches!(feature.as_str(), "storage" | "hfSearch" | "presets" | "hardwareReco") { return Err("Unknown desktop feature.".into()); }
    state.prefs.update(("desktop feature", "previous setting"), |p| match feature.as_str() {
        "storage" => p.desktop_storage_manager = enabled,
        "hfSearch" => p.desktop_hf_search = enabled,
        "presets" => p.desktop_prompt_presets = enabled,
        "hardwareReco" => p.desktop_hardware_recommendation = enabled,
        _ => unreachable!(),
    }).map_err(|e| e.to_string())
}

pub fn require(enabled: bool) -> Result<(), String> {
    if enabled { Ok(()) } else { Err("Enable this feature in Settings > Labs first.".into()) }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StoredModel { pub id: String, pub name: String, pub bytes: Option<u64>, pub can_delete: bool }
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StorageView {
    pub path: String, pub bytes: u64, pub free_bytes: u64, pub models: Vec<StoredModel>,
    pub busy: bool,
}

/// Reject symlinks at every level. An external import is never managed storage.
pub fn managed_file(path: &Path, root: &Path) -> bool {
    let Ok(rel) = path.strip_prefix(root) else { return false; };
    if rel.as_os_str().is_empty() || rel.components().any(|c| !matches!(c, std::path::Component::Normal(_))) { return false; }
    let mut cur = root.to_path_buf();
    for part in rel.components() {
        cur.push(part);
        if fs::symlink_metadata(&cur).map(|m| m.file_type().is_symlink()).unwrap_or(true) { return false; }
    }
    fs::symlink_metadata(path).is_ok_and(|m| m.is_file())
}

pub fn folder_bytes(root: &Path) -> Result<u64, String> {
    if !root.exists() { return Ok(0); }
    let mut bytes = 0u64;
    for entry in fs::read_dir(root).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        let meta = fs::symlink_metadata(entry.path()).map_err(|e| e.to_string())?;
        if meta.file_type().is_symlink() { continue; }
        let size = if meta.is_dir() { folder_bytes(&entry.path())? } else if meta.is_file() { meta.len() } else { 0 };
        bytes = bytes.checked_add(size).ok_or("Folder size is too large.")?;
    }
    Ok(bytes)
}

pub fn storage_snapshot(state: &AppState) -> Result<StorageView, String> {
    let root = state.models_dir();
    let lib = state.store.load_library().map_err(|e| e.to_string())?;
    let busy = state.engine_loaded() || state.downloads.any_active() || state.models_gate.try_lock().is_err();
    let rows = lib.models.iter().chain(lib.deleted.iter().filter_map(|d| match d { DeletedItem::Model { item, .. } => Some(item), _ => None }));
    let models = rows.filter(|m| m.app_managed).map(|m| {
        let safe = managed_file(Path::new(&m.path), &root);
        StoredModel { id: m.id.clone(), name: m.name.clone(), bytes: if safe {
            crate::mlx_models::measured_size(state.store.dir(), &m.id, Path::new(&m.path)).or_else(|| fs::metadata(&m.path).ok().map(|m| m.len()))
        } else { None }, can_delete: safe && !busy }
    }).collect();
    Ok(StorageView { path: root.to_string_lossy().into(), bytes: folder_bytes(&root)?, free_bytes: crate::disk::space_for(&root).map_err(|e| e.to_string())?.free_bytes, models, busy })
}

#[tauri::command]
pub async fn storage_view(state: State<'_, AppState>) -> Result<StorageView, String> {
    require(state.prefs.read().desktop_storage_manager)?;
    // Folder walks run on Tauri's async command pool, never the UI thread.
    storage_snapshot(&state)
}

/// Persist removal before unlinking; if unlink fails restore the original list.
/// Chats and answers are not edited, and imported bytes cannot pass this check.
pub fn delete_model(store: &crate::store::Store, id: &str) -> Result<(), String> {
    delete_model_with_save(store, id, |library| store.save_library(library).map_err(|e| e.to_string()))
}

fn delete_model_with_save(store: &crate::store::Store, id: &str, mut save: impl FnMut(&crate::store::Library) -> Result<(), String>) -> Result<(), String> {
    let before = store.load_library().map_err(|e| e.to_string())?;
    let row: &ModelRow = before.models.iter().find(|m| m.id == id).or_else(|| before.deleted.iter().find_map(|d| match d {
        DeletedItem::Model { item, .. } if item.id == id => Some(item), _ => None,
    })).ok_or("Model not found.")?;
    if !row.app_managed || !managed_file(Path::new(&row.path), &store.models_dir()) { return Err("Only model files managed in this folder can be deleted here.".into()); }
    if before.models.iter().any(|m| m.id != id && m.path == row.path) || before.deleted.iter().any(|d| matches!(d, DeletedItem::Model { item, .. } if item.id != id && item.path == row.path)) {
        return Err("Another library entry uses this file. Remove the duplicate entry first.".into());
    }
    let target=crate::model_delete::Prepared::new(&store.models_dir(),Path::new(&row.path)).map_err(|e|e.to_string())?;
    let mut after = before.clone();
    after.models.retain(|m| m.id != id);
    after.deleted.retain(|d| d.id() != id);
    save(&after)?;
    let removed=target.remove();
    if let Err(error) = removed {
        save(&before).map_err(|rollback| format!("{error}; restoring the model list failed: {rollback}"))?;
        return Err(error.to_string());
    }
    Ok(())
}

#[tauri::command]
pub async fn storage_delete_model(state: State<'_, AppState>, id: String) -> Result<StorageView, String> {
    require(state.prefs.read().desktop_storage_manager)?;
    let guard = state.models_gate.try_lock().map_err(|_| "Wait for the storage operation to finish.")?;
    if state.engine_loaded() || state.downloads.any_active() { return Err("Unload the model and finish or cancel active downloads first.".into()); }
    let _maintenance = crate::engine::runtime::begin_runtime_file_maintenance(&state.runtime).map_err(|_| "Unload the model before deleting files.")?;

    delete_model(&state.store, &id)?;
    state.downloads.forget_deleted_model(&id);
    drop(guard);
    storage_snapshot(&state)
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PromptPreset { pub name: String, pub system_prompt: String }
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PresetFile { pub version: u32, pub presets: Vec<PromptPreset> }
impl Default for PresetFile { fn default() -> Self { Self { version: 1, presets: vec![] } } }
pub const MAX_PRESET_JSON: usize = 1_048_576;
fn redact_preset(preset: &mut PromptPreset) {
    preset.name = crate::diagnostics::redact_serialized_text(&preset.name);
    preset.system_prompt = crate::diagnostics::redact_serialized_text(&preset.system_prompt);
}

pub fn parse_presets(json: &str) -> Result<PresetFile, String> {
    if json.len() > MAX_PRESET_JSON { return Err("Preset JSON must be under 1 MB.".into()); }
    let mut file: PresetFile = serde_json::from_str(json).map_err(|_| "Use JSON with version: 1 and presets: [{name, systemPrompt}]. No other fields are supported.")?;
    if file.version != 1 || file.presets.len() > 100 { return Err("Use version 1 with at most 100 presets.".into()); }
    let mut names = HashSet::new();
    for (index, p) in file.presets.iter_mut().enumerate() {
        p.name = p.name.trim().into();
        if p.name.is_empty() || p.name.chars().count() > 80 || p.name.chars().any(char::is_control)
            || p.system_prompt.trim().is_empty() || p.system_prompt.len() > 32_768 {
            return Err("Each preset needs a name (1 to 80 characters) and instructions (1 to 32768 bytes).".into());
        }
        redact_preset(p);
        if p.name == "[redacted]" {
            p.name = format!("[redacted] {}", index + 1);
        }
        if !names.insert(p.name.to_lowercase()) { return Err(format!("Duplicate preset name: {}.", p.name)); }
    }
    Ok(file)
}
fn load_presets(dir: &Path) -> Result<PresetFile, String> {
    match fs::read_to_string(dir.join("prompt-presets.json")) {
        Ok(json) => parse_presets(&json),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(PresetFile::default()),
        Err(e) => Err(e.to_string()),
    }
}
pub fn import_presets(dir: &Path, json: &str) -> Result<PresetFile, String> {
    let incoming = parse_presets(json)?;
    if incoming.presets.is_empty() { return Err("The JSON contains no presets.".into()); }
    let mut current = load_presets(dir)?;
    for p in &incoming.presets {
        if current.presets.iter().any(|v| v.name.eq_ignore_ascii_case(&p.name)) { return Err(format!("A preset named {} already exists. Rename it in the JSON first.", p.name)); }
    }
    current.presets.extend(incoming.presets);
    let json = serde_json::to_string_pretty(&current).map_err(|e| e.to_string())?;
    let current = parse_presets(&json)?;
    crate::prefs::write_atomic(&dir.join("prompt-presets.json"), &current).map_err(|e| e.to_string())?;
    load_presets(dir)
}
#[tauri::command]
pub fn prompt_presets_get(state: State<'_, AppState>) -> Result<PresetFile, String> {
    require(state.prefs.read().desktop_prompt_presets)?;
    load_presets(&state.dirs.data)
}
#[tauri::command]
pub fn prompt_presets_import(state: State<'_, AppState>, json: String) -> Result<PresetFile, String> {
    require(state.prefs.read().desktop_prompt_presets)?;
    let _guard = state.presets_gate.lock().map_err(|_| "Preset storage is busy.")?;
    import_presets(&state.dirs.data, &json)
}
#[tauri::command]
pub fn prompt_presets_delete(state: State<'_, AppState>, name: String) -> Result<PresetFile, String> {
    require(state.prefs.read().desktop_prompt_presets)?;
    let _guard = state.presets_gate.lock().map_err(|_| "Preset storage is busy.")?;
    let mut current = load_presets(&state.dirs.data)?;
    current.presets.retain(|p| p.name != name);
    crate::prefs::write_atomic(&state.dirs.data.join("prompt-presets.json"), &current).map_err(|e| e.to_string())?;
    load_presets(&state.dirs.data)
}

#[tauri::command]
pub async fn prompt_presets_pick_json(app: tauri::AppHandle, state: State<'_, AppState>) -> Result<Option<String>, String> {
    require(state.prefs.read().desktop_prompt_presets)?;
    tauri::async_runtime::spawn_blocking(move || {
        use tauri_plugin_dialog::DialogExt;
        let Some(file) = app.dialog().file().add_filter("Preset JSON", &["json"]).blocking_pick_file() else { return Ok(None); };
        let path = file.into_path().map_err(|e| e.to_string())?;
        if fs::metadata(&path).map_err(|e| e.to_string())?.len() > MAX_PRESET_JSON as u64 { return Err("Preset JSON must be under 1 MB.".into()); }
        let mut json = String::new();
        fs::File::open(&path).map_err(|e| e.to_string())?.take(MAX_PRESET_JSON as u64 + 1).read_to_string(&mut json).map_err(|e| e.to_string())?;
        let presets = parse_presets(&json)?;
        Ok(Some(serde_json::to_string(&presets).map_err(|e| e.to_string())?))
    }).await.map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn prompt_presets_export(app: tauri::AppHandle, state: State<'_, AppState>) -> Result<Option<String>, String> {
    require(state.prefs.read().desktop_prompt_presets)?;
    let file = load_presets(&state.dirs.data)?;
    tauri::async_runtime::spawn_blocking(move || {
        use tauri_plugin_dialog::DialogExt;
        let Some(chosen) = app.dialog().file().set_title("Export system prompt presets").set_file_name("hugging-bay-presets.json").add_filter("JSON", &["json"]).blocking_save_file() else { return Ok(None); };
        let path = chosen.into_path().map_err(|e| e.to_string())?;
        export_presets_to(&path, &file)?;
        Ok(Some(path.to_string_lossy().into()))
    }).await.map_err(|e| e.to_string())?
}

pub fn export_presets_to(path: &Path, file: &PresetFile) -> Result<(), String> {
    let parent = path.parent().ok_or("Choose a folder for the JSON file.")?;
    let mut safe = file.clone();
    safe.presets.iter_mut().for_each(redact_preset);
    let bytes = serde_json::to_vec_pretty(&safe).map_err(|e| e.to_string())?;
    let mut temp = tempfile::NamedTempFile::new_in(parent).map_err(|e| e.to_string())?;
    temp.write_all(&bytes).and_then(|_| temp.write_all(b"\n")).and_then(|_| temp.as_file().sync_all()).map_err(|e| e.to_string())?;
    temp.persist(path).map_err(|e| e.to_string())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn each_tool_starts_on_and_a_saved_off_after_0274_is_kept() {
        let on = |p: &Prefs| p.desktop_storage_manager && p.desktop_hf_search && p.desktop_prompt_presets && p.desktop_hardware_recommendation;
        assert!(on(&Prefs::default()) && on(&serde_json::from_str::<Prefs>("{}").unwrap()));
        let t = tempfile::tempdir().unwrap();
        let store = crate::prefs::PrefsStore::new(t.path().join("prefs.json"));
        // A profile saved before 0.2.74 has all four saved as false: reading it turns them on once.
        fs::write(t.path().join("prefs.json"), r#"{"desktopStorageManager":false,"desktopHfSearch":false,"desktopPromptPresets":false,"desktopHardwareRecommendation":false}"#).unwrap();
        assert!(on(&store.read()));
        // After that, turning one off is kept.
        store.update(("Hugging Face search off", "on"), |p| p.desktop_hf_search = false).unwrap();
        let after = store.read();
        assert!(!after.desktop_hf_search && after.desktop_storage_manager && after.desktop_tools_on_0274);
        // A damaged pre-0.2.74 profile goes through salvage and still gets the upgrade.
        let damaged = tempfile::tempdir().unwrap();
        fs::write(damaged.path().join("prefs.json"), r#"{"desktopStorageManager":false,"desktopHfSearch":false,"updateMode":5}"#).unwrap();
        assert!(on(&crate::prefs::PrefsStore::new(damaged.path().join("prefs.json")).read()));
    }
    #[test]
    fn preset_roundtrip_and_failed_import_are_atomic() {
        let t = tempfile::tempdir().unwrap();
        let json = r#"{"version":1,"presets":[{"name":"Brief","systemPrompt":"Be brief.\nKeep 日本語."}]}"#;
        let first = import_presets(t.path(), json).unwrap();
        assert_eq!(first, parse_presets(&serde_json::to_string(&first).unwrap()).unwrap());
        assert!(import_presets(t.path(), json).is_err());
        assert_eq!(load_presets(t.path()).unwrap(), first);
        assert!(import_presets(t.path(), r#"{"version":1,"presets":[{"name":"New","systemPrompt":"Hi"},{"name":"","systemPrompt":"Hi"}]}"#).is_err());
        assert_eq!(load_presets(t.path()).unwrap(), first);
    }
    #[test]
    fn rejects_unknown_fields_versions_and_oversized_prompts() {
        for json in [r#"{"version":2,"presets":[]}"#, r#"{"version":1,"presets":[],"token":"secret"}"#, r#"{"version":1,"presets":[{"name":"A","systemPrompt":"hi","tools":["run"]}]}"#] { assert!(parse_presets(json).is_err()); }
        assert!(parse_presets(&serde_json::json!({"version":1,"presets":[{"name":"A","systemPrompt":"a".repeat(32769)}]}).to_string()).is_err());
    }
    #[test]
    fn folder_size_includes_nested_and_partial_files() {
        let t = tempfile::tempdir().unwrap(); fs::create_dir(t.path().join("sub")).unwrap();
        fs::write(t.path().join("a.gguf"), b"123").unwrap(); fs::write(t.path().join("sub/b.part"), b"45").unwrap();
        assert_eq!(folder_bytes(t.path()).unwrap(), 5);
    }
    #[cfg(unix)]
    #[test]
    fn symlinks_and_traversal_cannot_delete_external_bytes() {
        let t = tempfile::tempdir().unwrap(); let root = t.path().join("models"); fs::create_dir(&root).unwrap();
        let external = t.path().join("outside.gguf"); fs::write(&external, b"private").unwrap();
        std::os::unix::fs::symlink(&external, root.join("link.gguf")).unwrap();
        assert!(!managed_file(&root.join("link.gguf"), &root));
        assert!(!managed_file(&root.join("../outside.gguf"), &root));
        assert_eq!(folder_bytes(&root).unwrap(), 0);
        assert_eq!(fs::read(external).unwrap(), b"private");
    }
    fn model(path: &Path, managed: bool) -> ModelRow {
        ModelRow { id: "model".into(), name: "Synthetic model".into(), path: path.to_string_lossy().into(), added_at: "2026-10-18T00:00:00Z".into(), checked: true, app_managed: managed, purpose: "".into(), license_label: None, scan_flagged: false, sha256: None, expected_sha256: None, import_check: None }
    }
    #[test]
    fn deletion_removes_only_owned_bytes_and_keeps_chat_history() {
        let t=tempfile::tempdir().unwrap(); let store=crate::store::Store::new(t.path());
        fs::create_dir(store.models_dir()).unwrap(); let path=store.models_dir().join("tiny.gguf"); fs::write(&path,b"123").unwrap();
        store.add_model(model(&path,true)).unwrap();
        let chats=t.path().join("chats.json"); fs::write(&chats,b"synthetic history sentinel").unwrap();
        delete_model(&store,"model").unwrap();
        assert!(!path.exists()); assert!(store.load_library().unwrap().models.is_empty());
        assert_eq!(fs::read(chats).unwrap(),b"synthetic history sentinel");
    }
    #[test]
    fn imports_cannot_be_deleted_even_if_they_live_in_models_folder() {
        let t=tempfile::tempdir().unwrap(); let store=crate::store::Store::new(t.path());
        fs::create_dir(store.models_dir()).unwrap(); let path=store.models_dir().join("own.gguf"); fs::write(&path,b"mine").unwrap();
        store.add_model(model(&path,false)).unwrap();
        assert!(delete_model(&store,"model").is_err()); assert!(path.exists()); assert_eq!(store.load_library().unwrap().models.len(),1);
    }
    #[test]
    fn failed_library_write_keeps_model_file() {
        let t=tempfile::tempdir().unwrap(); let store=crate::store::Store::new(t.path());
        fs::create_dir(store.models_dir()).unwrap(); let path=store.models_dir().join("tiny.gguf"); fs::write(&path,b"keep").unwrap();
        store.add_model(model(&path,true)).unwrap();
        assert!(delete_model_with_save(&store,"model", |_| Err("forced library write failure".into())).is_err());
        assert_eq!(fs::read(path).unwrap(),b"keep");
        assert_eq!(store.load_library().unwrap().models.len(), 1);
    }
    #[test]
    fn exported_plain_json_roundtrips_without_clobbering_a_neighbor() {
        let t=tempfile::tempdir().unwrap(); let target=t.path().join("presets.json");
        fs::write(t.path().join("presets.json.tmp"),b"unrelated user file").unwrap();
        let file=parse_presets(r#"{"version":1,"presets":[{"name":"Brief","systemPrompt":"Be brief."}]}"#).unwrap();
        export_presets_to(&target,&file).unwrap();
        assert_eq!(parse_presets(&fs::read_to_string(target).unwrap()).unwrap(),file);
        assert_eq!(fs::read(t.path().join("presets.json.tmp")).unwrap(),b"unrelated user file");
    }
}

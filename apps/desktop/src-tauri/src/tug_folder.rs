//! Default-off plain-file persistence. Never resolves caller-selected absolute paths.
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, fs, path::{Component, Path, PathBuf}};
use tauri::Manager;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Snapshot {
    values: BTreeMap<String, String>,
    files: BTreeMap<String, String>,
}
fn enabled() -> Result<(), String> {
    if cfg!(feature = "tug-folder") { Ok(()) } else { Err("Tug folder is turned off.".into()) }
}
fn root(app: &tauri::AppHandle) -> Result<PathBuf, String> {
    enabled()?;
    let root = app.path().document_dir().map_err(|e| e.to_string())?.join("Tug");
    fs::create_dir_all(&root).map_err(|e| e.to_string())?;
    checked(&root, ".tug-state.json")?;
    Ok(root)
}
fn checked(root: &Path, name: &str) -> Result<PathBuf, String> {
    if name.is_empty() || name.contains(['\\', ':', '<', '>', '"', '|', '?', '*']) || name.split('/').any(|p| p.is_empty() || p == "." || p == "..") || name.chars().any(|c| c.is_control()) { return Err("Invalid Tug file path.".into()); }
    let mut path = root.to_path_buf();
    // Check ancestors too: a replaced Documents/Tug link must not redirect writes.
    for ancestor in root.ancestors() {
        if fs::symlink_metadata(ancestor).is_ok_and(|m| m.file_type().is_symlink()) { return Err("Tug folders cannot be symbolic links.".into()); }
    }
    for part in Path::new(name).components() {
        let Component::Normal(part) = part else { return Err("Invalid Tug file path.".into()) };
        let part = part.to_string_lossy();
        let stem = part.split('.').next().unwrap_or("").to_ascii_uppercase();
        if part.ends_with(['.', ' ']) || matches!(stem.as_str(), "CON"|"PRN"|"AUX"|"NUL"|"COM1"|"COM2"|"COM3"|"COM4"|"COM5"|"COM6"|"COM7"|"COM8"|"COM9"|"LPT1"|"LPT2"|"LPT3"|"LPT4"|"LPT5"|"LPT6"|"LPT7"|"LPT8"|"LPT9") { return Err("Invalid Tug file name.".into()); }
        path.push(part.as_ref());
        if fs::symlink_metadata(&path).is_ok_and(|m| m.file_type().is_symlink()) { return Err("Tug folders cannot be symbolic links.".into()); }
    }
    Ok(path)
}
fn safe(value: &serde_json::Value) -> Result<(), String> {
    static SECRET: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    static PRIVATE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let secret = SECRET.get_or_init(|| regex::Regex::new(r#"(?i)sk-[a-z0-9_-]{12,}|gh[pousr]_[a-z0-9_]{12,}|github_pat_|AKIA[A-Z0-9]{16}|-----BEGIN[^\n]*PRIVATE KEY|Bearer\s+\S+|(?:password|passwd|secret|api[_ -]?key|token)["']?\s*[:=]\s*["']?[^\s"',;}]+|eyJ[\w-]+\.[\w-]+\.[\w-]+|https?://[^\s/@]+:[^\s/@]+@"#).unwrap());
    let private = PRIVATE.get_or_init(|| regex::Regex::new(r"(?i)^(accounts?|grants?|approval.*|password|passwd|secret|credentials?|authorization|cookie|api.?key|private.?key|access.?token|refresh.?token)$").unwrap());
    match value {
        serde_json::Value::String(s) if secret.is_match(s) || crate::diagnostics::redact_tug_text(s) != *s => return Err("Remove secrets before saving to your Tug folder.".into()),
        serde_json::Value::Array(rows) => for row in rows { safe(row)?; },
        serde_json::Value::Object(map) => for (key, value) in map {
            if private.is_match(key) { return Err("Private fields do not belong in the Tug folder.".into()); }
            safe(&serde_json::Value::String(key.clone()))?;
            safe(value)?;
        },
        _ => (),
    }
    Ok(())
}
fn validate(root: &Path, snapshot: &Snapshot) -> Result<(), String> {
    let bytes = serde_json::to_vec(snapshot).map_err(|e| e.to_string())?;
    if bytes.len() > 32 * 1024 * 1024 || snapshot.files.len() > 4096 { return Err("Your Tug folder snapshot is too large.".into()); }
    for (key, raw) in &snapshot.values {
        if !["hb:tug-recipes:v1", "tug:kept-apps:1", "hb:team-projects:v1"].contains(&key.as_str()) && !key.starts_with("tug:app-data:1:") { return Err("Unsupported Tug data.".into()); }
        safe(&serde_json::from_str::<serde_json::Value>(raw).map_err(|e| e.to_string())?)?;
    }
    let mut names = std::collections::HashSet::new();
    for (name, content) in &snapshot.files {
        if !names.insert(name.to_lowercase()) { return Err("Tug file names must be unique on every platform.".into()); }
        if !["Recipes/", "Apps/", "Projects/"].iter().any(|prefix| name.starts_with(prefix)) { return Err("Unsupported Tug file.".into()); }
        checked(root, name)?;
        safe(&serde_json::Value::String(name.clone()))?;
        safe(&serde_json::Value::String(content.clone()))?;
        if name.ends_with(".json") { if let Ok(v) = serde_json::from_str::<serde_json::Value>(content) { safe(&v)?; } }
    }
    Ok(())
}
fn write_file(root: &Path, name: &str, content: &str) -> Result<(), String> {
    use std::io::Write;
    let path = checked(root, name)?;
    fs::create_dir_all(path.parent().unwrap()).map_err(|e| e.to_string())?;
    let mut temp = tempfile::NamedTempFile::new_in(path.parent().unwrap()).map_err(|e| e.to_string())?;
    temp.write_all(content.as_bytes()).map_err(|e| e.to_string())?;
    temp.as_file().sync_all().map_err(|e| e.to_string())?;
    temp.persist(&path).map_err(|e| e.to_string())?;
    if fs::read_to_string(path).map_err(|e| e.to_string())? != content { return Err("Tug file verification failed.".into()); }
    Ok(())
}
fn read(root: &Path) -> Result<Option<Snapshot>, String> {
    let path = checked(root, ".tug-state.json")?;
    if !path.exists() { return Ok(None); }
    let mut snapshot: Snapshot = serde_json::from_slice(&fs::read(path).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    validate(root, &snapshot)?;
    // Notebook files are user editable. Return their latest contents before migration/save.
    for (name, content) in snapshot.files.iter_mut().filter(|(n, _)| n.ends_with("/notebook.md")) {
        *content = fs::read_to_string(checked(root, name)?).map_err(|e| e.to_string())?;
    }
    Ok(Some(snapshot))
}
fn write(root: &Path, snapshot: &Snapshot) -> Result<(), String> {
    validate(root, snapshot)?; // Validate the entire batch before creating any output.
    let old = read(root)?;
    // Refuse to overwrite notebook edits made since our last committed snapshot.
    let manifest = checked(root, ".tug-state.json")?;
    if manifest.exists() {
        let previous: Snapshot = serde_json::from_slice(&fs::read(manifest).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
        for (name, before) in previous.files.iter().filter(|(n, _)| n.ends_with("/notebook.md")) {
            if let Some(next) = snapshot.files.get(name) {
                let current = fs::read_to_string(checked(root, name)?).map_err(|e| e.to_string())?;
                if &current != before && next != &current { return Err("Your notebook changed outside Tug. Focus the window to reload it.".into()); }
            }
        }
    }
    for (name, content) in &snapshot.files { write_file(root, name, content)?; }
    write_file(root, ".tug-state.json", &serde_json::to_string(snapshot).map_err(|e| e.to_string())?)?;
    // Only remove previously managed files. Never remove a user's other files.
    if let Some(old) = old { for name in old.files.keys().filter(|n| !snapshot.files.contains_key(*n)) {
        let path = checked(root, name)?;
        if path.exists() { fs::remove_file(path).map_err(|e| e.to_string())?; }
    } }
    Ok(())
}
#[tauri::command]
pub async fn tug_folder_read(app: tauri::AppHandle) -> Result<Option<Snapshot>, String> {
    let root = root(&app)?;
    tauri::async_runtime::spawn_blocking(move || read(&root)).await.map_err(|e| e.to_string())?
}
#[tauri::command]
pub async fn tug_folder_write(app: tauri::AppHandle, snapshot: Snapshot) -> Result<(), String> {
    let root = root(&app)?;
    tauri::async_runtime::spawn_blocking(move || write(&root, &snapshot)).await.map_err(|e| e.to_string())?
}
#[tauri::command]
pub async fn tug_folder_notebooks(app: tauri::AppHandle) -> Result<BTreeMap<String, String>, String> {
    let root = root(&app)?;
    tauri::async_runtime::spawn_blocking(move || {
        Ok(read(&root)?.map(|s| s.files.into_iter().filter(|(n, _)| n.ends_with("/notebook.md")).collect()).unwrap_or_default())
    }).await.map_err(|e| e.to_string())?
}
#[tauri::command]
pub fn tug_folder_reveal(app: tauri::AppHandle) -> Result<(), String> {
    use tauri_plugin_opener::OpenerExt;
    app.opener().open_path(root(&app)?.to_string_lossy().as_ref(), None::<&str>).map_err(|e| e.to_string())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn plain_files_are_verified_and_private_fields_refused() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = Snapshot { values: BTreeMap::new(), files: BTreeMap::from([("Projects/Sunday/notebook.md".into(), "# Project notebook\n".into())]) };
        write(&dir.path().canonicalize().unwrap(), &s).unwrap();
        assert_eq!(read(&dir.path().canonicalize().unwrap()).unwrap().unwrap().files, s.files);
        for secret in [r#"{"account":"me"}"#, r#"{"grant":"approved"}"#, r#"{"text":"password=hunter2"}"#, r#"{"text":"sk-abcdefghijklmnop"}"#] {
            s.values.insert("hb:team-projects:v1".into(), secret.into());
            assert!(write(&dir.path().canonicalize().unwrap(), &s).is_err());
        }
        fn scan(path: &Path) -> String {
            fs::read_dir(path).unwrap().map(|entry| {
                let path = entry.unwrap().path();
                if path.is_dir() { scan(&path) } else { fs::read_to_string(path).unwrap() }
            }).collect::<Vec<_>>().join("\n")
        }
        let all_files = scan(dir.path());
        for forbidden in ["account", "grant", "hunter2", "sk-abcdefghijklmnop"] { assert!(!all_files.contains(forbidden)); }
    }

    #[test]
    fn external_notebooks_are_not_overwritten_and_unmanaged_files_survive() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let s = Snapshot { values: BTreeMap::new(), files: BTreeMap::from([("Projects/Sunday/notebook.md".into(), "# Project notebook\n".into())]) };
        write(&root, &s).unwrap();
        fs::write(root.join("Projects/Sunday/notebook.md"), "External edit").unwrap();
        assert!(write(&root, &s).unwrap_err().contains("changed outside"));
        fs::write(root.join("my-file.txt"), "Keep this").unwrap();
        write(&root, &Snapshot { values: BTreeMap::new(), files: BTreeMap::new() }).unwrap();
        assert!(!root.join("Projects/Sunday/notebook.md").exists());
        assert!(root.join("my-file.txt").exists());
    }
    #[test]
    fn portable_paths_and_symlinks() {
        let dir = tempfile::tempdir().unwrap();
        for bad in ["../escape", "/tmp/escape", "C:\\escape", "Apps/CON/file", "Apps/name./file", "Apps/file?.html", "Apps//file", "Apps/./file"] { assert!(checked(&dir.path().canonicalize().unwrap(), bad).is_err()); }
        assert!(checked(&dir.path().canonicalize().unwrap(), "Apps/Brick breaker/index.html").is_ok());
        #[cfg(unix)] {
            let outside = tempfile::tempdir().unwrap();
            std::os::unix::fs::symlink(outside.path(), dir.path().join("Apps")).unwrap();
            assert!(checked(&dir.path().canonicalize().unwrap(), "Apps/index.html").is_err());
        }
    }
}

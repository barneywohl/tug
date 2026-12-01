//! Tug 0.2.116 (C-export, C2-export): every file the user saves from the app (chat export, workspace archive,
//! recipe, answer page, share pictures, proof) goes through the native save dialog.
//! The webview's anchor download did nothing in the Linux app, so those buttons wrote no file and some said "Saved."
//! Only runs when the user clicks; the user picks the place in the save dialog. Runs off the main thread.
use std::collections::VecDeque;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use tauri::Manager;

const REVEAL_FAILED: &str = "Could not open the export folder.";

/// A reveal can only target a file saved through the native dialog in this session.
#[derive(Default)]
pub struct ExportLocations(Mutex<VecDeque<(String, PathBuf)>>);

impl ExportLocations {
    fn remember(&self, path: PathBuf) -> Option<String> {
        let mut nonce = [0; 16];
        getrandom::getrandom(&mut nonce).ok()?;
        let reveal_id = hex::encode(nonce);
        let mut locations = self.0.lock().ok()?;
        locations.push_front((reveal_id.clone(), path));
        locations.truncate(32);
        Some(reveal_id)
    }

    fn resolve(&self, reveal_id: &str) -> Option<PathBuf> {
        let locations = self.0.lock().ok()?;
        locations.iter().find(|(id, _)| id == reveal_id).map(|(_, path)| path.clone())
    }
}

/// A plain file name for the save dialog: letters, digits, dot, dash and underscore.
/// It keeps an extension from `extensions`, or adds the first one.
pub fn safe_file_name(name: &str, extensions: &[String]) -> String {
    let base: String = name.chars().filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_')).take(100).collect();
    let base = base.trim_start_matches('.').trim_end_matches('.');
    let has_ext = |n: &str| extensions.iter().any(|e| n.to_ascii_lowercase().ends_with(&format!(".{}", e.to_ascii_lowercase())));
    let base = if base.is_empty() || extensions.iter().any(|e| base.eq_ignore_ascii_case(e)) { "file" } else { base };
    match extensions.first() {
        Some(ext) if !has_ext(base) => format!("{base}.{ext}"),
        _ => base.to_string(),
    }
}

/// Kept for the chat tests: Markdown names.
#[cfg(test)]
pub fn markdown_file_name(name: &str) -> String {
    let named = name.chars().any(|c| c.is_ascii_alphanumeric());
    if named { safe_file_name(name, &["md".to_string()]) } else { "chat.md".into() }
}

fn plain_error(e: &std::io::Error) -> String {
    use std::io::ErrorKind::*;
    match e.kind() {
        PermissionDenied => "Could not save the file. This folder does not allow it. Choose another folder.".into(),
        StorageFull | QuotaExceeded => "Could not save the file. The disk is full. Free some space or choose another place.".into(),
        ReadOnlyFilesystem => "Could not save the file. This place is read-only. Choose another folder.".into(),
        NotFound => "Could not save the file. The folder was not found. Choose another folder.".into(),
        _ => format!("Could not save the file. {e}"),
    }
}

/// Write next to the chosen path first, then move it into place. A new file gets normal permissions (rw-r--r--);
/// a replaced file keeps the permissions it had.
pub fn write_file(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let parent = path.parent().filter(|p| !p.as_os_str().is_empty()).ok_or("Could not save the file. Choose a folder.")?;
    let mut temp = tempfile::NamedTempFile::new_in(parent).map_err(|e| plain_error(&e))?;
    temp.write_all(bytes).and_then(|_| temp.as_file().sync_all()).map_err(|e| plain_error(&e))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(path).map(|m| m.permissions().mode() & 0o7777).unwrap_or(0o644);
        temp.as_file().set_permissions(std::fs::Permissions::from_mode(mode)).map_err(|e| plain_error(&e))?;
    }
    temp.persist(path).map_err(|e| plain_error(&e.error))?;
    Ok(())
}

#[cfg(test)]
pub fn write_markdown(path: &Path, body: &str) -> Result<(), String> {
    write_file(path, &checked_text_export(body.as_bytes())?)
}

/// Opens the native save dialog (starting in Downloads) and writes the file. None = the user canceled.
pub async fn save_with_dialog(app: tauri::AppHandle, file_name: String, title: String, filter: Option<(String, Vec<String>)>, bytes: Vec<u8>) -> Result<Option<String>, String> {
    save_to_path(app, file_name, title, filter, bytes).await
        .map(|chosen| chosen.map(|path| path.to_string_lossy().into_owned()))
}

async fn save_to_path(app: tauri::AppHandle, file_name: String, title: String, filter: Option<(String, Vec<String>)>, bytes: Vec<u8>) -> Result<Option<PathBuf>, String> {
    let extensions = filter.as_ref().map(|f| f.1.clone()).unwrap_or_default();
    let name = safe_file_name(&file_name, &extensions);
    let title: String = title.chars().filter(|c| !c.is_control()).take(60).collect();
    tauri::async_runtime::spawn_blocking(move || {
        use tauri_plugin_dialog::DialogExt;
        let mut picker = app.dialog().file().set_title(if title.is_empty() { "Save file".to_string() } else { title }).set_file_name(&name);
        if let Some((label, exts)) = &filter {
            let exts: Vec<&str> = exts.iter().map(String::as_str).collect();
            if !exts.is_empty() { picker = picker.add_filter(label, &exts); }
        }
        #[cfg(target_os = "linux")]
        let picker = match crate::paths::linux_downloads_dir() { Some(p) => picker.set_directory(p), None => picker };
        #[cfg(not(target_os = "linux"))]
        let picker = match app.path().download_dir() { Ok(p) => picker.set_directory(p), Err(_) => picker };
        let Some(chosen) = picker.blocking_save_file() else { return Ok(None) };
        let path = chosen.into_path().map_err(|e| format!("Could not save the file. {e}"))?;
        write_file(&path, &bytes)?;
        Ok(Some(path))
    })
    .await
    .map_err(|e| format!("Could not save the file. {e}"))?
}

fn checked_text_export(bytes: &[u8]) -> Result<Vec<u8>, String> {
    if let Ok(text) = std::str::from_utf8(bytes) {
        if crate::diagnostics::redact_serialized_text(text) != text {
            return Err("Remove passwords or other secrets before exporting.".into());
        }
    }
    Ok(bytes.to_vec())
}

#[derive(serde::Serialize)]
#[serde(untagged)]
pub enum SavedFile {
    Path(String),
    #[serde(rename_all = "camelCase")]
    Revealable { path: String, reveal_id: String },
}

/// Generic save for the web side: text or bytes, a file name, a dialog title and one filter.
#[tauri::command]
pub async fn save_file_native(app: tauri::AppHandle, file_name: String, title: Option<String>, filter_name: Option<String>, extensions: Option<Vec<String>>, text: Option<String>, bytes: Option<Vec<u8>>, offer_reveal: Option<bool>) -> Result<Option<SavedFile>, String> {
    let data = match (text, bytes) {
        (Some(t), None) => checked_text_export(t.as_bytes())?,
        (None, Some(b)) => checked_text_export(&b)?,
        _ => return Err("Could not save the file. Nothing to save.".into()),
    };
    let filter = extensions.filter(|e| !e.is_empty()).map(|e| (filter_name.unwrap_or_else(|| "File".into()), e));
    let Some(chosen) = save_to_path(app.clone(), file_name, title.unwrap_or_default(), filter, data).await? else { return Ok(None) };
    let path = chosen.to_string_lossy().into_owned();
    if offer_reveal == Some(true) {
        if let Some(reveal_id) = app.state::<ExportLocations>().remember(chosen) {
            return Ok(Some(SavedFile::Revealable { path, reveal_id }));
        }
    }
    Ok(Some(SavedFile::Path(path)))
}

fn reveal_or_open_folder(
    path: &Path,
    reveal: impl FnOnce(&Path) -> bool,
    open_folder: impl FnOnce(&Path) -> bool,
) -> Result<(), &'static str> {
    // An export may have been moved or replaced since saving. Open its original directory in that case.
    if path.symlink_metadata().is_ok_and(|metadata| metadata.is_file()) && reveal(path) {
        return Ok(());
    }
    let folder = path.parent().filter(|parent| parent.is_absolute() && parent.is_dir()).ok_or(REVEAL_FAILED)?;
    if open_folder(folder) { Ok(()) } else { Err(REVEAL_FAILED) }
}

#[cfg(target_os = "windows")]
fn reveal_export_file(file: &Path) -> bool {
    use std::{os::windows::ffi::OsStrExt, ptr::null};
    use windows_sys::Win32::{
        System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED},
        UI::Shell::{ILCreateFromPathW, ILFree, SHOpenFolderAndSelectItems},
    };

    let wide: Vec<u16> = file.as_os_str().encode_wide().chain([0]).collect();
    // SAFETY: the path is NUL-terminated and every successful COM init and allocated PIDL is released here.
    unsafe {
        if CoInitializeEx(null(), COINIT_APARTMENTTHREADED as u32) < 0 {
            return false;
        }
        let item = ILCreateFromPathW(wide.as_ptr());
        let opened = if item.is_null() {
            false
        } else {
            // Zero children tells the Shell to reveal this absolute item in its parent.
            let result = SHOpenFolderAndSelectItems(item, 0, null(), 0);
            ILFree(item);
            result == 0
        };
        CoUninitialize();
        opened
    }
}

#[cfg(target_os = "macos")]
fn reveal_export_file(file: &Path) -> bool {
    use std::process::{Command, Stdio};
    Command::new("/usr/bin/open")
        .arg("-R")
        .arg(file)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

#[cfg(not(any(target_os = "windows", target_os = "macos")))]
fn reveal_export_file(file: &Path) -> bool {
    tauri_plugin_opener::reveal_item_in_dir(file).is_ok()
}

fn open_export_folder(folder: &Path) -> bool {
    #[cfg(target_os = "linux")]
    {
        use webkit2gtk::gio::{self, prelude::AppInfoExt};
        // GIO reports a missing directory handler or launch failure synchronously.
        gio::AppInfo::default_for_type("inode/directory", false).is_some_and(|handler| {
            handler.launch(&[gio::File::for_path(folder)], None::<&gio::AppLaunchContext>).is_ok()
        })
    }
    #[cfg(not(target_os = "linux"))]
    {
        tauri_plugin_opener::open_path(folder, None::<&str>).is_ok()
    }
}

#[tauri::command]
pub async fn reveal_saved_export(app: tauri::AppHandle, reveal_id: String) -> Result<(), String> {
    let path = app.state::<ExportLocations>().resolve(&reveal_id).ok_or(REVEAL_FAILED)?;
    tauri::async_runtime::spawn_blocking(move || {
        reveal_or_open_folder(&path, reveal_export_file, open_export_folder)
    })
    .await
    .map_err(|_| REVEAL_FAILED)?
    .map_err(String::from)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reveal_uses_exact_saved_path_and_falls_back_to_its_folder() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("My Exports 面談");
        std::fs::create_dir(&folder).unwrap();
        let path = folder.join("résumé.md");
        write_markdown(&path, "# Synthetic export\n").unwrap();

        let locations = ExportLocations::default();
        let reveal_id = locations.remember(path.clone()).unwrap();
        assert_eq!(locations.resolve(&reveal_id), Some(path.clone()));
        assert!(locations.resolve(path.to_str().unwrap()).is_none());
        assert!(ExportLocations::default().resolve(&reveal_id).is_none());
        let path_label = path.to_string_lossy().into_owned();
        assert_eq!(
            serde_json::to_value(SavedFile::Revealable { path: path_label.clone(), reveal_id: reveal_id.clone() }).unwrap(),
            serde_json::json!({ "path": path_label, "revealId": reveal_id })
        );
        assert_eq!(serde_json::to_value(SavedFile::Path(path_label.clone())).unwrap(), path_label);

        assert_eq!(reveal_or_open_folder(&path, |file| {
            assert_eq!(file, path);
            true
        }, |_| panic!("no fallback after reveal")), Ok(()));
        assert_eq!(reveal_or_open_folder(&path, |_| false, |parent| {
            assert_eq!(parent, folder);
            true
        }), Ok(()));
        assert_eq!(reveal_or_open_folder(&path, |_| false, |_| false), Err(REVEAL_FAILED));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "# Synthetic export\n");

        std::fs::remove_file(&path).unwrap();
        assert_eq!(reveal_or_open_folder(&path, |_| panic!("missing file"), |parent| {
            assert_eq!(parent, folder);
            true
        }), Ok(()));
        std::fs::remove_dir(&folder).unwrap();
        assert_eq!(reveal_or_open_folder(&path, |_| false, |_| panic!("missing folder")), Err(REVEAL_FAILED));
    }

    #[test]
    fn chat_export_writes_the_markdown_file_and_names_it_plainly() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("tug-chat-1.md");
        write_markdown(&path, "# Bricks\n\n**You:**\n\nwhy are bricks red\n").unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "# Bricks\n\n**You:**\n\nwhy are bricks red\n");
        // Overwrite (the user confirmed Replace in the dialog) keeps only the new text.
        write_markdown(&path, "new\n").unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "new\n");
        let err = write_markdown(&dir.path().join("missing/x.md"), "x").unwrap_err();
        assert!(err.starts_with("Could not save the file."), "{err}");
        assert_eq!(markdown_file_name("tug-chat-abc.md"), "tug-chat-abc.md");
        assert_eq!(markdown_file_name("../../etc/passwd"), "etcpasswd.md");
        assert_eq!(markdown_file_name(""), "chat.md");
        assert_eq!(markdown_file_name("a b/c"), "abc.md");
    }

    #[test]
    fn saved_files_get_plain_names_normal_permissions_and_plain_errors() {
        let png = vec!["png".to_string()];
        assert_eq!(safe_file_name("its-day-2026-11-28.png", &png), "its-day-2026-11-28.png");
        assert_eq!(safe_file_name("card", &png), "card.png");
        assert_eq!(safe_file_name("x.tug-recipe.json", &["json".to_string()]), "x.tug-recipe.json");
        assert_eq!(safe_file_name("page.HTML", &["html".to_string()]), "page.HTML");
        assert_eq!(safe_file_name("/", &png), "file.png");
        assert_eq!(safe_file_name("notes.txt", &[]), "notes.txt");
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.png");
        write_file(&path, &[137, 80, 78, 71]).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), vec![137, 80, 78, 71]);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o644);
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
            write_file(&path, b"again").unwrap();
            assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        }
        let denied = std::io::Error::from(std::io::ErrorKind::PermissionDenied);
        assert_eq!(plain_error(&denied), "Could not save the file. This folder does not allow it. Choose another folder.");
        assert!(!plain_error(&denied).contains("os error"));
    }
}

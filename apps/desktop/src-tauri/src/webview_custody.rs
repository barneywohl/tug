//! Retire the engine's old files before creating a new WebView. Browser
//! storage APIs can leave old values in database pages, journals and logs.
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::{self, Read},
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
};
use tauri::{Manager, WebviewUrl, WebviewWindow, WebviewWindowBuilder};

mod settings;

const PAGE: &str = "webview-custody-upgrade.html";
const RECEIPT: &str = "hb:webview-custody:118";
const JOURNAL: &str = "webview-custody-118.json";
const CAPTURE: &str = r#"(() => {
    const storage = window.localStorage;
    return Array.from({length: storage.length}, (_, i) => {
        const key = storage.key(i);
        return [key, storage.getItem(key)];
    });
})()"#;
const FAILURE: &str =
    "Tug could not finish updating local preferences. Close Tug and reopen it to retry.";

#[derive(Deserialize, Serialize)]
struct Snapshot {
    nonce: String,
    entries: Vec<(String, String)>,
}

#[derive(Deserialize, Serialize)]
#[serde(tag = "phase", rename_all = "snake_case")]
enum Journal {
    Captured {
        snapshot: Snapshot,
        browser: Option<BrowserProcess>,
    },
    Restoring {
        snapshot: Snapshot,
    },
    Complete,
}

#[derive(Deserialize, Serialize)]
struct BrowserProcess {
    pid: u32,
    created: u64,
}

pub struct CaptureOnly;

fn invalid_snapshot() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "Tug could not read its WebView migration records.",
    )
}

fn read_journal(path: &Path) -> io::Result<Option<Journal>> {
    let file = match crate::paths::open_owned(path, false, false) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    serde_json::from_reader(file.take(64 * 1024 * 1024))
        .map(Some)
        .map_err(|_| invalid_snapshot())
}

fn write_journal(path: &Path, journal: &Journal) -> io::Result<()> {
    crate::prefs::write_atomic(path, journal)?;
    #[cfg(unix)]
    fs::File::open(path.parent().ok_or_else(invalid_snapshot)?)?.sync_all()?;
    Ok(())
}

fn sanitized_snapshot(raw: &str) -> io::Result<Snapshot> {
    let entries: Vec<(String, String)> =
        serde_json::from_str(raw).map_err(|_| invalid_snapshot())?;
    let entries = entries
        .into_iter()
        .filter_map(|(key, value)| settings::migrate(key, value))
        .collect();
    Ok(Snapshot {
        nonce: crate::runtime_server::new_token(),
        entries,
    })
}

fn legacy_paths(app: &tauri::AppHandle) -> tauri::Result<Vec<PathBuf>> {
    // Keep this list bound to the default browser store used by the release
    // window and Quick Ask. The native application data can share its parent.
    #[cfg(target_os = "windows")]
    let roots = vec![app.path().app_local_data_dir()?.join("EBWebView")];
    #[cfg(target_os = "linux")]
    let roots = {
        let base = app.path().app_local_data_dir()?;
        // Wry sets both base directories to app_local_data_dir. WebKitGTK
        // has used both separate stores and unified per-origin storage.
        [
            "localstorage",
            "databases",
            "storage",
            "indexeddb",
            "sessionstorage",
            "serviceworkers",
            "CacheStorage",
            "WebKitCache",
            "MediaCache",
            "itp",
            "mediakeys",
            "mediakeyshashsalts",
            "deviceidhashsalts",
            "isolatedsites",
            "resourcemonitorthrottler",
            "AlternativeServices",
            "HSTS",
            "cookies",
            "cookies-journal",
            "cookies-wal",
            "cookies-shm",
            "webkitgtk",
        ]
        .into_iter()
        .map(|name| base.join(name))
        .collect()
    };
    #[cfg(target_os = "macos")]
    let roots = {
        let id = &app.config().identifier;
        let library = app.path().home_dir()?.join("Library");
        vec![
            library.join("WebKit").join(id),
            app.path().app_cache_dir()?.join("WebKit"),
            library.join("HTTPStorages").join(id),
            library
                .join("HTTPStorages")
                .join(format!("{id}.binarycookies")),
            library.join("Cookies").join(format!("{id}.binarycookies")),
        ]
    };
    Ok(roots)
}

fn metadata(path: &Path) -> io::Result<Option<fs::Metadata>> {
    match fs::symlink_metadata(path) {
        Ok(meta) => Ok(Some(meta)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

fn is_link(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return true;
        }
    }
    meta.is_symlink()
}

fn erase(path: &Path) -> io::Result<()> {
    for ancestor in path.ancestors() {
        if metadata(ancestor)?.is_some_and(|meta| is_link(&meta)) {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "Tug's WebView storage path contains a link.",
            ));
        }
    }
    let Some(meta) = metadata(path)? else {
        return Ok(());
    };
    if meta.is_dir() {
        fs::remove_dir_all(path)?;
    } else {
        fs::remove_file(path)?;
    }
    #[cfg(unix)]
    fs::File::open(path.parent().ok_or_else(invalid_snapshot)?)?.sync_all()?;
    Ok(())
}

fn retire(roots: &[PathBuf]) -> io::Result<()> {
    for root in roots {
        erase(root)?;
    }
    for root in roots {
        if metadata(root)?.is_some() {
            return Err(io::Error::other(
                "Tug's old WebView storage is still in use.",
            ));
        }
    }
    Ok(())
}

/// Returns true for the capture-only launch. It opens only the migration
/// document, so no app renderer, helper or Quick Ask window touches old data.
pub fn open_main(app: &tauri::AppHandle, data: &Path) -> Result<bool, Box<dyn std::error::Error>> {
    let mut config = app
        .config()
        .app
        .windows
        .iter()
        .find(|window| window.label == "main")
        .ok_or("Tug's main window configuration is missing.")?
        .clone();
    if tauri::is_dev()
        || app.config().identifier != "xyz.huggingbay.tug-community"
        || config.incognito
        || config.data_directory.is_some()
        || config.data_store_identifier.is_some()
    {
        WebviewWindowBuilder::from_config(app, &config)?.build()?;
        return Ok(false);
    }
    let path = data.join(JOURNAL);
    let state = match read_journal(&path)? {
        Some(Journal::Captured { snapshot, browser }) => {
            wait_for_browser(browser)?;
            retire(&legacy_paths(app)?)?;
            let state = Journal::Restoring { snapshot };
            write_journal(&path, &state)?;
            Some(state)
        }
        Some(state) => Some(state),
        None => {
            let mut found = false;
            for root in legacy_paths(app)? {
                found |= metadata(&root)?.is_some();
            }
            if found {
                None
            } else {
                write_journal(&path, &Journal::Complete)?;
                Some(Journal::Complete)
            }
        }
    };
    if matches!(state, Some(Journal::Complete)) {
        WebviewWindowBuilder::from_config(app, &config)?.build()?;
        return Ok(false);
    }

    config.url = WebviewUrl::App(PAGE.into());
    let capturing = state.is_none();
    if capturing {
        app.manage(CaptureOnly);
        config.visible = true;
    }
    #[cfg(windows)]
    let (scheme, host) = (
        if config.use_https_scheme {
            "https"
        } else {
            "http"
        },
        "tauri.localhost",
    );
    #[cfg(not(windows))]
    let (scheme, host) = ("tauri", "localhost");
    let migration_path = format!("/{PAGE}");
    let started = AtomicBool::new(false);
    WebviewWindowBuilder::from_config(app, &config)?
        .on_page_load(move |window, event| {
            let url = event.url();
            if !matches!(event.event(), tauri::webview::PageLoadEvent::Finished)
                || url.scheme() != scheme
                || url.host_str() != Some(host)
                || url.path() != migration_path
                || started.swap(true, Ordering::AcqRel)
            {
                return;
            }
            match &state {
                None => capture(window, path.clone()),
                Some(Journal::Restoring { snapshot }) => match url.join("./") {
                    Ok(next) => restore(window, &path, snapshot, next),
                    Err(_) => failed(&window),
                },
                _ => failed(&window),
            }
        })
        .build()?;
    Ok(capturing)
}

fn capture(window: WebviewWindow, path: PathBuf) {
    let callback_window = window.clone();
    if window
        .eval_with_callback(CAPTURE, move |raw| {
            let result = sanitized_snapshot(&raw).and_then(|snapshot| {
                let browser = browser_process(&callback_window)?;
                write_journal(&path, &Journal::Captured { snapshot, browser })
            });
            if result.is_err() {
                failed(&callback_window);
                return;
            }
            let app = callback_window.app_handle().clone();
            // The next process owns the purge. Let Tauri clean up its event loop
            // and release the single-instance registration before relaunching.
            app.request_restart();
        })
        .is_err()
    {
        failed(&window);
    }
}

fn restore(window: WebviewWindow, path: &Path, snapshot: &Snapshot, next: tauri::Url) {
    let snapshot = match serde_json::to_string(snapshot) {
        Ok(snapshot) => snapshot,
        Err(_) => return failed(&window),
    };
    let script = format!(
        r#"(() => {{
        const snapshot = {snapshot};
        const store = window.localStorage;
        if (store.getItem("{RECEIPT}") === snapshot.nonce) return "verified";
        for (const [key, value] of snapshot.entries) {{
            if (store.getItem(key) === null) store.setItem(key, value);
        }}
        store.setItem("{RECEIPT}", snapshot.nonce);
        return "restored";
    }})()"#
    );
    let path = path.to_owned();
    let callback_window = window.clone();
    if window
        .eval_with_callback(script, move |result| {
            // Only retire the sanitized checkpoint once a later process reads
            // the receipt back from disk. First-launch readback is in memory.
            let restored = match serde_json::from_str::<String>(&result).as_deref() {
                Ok("verified") => write_journal(&path, &Journal::Complete).is_ok(),
                Ok("restored") => true,
                _ => false,
            };
            if !restored || callback_window.navigate(next.clone()).is_err() {
                failed(&callback_window);
            }
        })
        .is_err()
    {
        failed(&window);
    }
}

fn failed(window: &WebviewWindow) {
    eprintln!("{FAILURE}");
    let _ = window.eval(format!("document.body.textContent = {FAILURE:?}"));
}

#[cfg(not(windows))]
fn browser_process(_: &WebviewWindow) -> io::Result<Option<BrowserProcess>> {
    Ok(None)
}

#[cfg(not(windows))]
fn wait_for_browser(_: Option<BrowserProcess>) -> io::Result<()> {
    Ok(())
}

#[cfg(windows)]
mod windows_browser;
#[cfg(windows)]
use windows_browser::{browser_process, wait_for_browser};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn captured_checkpoint_contains_only_sanitized_entries() {
        let marker = "fixture-native-custody-118";
        let text = format!("My password is {marker}");
        let raw = serde_json::json!([
            ["hb:desktop:appearance", "dark"],
            [
                "hb:conductor:prefs:v1",
                serde_json::json!({ "notes": [text], "password": marker }).to_string()
            ],
            ["password", marker],
            ["hb:old:password", marker],
            ["hb:old:unclassified", marker],
            ["hb:ask-history:v1", marker],
            ["hb:theme", marker],
            ["tug:app-data:1:password", marker],
            [text, "discard this key"],
            [RECEIPT, "old"],
        ]);
        let snapshot = sanitized_snapshot(&raw.to_string()).unwrap();
        assert_eq!(snapshot.entries.len(), 2);
        assert_eq!(
            snapshot.entries[0],
            ("hb:desktop:appearance".into(), "dark".into())
        );
        assert!(!snapshot.entries[1].1.contains(marker));
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().canonicalize().unwrap().join(JOURNAL);
        write_journal(
            &path,
            &Journal::Captured {
                snapshot,
                browser: None,
            },
        )
        .unwrap();
        assert!(!fs::read_to_string(&path).unwrap().contains(marker));
        assert!(matches!(
            read_journal(&path).unwrap(),
            Some(Journal::Captured { .. })
        ));
    }

    #[test]
    fn retirement_removes_active_and_stale_files_and_is_repeatable() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path().canonicalize().unwrap();
        let roots = [base.join("EBWebView"), base.join("WebKit")];
        for root in &roots {
            for folder in ["Local Storage", "IndexedDB", "Session Storage"] {
                let folder = root.join(folder);
                fs::create_dir_all(&folder).unwrap();
                for file in [
                    "000001.ldb",
                    "000002.log",
                    "MANIFEST-000003",
                    "db.sqlite-wal",
                ] {
                    fs::write(folder.join(file), "fixture-native-custody-118").unwrap();
                }
            }
        }
        let prefs = base.join("prefs.json");
        fs::write(&prefs, b"unrelated native settings").unwrap();
        retire(&roots).unwrap();
        retire(&roots).unwrap();
        assert_eq!(fs::read_dir(base).unwrap().count(), 1);
        assert_eq!(fs::read(prefs).unwrap(), b"unrelated native settings");
    }

    #[test]
    fn preserves_approval_frequency_and_pending_command_identity() {
        let marker = "fixture-native-custody-118";
        let raw = serde_json::json!([
            ["hb:tug-autonomy", "each-step"],
            ["hb:tug-messages:revoke-pending", "1"],
            ["hb:tug-takeover-sent:v1", "[\"notification-42\"]"],
            ["hb:always-on:v1", serde_json::json!({
                "pending": [{"commandId": "command-42", "prompt": "Summarize this", "at": 42, "password": marker}],
                "tasks": [], "files": {}, "unverified": {}, "seenAt": 0, "legacy": marker
            }).to_string()],
        ]);
        let snapshot = sanitized_snapshot(&raw.to_string()).unwrap();
        let settings: std::collections::HashMap<_, _> = snapshot.entries.into_iter().collect();
        assert_eq!(settings["hb:tug-autonomy"], "each-step");
        assert_eq!(settings["hb:tug-messages:revoke-pending"], "1");
        assert_eq!(settings["hb:tug-takeover-sent:v1"], "[\"notification-42\"]");
        let queue: serde_json::Value = serde_json::from_str(&settings["hb:always-on:v1"]).unwrap();
        assert_eq!(queue["pending"][0]["commandId"], "command-42");
        assert_eq!(queue["pending"][0]["prompt"], "Summarize this");
        assert!(!queue.to_string().contains(marker));
    }

    #[cfg(unix)]
    #[test]
    fn retirement_refuses_linked_profile_roots() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path().canonicalize().unwrap();
        let other = base.join("other");
        fs::create_dir(&other).unwrap();
        fs::write(other.join("settings"), b"keep").unwrap();
        let link = base.join("linked");
        std::os::unix::fs::symlink(&other, &link).unwrap();
        assert!(retire(&[link]).is_err());
        assert_eq!(fs::read(other.join("settings")).unwrap(), b"keep");
    }
}

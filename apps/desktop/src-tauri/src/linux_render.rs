//! Linux: a readable window when the GPU/EGL stack cannot draw.
//!
//! WebKitGTK draws the page in a separate web process. On machines with no
//! usable GPU (virtual machines, remote desktops, some NVIDIA/Wayland setups)
//! that process can abort while creating its EGL display, which used to leave
//! a blank white window and no explanation.
//!
//! 1. Before the webview starts: software rendering is switched on when the
//!    person asked for it (`HB_SOFTWARE_RENDER=1`), when an earlier launch on
//!    this machine needed it (marker file), or when there is no GPU render node
//!    at all (`/dev/dri/renderD*`), where hardware drawing cannot work anyway.
//!    Variables the person already set are never overridden.
//! 2. If the web process still crashes shortly after launch, the app switches
//!    to software rendering, remembers that, and reloads once.
//! 3. If it crashes again in software mode, the app shows a native dialog that
//!    says what to install, instead of a blank window.

use std::path::{Path, PathBuf};
use std::time::Duration;

/// Environment for WebKitGTK software drawing. Each is a documented
/// WebKitGTK/Mesa switch; none changes what the app sends or stores.
pub const SOFTWARE_ENV: [(&str, &str); 3] = [
    ("WEBKIT_DISABLE_DMABUF_RENDERER", "1"),
    ("WEBKIT_DISABLE_COMPOSITING_MODE", "1"),
    ("LIBGL_ALWAYS_SOFTWARE", "1"),
];

pub const MARKER_FILE: &str = "software-render.json";

/// A web-process crash this soon after start is a drawing failure, not a
/// later renderer crash (those keep the existing reload behaviour).
pub const STARTUP_WINDOW: Duration = Duration::from_secs(60);

pub const NO_GRAPHICS_TITLE: &str = "The Hugging Bay can’t draw its window";
pub const NO_GRAPHICS_MESSAGE: &str = "This computer’s graphics libraries did not start, even in software mode, so the window would stay blank.\n\nInstall the Mesa graphics libraries, then open the app again. On Ubuntu or Debian:\n\n    sudo apt install libegl1 libegl-mesa0 libgl1-mesa-dri\n\nOn Fedora: sudo dnf install mesa-libEGL mesa-dri-drivers";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SoftwareReason {
    Requested,
    RememberedCrash,
    NoRenderNode,
}

/// Decide, before the webview exists, whether to draw in software.
pub fn software_reason(requested: bool, marker_exists: bool, has_render_node: bool) -> Option<SoftwareReason> {
    if requested {
        Some(SoftwareReason::Requested)
    } else if marker_exists {
        Some(SoftwareReason::RememberedCrash)
    } else if !has_render_node {
        Some(SoftwareReason::NoRenderNode)
    } else {
        None
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CrashAction {
    /// Not a startup drawing failure; leave it to the normal behaviour.
    Ignore,
    /// Switch to software drawing, remember it, reload once.
    SwitchToSoftware,
    /// Software drawing failed too: explain what to install.
    Explain,
}

pub fn crash_action(crashed: bool, uptime: Duration, software: bool) -> CrashAction {
    if !crashed || uptime > STARTUP_WINDOW {
        CrashAction::Ignore
    } else if software {
        CrashAction::Explain
    } else {
        CrashAction::SwitchToSoftware
    }
}

/// `$XDG_DATA_HOME/<id>` or `~/.local/share/<id>`: the same folder Tauri uses
/// for app data on Linux, resolved before Tauri starts.
pub fn data_dir_from(xdg_data_home: Option<PathBuf>, home: Option<PathBuf>, id: &str) -> Option<PathBuf> {
    let base = xdg_data_home.filter(|p| p.is_absolute())
        .or_else(|| home.map(|h| h.join(".local").join("share")))?;
    Some(base.join(id))
}

pub fn has_render_node(dri: &Path) -> bool {
    std::fs::read_dir(dri).map(|rows| rows.flatten().any(|row| row.file_name().to_string_lossy().starts_with("renderD")))
        .unwrap_or(false)
}

pub fn remember(data: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(data)?;
    crate::prefs::write_atomic(&data.join(MARKER_FILE), &serde_json::json!({ "softwareRender": true }))
}

#[cfg(target_os = "linux")]
mod imp {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::OnceLock;
    use std::time::Instant;

    static STARTED: OnceLock<Instant> = OnceLock::new();
    static SOFTWARE: AtomicBool = AtomicBool::new(false);

    fn data_dir() -> Option<PathBuf> {
        data_dir_from(std::env::var_os("XDG_DATA_HOME").map(PathBuf::from),
            std::env::var_os("HOME").map(PathBuf::from), crate::linux_identity::APPLICATION_ID)
    }

    fn apply_software_env() {
        for (key, value) in SOFTWARE_ENV {
            if std::env::var_os(key).is_none() {
                std::env::set_var(key, value);
            }
        }
        SOFTWARE.store(true, Ordering::SeqCst);
    }

    /// Call at process entry, before GTK/WebKit start (single-threaded).
    pub fn prepare_before_webview() {
        STARTED.get_or_init(Instant::now);
        let requested = std::env::var("HB_SOFTWARE_RENDER").map(|v| v == "1").unwrap_or(false);
        let marker = data_dir().map(|d| d.join(MARKER_FILE).is_file()).unwrap_or(false);
        if let Some(reason) = software_reason(requested, marker, has_render_node(Path::new("/dev/dri"))) {
            eprintln!("software rendering: {reason:?}");
            apply_software_env();
        }
    }

    /// Watch the main webview's web process for a startup drawing failure.
    pub fn watch(app: &tauri::AppHandle) {
        use tauri::Manager;
        use webkit2gtk::{HardwareAccelerationPolicy, SettingsExt, WebProcessTerminationReason, WebViewExt};
        let Some(window) = app.get_webview_window("main") else { return };
        let handle = app.clone();
        let _ = window.with_webview(move |platform| {
            let webview = platform.inner();
            webview.connect_web_process_terminated(move |view, reason| {
                let uptime = STARTED.get().map(|t| t.elapsed()).unwrap_or_default();
                let crashed = matches!(reason, WebProcessTerminationReason::Crashed);
                match crash_action(crashed, uptime, SOFTWARE.load(Ordering::SeqCst)) {
                    CrashAction::Ignore => {}
                    CrashAction::SwitchToSoftware => {
                        eprintln!("web process crashed at startup; switching to software rendering");
                        if let Some(dir) = data_dir() { let _ = remember(&dir); }
                        // The next web process inherits this environment.
                        apply_software_env();
                        if let Some(settings) = WebViewExt::settings(view) {
                            settings.set_hardware_acceleration_policy(HardwareAccelerationPolicy::Never);
                        }
                        view.reload();
                    }
                    CrashAction::Explain => {
                        use tauri_plugin_dialog::{DialogExt, MessageDialogKind};
                        let exit = handle.clone();
                        handle.dialog().message(NO_GRAPHICS_MESSAGE).title(NO_GRAPHICS_TITLE)
                            .kind(MessageDialogKind::Error)
                            .show(move |_| exit.exit(1));
                    }
                }
            });
        });
    }
}

#[cfg(target_os = "linux")]
pub use imp::{prepare_before_webview, watch};

#[cfg(not(target_os = "linux"))]
pub fn prepare_before_webview() {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn software_only_when_asked_remembered_or_no_gpu_node() {
        assert_eq!(software_reason(false, false, true), None);
        assert_eq!(software_reason(true, false, true), Some(SoftwareReason::Requested));
        assert_eq!(software_reason(false, true, true), Some(SoftwareReason::RememberedCrash));
        assert_eq!(software_reason(false, false, false), Some(SoftwareReason::NoRenderNode));
    }

    #[test]
    fn startup_crash_switches_once_then_explains() {
        let early = Duration::from_secs(3);
        assert_eq!(crash_action(true, early, false), CrashAction::SwitchToSoftware);
        assert_eq!(crash_action(true, early, true), CrashAction::Explain);
        assert_eq!(crash_action(true, STARTUP_WINDOW + Duration::from_secs(1), false), CrashAction::Ignore);
        assert_eq!(crash_action(false, early, false), CrashAction::Ignore);
    }

    #[test]
    fn data_dir_matches_tauri_linux_layout() {
        let id = "xyz.huggingbay.desktop";
        assert_eq!(data_dir_from(None, Some("/home/a".into()), id), Some(PathBuf::from("/home/a/.local/share/xyz.huggingbay.desktop")));
        assert_eq!(data_dir_from(Some("/x".into()), Some("/home/a".into()), id), Some(PathBuf::from("/x/xyz.huggingbay.desktop")));
        assert_eq!(data_dir_from(Some("rel".into()), Some("/home/a".into()), id), Some(PathBuf::from("/home/a/.local/share/xyz.huggingbay.desktop")));
        assert_eq!(data_dir_from(None, None, id), None);
    }

    #[test]
    fn render_node_detection_and_marker() {
        let t = tempfile::tempdir().unwrap();
        assert!(!has_render_node(t.path()));
        std::fs::write(t.path().join("card0"), b"").unwrap();
        assert!(!has_render_node(t.path()));
        std::fs::write(t.path().join("renderD128"), b"").unwrap();
        assert!(has_render_node(t.path()));
        assert!(!has_render_node(&t.path().join("missing")));
        let data = t.path().join("data");
        remember(&data).unwrap();
        assert!(data.join(MARKER_FILE).is_file());
    }

    #[test]
    fn message_names_packages_to_install() {
        assert!(NO_GRAPHICS_MESSAGE.contains("libegl-mesa0"));
        assert!(NO_GRAPHICS_MESSAGE.contains("mesa-dri-drivers"));
    }
}

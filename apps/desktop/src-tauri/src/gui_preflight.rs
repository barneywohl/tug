//! Linux GUI entry checks that run before GTK starts.
//!
//! GTK cannot start without a display, and tao turns that into a panic; the
//! release profile aborts on panic. On servers and agent VMs (no X11/Wayland)
//! `hugging-bay-desktop --help` therefore printed a Rust panic and a core-dump
//! style exit. These checks answer `--help` / `--version` without GTK, and when
//! no display can be reached they say so in words and point at the
//! display-free companion (`hbay-desktop`, or the AppImage's `--headless`).
//!
//! The display probe only connects to the display socket; it never sends
//! anything. `HB_SKIP_DISPLAY_CHECK=1` bypasses it for unusual setups.

use std::path::{Path, PathBuf};
use std::time::Duration;

pub const NO_DISPLAY_EXIT: i32 = 2;

pub fn gui_help() -> String {
    format!(
        "The Hugging Bay {version} (desktop app)

Usage:
  hugging-bay-desktop                 open the app window (needs a graphical display)
  hugging-bay-desktop hbay://...      open a Hugging Bay model link in the app
  hugging-bay-desktop --headless ...  same as hbay-desktop (catalog, download, prompt)
  hugging-bay-desktop --help | --version

No display (servers, SSH sessions, agent VMs)? Use the display-free companion:
  hbay-desktop catalog qwen3
  hbay-desktop download ARTIFACT_ID
  hbay-desktop prompt MODEL.gguf --sha256 SHA --prompt \"Hello\"
From the AppImage (no FUSE or desktop libraries needed):
  ./The.Hugging.Bay_{version}_amd64.AppImage --appimage-extract-and-run --headless catalog qwen3",
        version = env!("CARGO_PKG_VERSION")
    )
}

pub fn no_display_message() -> String {
    format!(
        "The Hugging Bay: no graphical display was found, so the app window cannot open.
DISPLAY and WAYLAND_DISPLAY are unset or point at a display that is not running.

On a server, over SSH or on an agent VM, use the display-free companion instead:
  hbay-desktop catalog qwen3
  ./The.Hugging.Bay_{version}_amd64.AppImage --appimage-extract-and-run --headless catalog qwen3
Run `hugging-bay-desktop --help` for all commands. Set HB_SKIP_DISPLAY_CHECK=1 to start the window anyway.",
        version = env!("CARGO_PKG_VERSION")
    )
}

/// What `main` should do before GTK starts.
#[derive(Debug, PartialEq, Eq)]
pub enum Preflight {
    /// Start the GUI as before.
    Continue,
    /// Print `stdout` / `stderr` and exit with `code`; GTK is never touched.
    Exit { code: i32, stdout: String, stderr: String },
}

/// Environment the decision depends on (injected for tests).
#[derive(Debug, Default, Clone)]
pub struct DisplayEnv {
    pub display: Option<String>,
    pub wayland_display: Option<String>,
    pub xdg_runtime_dir: Option<String>,
    pub skip_check: bool,
}

impl DisplayEnv {
    pub fn from_process() -> Self {
        let get = |k: &str| std::env::var(k).ok().filter(|v| !v.trim().is_empty());
        DisplayEnv {
            display: get("DISPLAY"),
            wayland_display: get("WAYLAND_DISPLAY"),
            xdg_runtime_dir: get("XDG_RUNTIME_DIR"),
            skip_check: get("HB_SKIP_DISPLAY_CHECK").as_deref() == Some("1"),
        }
    }
}

/// Where a display server would be listening.
#[derive(Debug, PartialEq, Eq, Clone)]
pub enum DisplayTarget {
    /// Filesystem socket, plus the Linux abstract name X servers also bind.
    Unix { path: PathBuf, abstract_name: Option<String> },
    Tcp { host: String, port: u16 },
}

/// Parse an X11 `DISPLAY` value: `:0`, `:1.0`, `unix:0`, `localhost:10.0`,
/// `host:0`, or an absolute socket path. `None` = format not understood
/// (callers then let GTK decide rather than blocking a valid setup).
pub fn x11_target(display: &str) -> Option<DisplayTarget> {
    let display = display.trim();
    if display.starts_with('/') {
        return Some(DisplayTarget::Unix { path: PathBuf::from(display), abstract_name: None });
    }
    let (host, rest) = display.rsplit_once(':')?;
    let number: u16 = rest.split('.').next()?.parse().ok()?;
    if host.is_empty() || host == "unix" {
        let path = PathBuf::from(format!("/tmp/.X11-unix/X{number}"));
        let abstract_name = Some(path.to_string_lossy().into_owned());
        return Some(DisplayTarget::Unix { path, abstract_name });
    }
    let port = 6000u16.checked_add(number)?;
    let host = host.trim_start_matches('[').trim_end_matches(']').to_string();
    Some(DisplayTarget::Tcp { host, port })
}

pub fn wayland_target(wayland_display: &str, xdg_runtime_dir: Option<&str>) -> Option<DisplayTarget> {
    let p = Path::new(wayland_display);
    let path = if p.is_absolute() { p.to_path_buf() } else { Path::new(xdg_runtime_dir?).join(p) };
    Some(DisplayTarget::Unix { path, abstract_name: None })
}

/// Can a client connect to this display socket right now?
pub fn reachable(target: &DisplayTarget) -> bool {
    match target {
        DisplayTarget::Unix { path, abstract_name } => {
            #[cfg(unix)]
            {
                if std::os::unix::net::UnixStream::connect(path).is_ok() {
                    return true;
                }
                #[cfg(target_os = "linux")]
                if let Some(name) = abstract_name {
                    use std::os::linux::net::SocketAddrExt;
                    if let Ok(addr) = std::os::unix::net::SocketAddr::from_abstract_name(name.as_bytes()) {
                        if std::os::unix::net::UnixStream::connect_addr(&addr).is_ok() {
                            return true;
                        }
                    }
                }
                let _ = abstract_name;
                false
            }
            #[cfg(not(unix))]
            {
                let _ = (path, abstract_name);
                true
            }
        }
        DisplayTarget::Tcp { host, port } => {
            use std::net::ToSocketAddrs;
            let Ok(addrs) = (host.as_str(), *port).to_socket_addrs() else { return false };
            addrs
                .into_iter()
                .any(|a| std::net::TcpStream::connect_timeout(&a, Duration::from_secs(2)).is_ok())
        }
    }
}

/// Decide before GTK starts. `probe` reports whether a display target answers.
pub fn decide(first_arg: Option<&str>, env: &DisplayEnv, probe: impl Fn(&DisplayTarget) -> bool) -> Preflight {
    match first_arg {
        Some("--help") | Some("-h") | Some("help") => {
            return Preflight::Exit { code: 0, stdout: gui_help(), stderr: String::new() }
        }
        Some("--version") | Some("-V") => {
            return Preflight::Exit {
                code: 0,
                stdout: format!("The Hugging Bay {}", env!("CARGO_PKG_VERSION")),
                stderr: String::new(),
            }
        }
        _ => {}
    }
    if env.skip_check {
        return Preflight::Continue;
    }
    let mut targets = Vec::new();
    if let Some(w) = env.wayland_display.as_deref() {
        match wayland_target(w, env.xdg_runtime_dir.as_deref()) {
            Some(t) => targets.push(t),
            None => return Preflight::Continue, // cannot locate it; let GTK try
        }
    }
    if let Some(d) = env.display.as_deref() {
        match x11_target(d) {
            Some(t) => targets.push(t),
            None => return Preflight::Continue, // unfamiliar format; let GTK try
        }
    }
    if targets.iter().any(|t| probe(t)) {
        return Preflight::Continue;
    }
    Preflight::Exit { code: NO_DISPLAY_EXIT, stdout: String::new(), stderr: no_display_message() }
}

/// Last line of defence: if GTK still fails to start (for example a display
/// that accepts connections but refuses this client), print the same plain
/// explanation instead of only a Rust panic before the process aborts.
pub fn install_gtk_panic_hint() {
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let payload = info
            .payload()
            .downcast_ref::<String>()
            .map(String::as_str)
            .or_else(|| info.payload().downcast_ref::<&str>().copied())
            .unwrap_or("");
        if is_gtk_init_failure(payload) {
            eprintln!("{}", no_display_message());
        } else {
            default_hook(info);
        }
    }));
}

pub fn is_gtk_init_failure(panic_message: &str) -> bool {
    let m = panic_message.to_ascii_lowercase();
    m.contains("failed to initialize gtk")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env(display: Option<&str>, wayland: Option<&str>) -> DisplayEnv {
        DisplayEnv {
            display: display.map(str::to_owned),
            wayland_display: wayland.map(str::to_owned),
            xdg_runtime_dir: Some("/run/user/1000".into()),
            skip_check: false,
        }
    }

    #[test]
    fn help_and_version_never_need_a_display() {
        for arg in ["--help", "-h", "help"] {
            match decide(Some(arg), &env(None, None), |_| panic!("help must not probe")) {
                Preflight::Exit { code: 0, stdout, .. } => {
                    assert!(stdout.contains("hbay-desktop catalog"), "{stdout}");
                    assert!(stdout.contains("--appimage-extract-and-run --headless"), "{stdout}");
                }
                other => panic!("{arg}: {other:?}"),
            }
        }
        match decide(Some("--version"), &env(None, None), |_| false) {
            Preflight::Exit { code: 0, stdout, .. } => assert!(stdout.contains(env!("CARGO_PKG_VERSION"))),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn no_display_variables_exit_with_a_plain_message() {
        match decide(None, &env(None, None), |_| true) {
            Preflight::Exit { code, stderr, stdout } => {
                assert_eq!(code, NO_DISPLAY_EXIT);
                assert!(stdout.is_empty());
                assert!(stderr.contains("no graphical display"), "{stderr}");
                assert!(stderr.contains("hbay-desktop catalog"), "{stderr}");
                assert!(!stderr.to_lowercase().contains("panic"));
            }
            other => panic!("{other:?}"),
        }
        // Deep links get the same answer instead of a GTK abort.
        assert!(matches!(decide(Some("hbay://model/x"), &env(None, None), |_| true), Preflight::Exit { code: NO_DISPLAY_EXIT, .. }));
    }

    #[test]
    fn a_dead_display_exits_and_a_live_one_continues() {
        assert!(matches!(decide(None, &env(Some(":5"), None), |_| false), Preflight::Exit { code: NO_DISPLAY_EXIT, .. }));
        assert_eq!(decide(None, &env(Some(":0"), None), |_| true), Preflight::Continue);
        // Either display answering is enough.
        let probe = |t: &DisplayTarget| matches!(t, DisplayTarget::Unix { path, .. } if path.ends_with("wayland-0"));
        assert_eq!(decide(None, &env(Some(":9"), Some("wayland-0")), probe), Preflight::Continue);
    }

    #[test]
    fn unfamiliar_values_and_the_override_never_block_the_window() {
        assert_eq!(decide(None, &env(Some("weird-value"), None), |_| false), Preflight::Continue);
        let mut e = env(None, None);
        e.skip_check = true;
        assert_eq!(decide(None, &e, |_| false), Preflight::Continue);
        // Relative WAYLAND_DISPLAY without XDG_RUNTIME_DIR: cannot locate, let GTK try.
        let e = DisplayEnv { wayland_display: Some("wayland-0".into()), ..Default::default() };
        assert_eq!(decide(None, &e, |_| false), Preflight::Continue);
    }

    #[test]
    fn parses_x11_and_wayland_locations() {
        let local = |n: &str| DisplayTarget::Unix {
            path: PathBuf::from(format!("/tmp/.X11-unix/X{n}")),
            abstract_name: Some(format!("/tmp/.X11-unix/X{n}")),
        };
        assert_eq!(x11_target(":0"), Some(local("0")));
        assert_eq!(x11_target(":1.0"), Some(local("1")));
        assert_eq!(x11_target("unix:2"), Some(local("2")));
        assert_eq!(x11_target("localhost:10.0"), Some(DisplayTarget::Tcp { host: "localhost".into(), port: 6010 }));
        assert_eq!(x11_target("[::1]:3"), Some(DisplayTarget::Tcp { host: "::1".into(), port: 6003 }));
        assert_eq!(x11_target("/private/tmp/launch/org.xquartz:0").map(|t| matches!(t, DisplayTarget::Unix { .. })), Some(true));
        assert_eq!(x11_target("nonsense"), None);
        assert_eq!(
            wayland_target("wayland-0", Some("/run/user/1000")),
            Some(DisplayTarget::Unix { path: PathBuf::from("/run/user/1000/wayland-0"), abstract_name: None })
        );
        assert_eq!(
            wayland_target("/tmp/w", None),
            Some(DisplayTarget::Unix { path: PathBuf::from("/tmp/w"), abstract_name: None })
        );
    }

    #[cfg(unix)]
    #[test]
    fn probe_connects_to_a_real_socket_and_rejects_a_missing_one() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("X42");
        let _listener = std::os::unix::net::UnixListener::bind(&path).unwrap();
        assert!(reachable(&DisplayTarget::Unix { path: path.clone(), abstract_name: None }));
        assert!(!reachable(&DisplayTarget::Unix { path: dir.path().join("missing"), abstract_name: None }));
        let free = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = free.local_addr().unwrap().port();
        assert!(reachable(&DisplayTarget::Tcp { host: "127.0.0.1".into(), port }));
        drop(free);
        assert!(!reachable(&DisplayTarget::Tcp { host: "127.0.0.1".into(), port }));
    }

    #[test]
    fn recognises_the_gtk_start_panic() {
        assert!(is_gtk_init_failure("Failed to initialize gtk backend!: BoolError { message: \"Failed to initialize GTK\" }"));
        assert!(!is_gtk_init_failure("index out of bounds"));
    }
}

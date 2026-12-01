//! Detect a mounted installer or Gatekeeper's temporary copy before updating.
//!
//! With the one-minute flag on (`HB_ONE_MINUTE=1`, D5), a copy launched from a
//! DMG or an AppTranslocation mirror moves itself to Applications, relaunches,
//! ejects the DMG and toasts. It also reads the model slug from the downloaded
//! DMG's file name ("Hugging Bay (qwen3-8b).dmg"). With the flag off, `notify`
//! is exactly the old dialog.
use std::path::{Path, PathBuf};

pub fn needs_move(executable: &Path) -> bool {
    if !cfg!(target_os = "macos") { return false; }
    let components: Vec<_> = executable.components().map(|part| part.as_os_str().to_string_lossy()).collect();
    let bundled = components.iter().any(|part| part.ends_with(".app"));
    bundled && (executable.starts_with("/Volumes") || components.iter().any(|part| part == "AppTranslocation"))
}
pub fn require_installed() -> Result<(), String> {
    if std::env::current_exe().ok().is_some_and(|path| needs_move(&path)) {
        return Err("Move Hugging Bay to Applications, then reopen it to update.".into());
    }
    Ok(())
}
pub fn notify(app: &tauri::AppHandle) {
    if crate::engine::apple::one_minute_enabled() && cfg!(target_os = "macos") {
        one_minute(app);
        return;
    }
    legacy_dialog(app);
}
fn legacy_dialog(app: &tauri::AppHandle) {
    if require_installed().is_ok() { return; }
    let app = app.clone();
    std::thread::spawn(move || {
        use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogResult};
        use tauri_plugin_opener::OpenerExt;
        let result = app.dialog().message("Drag Hugging Bay to Applications, then open it there. Updates are off until you move it.")
            .title("Move Hugging Bay to Applications")
            .buttons(MessageDialogButtons::OkCancelCustom("Later".into(), "Open Applications".into()))
            .blocking_show_with_result();
        if matches!(result, MessageDialogResult::Custom(ref label) if label == "Open Applications") {
            let _ = app.opener().open_path("/Applications", None::<&str>);
        }
    });
}

// ---------- D5: self-move (flag on only) ----------

const MOVED_ARG: &str = "--hb-moved";
const SLUG_ARG: &str = "--hb-slug";
const EJECT_ARG: &str = "--hb-eject";
const EVENT_DELAY_MS: u64 = 1500;

fn one_minute(app: &tauri::AppHandle) {
    let args: Vec<String> = std::env::args().collect();
    let exe = std::env::current_exe().ok();
    if let Some(exe) = exe.as_deref().filter(|exe| needs_move(exe)) {
        let volume = dmg_volume(exe);
        let slug = volume.as_deref().and_then(|vol| hdiutil_info().and_then(|xml| image_path_for_mount(&xml, Some(vol)))).and_then(|p| slug_from_image_path(&p));
        match self_move(exe, volume.as_deref(), slug.as_deref()) {
            Ok(()) => std::process::exit(0),
            Err(reason) => {
                eprintln!("[install] self-move failed, showing the move dialog: {reason}");
                legacy_dialog(app);
                emit_later(app, false, slug);
            }
        }
        return;
    }
    let moved = args.iter().any(|a| a == MOVED_ARG);
    let eject = arg_value(&args, EJECT_ARG).filter(|v| is_dmg_volume(v));
    // Slug: carried across the relaunch, or (manual drag, DMG still mounted) read from hdiutil.
    let slug = arg_value(&args, SLUG_ARG).and_then(|s| valid_slug(&s));
    let app = app.clone();
    std::thread::spawn(move || {
        if let Some(volume) = eject { eject_volume(&volume); }
        let slug = slug.or_else(|| if moved { None } else { hdiutil_info().and_then(|xml| image_path_for_mount(&xml, None)).and_then(|p| slug_from_image_path(&p)) });
        std::thread::sleep(std::time::Duration::from_millis(EVENT_DELAY_MS));
        emit_now(&app, moved, slug);
    });
}

fn emit_later(app: &tauri::AppHandle, moved: bool, slug: Option<String>) {
    let app = app.clone();
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(EVENT_DELAY_MS));
        emit_now(&app, moved, slug);
    });
}

fn emit_now(app: &tauri::AppHandle, moved: bool, slug: Option<String>) {
    use tauri::Emitter;
    if moved {
        let mut payload = serde_json::json!({ "toast": "Moved to Applications." });
        if let Some(slug) = &slug { payload["slug"] = serde_json::Value::String(slug.clone()); }
        let _ = app.emit("one-minute://moved", payload);
    }
    if let Some(slug) = slug {
        let _ = app.emit("one-minute://slug", serde_json::json!({ "slug": slug }));
    }
}

fn arg_value(args: &[String], flag: &str) -> Option<String> {
    args.iter().position(|a| a == flag).and_then(|i| args.get(i + 1)).cloned()
}

/// The outermost `X.app` above the executable.
pub fn bundle_of(executable: &Path) -> Option<PathBuf> {
    executable.ancestors().filter(|p| p.extension().is_some_and(|e| e == "app")).last().map(Path::to_path_buf)
}

/// `/Volumes/<vol>` when running from a mounted image; None for AppTranslocation or anything else.
pub fn dmg_volume(executable: &Path) -> Option<String> {
    let mut parts = executable.components();
    parts.next(); // root
    if parts.next()?.as_os_str() != "Volumes" { return None; }
    let volume = format!("/Volumes/{}", parts.next()?.as_os_str().to_string_lossy());
    is_dmg_volume(&volume).then_some(volume)
}

fn is_dmg_volume(volume: &str) -> bool {
    volume.strip_prefix("/Volumes/").is_some_and(|name| !name.is_empty() && !name.contains('/') && name != "." && name != "..")
}

/// /Applications when writable, else ~/Applications.
pub fn choose_target_dir(home: &Path, writable: impl Fn(&Path) -> bool) -> PathBuf {
    let system = Path::new("/Applications");
    if writable(system) { system.to_path_buf() } else { home.join("Applications") }
}

fn dir_writable(dir: &Path) -> bool {
    let probe = dir.join(format!(".hb-write-test-{}", std::process::id()));
    match std::fs::File::create(&probe) {
        Ok(_) => { let _ = std::fs::remove_file(&probe); true }
        Err(_) => false,
    }
}

fn bundle_id(bundle: &Path) -> Option<String> {
    let out = std::process::Command::new("/usr/bin/defaults").arg("read").arg(bundle.join("Contents/Info")).arg("CFBundleIdentifier").output().ok()?;
    if !out.status.success() { return None; }
    let id = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (!id.is_empty()).then_some(id)
}

fn self_move(exe: &Path, volume: Option<&str>, slug: Option<&str>) -> Result<(), String> {
    use std::process::{Command, Stdio};
    let source = bundle_of(exe).ok_or("no .app bundle above the executable")?;
    let name = source.file_name().ok_or("bundle has no name")?.to_os_string();
    let home = std::env::var_os("HOME").map(PathBuf::from).ok_or("HOME not set")?;
    let dir = choose_target_dir(&home, dir_writable);
    std::fs::create_dir_all(&dir).map_err(|e| format!("create {}: {e}", dir.display()))?;
    let target = dir.join(&name);
    if target.exists() {
        let mine = bundle_id(&source).ok_or("cannot read this app's bundle id")?;
        if bundle_id(&target).as_deref() != Some(mine.as_str()) {
            return Err(format!("{} is a different app", target.display()));
        }
    }
    // Copy beside the target first, then swap, so a failed copy never leaves a half app.
    let staging = dir.join(format!(".{}.hb-moving-{}", name.to_string_lossy(), std::process::id()));
    let _ = std::fs::remove_dir_all(&staging);
    let status = Command::new("/usr/bin/ditto").arg(&source).arg(&staging).status().map_err(|e| format!("ditto: {e}"))?;
    if !status.success() {
        let _ = std::fs::remove_dir_all(&staging);
        return Err(format!("ditto exited {status}"));
    }
    if target.exists() {
        std::fs::remove_dir_all(&target).map_err(|e| { let _ = std::fs::remove_dir_all(&staging); format!("remove old copy: {e}") })?;
    }
    std::fs::rename(&staging, &target).map_err(|e| format!("rename into place: {e}"))?;
    // Relaunch after this process has gone, so the two copies never run together.
    let mut command = Command::new("/bin/sh");
    command.arg("-c").arg(r#"pid=$1; shift; i=0; while kill -0 "$pid" 2>/dev/null && [ $i -lt 50 ]; do sleep 0.2; i=$((i+1)); done; exec /usr/bin/open -n "$@""#)
        .arg("sh").arg(std::process::id().to_string())
        .arg("--env").arg("HB_ONE_MINUTE=1")
        .arg(&target).arg("--args").arg(MOVED_ARG);
    if let Some(slug) = slug { command.arg(SLUG_ARG).arg(slug); }
    if let Some(volume) = volume { command.arg(EJECT_ARG).arg(volume); } // never for AppTranslocation
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().map_err(|e| format!("relaunch: {e}"))?;
    Ok(())
}

fn eject_volume(volume: &str) {
    for _ in 0..6 {
        let ok = std::process::Command::new("/usr/bin/hdiutil").arg("detach").arg(volume).arg("-quiet").status().is_ok_and(|s| s.success());
        if ok || !Path::new(volume).exists() { return; }
        std::thread::sleep(std::time::Duration::from_millis(500));
    }
}

fn hdiutil_info() -> Option<String> {
    if !cfg!(target_os = "macos") { return None; }
    let out = std::process::Command::new("/usr/bin/hdiutil").args(["info", "-plist"]).output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

// ---------- D5b: slug carry (pure parsing; the front end validates) ----------

/// "Hugging Bay (qwen3-8b).dmg", "... 2.dmg", "...(1).dmg", "... (1).dmg" -> "qwen3-8b".
pub fn slug_from_image_path(path: &str) -> Option<String> {
    let name = path.rsplit('/').next()?;
    let stem = name.len().checked_sub(4).filter(|&n| name.is_char_boundary(n) && name[n..].eq_ignore_ascii_case(".dmg")).map(|n| &name[..n])?;
    let rest = stem.strip_prefix("Hugging Bay (")?;
    let close = rest.find(')')?;
    let (slug, tail) = (&rest[..close], &rest[close + 1..]);
    if !is_duplicate_suffix(tail) { return None; }
    valid_slug(slug)
}

fn is_duplicate_suffix(tail: &str) -> bool {
    let t = tail.trim_start_matches(' ');
    if t.is_empty() { return tail.is_empty(); }
    let digits = t.strip_prefix('(').and_then(|s| s.strip_suffix(')')).unwrap_or(t);
    let spaced = tail.starts_with(' ');
    let paren = t.starts_with('(');
    (spaced || paren) && !digits.is_empty() && digits.len() <= 4 && digits.bytes().all(|b| b.is_ascii_digit())
}

/// Lowercase, then ^[a-z0-9][a-z0-9._-]{0,63}$.
pub fn valid_slug(raw: &str) -> Option<String> {
    let slug = raw.to_ascii_lowercase();
    let bytes = slug.as_bytes();
    let first_ok = bytes.first().is_some_and(|b| b.is_ascii_lowercase() || b.is_ascii_digit());
    let rest_ok = bytes.iter().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'.' | b'_' | b'-'));
    (first_ok && rest_ok && bytes.len() <= 64).then_some(slug)
}

/// From `hdiutil info -plist`: the image-path of the image mounted at `mount`, or
/// with `mount = None` the first mounted image named "Hugging Bay (slug).dmg".
/// Minimal scan (plist is a dev-dependency only); keys are sorted, so each
/// image's system-entities follow its image-path.
pub fn image_path_for_mount(xml: &str, mount: Option<&str>) -> Option<String> {
    const KEY: &str = "<key>image-path</key>";
    let starts: Vec<usize> = xml.match_indices(KEY).map(|(i, _)| i).collect();
    starts.iter().enumerate().find_map(|(n, &start)| {
        let end = starts.get(n + 1).copied().unwrap_or(xml.len());
        let chunk = &xml[start + KEY.len()..end];
        let path = first_string(chunk)?;
        let matched = match mount {
            Some(mount) => chunk.match_indices("<key>mount-point</key>").any(|(i, _)| first_string(&chunk[i..]).as_deref() == Some(mount)),
            None => slug_from_image_path(&path).is_some(),
        };
        matched.then_some(path)
    })
}

fn first_string(s: &str) -> Option<String> {
    let open = s.find("<string>")? + "<string>".len();
    let close = s[open..].find("</string>")? + open;
    Some(s[open..close].replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&apos;", "'").replace("&amp;", "&"))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(target_os = "macos")]
    #[test]
    fn mounted_and_translocated_apps_require_a_move_but_dev_binaries_do_not() {
        assert!(needs_move(Path::new("/Volumes/Hugging Bay/Hugging Bay.app/Contents/MacOS/hugging-bay")));
        assert!(needs_move(Path::new("/private/var/folders/x/AppTranslocation/y/d/Hugging Bay.app/Contents/MacOS/hugging-bay")));
        assert!(!needs_move(Path::new("/Applications/Hugging Bay.app/Contents/MacOS/hugging-bay")));
        assert!(!needs_move(Path::new("/tmp/target/debug/hugging-bay")));
    }

    #[test]
    fn flag_off_keeps_require_installed_as_today() {
        // needs_move/require_installed never read the flag; the test binary is not in an .app.
        // (No env mutation here: other tests set HB_ONE_MINUTE in parallel.)
        assert!(require_installed().is_ok());
        assert!(!needs_move(Path::new("/Users/u/Applications/Hugging Bay.app/Contents/MacOS/hugging-bay")));
    }

    #[test]
    fn slug_parses_good_names_and_browser_duplicates() {
        for name in ["Hugging Bay (qwen3-8b).dmg", "/Users/a/Downloads/Hugging Bay (qwen3-8b).dmg", "Hugging Bay (qwen3-8b) 2.dmg",
                     "Hugging Bay (qwen3-8b)(1).dmg", "Hugging Bay (qwen3-8b) (12).dmg", "Hugging Bay (Qwen3-8B).DMG"] {
            assert_eq!(slug_from_image_path(name).as_deref(), Some("qwen3-8b"), "{name}");
        }
        assert_eq!(slug_from_image_path("Hugging Bay (llama-3.2_1b).dmg").as_deref(), Some("llama-3.2_1b"));
    }

    #[test]
    fn slug_rejects_bad_names() {
        for name in ["Hugging Bay.dmg", "Hugging Bay (qwen3 8b).dmg", "Hugging Bay (../x).dmg", "Hugging Bay (-x).dmg", "Hugging Bay ().dmg",
                     "Hugging Bay (qwen3-8b)x.dmg", "Hugging Bay (qwen3-8b) copy.dmg", "Hugging Bay (qwen3-8b).zip", "Other (qwen3-8b).dmg",
                     "Hugging Bay (qwén).dmg", "Hugging Bay (qwen3-8b"] {
            assert_eq!(slug_from_image_path(name), None, "{name}");
        }
        assert_eq!(slug_from_image_path(&format!("Hugging Bay ({}).dmg", "a".repeat(65))), None);
        assert!(slug_from_image_path(&format!("Hugging Bay ({}).dmg", "a".repeat(64))).is_some());
    }

    #[test]
    fn target_is_system_applications_when_writable_else_home() {
        let home = Path::new("/Users/u");
        assert_eq!(choose_target_dir(home, |_| true), PathBuf::from("/Applications"));
        assert_eq!(choose_target_dir(home, |_| false), PathBuf::from("/Users/u/Applications"));
    }

    #[test]
    fn bundle_and_volume_from_executable() {
        let exe = Path::new("/Volumes/Hugging Bay/Hugging Bay.app/Contents/MacOS/hugging-bay");
        assert_eq!(bundle_of(exe), Some(PathBuf::from("/Volumes/Hugging Bay/Hugging Bay.app")));
        assert_eq!(dmg_volume(exe).as_deref(), Some("/Volumes/Hugging Bay"));
        let translocated = Path::new("/private/var/folders/x/AppTranslocation/y/d/Hugging Bay.app/Contents/MacOS/hugging-bay");
        assert_eq!(bundle_of(translocated), Some(PathBuf::from("/private/var/folders/x/AppTranslocation/y/d/Hugging Bay.app")));
        assert_eq!(dmg_volume(translocated), None);
        assert!(!is_dmg_volume("/Volumes/a/b") && !is_dmg_volume("/Volumes/") && !is_dmg_volume("/Volumes/.."));
    }

    const HDIUTIL: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict><key>framework</key><string>1</string><key>images</key><array>
<dict><key>image-path</key><string>/Users/u/Downloads/Other.dmg</string><key>system-entities</key><array>
<dict><key>dev-entry</key><string>/dev/disk4s1</string><key>mount-point</key><string>/Volumes/Other</string></dict></array></dict>
<dict><key>image-path</key><string>/Users/u/Downloads/Hugging Bay (qwen3-8b) 2.dmg</string><key>system-entities</key><array>
<dict><key>dev-entry</key><string>/dev/disk5</string></dict>
<dict><key>dev-entry</key><string>/dev/disk5s1</string><key>mount-point</key><string>/Volumes/Hugging Bay</string></dict></array></dict>
<dict><key>image-path</key><string>/Users/u/Downloads/R&amp;D.dmg</string><key>system-entities</key><array>
<dict><key>mount-point</key><string>/Volumes/R&amp;D</string></dict></array></dict>
</array></dict></plist>"#;

    #[test]
    fn hdiutil_image_path_matches_by_mount_point_or_name() {
        let by_mount = image_path_for_mount(HDIUTIL, Some("/Volumes/Hugging Bay")).unwrap();
        assert_eq!(by_mount, "/Users/u/Downloads/Hugging Bay (qwen3-8b) 2.dmg");
        assert_eq!(slug_from_image_path(&by_mount).as_deref(), Some("qwen3-8b"));
        assert_eq!(image_path_for_mount(HDIUTIL, Some("/Volumes/Other")).as_deref(), Some("/Users/u/Downloads/Other.dmg"));
        assert_eq!(image_path_for_mount(HDIUTIL, Some("/Volumes/R&D")).as_deref(), Some("/Users/u/Downloads/R&D.dmg"));
        assert_eq!(image_path_for_mount(HDIUTIL, Some("/Volumes/Missing")), None);
        assert_eq!(image_path_for_mount(HDIUTIL, None).as_deref(), Some("/Users/u/Downloads/Hugging Bay (qwen3-8b) 2.dmg"));
        assert_eq!(image_path_for_mount("<plist/>", None), None);
    }

    #[test]
    fn arg_values_are_read_after_their_flag() {
        let args: Vec<String> = ["bin", "--hb-moved", "--hb-slug", "qwen3-8b"].iter().map(|s| s.to_string()).collect();
        assert_eq!(arg_value(&args, SLUG_ARG).as_deref(), Some("qwen3-8b"));
        assert_eq!(arg_value(&args, EJECT_ARG), None);
    }
}

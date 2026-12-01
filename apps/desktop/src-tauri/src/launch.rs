//! Launch context for the front-end launch router (handoff §3).
//!
//! The routing ORDER is fixed:
//!   1. installer integrity fail  -> w1_installer_integrity
//!   2. wrong-OS installer        -> wrong-OS door
//!   3. Linux                     -> Linux door (no "yet", no promise; FC-15)
//!   4. Chromebook                -> chromebook door
//!   5. first launch              -> Welcome -> Checking -> Result -> One-question -> Discover
//!   6. reinstall (downloads)     -> w1_reinstall (primary "Open my Library")
//!
//! Signals available to the NATIVE runtime are `os_family`/`arch` plus the real
//! reachable downloaded-program count. Installer-only doors (integrity, wrong-OS,
//! Chromebook, aged-out) are driven by installer-side signals that do not exist
//! inside a normally-launched native binary; the front end exposes them as
//! honest routes for review. `downloaded_program_count` is a REAL count — in
//! this scaffold no engine/download exists yet, so it is 0 (first launch).

use crate::probe::{detect_os_family, machine_label_for};
use serde::Serialize;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LaunchContext {
    pub os_family: String,
    pub arch: String,
    /// The {machine} slot label (Mac -> "this Mac", Windows -> "this PC").
    pub machine_label: String,
    /// Real reachable downloaded-program count. Binds W5-1 {N} on the reinstall
    /// screen. 0 in this slice (no download engine yet) -> first launch, not reinstall.
    pub downloaded_program_count: u32,
    /// True only when a real library profile with reachable programs is found.
    pub is_reinstall: bool,
    /// First run already finished on this Mac (Discover's program list was
    /// fetched once, which only happens after it) but nothing is downloaded:
    /// open the app, not Welcome again.
    #[serde(default)]
    pub returning: bool,
    /// The person finished the device check (or entered the app) on this
    /// profile once. Persisted on its own so an offline first launch, where the
    /// catalog never arrives, does not restart at Welcome every time.
    #[serde(default)]
    pub first_run_done: bool,
    #[serde(default)]
    pub first_chat_enabled: bool,
    #[serde(default)]
    pub first_chat_completed: bool,
    /// Review-only: `HB_START_ROUTE` (e.g. `/app/library`) opens the app on that
    /// hash route instead of the launch router. Never set for users.
    pub start_route: Option<String>,
}

/// The REAL reachable downloaded-program count: library rows whose file is on
/// disk right now. (Was a scaffold constant 0, so every relaunch, even with a
/// checked model in the Library, reopened first-run Welcome — ship audit
/// 2026-09-30.)
pub fn reachable_program_count(lib: &crate::store::Library) -> u32 {
    lib.models.iter().filter(|m| std::path::Path::new(&m.path).is_file()).count() as u32
}

#[tauri::command]
pub fn launch_context(state: tauri::State<'_, crate::commands::AppState>) -> LaunchContext {
    let lib = state.store.load_library().unwrap_or_default();
    let catalog_seen = state.dirs.catalog_file().is_file();
    let done = first_run_done(&state.dirs.data);
    let mut context = context_for(reachable_program_count(&lib), catalog_seen || done);
    context.first_run_done = done;
    let mut flag = crate::first_chat::read(&state.dirs.data);
    // A returning person (checked model on disk + an answered chat) never sees
    // the first-run surface again, even if the app quit before the
    // completion marker was written (Windows 0.2.6, cleanShutdown=false).
    if crate::first_chat::rollout_enabled(&flag) && !flag.completed {
        let chats = state.store.load_chats().unwrap_or_default();
        if returning_chatter(context.downloaded_program_count, &chats) {
            flag.completed = true;
            if let Err(e) = crate::first_chat::mark_completed(&state.dirs.data) { eprintln!("first chat marker: {e}"); }
        }
    }
    context.first_chat_enabled = crate::first_chat::rollout_enabled(&flag);
    context.first_chat_completed = flag.completed;
    context
}

/// A model is installed and at least one chat already holds an answer: this is
/// a returning person, not a first run.
pub fn returning_chatter(reachable_models: u32, chats: &crate::store::Chats) -> bool {
    reachable_models > 0
        && chats.chats.values().any(|c| c.messages.iter().any(|m| m.role == "assistant" && !m.text.trim().is_empty()))
}

/// Marker written once the device check finished or the person entered the app.
pub const FIRST_RUN_DONE_FILE: &str = "first-run-done.json";

pub fn first_run_done(data: &std::path::Path) -> bool {
    data.join(FIRST_RUN_DONE_FILE).is_file()
}

pub fn mark_first_run_done(data: &std::path::Path) -> std::io::Result<()> {
    let path = data.join(FIRST_RUN_DONE_FILE);
    if path.is_file() { return Ok(()); }
    std::fs::create_dir_all(data)?;
    let at = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    crate::prefs::write_atomic(&path, &serde_json::json!({ "done": true, "at": at }))
}

#[tauri::command]
pub fn first_run_mark_done(state: tauri::State<'_, crate::commands::AppState>) -> Result<(), String> {
    mark_first_run_done(&state.dirs.data).map_err(|e| e.to_string())
}

/// Review-only `HB_START_ROUTE`; compiled out of release builds.
fn review_start_route() -> Option<String> {
    #[cfg(any(test, feature = "review-hooks"))]
    {
        std::env::var("HB_START_ROUTE").ok().filter(|r| r.starts_with('/'))
    }
    #[cfg(not(any(test, feature = "review-hooks")))]
    {
        None
    }
}

pub fn context_for(downloaded_program_count: u32, catalog_seen: bool) -> LaunchContext {
    let os_family = detect_os_family().to_string();
    let arch = std::env::consts::ARCH.to_string();
    let machine_label = machine_label_for(&os_family);
    let is_reinstall = downloaded_program_count > 0;
    let returning = !is_reinstall && catalog_seen;

    LaunchContext {
        os_family,
        arch,
        machine_label,
        downloaded_program_count,
        is_reinstall,
        returning,
        first_run_done: false,
        first_chat_enabled: false,
        first_chat_completed: false,
        start_route: review_start_route(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::{Library, ModelRow};

    fn row(path: &str) -> ModelRow {
        serde_json::from_value(serde_json::json!({
            "id": "m1", "name": "M", "path": path, "addedAt": "2026-09-30T00:00:00Z", "checked": true, "appManaged": true
        }))
        .unwrap()
    }

    #[test]
    fn relaunch_with_a_downloaded_model_is_not_a_first_launch() {
        let t = tempfile::tempdir().unwrap();
        let f = t.path().join("m.gguf");
        std::fs::write(&f, b"x").unwrap();
        let mut lib = Library::default();
        lib.models.push(row(f.to_str().unwrap()));
        lib.models.push(row("/nonexistent/gone.gguf"));
        assert_eq!(reachable_program_count(&lib), 1);
        let c = context_for(1, true);
        assert!(c.is_reinstall && !c.returning);
        assert_eq!(c.downloaded_program_count, 1);
    }

    #[test]
    fn device_check_marker_persists_and_is_idempotent() {
        let t = tempfile::tempdir().unwrap();
        assert!(!first_run_done(t.path()));
        mark_first_run_done(t.path()).unwrap();
        assert!(first_run_done(t.path()));
        mark_first_run_done(t.path()).unwrap();
        assert!(first_run_done(t.path()));
        // An offline first run (no catalog.json) still counts as returning.
        let back = context_for(0, first_run_done(t.path()));
        assert!(back.returning && !back.is_reinstall);
    }

    fn chats_with(messages: &[(&str, &str)]) -> crate::store::Chats {
        serde_json::from_value(serde_json::json!({ "chats": { "c1": {
            "id": "c1", "modelId": "m1", "modelName": "M", "createdAt": "t", "updatedAt": "t",
            "messages": messages.iter().enumerate().map(|(i, (role, text))| serde_json::json!({
                "id": format!("m{i}"), "role": role, "text": text, "complete": true })).collect::<Vec<_>>()
        } } })).unwrap()
    }

    #[test]
    fn installed_model_plus_answered_chat_is_a_returning_person() {
        let answered = chats_with(&[("user", "hi"), ("assistant", "Hello 😊")]);
        assert!(returning_chatter(1, &answered));
        // No model on disk, no chats, or only an unanswered question: still first run.
        assert!(!returning_chatter(0, &answered));
        assert!(!returning_chatter(1, &crate::store::Chats::default()));
        assert!(!returning_chatter(1, &chats_with(&[("user", "hi"), ("assistant", "  ")])));
    }

    #[test]
    fn first_launch_and_returning_without_downloads() {
        let first = context_for(0, false);
        assert!(!first.is_reinstall && !first.returning);
        let back = context_for(0, true);
        assert!(!back.is_reinstall && back.returning);
    }
}

//! One native gate for window close, Command-Q, update install and restart.
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use tauri::{Emitter, Manager};
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind, MessageDialogResult};
static PENDING: AtomicBool = AtomicBool::new(false);
const DECISION_ALREADY_OPEN: &str = "A quit or update decision is already open.";
static EXIT_APPROVED: AtomicBool = AtomicBool::new(false);
/// Tug answers on its own model (gateway asks and research) run in the app, not
/// in the Team helper, so the helper's count never sees them. Count them here.
static REPLIES: AtomicU64 = AtomicU64::new(0);
pub struct Reply(());
impl Drop for Reply { fn drop(&mut self) { REPLIES.fetch_sub(1, Ordering::SeqCst); } }
/// Held for as long as a Tug reply is in flight; a cancelled command drops it too.
pub fn reply_in_flight() -> Reply { REPLIES.fetch_add(1, Ordering::SeqCst); Reply(()) }
pub(crate) fn replies() -> u64 { REPLIES.load(Ordering::SeqCst) }
/// Tug runs the app is working on (src/conductor/quit-guard.ts), including the time
/// before any model call starts ("Reading your request").
static RUNS: AtomicU64 = AtomicU64::new(0);
#[tauri::command]
pub fn work_guard_tug_runs(count: u64) { RUNS.store(count, Ordering::SeqCst); }

pub struct Guard;
impl Drop for Guard {
    fn drop(&mut self) {
        PENDING.store(false, Ordering::SeqCst);
    }
}
impl Guard {
    pub fn commit(self) {}
}

fn buttons(accept: &str) -> MessageDialogButtons {
    MessageDialogButtons::OkCancelCustom("Keep running".into(), accept.into())
}
fn explicitly_accepted(result: MessageDialogResult, accept: &str) -> bool {
    matches!(result, MessageDialogResult::Custom(ref label) if label == accept)
}
/// `count` is the Team helper's running work; `runs` the Tug runs in flight (a run with a
/// Team lane is counted by both, so the larger wins); `replies` Tug-model calls in flight.
fn warning(count: Option<u64>, runs: u64, replies: u64, action: &str) -> Option<String> {
    match count.map(|n| n.max(runs)) {
        Some(0) if replies == 0 => None,
        Some(0) => Some(format!("Tug is still answering. {} stops {}. Your requests and results are kept.", action, if replies == 1 { "the answer" } else { "the answers" })),
        Some(n) => Some(format!("{} {} running. {} stops {}. Your requests and results are kept.", n, if n == 1 { "task is" } else { "tasks are" }, action, if n == 1 { "it" } else { "them" })),
        None => Some(format!("I couldn’t check running work. {} stops any running tasks. Your requests and results are kept.", action)),
    }
}
/// Runs off the AppKit thread. Keep working / Escape never stops workers.
pub fn confirm(app: &tauri::AppHandle, action: &str, accept: &str) -> Result<Option<Guard>, String> {
    if PENDING.compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst).is_err() { return Err(DECISION_ALREADY_OPEN.into()); }
    let guard = Guard;
    let running = RUNS.load(Ordering::SeqCst);
    if let Some(text) = warning(Some(0), running, replies(), action) {
        // Keep working is the default (first native button); only the explicitly
        // named destructive button authorizes stopping work.
        let dialog = app.dialog().message(text).title("Keep your work running?")
            .kind(MessageDialogKind::Warning)
            .buttons(buttons(accept));
        let dialog = match visible_main(app) { Some(window) => dialog.parent(&window), None => dialog };
        // Tasks leave the time this dialog is open out of "Took N seconds".
        let _ = app.emit("work-guard://dialog", true);
        let result = dialog.blocking_show_with_result();
        let _ = app.emit("work-guard://dialog", false);
        if !explicitly_accepted(result, accept) { return Ok(None); }
    }
    Ok(Some(guard))
}
pub fn request_quit(app: &tauri::AppHandle) {
    let app = app.clone();
    std::thread::spawn(move || {
        match confirm(&app, "Quitting", "Quit anyway") {
            Ok(Some(guard)) => {
                let hidden = hide_windows_while_quitting(cfg!(target_os = "macos"));
                if hidden { for window in app.webview_windows().into_values() { let _ = window.hide(); } }
                match crate::shutdown_app(&app) {
                    Ok(()) => {
                        guard.commit(); EXIT_APPROVED.store(true, Ordering::SeqCst); app.exit(0);
                    }
                    Err(error) => {
                        drop(guard); eprintln!("app quit held: {error}");
                        if hidden { show_main(&app); }
                        show_quit_error(&app);
                    }
                }
            }
            Ok(None) => {},
            // A menu shortcut and its WebView fallback may arrive together.
            // Keep the existing decision instead of stacking an error dialog.
            Err(error) if error == DECISION_ALREADY_OPEN => {},
            Err(error) => { eprintln!("app quit held: {error}"); show_quit_error(&app); },
        }
    });
}
const QUIT_ERROR: &str = "Couldn’t save your work yet. Try Quit again in a moment.";
fn show_quit_error(app: &tauri::AppHandle) {
    let dialog = app.dialog().message(QUIT_ERROR)
        .title("Hugging Bay is still open").buttons(MessageDialogButtons::OkCustom("Keep running".into()));
    let dialog = match visible_main(app) { Some(window) => dialog.parent(&window), None => dialog };
    dialog.blocking_show();
}
pub fn approve_exit() { EXIT_APPROVED.store(true, Ordering::SeqCst); }
pub fn approved() -> bool { EXIT_APPROVED.load(Ordering::SeqCst) }
pub fn on_window_event(window: &tauri::Window, event: &tauri::WindowEvent) {
    crate::window_geometry::on_event(window, event);
    if window.label() == "main" && !approved() {
        if let tauri::WindowEvent::CloseRequested { api, .. } = event {
            api.prevent_close();
            match close_action(cfg!(target_os = "macos")) {
                CloseAction::Hide => hide_main(window),
                CloseAction::Quit => request_quit(window.app_handle()),
            }
        }
    }
}
/// The red button (or Command-W) on a Mac closes the window and keeps the app
/// running, as Mac apps do: routines, Quick ask, Telegram and MCP keep working.
/// Command-Q, Dock Quit and the menu keep the guarded quit. Windows and Linux
/// have no Dock to come back from, so close still means quit there.
/// Routines run on renderer timers, so the main window opts out of background
/// throttling (tauri.conf.json backgroundThrottling); walk-verify on a real Mac.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum CloseAction { Hide, Quit }
pub(crate) fn close_action(macos: bool) -> CloseAction { if macos { CloseAction::Hide } else { CloseAction::Quit } }
/// After the person approves Quit, Windows and Linux hide Tug's windows before stopping
/// its helpers (the Team service stop alone can take a few seconds), so a closed window
/// never looks like Tug ignored the close. A held quit shows the main window again.
pub(crate) fn hide_windows_while_quitting(macos: bool) -> bool { !macos }
/// Bumped by every show, so a delayed hide never undoes a Dock click that came after it.
static SHOWN: AtomicU64 = AtomicU64::new(0);
fn hide_main(window: &tauri::Window) {
    // A full screen window hidden in place leaves an empty black Space behind.
    if window.is_fullscreen().unwrap_or(false) {
        let _ = window.set_fullscreen(false);
        let window = window.clone();
        let shown = SHOWN.load(Ordering::SeqCst);
        std::thread::spawn(move || {
            for _ in 0..20 {
                std::thread::sleep(std::time::Duration::from_millis(100));
                if SHOWN.load(Ordering::SeqCst) != shown { return; }
                if !window.is_fullscreen().unwrap_or(false) { break; }
            }
            std::thread::sleep(std::time::Duration::from_millis(150));
            if SHOWN.load(Ordering::SeqCst) == shown { let _ = window.hide(); }
        });
    } else {
        let _ = window.hide();
    }
}
/// A sheet on a closed (hidden) Mac window would never be seen, so a quit asked from
/// the Dock with the window closed gets a free-standing dialog instead.
fn visible_main(app: &tauri::AppHandle) -> Option<tauri::WebviewWindow> {
    app.get_webview_window("main").filter(|window| window.is_visible().unwrap_or(true))
}
/// Dock click, the Quick ask menu or a link brings the main window back.
/// For callers that show the main window themselves (Quick ask "Open in Tug").
pub fn note_shown() { SHOWN.fetch_add(1, Ordering::SeqCst); }
pub fn show_main(app: &tauri::AppHandle) {
    note_shown();
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.show(); let _ = window.unminimize(); let _ = window.set_focus();
    }
}
/// Global reply counts need a fresh process: other engine/gateway tests also
/// hold replies, and a mutex in one test cannot serialize those callers.
#[cfg(test)]
pub(crate) fn run_isolated(test: &str) -> bool {
    const MARKER: &str = "HB_ISOLATED_WORK_GUARD_TEST";
    if std::env::var(MARKER).ok().as_deref() == Some(test) { return false; }
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", test, "--nocapture"]).env(MARKER, test).output().unwrap();
    assert!(output.status.success(), "isolated {test}: {}{}",
        String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn desk0288_mac_close_hides_and_other_platforms_quit() {
        assert_eq!(close_action(true), CloseAction::Hide);
        assert_eq!(close_action(false), CloseAction::Quit);
    }
    // tug-0115 (f): Linux and Windows quit on close. The Quick ask tray icon has no
    // Quit item and does not change that, so closing never leaves Tug running unseen.
    #[test] fn tug0115_linux_close_quits_and_never_hides_to_a_tray() {
        assert_eq!(close_action(false), CloseAction::Quit);
        assert!(!cfg!(target_os = "linux") || close_action(cfg!(target_os = "macos")) == CloseAction::Quit);
    }
    #[test] fn tug0115_approved_quit_hides_windows_first_off_mac() {
        assert!(hide_windows_while_quitting(false));
        assert!(!hide_windows_while_quitting(true));
    }
    #[test] fn tasks_flows_only_the_named_destructive_button_authorizes_stopping() {
        let accept = "Quit anyway";
        for result in [MessageDialogResult::Ok, MessageDialogResult::Yes, MessageDialogResult::No, MessageDialogResult::Cancel, MessageDialogResult::Custom("Keep running".into()), MessageDialogResult::Custom("Cancel".into())] {
            assert!(!explicitly_accepted(result, accept));
        }
        assert!(explicitly_accepted(MessageDialogResult::Custom(accept.into()), accept));
        assert!(matches!(buttons(accept), MessageDialogButtons::OkCancelCustom(first, second) if first == "Keep running" && second == accept));
    }
    #[test] fn tasks_flows_warnings_are_honest_for_zero_known_and_unknown_work() {
        assert!(warning(Some(0), 0, 0, "Quitting").is_none());
        assert_eq!(warning(Some(1), 0, 0, "Quitting").unwrap(), "1 task is running. Quitting stops it. Your requests and results are kept.");
        assert!(warning(Some(2), 0, 0, "Installing the update").unwrap().contains("2 tasks are running. Installing the update stops them."));
        assert!(warning(None, 0, 0, "Quitting").unwrap().contains("couldn’t check"));
    }
    // REPORT-0260 B: a direct Tug-model answer ("Working · On it.") is not Team-helper work,
    // and Command-Q quit with no warning. It must warn while any reply is in flight.
    #[test] fn desk0261_quit_warns_while_tug_answers_on_its_own_model() {
        if run_isolated("work_guard::tests::desk0261_quit_warns_while_tug_answers_on_its_own_model") { return; }
        // A Tug run before any model call ("Reading your request"), and one with a Team lane too.
        assert_eq!(warning(Some(0), 1, 0, "Quitting").unwrap(), "1 task is running. Quitting stops it. Your requests and results are kept.");
        assert!(warning(Some(1), 1, 0, "Quitting").unwrap().starts_with("1 task is running."));
        assert!(warning(Some(1), 2, 0, "Quitting").unwrap().starts_with("2 tasks are running."));
        // A Tug-model call outside any run.
        assert_eq!(warning(Some(0), 0, 1, "Quitting").unwrap(), "Tug is still answering. Quitting stops the answer. Your requests and results are kept.");
        work_guard_tug_runs(1);
        assert_eq!(RUNS.load(Ordering::SeqCst), 1);
        work_guard_tug_runs(0);
        let before = replies();
        let held = reply_in_flight();
        assert!(replies() >= before + 1);
        assert!(warning(Some(0), 0, replies(), "Quitting").is_some());
        drop(held);
        assert_eq!(replies(), before);
    }
}

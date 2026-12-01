//! Remember where the main window was and put it back there on relaunch.
//!
//! 0.2.6 always reopened at the configured default (Windows test:
//! the window moved on every relaunch). Position and size are saved in
//! physical pixels to `window-state.json` in the app data dir — throttled while
//! dragging, and again on close/exit — so an unclean quit loses at most the
//! last fraction of a second of movement. A saved spot that no longer lies on
//! any connected screen (monitor unplugged) is ignored.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

pub const FILE: &str = "window-state.json";
const MIN_W: u32 = 800;
const MIN_H: u32 = 600;
/// How much of the window's title strip must be on a screen to restore it.
const GRAB_W: i64 = 120;
const GRAB_H: i64 = 40;
const THROTTLE: Duration = Duration::from_millis(400);

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Geometry {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    #[serde(default)]
    pub maximized: bool,
}

/// A monitor's work area in physical pixels: (x, y, width, height).
pub type Screen = (i32, i32, u32, u32);

pub fn load(data: &Path) -> Option<Geometry> {
    let bytes = std::fs::read(data.join(FILE)).ok()?;
    serde_json::from_slice(&bytes).ok()
}

pub fn save(data: &Path, g: &Geometry) -> std::io::Result<()> {
    crate::prefs::write_atomic(&data.join(FILE), g)
}

/// Restorable when the title strip (where you grab the window) overlaps a screen.
pub fn restorable(g: &Geometry, screens: &[Screen]) -> bool {
    if g.width < MIN_W / 2 || g.height < MIN_H / 2 { return false; }
    let (gx, gy) = (g.x as i64, g.y as i64);
    let gw = (g.width as i64).min(GRAB_W.max(g.width as i64 / 3));
    screens.iter().any(|&(sx, sy, sw, sh)| {
        let (sx, sy, sw, sh) = (sx as i64, sy as i64, sw as i64, sh as i64);
        let ix = (gx + gw).min(sx + sw) - gx.max(sx);
        let iy = (gy + GRAB_H).min(sy + sh) - gy.max(sy);
        ix >= GRAB_W.min(gw) && iy >= GRAB_H / 2
    })
}

/// Clamp a restored size to the window minimums.
pub fn clamped(g: Geometry) -> Geometry {
    Geometry { width: g.width.max(MIN_W), height: g.height.max(MIN_H), ..g }
}

/// Saved dimensions include the frame; Tauri's set_size takes the content size.
/// Keep the existing on-disk format and subtract the current native frame once.
fn restored_inner_size(g: Geometry, outer: (u32, u32), inner: (u32, u32)) -> (u32, u32) {
    (g.width.saturating_sub(outer.0.saturating_sub(inner.0)).max(MIN_W),
     g.height.saturating_sub(outer.1.saturating_sub(inner.1)).max(MIN_H))
}

/// Saves with a throttle so a drag does not write the file on every event.
pub struct Saver {
    data: PathBuf,
    last: Mutex<Option<(Instant, Geometry)>>,
}

impl Saver {
    pub fn new(data: PathBuf) -> Self { Self { data, last: Mutex::new(None) } }

    /// `force` writes regardless of the throttle (close/exit).
    pub fn record(&self, g: Geometry, force: bool) {
        let mut last = self.last.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((at, prev)) = *last {
            if prev == g && !force { return; }
            if !force && at.elapsed() < THROTTLE { return; }
        }
        if save(&self.data, &g).is_ok() { *last = Some((Instant::now(), g)); }
    }
}

/// Current geometry of a window, keeping the last normal size while maximized.
pub fn read_window(w: &tauri::Window, previous: Option<Geometry>) -> Option<Geometry> {
    if w.is_minimized().unwrap_or(false) { return None; }
    let maximized = w.is_maximized().unwrap_or(false);
    if maximized {
        return previous.map(|p| Geometry { maximized: true, ..p });
    }
    let pos = w.outer_position().ok()?;
    let size = w.outer_size().ok()?;
    Some(Geometry { x: pos.x, y: pos.y, width: size.width, height: size.height, maximized: false })
}

/// First launch (nothing saved, or the saved spot is off every screen): fill most of the
/// screen's work area, centered, instead of the fixed 1280x800 default that left a small
/// window with empty space around it on a 1440x1000 Linux laptop .
pub fn first_run_geometry(work: Screen) -> Geometry {
    let (sx, sy, sw, sh) = work;
    let fit = |avail: u32, min: u32| ((avail as u64 * 9 / 10) as u32).max(min.min(avail)).min(avail);
    let (width, height) = (fit(sw, MIN_W), fit(sh, MIN_H));
    Geometry {
        x: sx + ((sw - width) / 2) as i32,
        y: sy + ((sh - height) / 2) as i32,
        width,
        height,
        // Linux window managers place a maximized window cleanly against panels and docks.
        maximized: cfg!(target_os = "linux"),
    }
}

/// First launch content size: the frame comes off the outer size, but the saved-size minimum
/// does not apply, so the window never exceeds a work area smaller than 800x600.
fn first_run_inner_size(g: Geometry, outer: (u32, u32), inner: (u32, u32)) -> (u32, u32) {
    (g.width.saturating_sub(outer.0.saturating_sub(inner.0)).max(1),
     g.height.saturating_sub(outer.1.saturating_sub(inner.1)).max(1))
}

fn size_to_screen(w: &tauri::WebviewWindow) {
    let monitor = w.current_monitor().ok().flatten().or_else(|| w.primary_monitor().ok().flatten());
    let Some(m) = monitor else { return };
    let a = m.work_area();
    let g = first_run_geometry((a.position.x, a.position.y, a.size.width, a.size.height));
    if let (Ok(outer), Ok(inner)) = (w.outer_size(), w.inner_size()) {
        let (width, height) = first_run_inner_size(g, (outer.width, outer.height), (inner.width, inner.height));
        let _ = w.set_size(tauri::PhysicalSize::new(width, height));
    }
    let _ = w.set_position(tauri::PhysicalPosition::new(g.x, g.y));
    if g.maximized { let _ = w.maximize(); }
}

/// Apply a saved geometry to the main window at startup, or size it to the screen.
pub fn restore(w: &tauri::WebviewWindow, data: &Path) {
    let Some(g) = load(data) else { return size_to_screen(w) };
    let screens: Vec<Screen> = w.available_monitors().unwrap_or_default().iter()
        .map(|m| (m.position().x, m.position().y, m.size().width, m.size().height)).collect();
    if !restorable(&g, &screens) { return size_to_screen(w); }
    let g = clamped(g);
    if let (Ok(outer), Ok(inner)) = (w.outer_size(), w.inner_size()) {
        let (width, height) = restored_inner_size(g, (outer.width, outer.height), (inner.width, inner.height));
        let _ = w.set_size(tauri::PhysicalSize::new(width, height));
    }
    let _ = w.set_position(tauri::PhysicalPosition::new(g.x, g.y));
    if g.maximized { let _ = w.maximize(); }
}

/// Position only: no test transport, IPC, provider, or permission hook is exposed.
/// The signed private Preview and an explicit disposable HOME must both match.
#[cfg(any(feature = "team", target_os = "macos"))]
pub fn offscreen_qualification(identifier: &str, qualification: &str, home: &str, fixed_home: &str) -> bool {
    identifier == "xyz.huggingbay.desktop.preview" && qualification == "1" && home == fixed_home
        && matches!(home, "/private/tmp/hbappfinal2-qa/home-new" | "/private/tmp/hbappfinal2-qa/home-inventory"
            | "/private/tmp/hbappsetupfix-qa/home-new" | "/private/tmp/hbappsetupfix-qa/home-inventory"
            | "/private/tmp/hbappfix-qa/home-new" | "/private/tmp/hbappfix-qa/home-inventory"
            | "/private/tmp/hbr2-qa/home-new" | "/private/tmp/hbr2-qa/home-inventory"
            | "/private/tmp/hbr3-qa/home-new" | "/private/tmp/hbr3-qa/home-inventory")
}

/// Window-event hook: remember moves/resizes, write for sure on close.
pub fn on_event(w: &tauri::Window, event: &tauri::WindowEvent) {
    use tauri::Manager;
    if w.label() != "main" { return; }
    let force = matches!(event, tauri::WindowEvent::CloseRequested { .. } | tauri::WindowEvent::Destroyed | tauri::WindowEvent::Focused(false));
    if !force && !matches!(event, tauri::WindowEvent::Moved(_) | tauri::WindowEvent::Resized(_)) { return; }
    let Some(saver) = w.app_handle().try_state::<Saver>() else { return };
    let previous = saver.last.lock().ok().and_then(|l| l.map(|(_, g)| g)).or_else(|| load(&saver.data));
    if let Some(g) = read_window(w, previous) { saver.record(g, force); }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MAIN: Screen = (0, 0, 2560, 1440);

    #[test]
    fn first_run_fills_most_of_the_screen_centered() {
        let g = first_run_geometry((0, 26, 1440, 974));
        assert_eq!((g.width, g.height), (1296, 876));
        assert_eq!((g.x, g.y), (72, 26 + 49));
        let big = first_run_geometry(MAIN);
        assert_eq!((big.width, big.height), (2304, 1296));
        assert_eq!(big.maximized, cfg!(target_os = "linux"));
    }

    #[test]
    fn first_run_never_exceeds_a_small_screen_and_keeps_minimums_when_it_can() {
        let g = first_run_geometry((0, 0, 820, 640));
        assert_eq!((g.width, g.height), (800, 600));
        let tiny = first_run_geometry((0, 0, 700, 500));
        assert_eq!((tiny.width, tiny.height), (700, 500));
        assert_eq!((tiny.x, tiny.y), (0, 0));
    }

    #[test]
    fn first_run_content_size_stays_inside_a_small_work_area() {
        let tiny = first_run_geometry((0, 0, 700, 500));
        // 2 px side borders and a 30 px title bar come off; no 800x600 floor on first launch.
        assert_eq!(first_run_inner_size(tiny, (704, 530), (700, 500)), (696, 470));
        assert_eq!(restored_inner_size(tiny, (704, 530), (700, 500)), (MIN_W, MIN_H));
        let big = first_run_geometry(MAIN);
        assert_eq!(first_run_inner_size(big, (1284, 830), (1280, 800)), (2300, 1266));
    }

    fn g(x: i32, y: i32) -> Geometry { Geometry { x, y, width: 1280, height: 800, maximized: false } }



    #[test]
    fn saved_position_round_trips() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(load(dir.path()), None);
        let saved = Geometry { x: 311, y: 127, width: 1100, height: 760, maximized: true };
        save(dir.path(), &saved).unwrap();
        assert_eq!(load(dir.path()), Some(saved));
    }

    #[test]
    fn restores_on_a_connected_screen_only() {
        assert!(restorable(&g(311, 127), &[MAIN]));
        // Second monitor to the left (negative coordinates, Windows layout).
        assert!(restorable(&g(-1500, 200), &[MAIN, (-1920, 0, 1920, 1080)]));
        // That monitor is gone now: do not open off-screen.
        assert!(!restorable(&g(-1500, 200), &[MAIN]));
        // Title strip above the top edge: unreachable, not restored.
        assert!(!restorable(&g(100, -400), &[MAIN]));
        // Mostly off the right edge but the grab strip is visible: restored.
        assert!(restorable(&g(2400, 300), &[MAIN]));
        assert!(!restorable(&g(2550, 300), &[MAIN]));
        // Nonsense sizes are ignored.
        assert!(!restorable(&Geometry { width: 10, height: 10, ..g(0, 0) }, &[MAIN]));
        assert!(!restorable(&g(0, 0), &[]));
    }

    #[test]
    fn restored_size_respects_minimums() {
        let small = clamped(Geometry { width: 500, height: 400, ..g(10, 10) });
        assert_eq!((small.width, small.height), (800, 600));
    }

    #[test]
    fn framed_window_does_not_grow_on_repeated_restore() {
        // HP Windows: a 1280x800 content area has a 16x39 physical-pixel frame.
        let mut saved = Geometry { width: 1296, height: 839, ..g(311, 127) };
        for _ in 0..3 {
            let size = restored_inner_size(saved, (1296, 839), (1280, 800));
            assert_eq!(size, (1280, 800));
            saved.width = size.0 + 16;
            saved.height = size.1 + 39;
        }
        assert_eq!((saved.width, saved.height), (1296, 839));
    }

    #[test]
    fn restored_content_size_handles_borderless_windows_and_minimums() {
        assert_eq!(restored_inner_size(g(0, 0), (1280, 800), (1280, 800)), (1280, 800));
        let small = Geometry { width: 800, height: 600, ..g(0, 0) };
        assert_eq!(restored_inner_size(small, (1296, 839), (1280, 800)), (800, 600));
        assert_eq!(restored_inner_size(small, (0, 0), (1280, 800)), (800, 600));
    }

    #[test]
    fn saver_throttles_drags_but_forces_on_close() {
        let dir = tempfile::tempdir().unwrap();
        let s = Saver::new(dir.path().to_path_buf());
        s.record(g(10, 10), false);
        assert_eq!(load(dir.path()), Some(g(10, 10)));
        s.record(g(20, 20), false); // inside the throttle window
        assert_eq!(load(dir.path()), Some(g(10, 10)));
        s.record(g(30, 30), true); // close/exit
        assert_eq!(load(dir.path()), Some(g(30, 30)));
    }
}

//! Optional menu-bar quick ask: a tiny always-on-top window and a global shortcut.
//! Enabled only when `prefs.menu_bar_quick_ask` is true (default off).

use tauri::{
    image::Image,
    menu::{Menu, MenuItem},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
    AppHandle, Manager, WebviewUrl, WebviewWindowBuilder,
};
use tauri_plugin_global_shortcut::{Code, GlobalShortcutExt, Modifiers, Shortcut};

pub const WINDOW_LABEL: &str = "quick-ask";
pub use crate::quick_ask_policy::default_shortcut;

pub fn parse_shortcut(value: &str) -> Result<Shortcut, String> {
    // A bounded set avoids swallowing typing shortcuts and works on all three OSes.
    match value {
        "Super+Shift+Space" => Ok(Shortcut::new(Some(Modifiers::SUPER | Modifiers::SHIFT), Code::Space)),
        "Alt+Space" => Ok(Shortcut::new(Some(Modifiers::ALT), Code::Space)),
        "Alt+Shift+Space" => Ok(Shortcut::new(
            Some(Modifiers::ALT | Modifiers::SHIFT),
            Code::Space,
        )),
        "Control+Shift+Space" => Ok(Shortcut::new(
            Some(Modifiers::CONTROL | Modifiers::SHIFT),
            Code::Space,
        )),
        _ => Err("Choose one of the Quick ask shortcuts.".into()),
    }
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QuickAskStatus {
    pub registered: bool,
    pub shortcut: String,
    pub error: Option<String>,
}

pub fn registered(app: &AppHandle) -> bool {
    let prefs = app.state::<crate::commands::AppState>().prefs.read();
    prefs.menu_bar_quick_ask && parse_shortcut(&prefs.quick_ask_shortcut)
        .is_ok_and(|key| app.global_shortcut().is_registered(key))
}

#[tauri::command]
pub fn quick_ask_status(app: AppHandle) -> QuickAskStatus {
    let prefs = app.state::<crate::commands::AppState>().prefs.read();
    let live = registered(&app);
    QuickAskStatus {
        registered: live,
        shortcut: prefs.quick_ask_shortcut,
        error: (prefs.menu_bar_quick_ask && !live).then(|| "Shortcut unavailable. Choose another shortcut or try turning Quick ask on again.".into()),
    }
}

pub fn sync(app: &AppHandle, enabled: bool) -> Result<(), String> {
    let value = app
        .state::<crate::commands::AppState>()
        .prefs
        .read()
        .quick_ask_shortcut;
    apply(app, enabled, &value)
}

fn apply(app: &AppHandle, enabled: bool, value: &str) -> Result<(), String> {
    let key = parse_shortcut(value)?;
    let gs = app.global_shortcut();
    if enabled {
        // Register before making UI: a conflict must leave the previous choice intact.
        if !gs.is_registered(key) {
            gs.register(key).map_err(|_| {
                "That shortcut is in use or unavailable. Choose another Quick ask shortcut."
                    .to_string()
            })?;
        }
        if let Err(error) = ensure_window(app).and_then(|_| ensure_tray(app)) {
            let _ = gs.unregister(key);
            return Err(error);
        }
    } else {
        if gs.is_registered(key) {
            gs.unregister(key).map_err(|e| e.to_string())?;
        }
        remove_tray(app);
        if let Some(w) = app.get_webview_window(WINDOW_LABEL) {
            let _ = w.hide();
        }
    }
    Ok(())
}

#[tauri::command]
pub fn quick_ask_configure(
    app: AppHandle,
    shortcut: String,
) -> Result<crate::prefs::Prefs, String> {
    parse_shortcut(&shortcut)?;
    let state = app.state::<crate::commands::AppState>();
    let old = state.prefs.read();
    if old.quick_ask_shortcut == shortcut {
        if old.menu_bar_quick_ask && !registered(&app) { apply(&app, true, &shortcut)?; }
        return Ok(old);
    }
    if old.menu_bar_quick_ask {
        apply(&app, true, &shortcut)?;
    }
    if old.menu_bar_quick_ask && app.global_shortcut().is_registered(parse_shortcut(&old.quick_ask_shortcut)?) {
        if let Err(error) = app
            .global_shortcut()
            .unregister(parse_shortcut(&old.quick_ask_shortcut)?)
        {
            let _ = app.global_shortcut().unregister(parse_shortcut(&shortcut)?);
            return Err(format!("Could not release the previous shortcut: {error}"));
        }
    }
    match state
        .prefs
        .update(("Quick ask shortcut", "Previous shortcut"), |p| {
            p.quick_ask_shortcut = shortcut.clone()
        }) {
        Ok(prefs) => Ok(prefs),
        Err(error) => {
            if old.menu_bar_quick_ask {
                let _ = app.global_shortcut().unregister(parse_shortcut(&shortcut)?);
                apply(&app, true, &old.quick_ask_shortcut)?;
            }
            Err(error.to_string())
        }
    }
}

pub fn toggle(app: &AppHandle) -> Result<(), String> {
    if let Some(w) = app.get_webview_window(WINDOW_LABEL) {
        if w.is_visible().unwrap_or(false) {
            return hide(app);
        }
    }
    show(app)
}

pub fn show(app: &AppHandle) -> Result<(), String> {
    if !app
        .state::<crate::commands::AppState>()
        .prefs
        .read()
        .menu_bar_quick_ask
    {
        return Err("Turn on Quick ask in Settings first.".into());
    }
    ensure_window(app)?;
    let w = app
        .get_webview_window(WINDOW_LABEL)
        .ok_or("Quick ask window missing")?;
    if !w.is_visible().unwrap_or(false) {
        crate::quick_ask_focus::remember();
    }
    w.show().map_err(|e| e.to_string())?;
    w.set_focus().map_err(|e| e.to_string())?;
    Ok(())
}

fn hide(app: &AppHandle) -> Result<(), String> {
    if let Some(w) = app.get_webview_window(WINDOW_LABEL) {
        w.hide().map_err(|e| e.to_string())?;
    }
    crate::quick_ask_focus::restore();
    Ok(())
}

#[tauri::command]
pub fn quick_ask_hide(app: AppHandle) -> Result<(), String> {
    hide(&app)
}

#[tauri::command]
pub fn quick_ask_open_main(app: AppHandle, draft: String) -> Result<(), String> {
    use tauri::Emitter;
    let w = app.get_webview_window("main").ok_or("Tug window missing")?;
    // Handoff is a draft only. The main window never sends it automatically.
    w.emit("quick-ask-draft", crate::diagnostics::redact_tug_text(&draft))
        .map_err(|e| e.to_string())?;
    if let Some(quick) = app.get_webview_window(WINDOW_LABEL) {
        let _ = quick.hide();
    }
    crate::quick_ask_focus::forget();
    crate::work_guard::note_shown();
    w.show().map_err(|e| e.to_string())?;
    let _ = w.unminimize();
    w.set_focus().map_err(|e| e.to_string())
}

pub fn on_window_event(window: &tauri::Window, event: &tauri::WindowEvent) {
    if window.label() == WINDOW_LABEL {
        if let tauri::WindowEvent::CloseRequested { api, .. } = event {
            api.prevent_close();
            let _ = hide(window.app_handle());
        }
    }
}

fn ensure_window(app: &AppHandle) -> Result<(), String> {
    if app.get_webview_window(WINDOW_LABEL).is_some() {
        return Ok(());
    }
    WebviewWindowBuilder::new(
        app,
        WINDOW_LABEL,
        WebviewUrl::App("index.html#/quick-ask".into()),
    )
    .title("Ask Tug")
    .inner_size(560.0, 360.0)
    .min_inner_size(360.0, 260.0)
    .resizable(true)
    .maximizable(false)
    .always_on_top(true)
    .visible(false)
    .center()
    .build()
    .map_err(|e| e.to_string())?;
    Ok(())
}

fn tray_icon(app: &AppHandle) -> Result<Image<'_>, String> {
    if let Some(icon) = app.default_window_icon() {
        return Ok(icon.clone());
    }
    Err("no app icon".into())
}

fn ensure_tray(app: &AppHandle) -> Result<(), String> {
    if app.tray_by_id(WINDOW_LABEL).is_some() {
        return Ok(());
    }
    let show_item = MenuItem::with_id(app, "quick-ask-show", "Quick ask", true, None::<&str>)
        .map_err(|e| e.to_string())?;
    // Every platform: a way back to the main window (on a Mac it can be closed while the app keeps running).
    let main_item = MenuItem::with_id(app, "quick-ask-open-main", "Open The Hugging Bay", true, None::<&str>)
        .map_err(|e| e.to_string())?;
    let menu = Menu::with_items(app, &[&show_item, &main_item]).map_err(|e| e.to_string())?;
    let icon = tray_icon(app)?;
    let _tray = TrayIconBuilder::with_id(WINDOW_LABEL)
        .icon(icon)
        .menu(&menu)
        .tooltip("Quick ask")
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| {
            if event.id.as_ref() == "quick-ask-show" {
                let _ = show(app);
            }
            if event.id.as_ref() == "quick-ask-open-main" {
                crate::work_guard::show_main(app);
            }
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                let _ = show(tray.app_handle());
            }
        })
        .build(app)
        .map_err(|e| e.to_string())?;
    Ok(())
}

fn remove_tray(app: &AppHandle) {
    let _ = app.remove_tray_by_id(WINDOW_LABEL);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn safe_default_and_legacy_choice_are_supported() {
        assert!(parse_shortcut(&default_shortcut()).is_ok());
        assert!(parse_shortcut("Super+Shift+Space").unwrap().matches(Modifiers::SUPER | Modifiers::SHIFT, Code::Space));
    }
    #[test]
    fn alternatives_and_invalid_values() {
        assert!(parse_shortcut("Alt+Shift+Space")
            .unwrap()
            .matches(Modifiers::ALT | Modifiers::SHIFT, Code::Space));
        assert!(parse_shortcut("Control+Shift+Space")
            .unwrap()
            .matches(Modifiers::CONTROL | Modifiers::SHIFT, Code::Space));
        for invalid in ["Space", "Alt+A", "", "Cmd+Q"] {
            assert!(parse_shortcut(invalid).is_err());
        }
    }
}

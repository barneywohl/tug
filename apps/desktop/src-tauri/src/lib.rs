//! The Hugging Bay desktop — Rust core.
//!
//! Honesty law (APP_BUILD_HANDOFF §2.7, §6.1, §7.1): every screen is
//! callback-driven — a line renders only when its REAL event completes.
//! `Ready` only after a real load; `Complete` only after the answer is on
//! disk; `✓ Checked` only after a real SHA-256 match. There is no timed/faked
//! progress anywhere.
//!
//! Slices:
//! - W1 first-run: the machine probe (`probe`), launch routing (`launch`).
//! - W2 discover/detail/download: the catalog + NV-5 serve check (`catalog`),
//!   the streaming download + real SHA-256 check (`download`, `verify`),
//!   disk truth (`disk`).
//! - W3 chat: the engine (F8) — `engine/`: llama.cpp via `llama-cpp-2` with
//!   Metal on macOS when the `llama-engine` feature is on (default); otherwise
//!   the honest `NotWiredEngine` that never claims running.
//! - W4 library/answers/downloads: the on-disk store — library (models ·
//!   answers · Recently deleted) and chats (threads · drafts · session) —
//!   `store.rs`; the shared fit object — `fit.rs`.
//! - W5 settings: prefs with read-back (`prefs`), the atomic copy-verify-delete
//!   move (`mover`), the update check (`updates`), the append-only egress
//!   journal every request goes through (`net`, `egress`), corrupt-list
//!   rebuild (`rebuild`).
//!
//! Assembly seams (v1):
//! - ONE download record: `download::Job` in `downloads.json`, written by the
//!   downloader, read by the Downloads list and the rail. `library.json` holds
//!   models · answers · deleted only.
//! - ONE fit rule: `fit.rs`. The catalog rows and serve-check files carry a
//!   `fit` computed here; no surface computes its own.
//! - ONE engine-loaded truth: the engine runtime. The move guard and the
//!   delete-forever guard read it; nothing else sets it.
//! - ONE models dir: the prefs `downloads_dir` (default `<data>/models`),
//!   shared by the downloader, the store and the mover.

mod startup_trace;
mod profile_lock;
pub mod blob_store;
pub mod capability;

pub mod catalog;
pub mod crash_report;
/// Owner-first device guard for every local and mesh job (release flag `deviceGuard`).
pub mod device_guard;
pub mod commands;

pub mod disk;
pub mod desktop024;
pub mod download;
#[cfg(test)]
mod e2e;
pub mod egress;
pub mod diagnostics;
pub mod engine;
pub mod mlx_models;
pub mod mlx_runtime;
pub mod fit;
pub mod gui_preflight;
pub mod hardware_recommendation;
pub mod default_model;
pub mod default_model_hardware;
pub mod first_chat;
pub mod file_chat;
#[cfg(not(target_os = "macos"))]
pub mod headless;
pub mod labels;
pub mod local_api;

pub mod conductor_skills;

pub mod launch;
pub mod linux_identity;
pub mod linux_render;
pub mod mover;
pub mod net;
pub mod disk_speed;
pub mod open_file;
pub mod model_link;
pub mod model_storage;
mod model_delete;
mod menu_shape;
pub mod paths;
pub mod prefs;
pub mod probe;
pub mod quick_ask;
mod quick_ask_policy;
mod crew_locations;
mod quick_ask_focus;
mod crew;
pub mod rebuild;
pub mod runtime_server;

pub mod stops;
pub mod store;
pub mod window_geometry;
pub mod win_paths;

pub mod updates;
mod install_location;
mod community_endpoints;
mod work_guard;

mod tug_folder;
pub mod verify;

use std::sync::atomic::{AtomicBool, AtomicU32};
use std::sync::{Arc, Mutex};
use tauri::{Emitter, Manager};

#[derive(Default)]
struct AppExit {
    result: Mutex<Option<Result<(), String>>>,
}

/// macOS Command-Q can reach `Exit` without destroying the window first.
/// Keep native teardown synchronous: AppKit may call exit as soon as we return.
pub(crate) fn shutdown_app(app: &tauri::AppHandle) -> Result<(), String> {
    // Native termination (including logout/restart) cannot wait for a dialog.
    let exit = app.state::<AppExit>();
    let mut result = exit.result.lock().map_err(|_| "App shutdown could not finish.")?;
    // A saved local result ends here; a failed one is tried again, so "Try Quit again" can succeed.
    if let Some(Ok(())) = result.as_ref() { return Ok(()); }
    let stopped = if let Some(state) = app.try_state::<commands::AppState>() {
        state.local_api.shutdown();

        if let Some(rt) = app.try_state::<runtime_server::Manager>() { rt.stop(); }

        engine::runtime::shutdown_session(&state.runtime, &state.store)
    } else { Ok(()) };
    *result = Some(stopped.clone());
    stopped
}

mod chat_file_export;
#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
mod webview_custody;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    startup_trace::point("run");

    linux_identity::prime_before_webview();
    let builder = tauri::Builder::default();
    #[cfg(any(target_os = "linux", target_os = "windows"))]
    let builder = builder.plugin(tauri_plugin_single_instance::init(|app, args, _cwd| {
        model_link::receive_args(app, args.into_iter().skip(1));
    }));
    let builder = builder
        .manage(AppExit::default())
        .manage(open_file::OpenedFiles::default())
        .manage(model_link::ModelLinks::default())
        .manage(model_link::AppLinks::default())
        .manage(chat_file_export::ExportLocations::default())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        // Registered so a signed build can install updates; inert unless
        // release-flags.json `signedUpdater` is true (see commands::update_install).
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(
            tauri_plugin_global_shortcut::Builder::new()
                .with_handler(|app, shortcut, event| {
                    use tauri_plugin_global_shortcut::ShortcutState;
                    if event.state != ShortcutState::Pressed {
                        return;
                    }
                    let Some(state) = app.try_state::<commands::AppState>() else { return; };
                    let prefs = state.prefs.read();
                    if quick_ask::parse_shortcut(&prefs.quick_ask_shortcut).as_ref().ok() != Some(shortcut) {
                        return;
                    }
                    if let Some(state) = app.try_state::<commands::AppState>() {
                        if !state.prefs.read().menu_bar_quick_ask {
                            return;
                        }
                    }
                    let _ = quick_ask::toggle(app);
                })
                .build(),
        );
    // Real-window truth: when macOS reclaims the WebContent process (memory
    // pressure, a renderer crash), WKWebView keeps a blank view forever —
    // seen live on 2026-09-26 as an all-grey window after an idle hour. The
    // app's state is on disk (persist-before-complete), so a reload is honest:
    // it re-renders what is really there. Nothing is faked or retried silently.
    #[cfg(target_os = "macos")]
    let builder = builder.on_web_content_process_terminate(|webview| {
        let _ = webview.reload();
    });
    let context = tauri::generate_context!();
    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    let context = {
        let mut context = context;
        for window in &mut context.config_mut().app.windows {
            if window.label == "main" {
                window.create = false;
            }
        }
        context
    };
    builder
        .on_window_event(|window, event| {
            #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
            if window.app_handle().try_state::<webview_custody::CaptureOnly>().is_some() {
                return;
            }
            quick_ask::on_window_event(window, event);
            work_guard::on_window_event(window, event);
        })
        .on_page_load(|_, payload| startup_trace::point(if matches!(payload.event(), tauri::webview::PageLoadEvent::Finished) { "page-finished" } else { "page-started" }))
        .setup(|app| {
            startup_trace::point("setup-start");
            let data = paths::review_data_dir(app.path().app_data_dir().expect("app data dir"));
            community_endpoints::validate()?;
            profile_lock::acquire(&data)?;
            startup_trace::point("ui-owner");
            #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
            if webview_custody::open_main(app.handle(), &data)? {
                return Ok(());
            }
            std::fs::create_dir_all(&data).ok();
            if diagnostics::upgrade_profile(&data).is_err() {
                eprintln!("Some Tug records could not be cleaned. Affected stores may require repair.");
            }
            // Decide new versus existing install before any profile writes.
            // A failed rollout write fails closed to the legacy first run.
            if let Err(error) = first_chat::initialize(&data) {
                eprintln!("first chat rollout: {error}");
            }
            startup_trace::point("first-chat");
            engine::backend_choice::set_cache_dir(data.clone());
            let dirs = paths::Dirs::new(data.clone());
            let journal = egress::Journal::new(dirs.egress_file());
            let net = net::Net::background(journal);
            let prefs = prefs::PrefsStore::new(dirs.prefs_file());
            engine::apple::set_settings_off(prefs.read().desktop_one_minute_off);
            let models_dir = prefs
                .read()
                .downloads_dir
                .map(std::path::PathBuf::from)
                .unwrap_or_else(|| dirs.default_models_dir());

            // W4/W3: the store (library + chats) shares the models dir.
            startup_trace::point("prefs");
            let store = store::Store::new(data.clone()).with_models_dir(models_dir.clone());
            startup_trace::point("store");

            let handle = app.handle().clone();
            let emit: download::Emit = Arc::new(move |job: &download::Job| {
                let _ = handle.emit(download::JOB_EVENT, job.clone());
            });
            let downloads = download::DownloadManager::new(net.clone(), dirs.downloads_file(), models_dir, emit);
            // Seam: a download that reaches Ready (real SHA-256 match) becomes a
            // library row (`checked: true`, app-managed). The row id is written
            // back onto the job as `libraryModelId`.
            downloads.set_ready_hook(commands::ready_hook(store.clone()));

            let runtime = Arc::new(Mutex::new(Some(engine::runtime::EngineRuntime::start(
                Box::new(engine::selection::SelectingEngine::new(data.clone(), prefs.clone(), commands::build_engine())),
                store.clone(),
                Arc::new(commands::WindowSink(app.handle().clone())),
            ))));

            let local_api = local_api::LocalApiManager::new(
                runtime.clone(),
                prefs.clone(),
                data.join("local_api.jsonl"),
            );
            let start_local_api = local_api.clone();

            // Put the window back where the person left it (0.2.7).
            if let Some(main) = app.get_webview_window("main") { window_geometry::restore(&main, &data); }
            app.manage(window_geometry::Saver::new(data.clone()));

            // Hugging Bay Runtime (local OpenAI-compatible server), off by default.
            let runtime_server = runtime_server::Manager::new(data.clone(), store.clone());
            let start_runtime_server = runtime_server.clone();
            app.manage(runtime_server);

            let crash_log = crash_report::CrashLog::new(dirs.crash_reports_file());
            if crash_log.upgrade_custody().is_err() {
                eprintln!("Tug could not clean some existing diagnostic records.");
            }
            crash_report::install_panic_hook(crash_log.clone());

            let state = commands::AppState {
                dirs,
                net,
                prefs,
                crash_log,
                downloads: downloads.clone(),
                catalog_requests: catalog::SearchRequests::default(),
                file_jobs: file_chat::Jobs::default(),
                store,
                runtime,
                local_api,
                models_gate: Arc::new(tokio::sync::Mutex::new(())),
                presets_gate: Mutex::new(()),
                move_cancel: Arc::new(AtomicBool::new(false)),
                mlx_cancel: Arc::new(AtomicBool::new(false)),
                move_strikes: Arc::new(AtomicU32::new(0)),
                auto_check_running: Arc::new(AtomicBool::new(false)),
                os_family: probe::detect_os_family().to_string(),
                bundle_version: app.package_info().version.to_string(),
                download_page_url: app
                    .config()
                    .plugins
                    .0
                    .get("huggingBay")
                    .and_then(|v| v.get("downloadPageUrl"))
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|u| !u.is_empty())
                    .map(String::from),
            };
            app.manage(state);
            // Native window truth: the window paints its own background in the
            // page's tone BEFORE the web content arrives (no white flash in dark
            // mode), and the drag strip under the overlay title bar is the page.
            // Review-only hooks for the real-window screenshot lane:
            //   HB_THEME=dark|light   pins the window theme (system appearance untouched)
            //   HB_WINDOW_SIZE=WxH    opens at that logical size (min-size check)
            if let Some(window) = app.get_webview_window("main") {


                let dark = matches!(window.theme(), Ok(tauri::Theme::Dark));
                let bg = if dark { tauri::window::Color(0, 0, 0, 255) } else { tauri::window::Color(255, 255, 255, 255) };
                let _ = window.set_background_color(Some(bg));
                startup_trace::point("window-show-call");
                window.show()?;
                startup_trace::point("window-shown");
            }
            install_location::notify(app.handle());
            startup_trace::point("install-location");
            tauri::async_runtime::spawn_blocking(move || {
                if let Err(error) = start_local_api.ensure_from_prefs() { eprintln!("local api: {error}"); }
                start_runtime_server.ensure_from_settings();
            });



            #[cfg(any(target_os = "linux", target_os = "windows"))]
            model_link::receive_args(app.handle(), std::env::args().skip(1));

            // FC-A3: Advanced leaves Settings for the app menu (the W5 proposal's
            // "app menu owns it"). On macOS "the app menu" is the application
            // menu itself, so the items live there in Apple's order:
            //   About · — · Settings… (Cmd+,) · Advanced Settings… · — · Services …
            // The predefined About panel is replaced by the in-app About page
            // (W1-ABOUT-2 carries the locked copy; the native panel carries none).
            // Each item emits a `menu://*` event and the renderer routes.
            {
                use tauri::menu::{Menu, MenuItemBuilder};
                use tauri::menu::MenuItemKind;
                #[cfg(not(target_os = "windows"))]
                use tauri::menu::PredefinedMenuItem;
                let menu = Menu::default(app.handle())?;
                // tug-0115 (d): GTK leaves predefined Window and Undo/Redo items out, so the
                // Window menu opened empty on Linux. Build the items muda draws there instead.
                for item in menu.items()? {
                    let MenuItemKind::Submenu(sub) = &item else { continue };
                    let title = sub.text()?.replace('&', "");
                    if title == "Window" {
                        if let Some(custom) = menu_shape::custom_window_items(std::env::consts::OS) {
                            for child in sub.items()? { sub.remove(&child)?; }
                            for entry in custom { sub.append(&MenuItemBuilder::with_id(entry.id, entry.label).build(app)?)?; }
                        }
                    } else if title == "Edit" {
                        if let Some(edit) = menu_shape::edit_items(std::env::consts::OS) {
                            use tauri::menu::PredefinedMenuItem as P;
                            for child in sub.items()? { sub.remove(&child)?; }
                            for entry in edit {
                                match entry {
                                    menu_shape::EditItem::Undo => sub.append(&P::undo(app, None)?)?,
                                    menu_shape::EditItem::Redo => sub.append(&P::redo(app, None)?)?,
                                    menu_shape::EditItem::Separator => sub.append(&P::separator(app)?)?,
                                    menu_shape::EditItem::Cut => sub.append(&P::cut(app, None)?)?,
                                    menu_shape::EditItem::Copy => sub.append(&P::copy(app, None)?)?,
                                    menu_shape::EditItem::Paste => sub.append(&P::paste(app, None)?)?,
                                    menu_shape::EditItem::SelectAll => sub.append(&P::select_all(app, None)?)?,
                                }
                            }
                        }
                    }
                }
                let quit_label = if cfg!(target_os = "windows") { "&Exit" } else { "Quit The Hugging Bay" };
                let guarded_quit = MenuItemBuilder::with_id("guarded-quit", quit_label).accelerator("CmdOrCtrl+Q").build(app)?;
                #[cfg(target_os = "windows")]
                for item in menu.items()? {
                    if let MenuItemKind::Submenu(sub) = item {
                        for (index, child) in sub.items()?.into_iter().enumerate() {
                            if matches!(&child, MenuItemKind::Predefined(p) if p.text()?.replace('&', "") == "Exit") {
                                // muda's predefined Exit posts WM_QUIT outside our guard.
                                // Insert into the attached File submenu so its root HACCEL
                                // also registers Ctrl-Q (prebuilt descendants are not gathered).
                                sub.remove(&child)?;
                                sub.insert(&guarded_quit, index)?;
                            }
                        }
                    }
                }
                let about = MenuItemBuilder::with_id("about", "About The Hugging Bay").build(app)?;
                let settings = MenuItemBuilder::with_id("settings", "Settings…").accelerator("CmdOrCtrl+,").build(app)?;
                let advanced = MenuItemBuilder::with_id("advanced", "Advanced Settings…").build(app)?;
                let palette = MenuItemBuilder::with_id("palette", "Command Palette")
                    .accelerator("CmdOrCtrl+K")
                    .build(app)?;
                let shortcuts = MenuItemBuilder::with_id("keyboard-shortcuts", "Keyboard shortcuts")
                    .accelerator("CmdOrCtrl+/")
                    .build(app)?;
                let new_chat = MenuItemBuilder::with_id("new-chat", "New Chat")
                    .accelerator("CmdOrCtrl+Shift+N")
                    .build(app)?;
                let model_switcher = MenuItemBuilder::with_id("model-switcher", "Switch Model")
                    .accelerator("CmdOrCtrl+Shift+M")
                    .build(app)?;
                let nav_tug = MenuItemBuilder::with_id("nav-tug", "Tug").accelerator("CmdOrCtrl+1").build(app)?;
                let nav_tasks = MenuItemBuilder::with_id("nav-tasks", "Tasks").accelerator("CmdOrCtrl+2").build(app)?;
                let nav_discover = MenuItemBuilder::with_id("nav-discover", "Discover").accelerator("CmdOrCtrl+3").build(app)?;
                let nav_library = MenuItemBuilder::with_id("nav-library", "Library").accelerator("CmdOrCtrl+4").build(app)?;
                let nav_settings = MenuItemBuilder::with_id("nav-settings", "Settings").accelerator("CmdOrCtrl+5").build(app)?;
                let discover_search = MenuItemBuilder::with_id("discover-search", "Search Models")
                    .accelerator("CmdOrCtrl+Shift+F")
                    .build(app)?;
                let copy_api = MenuItemBuilder::with_id("copy-api-url", "Copy Local API URL")
                    .accelerator("CmdOrCtrl+Shift+U")
                    .build(app)?;
                let export_chat = MenuItemBuilder::with_id("export-chat", "Export Chat")
                    .accelerator("CmdOrCtrl+Shift+E")
                    .build(app)?;
                use tauri::menu::SubmenuBuilder;
                let view_sub = SubmenuBuilder::new(app, "View")
                    .item(&palette)
                    .item(&new_chat)
                    .item(&model_switcher)
                    .item(&export_chat)
                    .separator()
                    .item(&nav_tug)
                    .item(&nav_tasks)
                    .item(&nav_discover)
                    .item(&nav_library)
                    .item(&nav_settings)
                    .item(&settings)
                    .separator()
                    .item(&discover_search)
                    .item(&copy_api)
                    .build()?;
                #[cfg(target_os = "macos")]
                let sep = PredefinedMenuItem::separator(app)?;
                #[cfg(target_os = "macos")]
                if let Some(MenuItemKind::Submenu(app_menu)) = menu.items()?.first() {
                    // Drop the predefined About (index 0) and its separator, then rebuild the head.
                    for item in app_menu.items()?.iter().take(2) {
                        let _ = app_menu.remove(item);
                    }
                    // AppKit's predefined Quit terminates outside the guarded menu action.
                    for item in app_menu.items()? {
                        if matches!(item, MenuItemKind::Predefined(ref predefined) if predefined.text()?.starts_with("Quit")) {
                            app_menu.remove(&item)?;
                        }
                    }
                    app_menu.append(&guarded_quit)?;
                    app_menu.insert_items(&[&about, &sep, &settings, &advanced, &PredefinedMenuItem::separator(app)?], 0)?;
                } else {
                    // Non-macOS: a Settings submenu holds the same items.
                    let sub = SubmenuBuilder::new(app, "Settings").item(&settings).item(&advanced).item(&about).build()?;
                    menu.append(&sub)?;
                }
                #[cfg(not(target_os = "macos"))]
                {
                    let sub = SubmenuBuilder::new(app, "Settings").item(&settings).item(&advanced).item(&about).build()?;
                    // desk-0294 walk: View and Settings go before Window and Help, the usual
                    // order on Windows and Linux, instead of trailing after Help.
                    // tug-windows-ux-r2: with the UX polish flag the Windows strip reads File Edit View Help, the usual
                    // pattern: Settings items open the File menu, the Window menu (the title bar has those buttons) goes,
                    // and About moves to Help.
                    #[cfg(target_os = "windows")]
                    let clean = option_env!("VITE_HB_TUG_UX_POLISH_1118") == Some("1");
                    #[cfg(not(target_os = "windows"))]
                    let clean = false;
                    #[cfg(target_os = "windows")]
                    if clean {
                        for item in menu.items()? {
                            if let MenuItemKind::Submenu(s) = &item {
                                let title = s.text()?.replace('&', "");
                                if title == "Window" { menu.remove(&item)?; }
                                else if title == "File" {
                                    s.insert(&tauri::menu::PredefinedMenuItem::separator(app)?, 0)?;
                                    s.insert(&advanced, 0)?;
                                    s.insert(&settings, 0)?;
                                }
                                else if title == "Help" {
                                    for child in s.items()? { if matches!(&child, MenuItemKind::Predefined(p) if p.text()?.replace('&', "").starts_with("About")) { s.remove(&child)?; } }
                                    s.append(&about)?;
                                }
                            }
                        }
                    }
                    let window_at = if clean { menu.items()?.iter().position(|item| {
                        matches!(item, MenuItemKind::Submenu(s) if s.text().map(|t| t.replace('&', "") == "Help").unwrap_or(false))
                    }) } else { menu.items()?.iter().position(|item| {
                        matches!(item, MenuItemKind::Submenu(s) if s.text().map(|t| t.replace('&', "") == "Window").unwrap_or(false))
                    }) };
                    match window_at {
                        Some(at) => {
                            menu.insert(&view_sub, at)?;
                            if !clean { menu.insert(&sub, at + 1)?; }
                        }
                        None => {
                            menu.append(&view_sub)?;
                            if !clean { menu.append(&sub)?; }
                        }
                    }
                    #[cfg(not(target_os = "windows"))]
                    {
                        // Attach first, then add the shortcut to the root accelerator table.
                        sub.append(&PredefinedMenuItem::separator(app)?)?;
                        sub.append(&guarded_quit)?;
                    }
                }
                #[cfg(target_os = "macos")]
                menu.append(&view_sub)?;
                let help = menu.items()?.into_iter().find_map(|item| match item {
                    MenuItemKind::Submenu(sub) if sub.text().map(|t| t.replace('&', "") == "Help").unwrap_or(false) => Some(sub),
                    _ => None,
                });
                if let Some(help) = help { help.append(&shortcuts)?; }
                else { menu.append(&SubmenuBuilder::new(app, "Help").item(&shortcuts).build()?)?; }
                app.set_menu(menu)?;
                app.on_menu_event(|handle, event| {
                    let id = event.id().as_ref();
                    if id == "guarded-quit" { work_guard::request_quit(handle); return; }
                    if let Some(action) = menu_shape::window_action(id) {
                        // The window the person is using; the main window if focus cannot be read.
                        let target = handle.webview_windows().into_values().find(|w| w.is_focused().unwrap_or(false))
                            .or_else(|| handle.get_webview_window("main"));
                        if let Some(window) = target {
                            let _ = match action {
                                menu_shape::WindowAction::Minimize => window.minimize(),
                                menu_shape::WindowAction::ToggleMaximize => if window.is_maximized().unwrap_or(false) { window.unmaximize() } else { window.maximize() },
                                // A close request, so the main window keeps its guarded quit.
                                menu_shape::WindowAction::Close => window.close(),
                            };
                        }
                        return;
                    }
                    if matches!(
                        id,
                        "advanced"
                            | "settings"
                            | "about"
                            | "palette"
                            | "keyboard-shortcuts"
                            | "new-chat"
                            | "model-switcher"
                            | "nav-discover"
                            | "nav-tug"
                            | "nav-tasks"
                            | "nav-library"
                            | "nav-settings"
                            | "discover-search"
                            | "copy-api-url"
                            | "export-chat"
                    ) {
                        let _ = handle.emit(&format!("menu://{id}"), ());
                    }
                });
            }
            // Linux: a startup web-process crash (no usable EGL/GPU) switches to
            // software drawing once, then explains what to install.
            #[cfg(target_os = "linux")]
            linux_render::watch(app.handle());
            // Restore saved progress; network transfers wait for Resume.
            tauri::async_runtime::spawn(async move {
                downloads.restore_on_launch();
            });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            tug_folder::tug_folder_read,
            tug_folder::tug_folder_write,
            tug_folder::tug_folder_notebooks,
            tug_folder::tug_folder_reveal,


            probe::probe_machine,
            launch::launch_context,
            launch::first_run_mark_done,
            engine::backend_choice::engine_backend_note,
            first_chat::first_chat_finish,
            // W2
            model_link::model_link_drain,
            model_link::app_link_drain,
            open_file::opened_files_drain,
            open_file::opened_file_pick,
            open_file::opened_file_info,
            open_file::opened_file_check,
            open_file::opened_file_check_local,
            open_file::opened_file_lookup,
            open_file::opened_file_cancel,
            open_file::opened_file_import,
            commands::machine_memory,

            commands::catalog_load,
            commands::catalog_search_page,
            commands::catalog_resolve_repo,
            commands::catalog_cached,
            commands::serve_check,
            commands::artifact_access,
            commands::disk_preflight,
            commands::download_start,
            commands::download_list,
            commands::download_pause,
            commands::download_resume,
            commands::download_cancel,
            commands::download_delete,
            commands::download_restart_fresh,
            commands::download_recheck,
            commands::download_diagnose,
            // W5
            commands::settings_view,
            desktop024::desktop_feature_set,
            hardware_recommendation::hardware_chat_recommendation,
            default_model::best_default_model,
            desktop024::storage_view,
            desktop024::storage_delete_model,
            desktop024::prompt_presets_get,
            desktop024::prompt_presets_pick_json,
            desktop024::prompt_presets_export,
            desktop024::prompt_presets_import,
            desktop024::prompt_presets_delete,
            commands::prefs_set_prefer_mlx,
            commands::desktop_mlx_status,
            commands::desktop_local_mlx_plan,
            commands::desktop_automatic_model,
            commands::desktop_mlx_prepare,
            commands::desktop_mlx_cancel_prepare,
            commands::prefs_set_automatic_mlx,
            commands::prefs_get,
            commands::prefs_set_menu_bar_quick_ask,
            commands::quick_ask_show,
            quick_ask::quick_ask_configure,
            quick_ask::quick_ask_status,
            quick_ask::quick_ask_hide,
            quick_ask::quick_ask_open_main,
            crew::crew_discover,
            commands::prefs_set_update_mode,
            commands::prefs_set_automatic_update_checks,
            commands::prefs_set_desktop_chat_threads,
            file_chat::commands::prefs_set_chat_with_files,
            engine::ollama::local_chat_models,
            file_chat::commands::file_chat_status,
            file_chat::commands::file_chat_install,
            file_chat::commands::file_chat_import,
            file_chat::commands::file_chat_import_bytes,
            file_chat::commands::file_chat_budget,
            file_chat::commands::file_chat_cancel,
            file_chat::commands::file_chat_view,
            file_chat::commands::file_chat_remove,
            file_chat::commands::file_chat_source,
            file_chat::commands::file_chat_pick,
            commands::prefs_set_crash_reports_enabled,
            commands::crash_report_list,
            commands::crash_report_preview,
            #[cfg(feature = "run-evidence")]
            commands::crash_report_capture_js,
            commands::update_check,
            commands::update_auto_check,
            commands::update_snooze,
            commands::update_install,
            commands::update_install_status,
            commands::update_restart,
            commands::move_pick_folder,
            commands::move_downloads,
            commands::move_cancel,
            commands::egress_view,
            commands::library_health,
            commands::library_repair,
            commands::library_rebuild,
            commands::reveal_downloads,
            commands::open_url,
            // W4
            commands::library_get,
            commands::library_import_file,
            commands::library_import_external,
            commands::library_rename,
            commands::library_delete,
            commands::library_put_back,
            commands::library_delete_forever,
            commands::answers_save,
            commands::downloads_check,
            commands::downloads_remove,
            commands::reveal_path,
            // W3
            commands::chats_launch,
            commands::chats_get,
            commands::session_exit,
            commands::session_mark_relaunch_seen,
            commands::session_set_active,
            commands::chat_send,
            commands::chat_egress,
            commands::chat_delete,
            commands::chat_restore,
            commands::chat_new,
            commands::chat_set_system_prompt,
            commands::chat_set_title,
            commands::chat_export,
            chat_file_export::save_file_native,
            chat_file_export::reveal_saved_export,
            commands::draft_set,
            commands::engine_load,
            commands::apple_llm_availability,
            commands::one_minute_runtime,
            commands::one_minute_set,
            model_storage::one_minute_found_files,
            commands::engine_stop,
            commands::engine_cancel_load,
            commands::engine_unload,
            commands::engine_status,
            commands::fit_biggest_that_fits,
            commands::fit_for_size,
            commands::desktop_installed_runtime,
            commands::desktop_fit_rows_for_plan,
            commands::desktop_run_plan,
            commands::desktop_run_plan_apply,
            commands::speed_receipt,
            commands::local_api_status,
            commands::local_api_set_enabled,

            runtime_server::runtime_server_status,
            runtime_server::runtime_server_set_enabled,
            runtime_server::runtime_server_set_model,
            runtime_server::runtime_server_set_port,
            runtime_server::runtime_server_new_token,

            work_guard::work_guard_tug_runs,

            conductor_skills::conductor_skills_read_folder,
            conductor_skills::conductor_skills_pick_folder,
            conductor_skills::conductor_skills_export,

            runtime_server::runtime_server_set_max_concurrent,
            model_storage::my_models_feature_set,
            model_storage::my_models_view,
            model_storage::my_models_delete,
            model_storage::my_models_reverify,
            model_storage::my_models_adopt_external,
        ])
        .build(context)
        .expect("error while building The Hugging Bay desktop app")
        .run(|app, event| {
            #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
            if app.try_state::<webview_custody::CaptureOnly>().is_some() {
                return;
            }
            if let tauri::RunEvent::ExitRequested { code, api, .. } = &event {
                // AppKit system termination reaches Exit directly in this Tao
                // version. A native last-window exit may reach this event first.
                // Window Close and our Quit menu already own their explicit guard.
                if cfg!(target_os = "macos") && code.is_none() {
                    work_guard::approve_exit();
                    if let Err(reason) = shutdown_app(app) { eprintln!("native app shutdown: {reason}"); }
                } else if !work_guard::approved() { api.prevent_exit(); work_guard::request_quit(app); }
            }
            if matches!(&event, tauri::RunEvent::Exit) {
                if let Err(reason) = shutdown_app(app) { eprintln!("app shutdown: {reason}"); }
            }
            #[cfg(target_os = "macos")]
            // A Dock click brings the main window back even while the Quick ask panel is up.
            if let tauri::RunEvent::Reopen { .. } = &event { work_guard::show_main(app); }
            #[cfg(target_os = "macos")]
            if let tauri::RunEvent::Opened { urls } = event { open_file::receive_urls(app, &urls); model_link::receive_urls(app, &urls); }
            #[cfg(not(target_os = "macos"))]
            let _ = (app, event);
        });
}

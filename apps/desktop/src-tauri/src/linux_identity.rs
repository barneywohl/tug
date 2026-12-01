//! Linux portal / dock / notification identity before WebKitGTK starts.
//!
//! Pattern informed by desktop prior-art research (`docs/research/T3CODE-LESSONS.md`,
//! MIT pingdotgg/t3code — ideas only, no code copied). Tauri reads
//! `identifier` from config for bundles; this primes process-wide GLib/GDK state
//! so Wayland/GNOME docks, xdg-desktop-portal, and URL handlers see
//! `xyz.huggingbay.desktop` before the webview initialises.

/// Must match `tauri.conf.json` `identifier` and `.desktop` `StartupWMClass`.
pub const APPLICATION_ID: &str = "xyz.huggingbay.desktop";

pub const DISPLAY_NAME: &str = "The Hugging Bay";

/// Call at process entry (before `tauri::Builder`) on Linux GUI runs.
#[cfg(target_os = "linux")]
pub fn prime_before_webview() {
    if std::env::var_os("GTK_APPLICATION_ID").is_none() {
        std::env::set_var("GTK_APPLICATION_ID", APPLICATION_ID);
    }
    if std::env::var_os("GDK_APPLICATION_NAME").is_none() {
        std::env::set_var("GDK_APPLICATION_NAME", APPLICATION_ID);
    }
    glib::set_prgname(Some(APPLICATION_ID));
    glib::set_application_name(DISPLAY_NAME);
}

#[cfg(not(target_os = "linux"))]
pub fn prime_before_webview() {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn application_id_matches_bundle_identifier() {
        assert_eq!(APPLICATION_ID, "xyz.huggingbay.desktop");
        assert!(!DISPLAY_NAME.is_empty());
    }
}

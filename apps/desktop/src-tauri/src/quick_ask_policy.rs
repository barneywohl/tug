//! Shortcut compatibility is independent of the window and shortcut plugin.
pub fn legacy_shortcut() -> String { "Super+Shift+Space".into() }
pub fn new_shortcut(os: &str) -> &'static str {
    if os == "macos" { "Super+Shift+Space" } else { "Control+Shift+Space" }
}
pub fn default_shortcut() -> String { new_shortcut(std::env::consts::OS).into() }
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn old_binding_is_preserved_and_new_defaults_avoid_window_menus() {
        assert_eq!(legacy_shortcut(), "Super+Shift+Space");
        assert_eq!(new_shortcut("macos"), "Super+Shift+Space");
        for os in ["windows", "linux"] { assert_eq!(new_shortcut(os), "Control+Shift+Space"); }
    }
}

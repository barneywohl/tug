//! Known desktop application paths. CLI executables do not imply Claude Desktop.
use std::path::{Path, PathBuf};
pub(crate) fn app_locations(home: &Path, os: &str, local_app_data: Option<&Path>) -> Vec<(&'static str, PathBuf)> {
    let names = [
        ("claude", "Claude"),
        ("chatgpt", "ChatGPT"),
        ("ollama", "Ollama"),
        ("lmstudio", "LM Studio"),
    ];
    let mut paths = Vec::new();
    for (id, name) in names {
        match os {
            "macos" => {
                for base in [PathBuf::from("/Applications"), home.join("Applications")] {
                    paths.push((id, base.join(format!("{name}.app"))));
                }
            }
            "windows" => {
                let base = local_app_data.map(Path::to_path_buf).unwrap_or_else(|| home.join("AppData/Local"));
                for dir in [
                    base.join(name),
                    base.join("Programs").join(name),
                    base.join("Programs").join(id),
                ] {
                    paths.push((id, dir));
                }
                if id == "claude" { paths.push((id, base.join("AnthropicClaude"))); }
                if id == "chatgpt" {
                    paths.push((
                        id,
                        base.join("Microsoft/WindowsApps/ChatGPT.exe"),
                    ));
                }
            }
            _ => {
                for base in [
                    home.join(".local/share/applications"),
                    PathBuf::from("/usr/share/applications"),
                ] {
                    for filename in [
                        format!("{id}.desktop"),
                        format!("{name}.desktop"),
                        format!("{id}-desktop.desktop"),
                    ] {
                        paths.push((id, base.join(filename)));
                    }
                }
                for base in [
                    home.join(".local/bin"),
                    PathBuf::from("/usr/local/bin"),
                    PathBuf::from("/usr/bin"),
                ] {
                    // The `claude` executable is Claude Code, not the Desktop app.
                    if id != "claude" { paths.push((id, base.join(id))); }
                }
            }
        }
    }
    paths
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn windows_honors_local_app_data_and_anthropic_desktop_location() {
        let home = Path::new("/home/person"); let local = Path::new("/custom/local");
        let paths = app_locations(home, "windows", Some(local));
        assert!(paths.contains(&("claude", local.join("AnthropicClaude"))));
        assert!(paths.contains(&("chatgpt", local.join("Microsoft/WindowsApps/ChatGPT.exe"))));
        assert!(!paths.iter().any(|(_, path)| path.starts_with(home)));
    }
    #[test]
    fn claude_cli_is_not_desktop_but_desktop_entries_and_mac_apps_are_checked() {
        let home = Path::new("/home/person");
        let paths = app_locations(home, "linux", None);
        assert!(!paths.iter().any(|(id, p)| *id == "claude" && p.file_name().is_some_and(|p| p == "claude")));
        assert!(paths.iter().any(|(id, p)| *id == "claude" && p.extension().is_some_and(|p| p == "desktop")));
        assert!(app_locations(home, "macos", None).contains(&("claude", home.join("Applications/Claude.app"))));
    }
}

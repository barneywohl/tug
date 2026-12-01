//! Persist the first-run rollout decision before any catalog or chat writes.
//! An existing profile, including an empty library or corrupt preferences,
//! never opts in merely because its catalog is missing.
use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FirstChatFlag {
    pub enabled: bool,
    pub completed: bool,
}

/// The Rust side reads the same build switch Vite uses for Start Here.
pub fn build_enabled() -> bool {
    matches!(option_env!("HB_DESKTOP_START_HERE"), Some("1"))
}

/// A stored opt-in is preserved, but is not active in a build with the gate off.
pub fn rollout_enabled(flag: &FirstChatFlag) -> bool {
    build_enabled() && flag.enabled
}

pub fn read(data: &Path) -> FirstChatFlag {
    std::fs::read(data.join("first-chat-60s.json")).ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok()).unwrap_or_default()
}

pub fn initialize(data: &Path) -> std::io::Result<FirstChatFlag> {
    let path = data.join("first-chat-60s.json");
    if path.exists() { return Ok(read(data)); }
    let existing = ["prefs.json", "catalog.json", "catalog_first_seen.json", "downloads.json", "library.json", "chats.json", "egress.jsonl"]
        .iter().any(|name| data.join(name).exists())
        || data.join("models").read_dir().map(|mut rows| rows.next().is_some()).unwrap_or(false);
    let flag = FirstChatFlag { enabled: !existing && build_enabled(), completed: false };
    std::fs::create_dir_all(data)?;
    crate::prefs::write_atomic(&path, &flag)?;
    Ok(flag)
}

/// Record that the first chat is behind this person (idempotent).
pub fn mark_completed(data: &Path) -> std::io::Result<()> {
    let mut flag = read(data);
    if flag.completed { return Ok(()); }
    flag.completed = true;
    crate::prefs::write_atomic(&data.join("first-chat-60s.json"), &flag)
}

#[tauri::command]
pub fn first_chat_finish(state: tauri::State<'_, crate::commands::AppState>) -> Result<(), String> {
    mark_completed(&state.dirs.data).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn new_install_opts_in_and_decision_survives_catalog_creation() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(initialize(dir.path()).unwrap().enabled, build_enabled());
        std::fs::write(dir.path().join("catalog.json"), b"{}").unwrap();
        assert_eq!(initialize(dir.path()).unwrap().enabled, build_enabled());
    }
    #[test]
    fn mark_completed_keeps_the_rollout_decision() {
        let dir = tempfile::tempdir().unwrap();
        let enabled = build_enabled();
        assert_eq!(initialize(dir.path()).unwrap().enabled, enabled);
        mark_completed(dir.path()).unwrap();
        mark_completed(dir.path()).unwrap();
        let flag = read(dir.path());
        assert_eq!(flag.enabled, enabled);
        assert!(flag.completed);
    }
    #[test]
    fn every_legacy_profile_marker_defaults_off() {
        for name in ["prefs.json", "catalog.json", "catalog_first_seen.json", "downloads.json", "library.json", "chats.json", "egress.jsonl"] {
            let dir = tempfile::tempdir().unwrap();
            std::fs::write(dir.path().join(name), b"corrupt or empty").unwrap();
            assert!(!initialize(dir.path()).unwrap().enabled, "{name}");
        }
    }
    #[test]
    fn explicit_off_and_completed_and_corrupt_flags_are_not_reenabled() {
        let dir = tempfile::tempdir().unwrap();
        for bytes in [br#"{"enabled":false,"completed":false}"#.as_slice(), br#"{"enabled":true,"completed":true}"#, b"corrupt"] {
            std::fs::write(dir.path().join("first-chat-60s.json"), bytes).unwrap();
            let flag = initialize(dir.path()).unwrap();
            assert!(!flag.enabled || flag.completed);
        }
    }

    #[test]
    fn saved_opt_in_is_preserved_but_respects_the_build_gate() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("first-chat-60s.json"), br#"{"enabled":true,"completed":false}"#).unwrap();
        let flag = initialize(dir.path()).unwrap();
        assert!(flag.enabled);
        assert_eq!(rollout_enabled(&flag), build_enabled());
    }
}

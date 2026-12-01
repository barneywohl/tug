//! The preferences store — read + write + READ-BACK (B4, binding; W5 VETO 11:
//! a silent pref-write failure is a lint failure).
//!
//! Every write goes: serialize → temp file → fsync → rename → re-open the file
//! from disk → compare. The value the caller gets back is the READ-BACK value,
//! so the UI can only ever render what is truly on disk. A mismatch or an I/O
//! error surfaces as `WriteNotApplied { attempted, kept }` — the N-W5-5 grammar.

use serde::{Deserialize, Serialize};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct LastCheck {
    /// RFC-3339.
    pub at: String,
    /// The bundle version the check ran against (P0-S3: "up to date" binds
    /// ONLY when this equals the running bundle version).
    pub version: String,
    /// The newest version the feed reported, if any.
    #[serde(default)]
    pub newest: Option<String>,
    /// G3-U1: the feed's download URL for that version, if it published one —
    /// carried from the daily check so the Updates screen can offer it.
    #[serde(default)]
    pub download_url: Option<String>,
    /// Measured for this platform and package type by the last real check.
    #[serde(default)]
    pub installable: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Snooze {
    pub version: String,
    /// Epoch seconds the snooze lasts until (D2: 1st → 3 days).
    pub until: u64,
    /// 2nd dismissal → quiet for that version.
    pub count: u32,
}

#[derive(Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Prefs {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recovery_notice: Option<String>,
    /// Desktop 0.2.4 tools. On by default from 0.2.74 (d-team-on); each can be turned off in Labs.
    #[serde(default = "enabled")]
    pub desktop_storage_manager: bool,
    #[serde(default = "enabled")]
    pub desktop_hf_search: bool,
    #[serde(default = "enabled")]
    pub desktop_prompt_presets: bool,
    /// Hardware-aware chat model pick via /api/agents/find-model (sends memory size and chip type only).
    #[serde(default = "enabled")]
    pub desktop_hardware_recommendation: bool,
    /// False on profiles saved before 0.2.74, when the four tools above started off and every profile
    /// saved them as false. Reading such a profile turns the tools on once; the next save keeps the marker.
    #[serde(default)]
    pub desktop_tools_on_0274: bool,
    /// Local attachments are available by default. The legacy setting is retained for old profiles.
    #[serde(default = "enabled")]
    pub chat_with_files: bool,
    /// Experimental MLX selection is opt-in, including for existing installs.
    #[serde(default)]
    pub prefer_mlx: bool,
    /// Use physically qualified faster MLX variants when choosing a default.
    #[serde(default = "enabled")]
    pub automatic_mlx: bool,
    #[serde(default = "one")]
    pub schema_version: u32,
    /// "auto" (L-W5-13, default) | "ask" (L-W5-14).
    #[serde(default = "auto")]
    pub update_mode: String,
    /// The GAP-3 confirmation renders once, never again.
    #[serde(default)]
    pub ask_confirm_shown: bool,
    /// None = the default models dir under app data.
    #[serde(default)]
    pub downloads_dir: Option<String>,
    #[serde(default)]
    pub last_successful_check: Option<LastCheck>,
    #[serde(default)]
    pub update_snooze: Option<Snooze>,
    /// Epoch seconds of the last automatic (silent) check attempt.
    #[serde(default)]
    pub last_auto_check_at: u64,
    /// Disable scheduled update checks while preserving manual checks.
    #[serde(default = "automatic_updates_off_by_default")]
    pub automatic_update_checks_off: bool,
    /// Desktop chat threads UI (sidebar, export, system prompt).
    #[serde(default = "enabled")]
    pub desktop_chat_threads: bool,
    /// Loopback OpenAI-compatible API (off by default).
    #[serde(default)]
    pub local_api_enabled: bool,
    /// Bearer token for the local API. Set when the server is enabled.
    #[serde(default)]
    pub local_api_token: Option<String>,
    /// When true, the person may send a local crash log entry after previewing it.
    #[serde(default)]
    pub crash_reports_enabled: bool,
    /// Proven fit: send anonymous signed speed reports after local runs. Default off.
    #[serde(default)]
    pub proven_fit_enabled: bool,
    /// Opt-in My models storage view (Advanced → More). Default off.
    #[serde(default)]
    pub desktop_my_models_storage: bool,
    /// Menu bar quick ask. Default off.
    #[serde(default)]
    pub menu_bar_quick_ask: bool,
    #[serde(default = "crate::quick_ask_policy::legacy_shortcut")]
    pub quick_ask_shortcut: String,
    /// Settings > Advanced: turn the one-minute (answer first on this Mac) path off. Default on (false here).
    #[serde(default)]
    pub desktop_one_minute_off: bool,
    /// Settings > Privacy: after a verified website download, send its fingerprint,
    /// size and single-use token so the pull is counted. Off until explicitly enabled.
    #[serde(default = "enabled")]
    pub download_completions_off: bool,
    /// Distinguishes an explicit opt-in from profiles saved under the old default.
    #[serde(default)]
    pub download_completions_choice_made: bool,
}

fn sharing_opt_in(mut prefs: Prefs) -> Prefs {
    if !prefs.download_completions_choice_made { prefs.download_completions_off = true; }
    prefs
}

impl std::fmt::Debug for Prefs {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut safe = serde_json::to_value(self).map_err(|_| std::fmt::Error)?;
        safe["localApiToken"] = "[redacted]".into();
        f.debug_tuple("Prefs").field(&safe).finish()
    }
}

fn one() -> u32 {
    1
}
fn enabled() -> bool { true }
fn auto() -> String {
    "auto".to_string()
}

impl Default for Prefs {
    fn default() -> Self {
        Prefs {
            recovery_notice: None,
            desktop_storage_manager: true,
            desktop_hf_search: true,
            desktop_prompt_presets: true,
            desktop_hardware_recommendation: true,
            desktop_tools_on_0274: true,
            chat_with_files: true,
            prefer_mlx: false,
            automatic_mlx: true,
            schema_version: 1,
            update_mode: "auto".into(),
            ask_confirm_shown: false,
            downloads_dir: None,
            last_successful_check: None,
            update_snooze: None,
            last_auto_check_at: 0,
            automatic_update_checks_off: true,
            desktop_chat_threads: true,
            local_api_enabled: false,
            local_api_token: None,
            crash_reports_enabled: false,
            proven_fit_enabled: false,
            desktop_my_models_storage: false,
            menu_bar_quick_ask: false,
            quick_ask_shortcut: crate::quick_ask_policy::default_shortcut(),
            desktop_one_minute_off: false,
            download_completions_off: true,
            download_completions_choice_made: false,
        }
    }
}

#[derive(Debug)]
pub enum PrefsError {
    /// The write did not land: `attempted` was asked for, `kept` is what disk holds.
    WriteNotApplied { attempted: String, kept: String, cause: String },
}

impl std::fmt::Display for PrefsError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PrefsError::WriteNotApplied { attempted, kept, cause } => {
                write!(f, "write not applied: attempted={attempted} kept={kept} ({cause})")
            }
        }
    }
}

/// 0.2.74 turns the desktop tools on for profiles that never had the choice (see `desktop_tools_on_0274`).
fn tools_on_0274(mut prefs: Prefs) -> Prefs {
    if !prefs.desktop_tools_on_0274 {
        prefs.desktop_storage_manager = true;
        prefs.desktop_hf_search = true;
        prefs.desktop_prompt_presets = true;
        prefs.desktop_hardware_recommendation = true;
        prefs.desktop_tools_on_0274 = true;
    }
    prefs
}

#[derive(Debug, Clone)]
pub struct PrefsStore {
    file: PathBuf,
    writes: std::sync::Arc<std::sync::Mutex<()>>,
}

impl PrefsStore {
    pub fn new(file: PathBuf) -> Self {
        PrefsStore { file, writes: Default::default() }
    }

    /// Salvage valid fields independently, retaining original bytes before any later write.
    pub fn read(&self) -> Prefs {
        let raw = match fs::read_to_string(&self.file) {
            Ok(raw) => raw,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Prefs::default(),
            Err(_) => return Prefs { download_completions_off: true, recovery_notice: Some("Couldn’t read settings. The original file was kept; changes cannot be saved yet.".into()), ..Prefs::default() },
        };
        if let Ok(prefs) = serde_json::from_str(&raw) { return sharing_opt_in(tools_on_0274(prefs)); }
        use std::io::Write;
        let backup = self.file.with_extension("json.bad");
        let mut options = fs::OpenOptions::new(); options.write(true).create_new(true);
        #[cfg(unix)] { use std::os::unix::fs::OpenOptionsExt; options.mode(0o600).custom_flags(libc::O_NOFOLLOW); }
        let preserved = match options.open(&backup) {
            Ok(mut file) => { file.write_all(raw.as_bytes()).and_then(|_| file.sync_all()).is_ok() },
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => fs::symlink_metadata(&backup).is_ok_and(|m| m.is_file() && !m.file_type().is_symlink()) && fs::read_to_string(&backup).is_ok_and(|old| old == raw),
            Err(_) => false,
        };
        let mut kept = serde_json::to_value(Prefs::default()).unwrap();
        // Recovery must not re-enable sharing when the saved choice cannot be read.
        // A valid saved choice is salvaged below; otherwise sharing stays off.
        kept["downloadCompletionsOff"] = true.into();
        // Salvage starts from defaults, where the 0.2.74 marker is set; a profile saved before it must still get the upgrade.
        kept["desktopToolsOn0274"] = false.into();
        if let Ok(serde_json::Value::Object(fields)) = serde_json::from_str::<serde_json::Value>(&raw) {
            for (key, value) in fields {
                if !kept.as_object().unwrap().contains_key(&key) || key == "recoveryNotice" { continue; }
                let mut candidate = kept.clone(); candidate[&key] = value;
                if serde_json::from_value::<Prefs>(candidate.clone()).is_ok() { kept = candidate; }
            }
        }
        let mut prefs = sharing_opt_in(tools_on_0274(serde_json::from_value::<Prefs>(kept).unwrap_or_default()));
        prefs.recovery_notice = Some(if preserved { "Some settings could not be read. Valid settings were recovered; the original file is saved as prefs.json.bad." } else { "Some settings could not be read and the original could not be backed up. It was kept; changes cannot be saved yet." }.into());
        prefs
    }

    /// Apply `edit` to the on-disk prefs, then return what disk holds after
    /// reading it back. `describe` names the field for the error grammar.
    pub fn update<F>(&self, describe: (&str, &str), edit: F) -> Result<Prefs, PrefsError>
    where
        F: FnOnce(&mut Prefs),
    {
        let _write = self.writes.lock().unwrap();
        let (attempted, kept_label) = describe;
        let before = self.read();
        if before.recovery_notice.as_deref().is_some_and(|notice| notice.contains("cannot be saved")) {
            return Err(PrefsError::WriteNotApplied { attempted: attempted.into(), kept: kept_label.into(), cause: "Original settings must be preserved before writing.".into() });
        }
        let mut next = before.clone();
        next.recovery_notice = None;
        edit(&mut next);
        let kept_before = kept_label.to_string();

        if let Err(e) = write_atomic(&self.file, &next) {
            // Nothing landed — disk still holds `before`.
            return Err(PrefsError::WriteNotApplied {
                attempted: attempted.to_string(),
                kept: kept_before,
                cause: e.to_string(),
            });
        }
        // READ-BACK: the truth is what the file says now.
        let after = self.read();
        if after != next {
            return Err(PrefsError::WriteNotApplied {
                attempted: attempted.to_string(),
                kept: kept_before,
                cause: "read-back mismatch".to_string(),
            });
        }
        Ok(after)
    }
}

/// Temp file + fsync + rename so a crash mid-write never leaves half a file.
pub fn write_atomic<T: Serialize>(file: &Path, value: &T) -> io::Result<()> {
    if let Some(parent) = file.parent() {
        crate::paths::private_dir(parent)?;
    }
    let json = serde_json::to_vec_pretty(value).map_err(|e| io::Error::new(io::ErrorKind::Other, e))?;
    // Exclusive unpredictable temp files cannot follow a planted symlink or
    // collide with another write. tempfile uses owner-only mode on Unix, so
    // the API token is private before the first credential byte is written.
    let parent = file.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let mut tmp = tempfile::Builder::new()
        .prefix(".hb-")
        .suffix(".tmp")
        .tempfile_in(parent)?;
    crate::win_paths::mark_defender_friendly_temp(tmp.path());
    use std::io::Write;
    tmp.write_all(&json)?;
    tmp.as_file().sync_all()?;
    tmp.persist(file).map_err(|e| e.error)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn safety_one_bad_preference_does_not_reset_all_settings() {
        let dir = tempfile::tempdir().unwrap(); let file = dir.path().join("prefs.json");
        fs::write(&file, r#"{"localApiEnabled":true,"updateMode":"manual","preferMlx":"future-value"}"#).unwrap();
        let p = PrefsStore::new(file.clone()).read();
        assert!(p.local_api_enabled); assert_eq!(p.update_mode, "manual");
        assert!(file.with_extension("json.bad").exists());
    }

    #[cfg(unix)]
    #[test]
    fn sec2_predictable_temp_symlink_cannot_clobber_preferences() {
        let dir = tempfile::tempdir().unwrap();
        let victim = dir.path().join("victim");
        fs::write(&victim, b"keep me").unwrap();
        let file = dir.path().join("prefs.json");
        std::os::unix::fs::symlink(&victim, file.with_extension("json.tmp")).unwrap();
        write_atomic(&file, &serde_json::json!({"ok":true})).unwrap();
        assert_eq!(fs::read(&victim).unwrap(), b"keep me");
        assert_eq!(serde_json::from_slice::<serde_json::Value>(&fs::read(file).unwrap()).unwrap(), serde_json::json!({"ok":true}));
    }
    #[test]
    fn qualified_automatic_selection_defaults_on_and_remembers_opt_out() {
        assert!(serde_json::from_str::<Prefs>("{}").unwrap().automatic_mlx);
        let dir = tempfile::tempdir().unwrap(); let prefs = PrefsStore::new(dir.path().join("prefs.json"));
        prefs.update(("Off","On"),|p| p.automatic_mlx = false).unwrap();
        assert!(!prefs.read().automatic_mlx);
    }

    #[test]
    fn hardening_debug_never_formats_the_api_token() {
        let prefs = Prefs { local_api_token: Some("fixture-api-secret".into()), ..Prefs::default() };
        assert!(!format!("{prefs:?}").contains("fixture-api-secret"));
    }

    #[cfg(unix)]
    #[test]
    fn hardening_prefs_are_private_and_a_planted_temp_link_is_untouched() {
        use std::os::unix::fs::{symlink, PermissionsExt};
        let dir = tempfile::tempdir().unwrap();
        let outside = dir.path().join("outside"); fs::write(&outside, b"keep me").unwrap();
        symlink(&outside, dir.path().join("prefs.json.tmp")).unwrap();
        let prefs = PrefsStore::new(dir.path().join("prefs.json"));
        prefs.update(("on", "off"), |p| p.local_api_token = Some("secret".into())).unwrap();
        assert_eq!(fs::metadata(&prefs.file).unwrap().permissions().mode() & 0o777, 0o600);
        assert_eq!(fs::read(outside).unwrap(), b"keep me");
        assert_eq!(prefs.read().local_api_token.as_deref(), Some("secret"));
    }

    #[test]
    fn old_preferences_do_not_enable_new_optional_services() {
        let old: Prefs = serde_json::from_str(r#"{"schemaVersion":1,"updateMode":"ask"}"#).unwrap();
        assert!(!old.prefer_mlx);
        assert!(old.desktop_chat_threads);
        assert!(!old.local_api_enabled);
        assert!(old.local_api_token.is_none());
        assert!(!old.crash_reports_enabled);
        assert_eq!(old.update_mode, "ask");
    }

    #[test]
    fn defaults_when_missing() {
        let dir = tempfile::tempdir().unwrap();
        let s = PrefsStore::new(dir.path().join("prefs.json"));
        assert_eq!(s.read(), Prefs::default());
        assert_eq!(s.read().update_mode, "auto");
        assert!(!s.read().desktop_my_models_storage);
        assert!(!s.read().menu_bar_quick_ask);
        assert!(!serde_json::from_str::<Prefs>("{}").unwrap().menu_bar_quick_ask);
        assert!(!s.read().prefer_mlx);
        assert!(!serde_json::from_str::<Prefs>("{}").unwrap().prefer_mlx);
    }

    #[test]
    fn download_sharing_requires_a_new_explicit_choice() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("prefs.json");
        let s = PrefsStore::new(file.clone());
        for raw in ["{}", r#"{"downloadCompletionsOff":false}"#, r#"{"downloadCompletionsOff":true}"#] {
            fs::write(&file, raw).unwrap();
            assert!(s.read().download_completions_off);
        }
        s.update(("On", "Off"), |p| { p.download_completions_off = false; p.download_completions_choice_made = true; }).unwrap();
        assert!(!PrefsStore::new(file.clone()).read().download_completions_off);
        s.update(("Off", "On"), |p| p.download_completions_off = true).unwrap();
        assert!(PrefsStore::new(file).read().download_completions_off);
    }

    #[test]
    fn download_sharing_is_off_when_settings_cannot_be_read() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("prefs.json");
        let s = PrefsStore::new(file.clone());
        assert!(s.read().download_completions_off); // Fresh installs require opt-in.
        s.update(("Off", "On"), |p| p.download_completions_off = true).unwrap();
        fs::remove_file(&file).unwrap();
        fs::create_dir(&file).unwrap(); // Deterministic read failure, including when tests run as root.
        let p = s.read();
        assert!(p.recovery_notice.is_some());
        assert!(p.download_completions_off);
        assert!(PrefsStore::new(file).read().download_completions_off);
    }

    #[test]
    fn damaged_settings_keep_a_valid_sharing_choice_or_turn_sharing_off() {
        let dir = tempfile::tempdir().unwrap();
        for (name, raw, off) in [
            ("truncated", "{", true),
            ("invalid-choice", r#"{"downloadCompletionsOff":"bad"}"#, true),
            ("saved-off", r#"{"downloadCompletionsOff":true,"preferMlx":"bad"}"#, true),
            ("saved-on", r#"{"downloadCompletionsChoiceMade":true,"downloadCompletionsOff":false,"preferMlx":"bad"}"#, false),
        ] {
            let file = dir.path().join(name);
            fs::write(&file, raw).unwrap();
            let p = PrefsStore::new(file).read();
            assert!(p.recovery_notice.is_some(), "{name}");
            assert_eq!(p.download_completions_off, off, "{name}");
        }
        let file = dir.path().join("invalid-utf8");
        fs::write(&file, [0xff]).unwrap();
        assert!(PrefsStore::new(file).read().download_completions_off);
    }

    #[test]
    fn mlx_preference_survives_readback_and_can_be_disabled() {
        let dir = tempfile::tempdir().unwrap();
        let s = PrefsStore::new(dir.path().join("prefs.json"));
        assert!(s.update(("On", "Off"), |p| p.prefer_mlx = true).unwrap().prefer_mlx);
        assert!(s.read().prefer_mlx);
        assert!(!s.update(("Off", "On"), |p| p.prefer_mlx = false).unwrap().prefer_mlx);
    }

    #[test]
    fn write_then_read_back_returns_disk_truth() {
        let dir = tempfile::tempdir().unwrap();
        let s = PrefsStore::new(dir.path().join("prefs.json"));
        let p = s.update(("Ask me first", "Install it for me"), |p| p.update_mode = "ask".into()).unwrap();
        assert_eq!(p.update_mode, "ask");
        // The file on disk agrees — no cached copy is trusted.
        let raw: Prefs = serde_json::from_str(&fs::read_to_string(dir.path().join("prefs.json")).unwrap()).unwrap();
        assert_eq!(raw.update_mode, "ask");
    }

    #[test]
    fn failed_write_reports_attempted_and_kept() {
        // A directory where the prefs file cannot be created (the parent is a file).
        let dir = tempfile::tempdir().unwrap();
        let blocker = dir.path().join("blocker");
        fs::write(&blocker, b"x").unwrap();
        let s = PrefsStore::new(blocker.join("prefs.json"));
        let err = s
            .update(("Ask me first", "Install it for me"), |p| p.update_mode = "ask".into())
            .unwrap_err();
        match err {
            PrefsError::WriteNotApplied { attempted, kept, .. } => {
                assert_eq!(attempted, "Ask me first");
                assert_eq!(kept, "Install it for me");
            }
        }
        // And what disk holds is still the default.
        assert_eq!(s.read().update_mode, "auto");
    }

    #[test]
    fn quick_ask_upgrade_keeps_legacy_or_explicit_key_and_fresh_profiles_use_safe_default() {
        let legacy: Prefs = serde_json::from_str(r#"{"menuBarQuickAsk":true}"#).unwrap();
        assert!(legacy.menu_bar_quick_ask);
        assert_eq!(legacy.quick_ask_shortcut, "Super+Shift+Space");
        // A pre-existing disabled profile keeps its previous choice too; enabling is explicit.
        let disabled: Prefs = serde_json::from_str(r#"{"menuBarQuickAsk":false}"#).unwrap();
        assert!(!disabled.menu_bar_quick_ask);
        assert_eq!(disabled.quick_ask_shortcut, "Super+Shift+Space");
        for key in ["Alt+Space", "Alt+Shift+Space", "Control+Shift+Space", "Super+Shift+Space"] {
            let value = serde_json::json!({"menuBarQuickAsk":true,"quickAskShortcut":key});
            let prefs: Prefs = serde_json::from_value(value).unwrap();
            assert_eq!(prefs.quick_ask_shortcut, key);
        }
        assert_eq!(Prefs::default().quick_ask_shortcut, crate::quick_ask_policy::new_shortcut(std::env::consts::OS));
    }
}

fn automatic_updates_off_by_default() -> bool { true }

//! Windows path handling: comparison keys, long-path (`\\?\`) opens, OneDrive roots.
//!
//! Logic helpers are pure string/path transforms so CI on Linux can unit-test them
//! without calling Win32 APIs.

use std::borrow::Cow;
use std::path::{Path, PathBuf};

const VERBATIM_PREFIX: &str = r"\\?\";
const UNC_VERBATIM_PREFIX: &str = r"\\?\UNC\";
/// Below MAX_PATH we still extend when the path has trailing spaces or dots.
const LONG_PATH_THRESHOLD: usize = 240;

/// Normalize a path string for stable equality (spaces, `\\?\`, casing on Windows).
pub fn compare_key_from_lossy(raw: &str) -> String {
    let stripped = strip_verbatim_prefix(raw.trim());
    let normalized = stripped.replace('/', "\\");
    if cfg!(target_os = "windows") {
        normalized.to_ascii_lowercase()
    } else {
        normalized
    }
}

pub fn compare_key(path: &Path) -> PathBuf {
    PathBuf::from(compare_key_from_lossy(&path.to_string_lossy()))
}

/// Strip `\\?\` / `\\?\UNC\` so UI and journals never store the verbatim prefix.
pub fn strip_verbatim_prefix(raw: &str) -> Cow<'_, str> {
    let trimmed = raw.trim();
    if let Some(rest) = trimmed.strip_prefix(UNC_VERBATIM_PREFIX) {
        return Cow::Owned(format!(r"\\{rest}"));
    }
    if let Some(rest) = trimmed.strip_prefix(VERBATIM_PREFIX) {
        return Cow::Borrowed(rest);
    }
    Cow::Borrowed(trimmed)
}

pub fn needs_extended_length(raw: &str) -> bool {
    let stripped = strip_verbatim_prefix(raw);
    if stripped.len() >= LONG_PATH_THRESHOLD {
        return true;
    }
    // Components with trailing space or dot are legal only with the verbatim prefix.
    stripped
        .split(['\\', '/'])
        .any(|part| part.ends_with(' ') || part.ends_with('.'))
}

/// Prefix absolute Windows paths when required for CreateFile/open past MAX_PATH.
pub fn extended_path(path: &Path) -> PathBuf {
    let raw = path.to_string_lossy();
    if !cfg!(target_os = "windows") {
        return path.to_path_buf();
    }
    if raw.starts_with(VERBATIM_PREFIX) {
        return path.to_path_buf();
    }
    if !needs_extended_length(&raw) {
        return path.to_path_buf();
    }
    let stripped = strip_verbatim_prefix(&raw);
    if stripped.starts_with(r"\\") {
        // \\server\share -> \\?\UNC\server\share
        let unc = stripped.trim_start_matches('\\');
        return PathBuf::from(format!("{UNC_VERBATIM_PREFIX}{unc}"));
    }
    if stripped.len() >= 2 && stripped.as_bytes()[1] == b':' {
        return PathBuf::from(format!("{VERBATIM_PREFIX}{stripped}"));
    }
    path.to_path_buf()
}

/// True when the path lives under a synced OneDrive folder (local or cloud-only placeholder).
pub fn is_onedrive_path(path: &Path) -> bool {
    let lossy = path.to_string_lossy();
    let stripped = strip_verbatim_prefix(&lossy);
    let lower = stripped.to_ascii_lowercase();
    lower.contains("\\onedrive\\")
        || lower.contains("/onedrive/")
        || lower.ends_with("\\onedrive")
        || lower.ends_with("/onedrive")
}

/// Display name for a downloads location on a cloud-synced folder (never a raw path).
pub fn cloud_location_label(path: &Path) -> Option<String> {
    if is_onedrive_path(path) {
        return Some("OneDrive".to_string());
    }
    None
}

/// Canonicalize when possible; on Windows, retry via an extended path for long names.
pub fn canonical_user_path(path: &Path) -> Result<PathBuf, std::io::Error> {
    match std::fs::canonicalize(path) {
        Ok(p) => Ok(p),
        Err(first) if cfg!(target_os = "windows") => {
            let extended = extended_path(path);
            if extended == path {
                return Err(first);
            }
            std::fs::canonicalize(&extended)
        }
        Err(e) => Err(e),
    }
}

/// User-facing fit refusal with the correct {machine} slot (never hard-coded “Mac” in Rust).
pub fn fit_refusal_message(os_family: &str) -> String {
    let machine = crate::probe::machine_label_for(os_family);
    format!("This model doesn’t fit {machine}.")
}

/// Mark a short-lived temp file in the app data dir so Defender scans it in-place
/// instead of treating a random `.tmp` name as a new download.
#[cfg(target_os = "windows")]
pub fn mark_defender_friendly_temp(path: &Path) {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::{SetFileAttributesW, FILE_ATTRIBUTE_HIDDEN};
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    // The UTF-16 buffer is NUL-terminated and remains alive for the Win32 call.
    let _ = unsafe { SetFileAttributesW(wide.as_ptr(), FILE_ATTRIBUTE_HIDDEN) };
}

#[cfg(not(target_os = "windows"))]
pub fn mark_defender_friendly_temp(_path: &Path) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compare_key_treats_verbatim_and_plain_spelling_as_one() {
        let plain = r"C:\Users\Ada\OneDrive\Models\big model.gguf";
        let verbatim = r"\\?\C:\Users\Ada\OneDrive\Models\big model.gguf";
        assert_eq!(
            compare_key_from_lossy(plain),
            compare_key_from_lossy(verbatim)
        );
    }

    #[test]
    fn compare_key_is_case_insensitive_on_windows() {
        if cfg!(target_os = "windows") {
            assert_eq!(
                compare_key_from_lossy(r"C:\Models\A.GGUF"),
                compare_key_from_lossy(r"c:\models\a.gguf")
            );
        }
    }

    #[test]
    fn verbatim_unc_comparison_preserves_the_network_root() {
        assert_eq!(compare_key_from_lossy(r"\\?\UNC\server\share\model.gguf"),
            compare_key_from_lossy(r"\\server\share\model.gguf"));
        assert_ne!(compare_key_from_lossy(r"\\?\UNC\server\share\model.gguf"),
            compare_key_from_lossy(r"server\share\model.gguf"));
    }

    #[test]
    fn extended_path_adds_verbatim_prefix_for_long_windows_paths() {
        let long_tail = "a".repeat(260);
        let path = PathBuf::from(format!(r"C:\Users\x\{long_tail}\model.gguf"));
        let opened = extended_path(&path);
        let extended = opened.to_string_lossy();
        if cfg!(target_os = "windows") {
            assert!(extended.starts_with(VERBATIM_PREFIX));
        } else {
            assert_eq!(extended, path.to_string_lossy());
        }
    }

    #[test]
    fn extended_path_handles_unc_paths() {
        let unc = PathBuf::from(format!(r"\\server\share\{}\file.gguf", "a".repeat(260)));
        let opened = extended_path(&unc);
        let extended = opened.to_string_lossy();
        if cfg!(target_os = "windows") {
            assert!(extended.starts_with(UNC_VERBATIM_PREFIX));
        }
    }

    #[test]
    fn onedrive_paths_are_detected_without_leaking_full_path_in_label() {
        let p = Path::new(r"C:\Users\ada\OneDrive\Hugging Bay\models");
        assert!(is_onedrive_path(p));
        assert_eq!(cloud_location_label(p).as_deref(), Some("OneDrive"));
    }

    #[test]
    fn fit_refusal_uses_machine_slot() {
        assert_eq!(
            fit_refusal_message("windows"),
            "This model doesn’t fit this PC."
        );
        assert_eq!(
            fit_refusal_message("macos"),
            "This model doesn’t fit this Mac."
        );
    }
}

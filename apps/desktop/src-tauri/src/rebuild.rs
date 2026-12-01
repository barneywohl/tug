//! Corrupt library list → rebuild (W5 err-corruptdb, D11 v2).
//!
//! `library.json` is W4's on-disk list. If it exists but cannot be read, the
//! launch router (handoff §3.6) shows the full-window rebuild screen. The steps
//! the screen promises are exactly what this module does:
//!   1. We scan your Downloads folder.
//!   2. Every program found comes back on the list.
//!   3. Nothing gets deleted — your programs stay exactly where they are.
//! The unreadable file is moved aside (`library.json.corrupt-<ts>`), never deleted.
//! `Start fresh` does not exist (VETO 7).

use serde::Serialize;
use serde_json::{json, Value};
use std::fs;
use std::io;
use std::path::Path;

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase", tag = "kind")]
pub enum LibraryHealth {
    /// No list yet (first run) — not an error.
    Missing,
    Ok { models: usize },
    Corrupt { detail: String },
}

pub fn library_health(file: &Path) -> LibraryHealth {
    let Ok(text) = fs::read_to_string(file) else {
        return if file.exists() {
            LibraryHealth::Corrupt { detail: "unreadable".into() }
        } else {
            LibraryHealth::Missing
        };
    };
    match parse_library(&text) {
        Ok(n) => LibraryHealth::Ok { models: n },
        Err(e) => LibraryHealth::Corrupt { detail: e },
    }
}

fn parse_library(text: &str) -> Result<usize, String> {
    let v: Value = serde_json::from_str(text).map_err(|e| e.to_string())?;
    let models = v
        .get("models")
        .and_then(|m| m.as_array())
        .ok_or_else(|| "no models array".to_string())?;
    Ok(models.len())
}

/// `[Try to repair]`: the one honest repair we can attempt — a file truncated
/// mid-write (trailing garbage / missing closing braces). If the repaired text
/// parses, it is written back atomically with the original kept beside it.
pub fn try_repair(file: &Path) -> Result<usize, String> {
    let text = fs::read_to_string(file).map_err(|e| e.to_string())?;
    // Strip trailing non-JSON and close the object if it was cut off.
    let trimmed = text.trim_end_matches(|c: char| c != '}' && c != ']').to_string();
    let candidates = [trimmed.clone(), format!("{trimmed}}}"), format!("{trimmed}]}}"), format!("{trimmed}}}]}}")];
    for c in candidates.iter() {
        if let Ok(n) = parse_library(c) {
            let backup = sidecar(file, "before-repair");
            fs::copy(file, &backup).map_err(|e| e.to_string())?;
            let v: Value = serde_json::from_str(c).map_err(|e| e.to_string())?;
            crate::prefs::write_atomic(file, &v).map_err(|e| e.to_string())?;
            return Ok(n);
        }
    }
    Err("could not repair".into())
}

fn sidecar(file: &Path, tag: &str) -> std::path::PathBuf {
    let ts = crate::egress::now_rfc3339().replace(':', "-");
    let mut s = file.as_os_str().to_owned();
    s.push(format!(".{tag}-{ts}"));
    std::path::PathBuf::from(s)
}

/// `[Rebuild my list]`: scan `models_dir` for model files, write a fresh list in
/// the ONE `library.json` schema (`store::Library`; every found program `checked: false` — a rebuilt entry never
/// inherits a ✓), and move the unreadable file aside. Returns N found.
pub fn rebuild(file: &Path, models_dir: &Path) -> io::Result<usize> {
    let mut found: Vec<Value> = Vec::new();
    if models_dir.exists() {
        let mut entries: Vec<_> = fs::read_dir(models_dir)?.filter_map(|e| e.ok()).collect();
        entries.sort_by_key(|e| e.file_name());
        for e in entries {
            let p = e.path();
            let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("").to_string();
            if !p.is_file() || !name.to_lowercase().ends_with(".gguf") {
                continue;
            }
            let stem = name.trim_end_matches(".gguf").trim_end_matches(".GGUF").to_string();
            found.push(json!({
                "id": format!("found-{}", stem.to_lowercase()),
                "name": stem,
                "path": p.to_string_lossy(),
                "addedAt": crate::egress::now_rfc3339(),
                "checked": false,
                "appManaged": true,
                "purpose": ""
            }));
        }
    }
    if file.exists() {
        let aside = sidecar(file, "corrupt");
        fs::rename(file, &aside)?;
    }
    let n = found.len();
    let lib = json!({
        "schemaVersion": 1,
        "models": found,
        "answers": [],
        "deleted": []
    });
    crate::prefs::write_atomic(file, &lib)?;
    Ok(n)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn health_states() {
        let t = tempfile::tempdir().unwrap();
        let f = t.path().join("library.json");
        assert_eq!(library_health(&f), LibraryHealth::Missing);
        fs::write(&f, r#"{"schemaVersion":1,"models":[{"id":"a"}]}"#).unwrap();
        assert_eq!(library_health(&f), LibraryHealth::Ok { models: 1 });
        fs::write(&f, r#"{"schemaVersion":1,"models":[{"id":"a"}"#).unwrap();
        assert!(matches!(library_health(&f), LibraryHealth::Corrupt { .. }));
    }

    #[test]
    fn repair_closes_a_truncated_file_and_keeps_a_backup() {
        let t = tempfile::tempdir().unwrap();
        let f = t.path().join("library.json");
        fs::write(&f, r#"{"schemaVersion":1,"models":[{"id":"a"}]"#).unwrap();
        assert_eq!(try_repair(&f).unwrap(), 1);
        assert_eq!(library_health(&f), LibraryHealth::Ok { models: 1 });
        let backups: Vec<_> = fs::read_dir(t.path()).unwrap().filter_map(|e| e.ok()).filter(|e| e.file_name().to_string_lossy().contains("before-repair")).collect();
        assert_eq!(backups.len(), 1);
        fs::write(&f, "total garbage").unwrap();
        assert!(try_repair(&f).is_err());
    }

    #[test]
    fn rebuild_scans_and_never_deletes() {
        let t = tempfile::tempdir().unwrap();
        let f = t.path().join("library.json");
        let models = t.path().join("models");
        fs::create_dir_all(&models).unwrap();
        fs::write(models.join("Harbor-Chat-8B-Q4.gguf"), b"x").unwrap();
        fs::write(models.join("notes.txt"), b"x").unwrap();
        fs::write(&f, "corrupt{{{").unwrap();
        let n = rebuild(&f, &models).unwrap();
        assert_eq!(n, 1);
        assert_eq!(library_health(&f), LibraryHealth::Ok { models: 1 });
        assert!(models.join("Harbor-Chat-8B-Q4.gguf").exists(), "nothing deleted");
        let aside: Vec<_> = fs::read_dir(t.path()).unwrap().filter_map(|e| e.ok()).filter(|e| e.file_name().to_string_lossy().contains(".corrupt-")).collect();
        assert_eq!(aside.len(), 1, "the unreadable file is kept aside");
        let v: Value = serde_json::from_str(&fs::read_to_string(&f).unwrap()).unwrap();
        assert_eq!(v["models"][0]["checked"], Value::Bool(false), "a rebuilt entry never inherits a check");
    }
}

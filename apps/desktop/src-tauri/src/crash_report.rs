//! Local crash and error log.

use serde::{Deserialize, Serialize};
use std::fs::{self, OpenOptions};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

static UNCLEAN_LOGGED: Mutex<bool> = Mutex::new(false);

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum CrashKind {
    Panic,
    JsError,
    UncleanShutdown,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct CrashEntry {
    pub id: String,
    pub kind: CrashKind,
    pub message: String,
    pub stack: String,
    #[serde(default)]
    pub note: String,
    pub captured_at: String,
    #[serde(default)]
    pub sent_at: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CrashSendPayload {
    pub report_id: String,
    pub bundle_version: String,
    pub os_family: String,
    pub kind: String,
    pub message: String,
    pub stack: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub note: String,
    pub captured_at: String,
}

#[derive(Clone)]
pub struct CrashLog {
    file: PathBuf,
}

impl CrashLog {
    pub fn new(file: PathBuf) -> Self {
        CrashLog { file }
    }

    pub fn upgrade_custody(&self) -> std::io::Result<()> {
        use std::io::{ErrorKind, Read};
        let file = match crate::paths::open_owned(&self.file, false, false) {
            Ok(file) => file,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(error),
        };
        let mut before = String::new();
        file.take(8 * 1024 * 1024 + 1).read_to_string(&mut before)?;
        if before.len() > 8 * 1024 * 1024 {
            return Err(std::io::Error::new(ErrorKind::InvalidData, "The crash record is too large to clean."));
        }
        let mut safe = String::new();
        for record in before.lines() {
            if let Ok(mut entry) = serde_json::from_str::<CrashEntry>(record) {
                entry.message = redact_text(entry.message);
                entry.stack = redact_text(entry.stack);
                entry.note = redact_text(entry.note);
                safe.push_str(&serde_json::to_string(&entry)?);
                safe.push('\n');
            }
        }
        if safe != before {
            let directory = self.file.parent().ok_or_else(|| std::io::Error::other("Missing diagnostics directory."))?;
            let mut replacement = tempfile::NamedTempFile::new_in(directory)?;
            replacement.write_all(safe.as_bytes())?;
            replacement.as_file().sync_all()?;
            replacement.persist(&self.file).map_err(|error| error.error)?;
        }
        Ok(())
    }

    pub fn path(&self) -> &Path {
        &self.file
    }

    pub fn read_all(&self) -> Vec<CrashEntry> {
        let file = match fs::File::open(&self.file) {
            Ok(f) => f,
            Err(_) => return Vec::new(),
        };
        let mut out = Vec::new();
        for line in BufReader::new(file).lines().map_while(Result::ok) {
            if line.trim().is_empty() {
                continue;
            }
            if let Ok(mut entry) = serde_json::from_str::<CrashEntry>(&line) {
                // Old versions may have retained weaker-redacted diagnostics.
                // Reading for preview or mark_sent must never re-export them.
                entry.message = redact_text(entry.message);
                entry.stack = redact_text(entry.stack);
                entry.note = redact_text(entry.note);
                out.push(entry);
            }
        }
        out
    }

    fn append(&self, entry: CrashEntry) -> Result<(), String> {
        if let Some(parent) = self.file.parent() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.file)
            .map_err(|e| e.to_string())?;
        let line = serde_json::to_string(&entry).map_err(|e| e.to_string())?;
        writeln!(file, "{line}").map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn record(
        &self,
        kind: CrashKind,
        message: impl Into<String>,
        stack: impl Into<String>,
        note: impl Into<String>,
    ) -> Result<CrashEntry, String> {
        let entry = CrashEntry {
            id: format!("cr-{}", uuid_simple()),
            kind,
            message: redact_text(message.into()),
            stack: redact_text(stack.into()),
            note: redact_text(note.into()),
            captured_at: crate::egress::now_rfc3339(),
            sent_at: None,
        };
        self.append(entry.clone())?;
        Ok(entry)
    }

    pub fn mark_sent(&self, id: &str) -> Result<(), String> {
        let all = self.read_all();
        let mut found = false;
        let mut next = Vec::new();
        for entry in all {
            if entry.id == id {
                found = true;
                next.push(CrashEntry {
                    sent_at: Some(crate::egress::now_rfc3339()),
                    ..entry
                });
            } else {
                next.push(entry);
            }
        }
        if !found {
            return Err("crash_report_not_found".into());
        }
        let tmp = self.file.with_extension("jsonl.tmp");
        {
            let mut file = fs::File::create(&tmp).map_err(|e| e.to_string())?;
            for entry in next {
                let line = serde_json::to_string(&entry).map_err(|e| e.to_string())?;
                writeln!(file, "{line}").map_err(|e| e.to_string())?;
            }
            file.sync_all().map_err(|e| e.to_string())?;
        }
        fs::rename(&tmp, &self.file).map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn preview_payload(
        &self,
        id: &str,
        bundle_version: &str,
        os_family: &str,
    ) -> Result<CrashSendPayload, String> {
        let entry = self
            .read_all()
            .into_iter()
            .find(|e| e.id == id)
            .ok_or_else(|| "crash_report_not_found".to_string())?;
        Ok(payload_from_entry(&entry, bundle_version, os_family))
    }
}

pub fn payload_from_entry(entry: &CrashEntry, bundle_version: &str, os_family: &str) -> CrashSendPayload {
    CrashSendPayload {
        report_id: entry.id.clone(),
        bundle_version: bundle_version.to_string(),
        os_family: os_family.to_string(),
        kind: kind_slug(entry.kind),
        message: redact_text(entry.message.clone()),
        stack: redact_text(entry.stack.clone()),
        note: redact_text(entry.note.clone()),
        captured_at: entry.captured_at.clone(),
    }
}

fn kind_slug(kind: CrashKind) -> String {
    match kind {
        CrashKind::Panic => "panic".into(),
        CrashKind::JsError => "js-error".into(),
        CrashKind::UncleanShutdown => "unclean-shutdown".into(),
    }
}

fn uuid_simple() -> String {
    use std::time::{SystemTime, UNIX_EPOCH};
    let n = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    format!("{:x}", n)
}

pub fn redact_text(input: String) -> String {
    let mut out = crate::diagnostics::redact(&input);
    for home in home_prefixes() {
        if !home.is_empty() {
            out = out.replace(&home, "[home]/");
        }
    }
    while let Some(at) = out.find('@') {
        let start = out[..at]
            .rfind(|c: char| c.is_whitespace() || c == '(' || c == '"' || c == '\'')
            .map(|i| i + 1)
            .unwrap_or(0);
        let end = out[at..]
            .find(|c: char| c.is_whitespace() || c == ')' || c == '"' || c == ',')
            .map(|i| at + i)
            .unwrap_or(out.len());
        if end > start {
            out.replace_range(start..end, "[email]");
        } else {
            break;
        }
    }
    out
}

fn home_prefixes() -> Vec<String> {
    let mut out = Vec::new();
    if let Ok(h) = std::env::var("HOME") {
        out.push(h);
    }
    if let Ok(p) = std::env::var("USERPROFILE") {
        out.push(p);
    }
    out
}

pub fn install_panic_hook(log: CrashLog) {
    std::panic::set_hook(Box::new(move |info| {
        let message = info
            .payload()
            .downcast_ref::<&str>()
            .map(|s| s.to_string())
            .or_else(|| info.payload().downcast_ref::<String>().cloned())
            .unwrap_or_else(|| "panic".to_string());
        let location = info.location().map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column())).unwrap_or_default();
        let stack = if location.is_empty() { message.clone() } else { format!("{message}\n at {location}") };
        let _ = log.record(CrashKind::Panic, message, stack, "");
        // The default/previous hook receives the original payload and would
        // print credentials to stderr (and therefore OS crash diagnostics).
        eprintln!("Application panic recorded with diagnostic redaction.");
    }));
}

pub fn maybe_log_unclean_shutdown(log: &CrashLog) {
    let mut guard = UNCLEAN_LOGGED.lock().unwrap();
    if *guard {
        return;
    }
    *guard = true;
    let _ = log.record(
        CrashKind::UncleanShutdown,
        "The app did not shut down cleanly last time.",
        "",
        "",
    );
}





#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redact_strips_home_and_email() {
        let home = std::env::var("HOME").unwrap_or_else(|_| "/Users/tester".into());
        let raw = format!("failed at {home}/secret/file\ncontact leak@example.com now");
        let out = redact_text(raw);
        assert!(!out.contains(&home));
        assert!(!out.contains("leak@example.com"));
        assert!(out.contains("[home]/"));
        assert!(out.contains("[email]"));
    }

    #[test]
    fn redacts_every_token_without_splitting_utf8_or_leaving_long_suffixes() {
        let long = "x".repeat(120);
        let out = redact_text(format!("Bearer first_fixture Bearer {long} hb_one_fixture hb_two_fixture Bearer {}", "🧪".repeat(40)));
        assert!(!out.contains("first_fixture"));
        assert!(!out.contains(&long));
        assert!(!out.contains("one_fixture"));
        assert!(!out.contains("two_fixture"));
        assert!(!out.contains('🧪'));
        assert_eq!(out.matches("[redacted]").count(), 5);
    }

    #[test]
    fn hardening_panic_hook_child() {
        let Some(file) = std::env::var_os("HB_HARDENING_PANIC_LOG") else { return; };
        install_panic_hook(CrashLog::new(file.into()));
        panic!("token=fixture-panic-token");
    }

    #[test]
    fn hardening_panic_hook_does_not_print_the_original_payload() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("panic.jsonl");
        let child = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "crash_report::tests::hardening_panic_hook_child", "--nocapture"])
            .env("HB_HARDENING_PANIC_LOG", &file).output().unwrap();
        assert!(!child.status.success());
        for output in [&child.stdout, &child.stderr, &fs::read(&file).unwrap()] {
            assert!(!String::from_utf8_lossy(output).contains("fixture-panic-token"));
        }
    }

    #[test]
    fn hardening_secrets_are_removed_on_disk_and_from_legacy_report_exports() {
        let dir = tempfile::tempdir().unwrap();
        let log = CrashLog::new(dir.path().join("crash.jsonl"));
        let secret = "ab".repeat(32);
        let entry = log.record(CrashKind::Panic, format!("token={secret}"), "apiKey=key-fixture", "bearer note-fixture").unwrap();
        let disk = fs::read_to_string(log.path()).unwrap();
        let exported = serde_json::to_string(&log.preview_payload(&entry.id, "0.2.2", "macos").unwrap()).unwrap();
        for raw in [&secret, "key-fixture", "note-fixture"] {
            assert!(!disk.contains(raw)); assert!(!exported.contains(raw));
        }
        let mut legacy = entry;
        legacy.stack = "-----BEGIN PRIVATE KEY-----\nkey-material\n-----END PRIVATE KEY-----".into();
        assert!(!serde_json::to_string(&payload_from_entry(&legacy, "0.2.2", "macos")).unwrap().contains("key-material"));
    }

    #[test]
    fn log_round_trip_and_preview() {
        let dir = tempfile::tempdir().unwrap();
        let log = CrashLog::new(dir.path().join("crash.jsonl"));
        let entry = log.record(CrashKind::JsError, "boom", "stack line", "").unwrap();
        let payload = log.preview_payload(&entry.id, "0.1.3", "macos").unwrap();
        assert_eq!(payload.kind, "js-error");
        assert_eq!(payload.report_id, entry.id);
    }
}

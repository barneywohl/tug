//! The append-only egress journal (handoff §5.7).
//!
//! Every outbound request the app makes goes through `net.rs`, which appends
//! ONE entry here BEFORE the bytes leave. The privacy screens (W5 F10-5 list,
//! the "What went where" receipt) render this file — never a hand-written list.
//! Entries are never edited or removed; a fresh install has a legitimately
//! short log, not an apology.

use serde::{Deserialize, Serialize};
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};

/// A closed vocabulary of egress kinds — the closed-list screen groups by it.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "kebab-case")]
pub enum EgressKind {
    /// F10-3: "is there a newer version than {version}?"
    UpdateCheck,
    /// F2: the program list from the catalog.
    Catalog,
    /// A model name submitted by the person, or a saved receipt status check.
    ModelRequest,
    /// NV-5: the serve check before any byte moves.
    ServeCheck,
    /// F4: the download itself.
    Download,
    /// Explicit file fingerprint lookup.
    FingerprintLookup,
    /// A crash report the person chose to send after previewing it.
    CrashReport,
    // Keep historical entries readable in builds whose transport is disabled.
    RemoteConnection,
    /// An explicitly approved public source, never private files or a whole chat.
    PublicResearch,
    /// The person's paired always-on box (status, a task they sent, its files).
    AlwaysOn,
    /// "Share how this ran": model, Mac type and speed, only after the person turned it on.
    RunReport,
}

impl EgressKind {
    /// The closed vocabulary — every kind the network layer can journal. The
    /// privacy screen's sentence (G2-1) and full-list rows (G2-2) are generated
    /// from THIS set, never hand-written; a new variant must be added here and
    /// the sentence re-locked (the honesty law working as designed).
    pub const ALL: &'static [EgressKind] = &[
        EgressKind::UpdateCheck,
        EgressKind::Catalog,
        EgressKind::ModelRequest,
        EgressKind::ServeCheck,
        EgressKind::Download,
        EgressKind::FingerprintLookup,
        EgressKind::CrashReport,
        #[cfg(any(debug_assertions, feature = "tug-tasks"))]
        EgressKind::PublicResearch,


        #[cfg(any(feature = "run-evidence", feature = "proven-fit"))]
        EgressKind::RunReport,
    ];

    /// Plain words for the receipt's "what it was" column.
    pub fn plain(&self, detail: &str) -> String {
        match self {
            EgressKind::UpdateCheck => format!("update check (\u{201c}newer than {detail}?\u{201d})"),
            EgressKind::ModelRequest => "a model request or its status (no chat text)".into(),
            EgressKind::Catalog => "the model list".to_string(),
            EgressKind::ServeCheck => format!("checking a download will work ({detail})"),
            EgressKind::FingerprintLookup => "a file’s fingerprint, to find it in the catalog".into(),
            EgressKind::Download => format!("downloading {detail}"),
            EgressKind::RemoteConnection => format!("your paired computer: {detail}"),
            EgressKind::PublicResearch => "a public source URL you approved (no private files or chat)".into(),
            EgressKind::AlwaysOn => format!("your always-on box: {detail}"),
            EgressKind::CrashReport => format!("a crash report you chose to send ({detail})"),
            EgressKind::RunReport => format!("how a local model ran: {detail}"),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct EgressEntry {
    /// RFC-3339 UTC.
    pub ts: String,
    /// Host only — never a full URL with query strings.
    pub destination: String,
    pub kind: EgressKind,
    /// Plain words (rendered as-is on the receipt).
    pub what: String,
}

/// Serialises appends across every `Journal` handle in the process (the net
/// layer and the updater command each hold one; they share the file).
static APPEND_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatMeter {
    pub sent_bytes: Option<u64>,
    pub requests: Option<usize>,
    /// Requests of a kind that can carry this chat's words (a paired computer, an approved
    /// public source, the always-on box). The rest are background catalog, check and download calls.
    pub chat_requests: Option<usize>,
}

impl EgressKind {
    /// True for the kinds a chat can cause to send its words or a task off this Mac.
    pub fn carries_chat(&self) -> bool {
        matches!(self, EgressKind::RemoteConnection | EgressKind::PublicResearch | EgressKind::AlwaysOn)
    }
}

#[derive(Serialize, Deserialize)]
struct ChatMark { offset: usize, prefix_sha256: String, modified_ns: u128 }

fn modified_ns(path: &Path) -> std::io::Result<u128> {
    fs::metadata(path)?.modified()?.duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos()).map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))
}

fn digest(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    hex::encode(Sha256::digest(bytes))
}

fn mark_file(data: &Path, chat_id: &str) -> PathBuf {
    data.join("chat-egress").join(format!("{}.json", digest(chat_id.as_bytes())))
}

#[derive(Debug, Clone)]
pub struct Journal {
    file: PathBuf,
}

#[derive(Clone)]
struct MeterCache { stamp: String, meter: ChatMeter }
fn meter_cache() -> &'static std::sync::Mutex<std::collections::HashMap<(PathBuf, PathBuf), MeterCache>> {
    static CACHE: std::sync::OnceLock<std::sync::Mutex<std::collections::HashMap<(PathBuf, PathBuf), MeterCache>>> = std::sync::OnceLock::new();
    CACHE.get_or_init(Default::default)
}
fn meter_stamp(path: &Path, mark: &[u8]) -> Option<String> {
    let metadata = fs::metadata(path).ok()?;
    #[cfg(unix)]
    { use std::os::unix::fs::MetadataExt;
      Some(format!("{}:{}:{}:{}:{}:{}:{}:{}", metadata.dev(), metadata.ino(), metadata.len(), metadata.mtime(), metadata.mtime_nsec(), metadata.ctime(), metadata.ctime_nsec(), digest(mark))) }
    #[cfg(not(unix))]
    { Some(format!("{}:{:?}:{:?}:{}", metadata.len(), metadata.modified().ok()?, metadata.created().ok(), digest(mark))) }
}

impl Journal {
    pub fn new(file: PathBuf) -> Self {
        Journal { file }
    }

    pub fn path(&self) -> &Path {
        &self.file
    }

    /// Append one entry. Append-only: the file is opened O_APPEND, never truncated.
    pub fn append(&self, destination: &str, kind: EgressKind, detail: &str) -> std::io::Result<EgressEntry> {
        if let Some(parent) = self.file.parent() {
            crate::paths::private_dir(parent)?;
        }
        let entry = EgressEntry {
            ts: now_rfc3339(),
            destination: crate::diagnostics::redact(destination),
            kind,
            what: crate::diagnostics::redact(&kind.plain(detail)),
        };
        // ONE write of the whole line, under a process-wide lock. Two writes
        // (line, then "\n") let concurrent appends interleave — seen in the
        // release-prep egress run (2026-09-27): the daily update check and the
        // program list journaled in the same instant produced `{…}{…}\n\n`,
        // one unparseable line, and the privacy screen silently lost BOTH rows.
        let mut line = serde_json::to_string(&entry).map_err(|e| std::io::Error::new(std::io::ErrorKind::Other, e))?;
        line.push('\n');
        let _guard = APPEND_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let mut f = crate::paths::open_owned(&self.file, true, true)?;
        f.write_all(line.as_bytes())?;
        f.flush()?;
        Ok(entry)
    }

    /// A persistent, exact byte boundary before the first user turn. Never
    /// re-baseline an existing chat or accept a truncated/replaced journal.
    pub fn begin_chat(&self, data: &Path, chat_id: &str) -> std::io::Result<()> {
        let _guard = APPEND_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let path = mark_file(data, chat_id);
        if path.exists() { return Ok(()); }
        if let Some(parent) = self.file.parent() { crate::paths::private_dir(parent)?; }
        let mut file = crate::paths::open_owned(&self.file, true, true)?;
        let mut bytes = Vec::new();
        std::io::Read::read_to_end(&mut file, &mut bytes)?;
        // Validate the complete prefix too: read_all's lossy reader is for
        // the history screen, never evidence for a zero-byte claim.
        strict_entries(&bytes)?;
        fs::create_dir_all(path.parent().unwrap())?;
        crate::prefs::write_atomic(&path, &ChatMark { offset: bytes.len(), prefix_sha256: digest(&bytes), modified_ns: modified_ns(&self.file)? })
    }

    pub fn chat_meter(&self, data: &Path, chat_id: &str) -> ChatMeter {
        let unavailable = ChatMeter { sent_bytes: None, requests: None, chat_requests: None };
        let _guard = APPEND_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let key = (self.file.clone(), mark_file(data, chat_id));
        let mark_bytes = fs::read(&key.1).ok();
        let stamp = mark_bytes.as_ref().and_then(|mark| meter_stamp(&self.file, mark));
        if let Some(ref stamp) = stamp {
            if let Some(cached) = meter_cache().lock().unwrap_or_else(|p| p.into_inner()).get(&key).filter(|entry| entry.stamp == *stamp) {
                return cached.meter.clone();
            }
        }
        let result = (|| -> Option<(usize, usize)> {
            let mark: ChatMark = serde_json::from_slice(mark_bytes.as_ref()?).ok()?;
            let bytes = fs::read(&self.file).ok()?;
            let prefix = bytes.get(..mark.offset)?;
            if digest(prefix) != mark.prefix_sha256 { return None; }
            // Also reject append-then-truncate, including an initially empty
            // log. Reading no events is evidence only if that file is unchanged.
            if bytes.len() == mark.offset && modified_ns(&self.file).ok()? != mark.modified_ns { return None; }
            strict_entry_kinds(&bytes[mark.offset..]).ok()
        })();
        let meter = match result {
            // The journal has request events, not wire sizes. Only absence
            // of requests proves zero; a request never becomes a guessed size.
            Some((requests, chat)) => ChatMeter { sent_bytes: if requests == 0 { Some(0) } else { None }, requests: Some(requests), chat_requests: Some(chat) },
            None => unavailable,
        };
        if let Some(stamp) = stamp {
            let mut cache = meter_cache().lock().unwrap_or_else(|p| p.into_inner());
            if cache.len() >= 64 { cache.clear(); }
            cache.insert(key, MeterCache { stamp, meter: meter.clone() });
        }
        meter
    }

    /// Every entry, oldest first. Unparseable lines are skipped, never "fixed".
    pub fn read_all(&self) -> Vec<EgressEntry> {
        let Ok(f) = fs::File::open(&self.file) else {
            return Vec::new();
        };
        BufReader::new(f)
            .lines()
            .map_while(Result::ok)
            .filter_map(|l| serde_json::from_str::<EgressEntry>(&l).ok())
            .collect()
    }

    /// The distinct kinds the app has ever sent — drives the closed-list screen.
    pub fn kinds(&self) -> Vec<EgressKind> {
        let mut seen: Vec<EgressKind> = Vec::new();
        for e in self.read_all() {
            if !seen.contains(&e.kind) {
                seen.push(e.kind);
            }
        }
        seen
    }
}

fn strict_entries(bytes: &[u8]) -> std::io::Result<usize> {
    strict_entry_kinds(bytes).map(|(count, _)| count)
}

/// Every entry and how many of them can carry a chat's words. Any unreadable line fails the whole read.
fn strict_entry_kinds(bytes: &[u8]) -> std::io::Result<(usize, usize)> {
    let invalid = || std::io::Error::new(std::io::ErrorKind::InvalidData, "egress journal is incomplete");
    if bytes.is_empty() { return Ok((0, 0)); }
    if !bytes.ends_with(b"\n") { return Err(invalid()); }
    let (mut count, mut chat) = (0, 0);
    for line in bytes[..bytes.len() - 1].split(|b| *b == b'\n') {
        let entry = serde_json::from_slice::<EgressEntry>(line).map_err(|_| invalid())?;
        count += 1;
        if entry.kind.carries_chat() { chat += 1; }
    }
    Ok((count, chat))
}

/// UTC timestamp without pulling in chrono: seconds since epoch → RFC-3339.
pub fn now_rfc3339() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    epoch_to_rfc3339(secs)
}

pub fn epoch_to_rfc3339(secs: u64) -> String {
    // Civil-from-days (Howard Hinnant), enough for a log timestamp.
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let (h, m, s) = (rem / 3600, (rem % 3600) / 60, rem % 60);
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let mo = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if mo <= 2 { y + 1 } else { y };
    format!("{y:04}-{mo:02}-{d:02}T{h:02}:{m:02}:{s:02}Z")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chat_meter_tracks_real_requests_and_keeps_its_boundary_across_restarts() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("egress.jsonl");
        let j = Journal::new(path.clone());
        assert_eq!(j.chat_meter(dir.path(), "old-chat").sent_bytes, None);
        j.append("huggingbay.xyz", EgressKind::Download, "setup").unwrap();
        j.begin_chat(dir.path(), "chat").unwrap();
        assert_eq!(j.chat_meter(dir.path(), "chat").sent_bytes, Some(0));
        j.append("huggingbay.xyz", EgressKind::UpdateCheck, "0.2.11").unwrap();
        let restarted = Journal::new(path);
        restarted.begin_chat(dir.path(), "chat").unwrap();
        let reading = restarted.chat_meter(dir.path(), "chat");
        assert_eq!(reading.requests, Some(1));
        assert_eq!(reading.sent_bytes, None, "a request's wire size is not known");
        assert_eq!(reading.chat_requests, Some(0), "an update check carries no chat words");
        restarted.append("paired-computer", EgressKind::RemoteConnection, "text chat").unwrap();
        assert_eq!(restarted.chat_meter(dir.path(), "chat").chat_requests, Some(1));
        restarted.begin_chat(dir.path(), "second-chat").unwrap();
        assert_eq!(restarted.chat_meter(dir.path(), "second-chat").sent_bytes, Some(0));
    }

    #[test]
    fn chat_meter_never_converts_corruption_deletion_or_rotation_to_zero() {
        for replacement in [b"".as_slice(), b"broken\n", b"incomplete"] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("egress.jsonl");
            let j = Journal::new(path.clone());
            j.append("huggingbay.xyz", EgressKind::Catalog, "").unwrap();
            j.begin_chat(dir.path(), "chat").unwrap();
            fs::write(&path, replacement).unwrap();
            assert_eq!(j.chat_meter(dir.path(), "chat").sent_bytes, None);
            fs::remove_file(&path).unwrap();
            assert_eq!(j.chat_meter(dir.path(), "chat").requests, None);
        }
        let dir = tempfile::tempdir().unwrap();
        let j = Journal::new(dir.path().join("egress.jsonl"));
        j.begin_chat(dir.path(), "chat").unwrap();
        fs::write(j.path(), b"broken\n").unwrap();
        assert_eq!(j.chat_meter(dir.path(), "chat").sent_bytes, None);
    }

    #[test]
    fn remote_history_stays_readable_with_transport_disabled() {
        let dir = tempfile::tempdir().unwrap();
        let journal = Journal::new(dir.path().join("egress.jsonl"));
        journal.append("paired-computer", EgressKind::RemoteConnection, "text chat").unwrap();
        let entries = journal.read_all();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].kind, EgressKind::RemoteConnection);
    }

    #[test]
    fn hardening_journal_redacts_credentials_in_untrusted_details() {
        let dir = tempfile::tempdir().unwrap();
        let journal = Journal::new(dir.path().join("egress.jsonl"));
        let token = "de".repeat(32);
        journal.append("huggingbay.xyz", EgressKind::Download, &format!("model token={token} apiKey=fixture-key")).unwrap();
        let disk = std::fs::read_to_string(journal.path()).unwrap();
        assert!(!disk.contains(&token)); assert!(!disk.contains("fixture-key"));
    }

    #[test]
    fn concurrent_appends_never_interleave() {
        // The daily update check and the program list journal at the same
        // instant from different tasks; every entry must stay its own line.
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("egress.jsonl");
        let threads: Vec<_> = (0..16)
            .map(|i| {
                let j = Journal::new(path.clone());
                std::thread::spawn(move || {
                    for _ in 0..50 {
                        let kind = if i % 2 == 0 { EgressKind::Catalog } else { EgressKind::UpdateCheck };
                        j.append("huggingbay.xyz", kind, "0.1.0").unwrap();
                    }
                })
            })
            .collect();
        for t in threads {
            t.join().unwrap();
        }
        let raw = std::fs::read_to_string(&path).unwrap();
        assert_eq!(raw.lines().count(), 800, "one line per entry");
        assert_eq!(Journal::new(path).read_all().len(), 800, "every line parses — none lost to interleaving");
    }

    #[test]
    fn journal_is_append_only_and_readable() {
        let dir = tempfile::tempdir().unwrap();
        let j = Journal::new(dir.path().join("egress.jsonl"));
        assert!(j.read_all().is_empty());
        j.append("huggingbay.xyz", EgressKind::Catalog, "").unwrap();
        j.append("huggingbay.xyz", EgressKind::UpdateCheck, "0.1.0").unwrap();
        let all = j.read_all();
        assert_eq!(all.len(), 2);
        assert_eq!(all[0].kind, EgressKind::Catalog);
        assert_eq!(all[1].what, "update check (\u{201c}newer than 0.1.0?\u{201d})");
        // A second append never truncates.
        j.append("huggingbay.xyz", EgressKind::Catalog, "").unwrap();
        assert_eq!(j.read_all().len(), 3);
        assert_eq!(j.kinds(), vec![EgressKind::Catalog, EgressKind::UpdateCheck]);
    }

    /// G2-1 binding: the privacy sentence is TRUE iff the journal's kind
    /// vocabulary is the base six unless remote transport is compiled in.
    /// Privacy withdraws the six-kind summary when remote traffic is known.
    #[test]
    fn vocabulary_matches_this_build() {
        let names: Vec<String> = EgressKind::ALL.iter().map(|k| serde_json::to_string(k).unwrap()).collect();
        assert_eq!(
            names,
            vec![
                "\"update-check\"",
                "\"catalog\"",
                "\"model-request\"",
                "\"serve-check\"",
                "\"download\"",
                "\"fingerprint-lookup\"",
                "\"crash-report\"",
                #[cfg(any(debug_assertions, feature = "tug-tasks"))]
                "\"public-research\"",
                #[cfg(feature = "remote-connections")]
                "\"remote-connection\"",
                #[cfg(feature = "always-on")]
                "\"always-on\"",
                #[cfg(any(feature = "run-evidence", feature = "proven-fit"))]
                "\"run-report\"",
            ],
        );
        for k in EgressKind::ALL {
            let _ = match k {
                EgressKind::RemoteConnection => (),
                EgressKind::PublicResearch => (),
                EgressKind::AlwaysOn => (),
                EgressKind::RunReport => (),
                EgressKind::UpdateCheck
                | EgressKind::Catalog
                | EgressKind::ModelRequest
                | EgressKind::ServeCheck
                | EgressKind::Download
                | EgressKind::FingerprintLookup
                | EgressKind::CrashReport => (),
            };
        }
    }

    #[test]
    fn rfc3339_known_dates() {
        assert_eq!(epoch_to_rfc3339(0), "1970-01-01T00:00:00Z");
        assert_eq!(epoch_to_rfc3339(1_790_000_000), "2026-09-21T14:13:20Z");
    }
}

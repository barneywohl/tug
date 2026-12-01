//! The real on-disk store (W4 + W3 data), JSON files in the app data dir.
//!
//! Two files, both written atomically (temp file + rename) so a crash mid-write
//! never leaves a half-written list:
//!   `library.json` — saved models, saved answers, Recently deleted
//!   (downloads live in `downloads.json`, owned by `download.rs` — ONE record)
//!   `chats.json`   — chat threads, per-model drafts, the session flag
//!
//! Honesty contracts this module carries (handoff §2, §5, §6):
//! - sizes are MEASURED at render (`measure_models` reads `fs::metadata` every
//!   call) and never cached in the file;
//! - Recently deleted is ONE net for the whole library and never expires;
//!   `Put back` restores, `Delete forever` is byte-immediate;
//! - persist-before-complete: the engine runtime calls `flush_chat` BEFORE it
//!   emits the Complete event (see `engine/runtime.rs`);
//! - AnswerRecord v1 producer: `save_answer` writes the record to disk and only
//!   then returns it — a "saved" confirmation with no record is impossible.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

pub const SCHEMA_VERSION: u32 = 1;

// ------------------------------------------------------------------ records

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ModelRow {
    pub id: String,
    /// Display name (F8 canonical). C-B3 rename changes this only.
    pub name: String,
    /// Absolute path of the GGUF on disk.
    pub path: String,
    pub added_at: String,
    /// True ONLY when `check.result {verdict: matched}` happened for this file.
    pub checked: bool,
    /// True when the app itself downloaded/owns the bytes (lives in the app's
    /// models dir). Imported files (L9 door) are the user's own — never deleted.
    pub app_managed: bool,
    /// Short purpose line for L-W3-23 fit-note cards (catalog-supplied; may be empty).
    #[serde(default)]
    pub purpose: String,
    /// LABEL only (labels.rs): the licence label the program carried when it was
    /// downloaded; None for an import (the app knows nothing about its licence).
    #[serde(default)]
    pub license_label: Option<String>,
    #[serde(default)]
    pub scan_flagged: bool,
    /// SHA-256 of the bytes most recently observed on disk. This is not a new
    /// expected fingerprint after a mismatch.
    #[serde(default)]
    pub sha256: Option<String>,
    /// SHA-256 fingerprint the file is expected to match, kept separate from
    /// the most recently observed `sha256`.
    #[serde(default)]
    pub expected_sha256: Option<String>,
    /// Imports only: the honest comparison against the catalog's published
    /// SHA-256. None = not checked (no fingerprint known yet, or not asked);
    /// "matched" / "mismatched" only after a REAL comparison. Never faked.
    #[serde(default)]
    pub import_check: Option<String>,
}

/// AnswerRecord v1 — the W3 producer → W4 consumer seam (handoff §5.4).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AnswerRecord {
    pub record_version: u32,
    pub id: String,
    /// Verbatim user text.
    pub question: String,
    /// ~140 chars, word-boundary cut + …
    pub answer_snippet: String,
    /// Full answer text so `Open →` can show the saved Q&A read-only even if the
    /// source chat is gone (cards render from the record alone).
    #[serde(default)]
    pub answer_text: String,
    /// F8 canonical display name, denormalized at save.
    pub program_name: String,
    /// ISO-8601.
    pub saved_at: String,
    pub source_chat_id: String,
    pub source_message_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", tag = "kind")]
pub enum DeletedItem {
    // `rename_all` on an enum renames the VARIANTS only; the struct-variant
    // fields need their own rename (the front ends read `deletedAt`). Files
    // written before this fix carry `deleted_at` — accepted via the alias.
    // (Same fix as the phone lane, 6c26308b.)
    #[serde(rename_all = "camelCase")]
    Model {
        #[serde(alias = "deleted_at")]
        deleted_at: String,
        item: ModelRow,
    },
    #[serde(rename_all = "camelCase")]
    Answer {
        #[serde(alias = "deleted_at")]
        deleted_at: String,
        item: AnswerRecord,
    },
}

impl DeletedItem {
    pub fn id(&self) -> &str {
        match self {
            DeletedItem::Model { item, .. } => &item.id,
            DeletedItem::Answer { item, .. } => &item.id,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "camelCase")]
pub struct Library {
    #[serde(default = "schema_version")]
    pub schema_version: u32,
    #[serde(default)]
    pub models: Vec<ModelRow>,
    #[serde(default)]
    pub answers: Vec<AnswerRecord>,
    #[serde(default)]
    pub deleted: Vec<DeletedItem>,
}

fn schema_version() -> u32 {
    SCHEMA_VERSION
}

/// Exact local source passage used for this assistant turn. Never a model URL.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct FileCitation {
    pub number: usize, pub document_id: String, pub name: String, pub location: String,
    pub page: usize, pub start: usize, pub end: usize, pub quote: String, pub source_sha: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub used_sections: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total_sections: Option<usize>,
}

/// Keep small models useful when they omit citation syntax. This labels the
/// retrieved passages explicitly; it never invents an attribution to the model.
pub fn with_source_footer(text: &str, citations: &[FileCitation]) -> Option<String> {
    let visible = text.rsplit_once("</think>").map_or(text, |(_, answer)| answer);
    if citations.is_empty() || visible.trim().is_empty() ||
        (visible.contains("<think>") && !visible.contains("</think>")) ||
        citations.iter().any(|c| visible.contains(&format!("[{}]", c.number))) { return None; }
    let numbers = citations.iter().map(|c| format!("[{}]", c.number)).collect::<Vec<_>>().join(" ");
    Some(format!("{text}\n\nThe model did not cite its answer. Check the retrieved passages: {numbers}"))
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ChatMessage {
    /// The model that produced this reply, independent of later chat switches.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_name: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub citations: Vec<FileCitation>,
    pub id: String,
    /// "user" | "assistant"
    pub role: String,
    pub text: String,
    /// False while streaming or after Stop (L-W3-08 partial).
    pub complete: bool,
    #[serde(default)]
    pub stopped: bool,
    #[serde(default)]
    pub length_limited: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Chat {
    #[serde(default)]
    pub tug: bool,
    /// File-chat history remains local after the Labs preference is disabled.
    #[serde(default)]
    pub local_only: bool,
    pub id: String,
    pub model_id: String,
    pub model_name: String,
    pub messages: Vec<ChatMessage>,
    pub created_at: String,
    pub updated_at: String,
    /// True from the moment generation starts until the answer is flushed as
    /// complete/stopped. Still true at launch = the app closed mid-answer
    /// (L-W3-27 card at relaunch).
    #[serde(default)]
    pub generating: bool,
    /// Optional per-thread system instruction (desktop chat threads, prefs-gated UI).
    #[serde(default)]
    pub system_prompt: Option<String>,
    /// Optional sidebar label (desktop chat threads).
    #[serde(default)]
    pub title: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "camelCase")]
pub struct Session {
    /// Set false at launch, true at clean exit. False at launch with a prior
    /// session on disk = unexpected close (L-W3-28 banner).
    #[serde(default)]
    pub clean_shutdown: bool,
    #[serde(default)]
    pub has_run_before: bool,
    #[serde(default)]
    pub last_chat_id: Option<String>,
    #[serde(default)]
    pub active_model_id: Option<String>,
    /// C-A1: the first-load narrated wait renders on the first engine load only.
    #[serde(default)]
    pub first_load_narrated: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "camelCase")]
pub struct Chats {
    #[serde(default = "schema_version")]
    pub schema_version: u32,
    #[serde(default)]
    pub chats: BTreeMap<String, Chat>,
    /// Process-local draft state for the renderer. Old saved drafts are discarded.
    #[serde(skip_deserializing, default, skip_serializing_if = "BTreeMap::is_empty")]
    pub drafts: BTreeMap<String, String>,
    #[serde(default)]
    pub session: Session,
}

// ------------------------------------------------------------------ errors

#[derive(Debug)]
pub enum StoreError {
    Io(io::Error),
    Corrupt(String),
    NotFound(String),
}

impl std::fmt::Display for StoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            StoreError::Io(e) => write!(f, "io: {e}"),
            StoreError::Corrupt(s) => write!(f, "corrupt: {s}"),
            StoreError::NotFound(s) => write!(f, "not found: {s}"),
        }
    }
}

impl From<io::Error> for StoreError {
    fn from(e: io::Error) -> Self {
        StoreError::Io(e)
    }
}

// ------------------------------------------------------------------ store

#[derive(Debug, Clone)]
pub struct Store {
    dir: PathBuf,
    /// The ONE models dir (prefs `downloads_dir`, default `<data>/models`),
    /// shared with the downloader and the mover; rebased after a move.
    models_dir: std::sync::Arc<std::sync::Mutex<PathBuf>>,
    chat_session_started: std::sync::Arc<std::sync::Mutex<bool>>,
    chat_drafts: std::sync::Arc<std::sync::Mutex<BTreeMap<String, String>>>,
    /// Only the latest Delete can be undone. No deleted file text or image
    /// bytes remain on disk, and this snapshot disappears when the app exits.
    deleted_chat_files: std::sync::Arc<std::sync::Mutex<Option<(String, crate::file_chat::Index)>>>,
}

impl Store {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        let dir: PathBuf = dir.into();
        let models = dir.join("models");
        Store { dir, models_dir: std::sync::Arc::new(std::sync::Mutex::new(models)),
            chat_session_started: Default::default(), chat_drafts: Default::default(), deleted_chat_files: Default::default() }
    }

    /// Point the store at the shared models dir (the prefs value).
    pub fn with_models_dir(self, models_dir: PathBuf) -> Self {
        *self.models_dir.lock().unwrap() = models_dir;
        self
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// App-managed model files live here (the only place `Delete forever` touches bytes).
    pub fn models_dir(&self) -> PathBuf {
        self.models_dir.lock().unwrap().clone()
    }

    /// After an atomic move (mover.rs): the files were verified at the new
    /// place before this is called. Rebase every model row under the old dir.
    pub fn set_models_dir(&self, new_dir: PathBuf) -> Result<(), StoreError> {
        let old = self.models_dir();
        let mut lib = self.load_library()?;
        let rebase = |p: &mut String| {
            if let Ok(rel) = Path::new(p.as_str()).strip_prefix(&old) {
                *p = new_dir.join(rel).to_string_lossy().to_string();
            }
        };
        for m in lib.models.iter_mut() {
            rebase(&mut m.path);
        }
        for d in lib.deleted.iter_mut() {
            if let DeletedItem::Model { item, .. } = d {
                rebase(&mut item.path);
            }
        }
        self.save_library(&lib)?;
        *self.models_dir.lock().unwrap() = new_dir;
        Ok(())
    }

    fn library_path(&self) -> PathBuf {
        self.dir.join("library.json")
    }

    fn chats_path(&self) -> PathBuf {
        self.dir.join("chats.json")
    }

    fn read_json<T: for<'de> Deserialize<'de> + Default>(
        &self,
        path: &Path,
    ) -> Result<T, StoreError> {
        match fs::read(path) {
            // Always UTF-8. A byte-order mark (Windows editors add one) is not
            // corruption: skip it rather than refusing the whole history.
            Ok(bytes) => serde_json::from_slice::<T>(bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&bytes))
                .map_err(|e| StoreError::Corrupt(format!("{}: {e}", path.display()))),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(T::default()),
            Err(e) => Err(StoreError::Io(e)),
        }
    }

    fn write_json<T: Serialize>(&self, path: &Path, value: &T) -> Result<(), StoreError> {
        crate::prefs::write_atomic(path, value)?;
        Ok(())
    }

    // ---- library --------------------------------------------------------

    pub fn load_library(&self) -> Result<Library, StoreError> {
        let mut lib: Library = self.read_json(&self.library_path())?;
        Self::scrub_library(&mut lib);
        Ok(lib)
    }

    pub fn save_library(&self, lib: &Library) -> Result<(), StoreError> {
        let mut safe = lib.clone();
        Self::scrub_library(&mut safe);
        self.write_json(&self.library_path(), &safe)
    }

    fn scrub_library(lib: &mut Library) {
        for answer in &mut lib.answers { Self::scrub_answer(answer); }
        for item in &mut lib.deleted {
            if let DeletedItem::Answer { item, .. } = item { Self::scrub_answer(item); }
        }
    }

    fn scrub_answer(answer: &mut AnswerRecord) {
        use crate::diagnostics::redact_serialized_text as redact;
        answer.question = redact(&answer.question);
        let safe = redact(&answer.answer_text);
        answer.answer_snippet = if safe != answer.answer_text {
            snippet_140(&safe)
        } else {
            redact(&answer.answer_snippet)
        };
        answer.answer_text = safe;
        answer.program_name = redact(&answer.program_name);
    }

    /// When the list can't be read, the W4 error state may only reassure that
    /// files are still on this device if bytes are actually there.
    pub fn app_managed_bytes_on_disk(&self) -> bool {
        fs::read_dir(self.models_dir())
            .map(|mut d| d.next().is_some())
            .unwrap_or(false)
    }

    pub fn add_model(&self, row: ModelRow) -> Result<Library, StoreError> {
        let mut lib = self.load_library()?;
        if let Some(existing) = lib.models.iter_mut().find(|m| m.path == row.path) {
            *existing = row;
        } else {
            lib.models.insert(0, row);
        }
        self.save_library(&lib)?;
        Ok(lib)
    }

    /// A finished download of a file kept in Recently deleted puts that entry
    /// back (replaced by `row`) instead of adding a second row for one file.
    pub fn add_model_putting_back(&self, row: ModelRow) -> Result<Library, StoreError> {
        let mut lib = self.load_library()?;
        lib.deleted.retain(|d| !matches!(d, DeletedItem::Model { item, .. } if item.path == row.path));
        if let Some(existing) = lib.models.iter_mut().find(|m| m.path == row.path) {
            *existing = row;
        } else {
            lib.models.insert(0, row);
        }
        self.save_library(&lib)?;
        Ok(lib)
    }

    /// Record a real SHA-256 check on an app-managed row. Expected and observed
    /// hashes stay separate so a mismatch cannot replace the expected value.
    pub fn set_managed_check(
        &self,
        id: &str,
        matched: bool,
        expected_sha256: Option<String>,
        actual_sha256: Option<String>,
    ) -> Result<Library, StoreError> {
        let mut lib = self.load_library()?;
        let m = lib.models.iter_mut().find(|m| m.id == id).ok_or_else(|| StoreError::NotFound(id.to_string()))?;
        m.checked = matched;
        if let Some(h) = expected_sha256 {
            m.expected_sha256 = Some(h);
        }
        if let Some(h) = actual_sha256 {
            m.sha256 = Some(h);
        }
        self.save_library(&lib)?;
        Ok(lib)
    }

    /// Record a real comparison between an import and its catalog fingerprint.
    pub fn set_import_check(&self, id: &str, matched: bool, actual_sha256: Option<String>) -> Result<Library, StoreError> {
        let mut lib = self.load_library()?;
        let m = lib.models.iter_mut().find(|m| m.id == id).ok_or_else(|| StoreError::NotFound(id.to_string()))?;
        m.checked = matched;
        m.import_check = Some(if matched { "matched" } else { "mismatched" }.to_string());
        if let Some(h) = actual_sha256 {
            m.sha256 = Some(h);
        }
        self.save_library(&lib)?;
        Ok(lib)
    }

    /// Record a storage re-verification for an imported file without changing
    /// the separate catalog comparison (`import_check`).
    pub fn set_import_storage_check(
        &self,
        id: &str,
        matched: bool,
        expected_sha256: Option<String>,
        actual_sha256: Option<String>,
    ) -> Result<Library, StoreError> {
        let mut lib = self.load_library()?;
        let m = lib.models.iter_mut().find(|m| m.id == id).ok_or_else(|| StoreError::NotFound(id.to_string()))?;
        m.checked = matched;
        if let Some(h) = expected_sha256 {
            m.expected_sha256 = Some(h);
        }
        if let Some(h) = actual_sha256 {
            m.sha256 = Some(h);
        }
        self.save_library(&lib)?;
        Ok(lib)
    }

    pub fn rename_model(&self, id: &str, name: &str) -> Result<Library, StoreError> {
        let mut lib = self.load_library()?;
        let m = lib
            .models
            .iter_mut()
            .find(|m| m.id == id)
            .ok_or_else(|| StoreError::NotFound(id.to_string()))?;
        m.name = name.trim().to_string();
        self.save_library(&lib)?;
        Ok(lib)
    }

    /// Delete (either shelf) → Recently deleted. Never bytes, never a toast.
    pub fn delete_to_recently_deleted(&self, id: &str) -> Result<Library, StoreError> {
        let mut lib = self.load_library()?;
        let now = now_iso();
        if let Some(pos) = lib.models.iter().position(|m| m.id == id) {
            let item = lib.models.remove(pos);
            lib.deleted.insert(0, DeletedItem::Model { deleted_at: now, item });
        } else if let Some(pos) = lib.answers.iter().position(|a| a.id == id) {
            let item = lib.answers.remove(pos);
            lib.deleted.insert(0, DeletedItem::Answer { deleted_at: now, item });
        } else {
            return Err(StoreError::NotFound(id.to_string()));
        }
        self.save_library(&lib)?;
        Ok(lib)
    }

    pub fn put_back(&self, id: &str) -> Result<Library, StoreError> {
        let mut lib = self.load_library()?;
        let pos = lib
            .deleted
            .iter()
            .position(|d| d.id() == id)
            .ok_or_else(|| StoreError::NotFound(id.to_string()))?;
        match lib.deleted.remove(pos) {
            DeletedItem::Model { item, .. } => lib.models.insert(0, item),
            DeletedItem::Answer { item, .. } => lib.answers.insert(0, item),
        }
        self.save_library(&lib)?;
        Ok(lib)
    }

    /// Byte-immediate. App-managed model bytes are removed; imported files (the
    /// user's own) are never touched — only the row goes.
    pub fn delete_forever(&self, id: &str) -> Result<Library, StoreError> {
        let mut lib = self.load_library()?;
        let pos = lib
            .deleted
            .iter()
            .position(|d| d.id() == id)
            .ok_or_else(|| StoreError::NotFound(id.to_string()))?;
        let before = lib.clone();
        let removed = lib.deleted.remove(pos);
        // D2-redownload P1-1(b): bytes a live row (or another trash entry) still
        // uses are never removed. Only this entry goes.
        let shared = matches!(&removed, DeletedItem::Model { item, .. } if lib.models.iter().any(|m| m.path == item.path)
            || lib.deleted.iter().any(|d| matches!(d, DeletedItem::Model { item: other, .. } if other.path == item.path)));
        if shared {
            self.save_library(&lib)?;
            return Ok(lib);
        }
        let prepared = if let DeletedItem::Model { item, .. } = &removed {
            if item.app_managed && Path::new(&item.path).starts_with(self.models_dir()) {
                Some(crate::model_delete::Prepared::new(&self.models_dir(), Path::new(&item.path))?)
            } else { None }
        } else { None };
        self.save_library(&lib)?;
        let deletion: Result<(), StoreError> = (|| {
            if let DeletedItem::Model { item, .. } = &removed {
                if item.app_managed {
                    // A registered MLX model owns a whole closure, including when
                    // its primary weight lives inside the movable models folder.
                    #[cfg(not(feature = "headless-core"))]
                    if Path::new(&item.path).extension().and_then(|s| s.to_str()) == Some("safetensors")
                        && crate::mlx_models::delete(self.dir(), &item.id, Path::new(&item.path)).map_err(StoreError::Corrupt)? { return Ok(()); }
                    if let Some(target) = prepared { target.remove()?; }
                    else { return Err(StoreError::Corrupt("The managed model path changed. Its row was kept; check the models folder.".into())); }
                }
            }
            Ok(())
        })();
        if let Err(error) = deletion {
            self.save_library(&before).map_err(|rollback| StoreError::Corrupt(format!("{error}; restoring the model list failed: {rollback}")))?;
            return Err(error);
        }
        Ok(lib)
    }

    // ---- answers (AnswerRecord v1 producer) ------------------------------

    /// Write-before-confirm: returns the record only after it is on disk.
    /// One keep = one record — re-keeping the same message updates `savedAt`.
    pub fn save_answer(&self, mut input: SaveAnswerInput) -> Result<AnswerRecord, StoreError> {
        use crate::diagnostics::redact_serialized_text as redact;
        input.question = redact(&input.question);
        input.answer_text = redact(&input.answer_text);
        input.program_name = redact(&input.program_name);
        let mut lib = self.load_library()?;
        let now = now_iso();
        let snippet = snippet_140(&input.answer_text);
        let record = if let Some(existing) = lib.answers.iter_mut().find(|a| {
            a.source_chat_id == input.source_chat_id
                && a.source_message_id == input.source_message_id
        }) {
            existing.saved_at = now;
            existing.answer_snippet = snippet;
            existing.answer_text = input.answer_text.clone();
            existing.clone()
        } else {
            let record = AnswerRecord {
                record_version: 1,
                id: new_id(),
                question: input.question.clone(),
                answer_snippet: snippet,
                answer_text: input.answer_text.clone(),
                program_name: input.program_name.clone(),
                saved_at: now,
                source_chat_id: input.source_chat_id.clone(),
                source_message_id: input.source_message_id.clone(),
            };
            lib.answers.insert(0, record.clone());
            record
        };
        // Just-saved first: move the touched record to the front.
        if let Some(pos) = lib.answers.iter().position(|a| a.id == record.id) {
            let r = lib.answers.remove(pos);
            lib.answers.insert(0, r);
        }
        self.save_library(&lib)?;
        Ok(record)
    }

    // ---- chats -----------------------------------------------------------

    fn scrub_chat(chat: &mut Chat) {
        use crate::diagnostics::redact_serialized_text as redact_tug_text;
        chat.title = chat.title.as_deref().map(redact_tug_text);
        chat.system_prompt = chat.system_prompt.as_deref().map(redact_tug_text);
        for message in &mut chat.messages {
            message.text = redact_tug_text(&message.text);
            for citation in &mut message.citations {
                citation.quote = redact_tug_text(&citation.quote);
                citation.name = redact_tug_text(&citation.name);
            }
        }
    }

    fn scrub_chats(chats: &mut Chats) {
        chats.chats.values_mut().for_each(Self::scrub_chat);
    }

    pub fn load_chats(&self) -> Result<Chats, StoreError> {
        let mut chats = self.read_json(&self.chats_path())?;
        Self::scrub_chats(&mut chats);
        chats.drafts = self.chat_drafts.lock()
            .map_err(|_| StoreError::Corrupt("Chat drafts unavailable".into()))?.clone();
        Ok(chats)
    }

    pub fn save_chats(&self, chats: &Chats) -> Result<(), StoreError> {
        let mut safe = chats.clone();
        Self::scrub_chats(&mut safe);
        safe.drafts.clear();
        self.write_json(&self.chats_path(), &safe)
    }

    /// Persist a thread to disk before the engine emits Complete.
    pub fn flush_chat(&self, chat: &Chat) -> Result<(), StoreError> {
        let mut all = self.load_chats()?;
        let mut c = chat.clone();
        c.updated_at = now_iso();
        all.chats.insert(c.id.clone(), c);
        self.save_chats(&all)
    }

    pub fn get_chat(&self, id: &str) -> Result<Option<Chat>, StoreError> {
        Ok(self.load_chats()?.chats.get(id).cloned())
    }

    /// Immediate disk deletion; only one in-memory attachment snapshot is kept
    /// alongside the caller's last deleted thread for Undo.
    pub fn delete_chat(&self, id: &str) -> Result<Option<Chat>, StoreError> {
        let mut undo = self.deleted_chat_files.lock()
            .map_err(|_| StoreError::Corrupt("Chat undo lock unavailable".into()))?;
        let mut all = self.load_chats()?;
        let removed = all.chats.remove(id);
        if removed.is_some() {
            let files = crate::file_chat::delete_chat_data(&self.dir, id).map_err(StoreError::Corrupt)?;
            if let Err(error) = self.save_chats(&all) {
                if let Some(index) = &files {
                    crate::file_chat::restore_chat_data(&self.dir, id, index).map_err(StoreError::Corrupt)?;
                }
                return Err(error);
            }
            *undo = files.map(|index| (id.to_owned(), index));
        }
        Ok(removed)
    }

    pub fn restore_chat(&self, chat: &Chat) -> Result<(), StoreError> {
        let mut undo = self.deleted_chat_files.lock()
            .map_err(|_| StoreError::Corrupt("Chat undo lock unavailable".into()))?;
        let files = undo.as_ref().filter(|(id, _)| id == &chat.id);
        if let Some((_, index)) = files {
            crate::file_chat::restore_chat_data(&self.dir, &chat.id, index).map_err(StoreError::Corrupt)?;
        }
        if let Err(error) = self.flush_chat(chat) {
            if files.is_some() {
                crate::file_chat::delete_chat_data(&self.dir, &chat.id).map_err(StoreError::Corrupt)?;
            }
            return Err(error);
        }
        if files.is_some() { *undo = None; }
        Ok(())
    }

    pub fn set_draft(&self, model_id: &str, text: &str) -> Result<(), StoreError> {
        let mut drafts = self.chat_drafts.lock()
            .map_err(|_| StoreError::Corrupt("Chat drafts unavailable".into()))?;
        if text.is_empty() {
            drafts.remove(model_id);
        } else {
            drafts.insert(model_id.to_string(), crate::diagnostics::redact_tug_text(text));
        }
        Ok(())
    }

    /// Route remounts and first-chat handoff share one native process session.
    /// Only its first launch may interpret the persisted running marker as a crash.
    pub fn begin_chat_session(&self) -> Result<(Chats, bool), StoreError> {
        let mut started = self.chat_session_started.lock()
            .map_err(|_| StoreError::Corrupt("Chat session lock unavailable".into()))?;
        let all = self.load_chats()?;
        if *started { return Ok((all, false)); }
        let unexpected = all.session.has_run_before && !all.session.clean_shutdown;
        self.update_session(|s| {
            s.has_run_before = true;
            s.clean_shutdown = false;
        })?;
        *started = true;
        Ok((all, unexpected))
    }

    pub fn update_session(
        &self,
        f: impl FnOnce(&mut Session),
    ) -> Result<Session, StoreError> {
        let mut all = self.load_chats()?;
        f(&mut all.session);
        self.save_chats(&all)?;
        Ok(all.session)
    }

    // ---- measurement (never cached) --------------------------------------

    /// Real `fs::metadata` per row, at render. None = unmeasurable/missing.
    pub fn measure_models(&self, models: &[ModelRow]) -> Vec<Option<u64>> {
        models
            .iter()
            .map(|m| {
                #[cfg(not(feature = "headless-core"))]
                if let Some(size) = crate::mlx_models::measured_size(self.dir(), &m.id, Path::new(&m.path)) { return Some(size); }
                fs::metadata(&m.path).ok().map(|md| md.len())
            })
            .collect()
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SaveAnswerInput {
    pub question: String,
    pub answer_text: String,
    pub program_name: String,
    pub source_chat_id: String,
    pub source_message_id: String,
}

// ------------------------------------------------------------------ helpers

/// ~140 chars, cut on a word boundary, + … (U+2026). Short text is returned as-is.
pub fn snippet_140(text: &str) -> String {
    const MAX: usize = 140;
    let flat: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() <= MAX {
        return flat;
    }
    let head: String = flat.chars().take(MAX).collect();
    let cut = match head.rfind(' ') {
        Some(i) if i > MAX / 2 => i,
        _ => head.len(),
    };
    let mut s = head[..cut].trim_end_matches([' ', ',', ';', ':', '—', '-']).to_string();
    s.push('…');
    s
}

/// Unique id without a uuid dependency: nanos since epoch + a counter, hex.
pub fn new_id() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let t = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    format!("{t:x}-{n:x}-{:x}", std::process::id())
}

/// ISO-8601 UTC timestamp (seconds precision), no chrono dependency.
pub fn now_iso() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    iso_from_unix(secs)
}

pub fn iso_from_unix(secs: u64) -> String {
    // civil-from-days (Howard Hinnant), UTC.
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let (h, m, s) = (rem / 3600, (rem % 3600) / 60, rem % 60);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let mo = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if mo <= 2 { y + 1 } else { y };
    format!("{y:04}-{mo:02}-{d:02}T{h:02}:{m:02}:{s:02}Z")
}

// ------------------------------------------------------------------ tests

/// True only when `path` really is inside `dir` once both are resolved:
/// `Path::starts_with` alone compares text, so `models/../x` would pass it.
pub fn inside_dir(path: &Path, dir: &Path) -> bool {
    match (fs::canonicalize(path), fs::canonicalize(dir)) {
        (Ok(p), Ok(d)) => p.starts_with(&d) && p != d,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn safety_delete_failure_preserves_visible_row_and_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let s = Store::new(dir.path());
        fs::create_dir_all(s.models_dir()).unwrap();
        let outside = dir.path().join("moved-model.gguf"); fs::write(&outside, b"managed bytes").unwrap();
        let mut row = model("m", outside.to_str().unwrap()); row.app_managed = true;
        s.add_model(row).unwrap(); s.delete_to_recently_deleted("m").unwrap();
        assert!(s.delete_forever("m").is_err(), "an unconfined managed path must not claim deletion");
        assert_eq!(s.load_library().unwrap().deleted.len(), 1); assert!(outside.exists());
    }
    fn tmp_store(tag: &str) -> Store {
        let dir = std::env::temp_dir().join(format!("hb-desktop-store-{tag}-{}", new_id()));
        Store::new(dir)
    }

    fn model(id: &str, path: &str) -> ModelRow {
        ModelRow {
            id: id.into(),
            name: format!("Model {id}"),
            path: path.into(),
            added_at: now_iso(),
            checked: false,
            app_managed: false,
            purpose: String::new(),
            license_label: None,
            scan_flagged: false,
            sha256: None,
            expected_sha256: None,
            import_check: None,
        }
    }

    #[test]
    fn empty_store_reads_as_default() {
        let s = tmp_store("empty");
        let lib = s.load_library().unwrap();
        assert!(lib.models.is_empty() && lib.answers.is_empty() && lib.deleted.is_empty());
        let chats = s.load_chats().unwrap();
        assert!(chats.chats.is_empty());
        assert!(!chats.session.has_run_before);
    }

    #[test]
    fn library_roundtrip_is_atomic_and_readable() {
        let s = tmp_store("rt");
        s.add_model(model("a", "/nowhere/a.gguf")).unwrap();
        s.add_model(model("b", "/nowhere/b.gguf")).unwrap();
        let lib = s.load_library().unwrap();
        assert_eq!(lib.models.len(), 2);
        assert_eq!(lib.models[0].id, "b", "newest first");
        assert!(!s.dir().join("library.json.tmp").exists(), "temp file renamed away");
    }

    #[test]
    fn delete_goes_to_recently_deleted_and_put_back_restores() {
        let s = tmp_store("rd");
        s.add_model(model("a", "/nowhere/a.gguf")).unwrap();
        let lib = s.delete_to_recently_deleted("a").unwrap();
        assert!(lib.models.is_empty());
        assert_eq!(lib.deleted.len(), 1);
        assert!(matches!(lib.deleted[0], DeletedItem::Model { .. }));
        let lib = s.put_back("a").unwrap();
        assert_eq!(lib.models.len(), 1);
        assert!(lib.deleted.is_empty());
    }

    #[test]
    fn recently_deleted_never_expires_across_reloads() {
        let s = tmp_store("noexp");
        s.add_model(model("a", "/nowhere/a.gguf")).unwrap();
        s.delete_to_recently_deleted("a").unwrap();
        // A fresh Store on the same dir (simulates relaunch) still sees it.
        let again = Store::new(s.dir().to_path_buf());
        assert_eq!(again.load_library().unwrap().deleted.len(), 1);
    }

    #[test]
    fn delete_forever_removes_row_and_only_app_managed_bytes() {
        let s = tmp_store("forever");
        fs::create_dir_all(s.models_dir()).unwrap();
        let managed = s.models_dir().join("m.gguf");
        fs::write(&managed, b"gguf").unwrap();
        let external = s.dir().join("external.gguf");
        fs::write(&external, b"gguf").unwrap();
        let mut m1 = model("m", managed.to_str().unwrap());
        m1.app_managed = true;
        let m2 = model("x", external.to_str().unwrap());
        s.add_model(m1).unwrap();
        s.add_model(m2).unwrap();
        s.delete_to_recently_deleted("m").unwrap();
        s.delete_to_recently_deleted("x").unwrap();
        let lib = s.delete_forever("m").unwrap();
        assert!(!managed.exists(), "app-managed bytes are gone, byte-immediate");
        let lib2 = s.delete_forever("x").unwrap();
        assert!(external.exists(), "the user's own file is never deleted");
        assert_eq!(lib.deleted.len(), 1);
        assert!(lib2.deleted.is_empty());
    }

    // D2-redownload P1-1(b): Delete forever on a Recently deleted entry never
    // removes bytes that a live row still uses. Only the trash entry goes.
    #[test]
    fn delete_forever_keeps_a_file_that_a_live_row_still_uses() {
        let s = tmp_store("forever-shared");
        fs::create_dir_all(s.models_dir()).unwrap();
        let managed = s.models_dir().join("m.gguf");
        fs::write(&managed, b"gguf").unwrap();
        let mut old = model("m", managed.to_str().unwrap());
        old.app_managed = true;
        s.add_model(old.clone()).unwrap();
        s.delete_to_recently_deleted("m").unwrap();
        // 0.2.115 data: the re-download bound a live row to the same file
        // (same id, as ready_hook used to do; and a different id).
        for live_id in ["m", "n"] {
            let mut live = old.clone();
            live.id = live_id.into();
            let mut lib = s.load_library().unwrap();
            lib.models = vec![live];
            if lib.deleted.is_empty() { lib.deleted.push(DeletedItem::Model { deleted_at: now_iso(), item: old.clone() }); }
            s.save_library(&lib).unwrap();
            let after = s.delete_forever("m").unwrap();
            assert!(managed.exists(), "the live {live_id} row keeps its file");
            assert!(after.deleted.is_empty(), "the trash entry is removed");
            assert_eq!(after.models.len(), 1);
        }
    }

    #[test]
    fn deleting_an_unregistered_weight_does_not_need_a_healthy_mlx_registry() {
        let s = tmp_store("ordinary-safetensors");
        fs::create_dir_all(s.models_dir()).unwrap();
        fs::create_dir_all(s.dir().join("mlx")).unwrap();
        let registry = s.dir().join("mlx/models.json");
        fs::write(&registry, b"invalid registry").unwrap();
        let path = s.models_dir().join("ordinary.safetensors");
        fs::write(&path, b"ordinary weight").unwrap();
        let mut row = model("ordinary", path.to_str().unwrap());
        row.app_managed = true;
        s.add_model(row).unwrap();
        s.delete_to_recently_deleted("ordinary").unwrap();
        assert!(s.delete_forever("ordinary").unwrap().deleted.is_empty());
        assert!(!path.exists());
        assert_eq!(fs::read(registry).unwrap(), b"invalid registry");
    }

    #[test]
    fn answer_record_v1_is_written_before_it_is_returned() {
        let s = tmp_store("answer");
        let rec = s
            .save_answer(SaveAnswerInput {
                question: "How do I feed a sourdough starter?".into(),
                answer_text: "A starter is happiest on a simple rhythm: once a day at room temperature, keep about 50 g of starter, feed it 50 g flour and 50 g water, stir, and leave it loosely covered. It should double in 4–8 hours.".into(),
                program_name: "Qwen2.5 0.5B".into(),
                source_chat_id: "chat1".into(),
                source_message_id: "msg1".into(),
            })
            .unwrap();
        assert_eq!(rec.record_version, 1);
        assert!(rec.answer_snippet.ends_with('…'));
        assert!(rec.answer_snippet.chars().count() <= 141);
        assert!(!rec.answer_snippet.ends_with(" …"), "word-boundary cut, no dangling space");
        // The confirmation (return) came after the write: the record is on disk.
        let on_disk = s.load_library().unwrap();
        assert_eq!(on_disk.answers.len(), 1);
        assert_eq!(on_disk.answers[0], rec);
    }

    #[test]
    fn re_keep_updates_saved_at_and_never_duplicates() {
        let s = tmp_store("rekeep");
        let input = SaveAnswerInput {
            question: "q".into(),
            answer_text: "short answer".into(),
            program_name: "P".into(),
            source_chat_id: "c".into(),
            source_message_id: "m".into(),
        };
        let first = s.save_answer(input.clone()).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(1100));
        let second = s.save_answer(input).unwrap();
        assert_eq!(first.id, second.id);
        assert!(second.saved_at >= first.saved_at);
        assert_eq!(s.load_library().unwrap().answers.len(), 1);
    }

    #[test]
    fn deleted_answer_enters_the_same_net_and_survives_model_deletion() {
        let s = tmp_store("onenet");
        s.add_model(model("a", "/nowhere/a.gguf")).unwrap();
        let rec = s
            .save_answer(SaveAnswerInput {
                question: "q".into(),
                answer_text: "a".into(),
                program_name: "Model a".into(),
                source_chat_id: "c".into(),
                source_message_id: "m".into(),
            })
            .unwrap();
        s.delete_to_recently_deleted("a").unwrap();
        s.delete_forever("a").unwrap();
        let lib = s.load_library().unwrap();
        assert_eq!(lib.answers.len(), 1, "model deletion never orphans a card");
        let lib = s.delete_to_recently_deleted(&rec.id).unwrap();
        assert!(matches!(lib.deleted[0], DeletedItem::Answer { .. }));
    }

    #[test]
    fn snippet_short_text_is_unchanged_and_long_text_cuts_on_words() {
        assert_eq!(snippet_140("hello  world"), "hello world");
        let long = "word ".repeat(60);
        let s = snippet_140(&long);
        assert!(s.ends_with("word…"));
        assert!(s.chars().count() <= 141);
    }

    #[test]
    fn tug_credential_custody_redacts_native_chat_before_writing() {
        let store = tmp_store("tug-credential-custody");
        let canary = "synthetic fixture value";
        let chat: Chat = serde_json::from_value(serde_json::json!({
            "tug": true, "id": "tug-c", "modelId": "m", "modelName": "M",
            "title": format!("Code word: {canary}"),
            "systemPrompt": format!("My PIN is {canary}"),
            "messages": [
                {"id": "q", "role": "user", "text": "How do I reset my password?", "complete": true},
                {"id": "a", "role": "assistant", "text": format!("The passphrase for example.test is {canary}"), "complete": true}
            ],
            "createdAt": "2026-11-28T00:00:00Z", "updatedAt": "2026-11-28T00:00:00Z",
            "generating": false
        })).unwrap();
        store.flush_chat(&chat).unwrap();
        assert!(!std::fs::read_to_string(store.chats_path()).unwrap().contains(canary));
        let saved = store.get_chat("tug-c").unwrap().unwrap();
        assert_eq!(saved.messages[0].text, "How do I reset my password?");
        assert_eq!(saved.messages[1].text, "[redacted]");
        assert_eq!(saved.title.as_deref(), Some("[redacted]"));
        assert_eq!(saved.system_prompt.as_deref(), Some("[redacted]"));
    }

    #[test]
    fn chat_system_prompt_round_trips() {
        let s = tmp_store("sysprompt");
        let chat = Chat { tug: false, local_only: false,
            id: "c1".into(),
            model_id: "m".into(),
            model_name: "M".into(),
            messages: vec![],
            created_at: now_iso(),
            updated_at: now_iso(),
            generating: false,
            system_prompt: Some("Be brief.".into()),
            title: None,
        };
        s.flush_chat(&chat).unwrap();
        let back = s.get_chat("c1").unwrap().unwrap();
        assert_eq!(back.system_prompt.as_deref(), Some("Be brief."));
    }

    #[test]
    fn stopped_partial_assistant_turn_persists_for_relaunch() {
        let s = tmp_store("stopped");
        let chat = Chat { tug: false, local_only: false,
            id: "c1".into(),
            model_id: "m".into(),
            model_name: "M".into(),
            messages: vec![
                ChatMessage { model_id: None, model_name: None, citations: vec![],
                    id: "u1".into(),
                    role: "user".into(),
                    text: "hi".into(),
                    complete: true,
                    length_limited: false, stopped: false,
                },
                ChatMessage { model_id: None, model_name: None, citations: vec![],
                    id: "a1".into(),
                    role: "assistant".into(),
                    text: "partial".into(),
                    complete: false,
                    length_limited: false, stopped: true,
                },
            ],
            created_at: now_iso(),
            updated_at: now_iso(),
            generating: false,
            system_prompt: None,
            title: None,
        };
        s.flush_chat(&chat).unwrap();
        let back = s.get_chat("c1").unwrap().unwrap();
        assert!(back.messages[1].stopped);
        assert!(!back.messages[1].complete);
        assert_eq!(back.messages[1].text, "partial");
        assert!(!back.generating);
    }

    #[test]
    fn chat_flush_then_reload_restores_thread_and_generating_flag() {
        let s = tmp_store("chat");
        let chat = Chat { tug: false, local_only: false,
            id: "c1".into(),
            model_id: "m".into(),
            model_name: "M".into(),
            messages: vec![ChatMessage { model_id: None, model_name: None, citations: vec![],
                id: "u1".into(),
                role: "user".into(),
                text: "hi".into(),
                complete: true,
                length_limited: false, stopped: false,
            }],
            created_at: now_iso(),
            updated_at: now_iso(),
            generating: true,
            system_prompt: None,
            title: None,
        };
        s.flush_chat(&chat).unwrap();
        let back = s.get_chat("c1").unwrap().unwrap();
        assert_eq!(back.messages, chat.messages);
        assert!(back.generating, "mid-answer flag survives for the relaunch card");
        let removed = s.delete_chat("c1").unwrap().unwrap();
        assert!(s.get_chat("c1").unwrap().is_none());
        s.flush_chat(&removed).unwrap(); // Undo
        assert!(s.get_chat("c1").unwrap().is_some());
    }

    #[test]
    fn chat_delete_removes_attachment_bytes_and_undo_restores_only_latest() {
        let s = tmp_store("chat-attachment-delete");
        let mut chat = Chat { tug: false, local_only: true, id: "attachment-chat".into(),
            model_id: "m".into(), model_name: "M".into(), messages: vec![],
            created_at: now_iso(), updated_at: now_iso(), generating: false,
            system_prompt: None, title: None };
        let index = crate::file_chat::Index {
            model_sha: crate::file_chat::MODEL_SHA.into(), chunks: vec![],
            documents: vec![crate::file_chat::Document {
                id: "local-file".into(), name: "private.png".into(), kind: "png".into(),
                sha256: "fixture".into(), size_bytes: 11,
                image_base64: Some("aW1hZ2UtYnl0ZXM=".into()),
                pages: vec![crate::file_chat::Page { number: 1, text: "private extracted text".into() }],
            }],
        };
        s.flush_chat(&chat).unwrap();
        crate::file_chat::restore_chat_data(s.dir(), &chat.id, &index).unwrap();
        let path = s.dir().join("file-chat").join(&chat.id);
        let removed = s.delete_chat(&chat.id).unwrap().unwrap();
        assert!(!path.exists(), "deleted attachment bytes must leave disk immediately");
        assert!(s.get_chat(&chat.id).unwrap().is_none());
        s.clone().restore_chat(&removed).unwrap();
        let restored = crate::file_chat::read(s.dir(), &chat.id).unwrap();
        assert_eq!(restored.documents[0].image_base64, index.documents[0].image_base64);
        assert_eq!(restored.documents[0].pages, index.documents[0].pages);
        s.delete_chat(&chat.id).unwrap();
        chat.id = "next-chat".into();
        s.flush_chat(&chat).unwrap();
        s.delete_chat(&chat.id).unwrap();
        assert!(s.deleted_chat_files.lock().unwrap().is_none(), "only the last Undo survives");
        assert!(!path.exists());
        assert!(Store::new(s.dir()).deleted_chat_files.lock().unwrap().is_none());
        // Failed writes and unreadable old indexes must not make local bytes
        // undeletable. Undo still restores the thread, without unreadable files.
        for filename in ["index.tmp", "index.json"] {
            chat.id = "interrupted-chat".into();
            s.flush_chat(&chat).unwrap();
            let directory = s.dir().join("file-chat").join(&chat.id);
            fs::create_dir_all(&directory).unwrap();
            fs::write(directory.join(filename), b"private incomplete index bytes").unwrap();
            s.delete_chat(&chat.id).unwrap();
            assert!(!directory.exists());
            assert!(s.deleted_chat_files.lock().unwrap().is_none());
        }
    }

    #[test]
    fn chat_route_remount_is_not_an_unexpected_close_but_a_new_process_is() {
        let s = tmp_store("launch-once");
        assert!(!s.begin_chat_session().unwrap().1, "fresh install");
        s.set_draft("m", "keep my draft").unwrap();
        let (current, unexpected) = s.clone().begin_chat_session().unwrap();
        assert!(!unexpected, "first-chat handoff and route remount share the process");
        assert_eq!(current.drafts["m"], "keep my draft", "return fresh data");
        let relaunched = Store::new(s.dir());
        assert!(relaunched.begin_chat_session().unwrap().1, "genuine unclean relaunch");
        assert!(!relaunched.begin_chat_session().unwrap().1, "show it once");
        relaunched.update_session(|s| s.clean_shutdown = true).unwrap();
        assert!(!Store::new(s.dir()).begin_chat_session().unwrap().1, "clean quit");
    }

    #[test]
    fn signed_update_restart_after_clean_marker_is_not_unexpected_close() {
        let s = tmp_store("updater-restart");
        assert!(!s.begin_chat_session().unwrap().1, "fresh install");
        assert!(
            s.load_chats().unwrap().session.has_run_before && !s.load_chats().unwrap().session.clean_shutdown,
            "a running session stays dirty until an orderly native exit"
        );
        s.update_session(|sess| sess.clean_shutdown = true).unwrap();
        let after_update = Store::new(s.dir());
        assert!(
            !after_update.begin_chat_session().unwrap().1,
            "0.2.10: update_restart must persist clean_shutdown before app.restart()"
        );
    }

    #[test]
    fn abrupt_exit_without_clean_marker_still_surfaces_unexpected_close() {
        let s = tmp_store("updater-crash");
        s.update_session(|sess| {
            sess.has_run_before = true;
            sess.clean_shutdown = false;
        })
        .unwrap();
        let relaunched = Store::new(s.dir());
        assert!(
            relaunched.begin_chat_session().unwrap().1,
            "genuine crash must still trigger the L-W3-28 banner"
        );
    }

    #[test]
    fn emoji_replies_are_stored_as_utf8_and_read_back_intact() {
        // Windows 0.2.6: chats.json looked like "dY~S" in a console. That is
        // the cp1252 best-fit view of the UTF-8 bytes F0 9F 98 8A; the file
        // must hold exactly those bytes and read back as the emoji.
        let s = tmp_store("utf8");
        let reply = "Sure 😊 — café, 日本語, 👩‍💻";
        let chat = Chat { tug: false, local_only: false, id: "c1".into(), model_id: "m".into(), model_name: "M".into(),
            messages: vec![ChatMessage { model_id: None, model_name: None, citations: vec![], id: "a".into(), role: "assistant".into(), text: reply.into(), complete: true, length_limited: false, stopped: false }],
            created_at: now_iso(), updated_at: now_iso(), generating: false, system_prompt: None, title: None };
        s.flush_chat(&chat).unwrap();
        let raw = std::fs::read(s.dir().join("chats.json")).unwrap();
        assert!(!raw.starts_with(b"\xEF\xBB\xBF"), "no BOM");
        assert!(std::str::from_utf8(&raw).is_ok());
        assert!(raw.windows(4).any(|w| w == [0xF0, 0x9F, 0x98, 0x8A]), "raw UTF-8 emoji, not \\u escapes or cp1252");
        assert_eq!(Store::new(s.dir()).get_chat("c1").unwrap().unwrap().messages[0].text, reply);
        // A copy re-saved with a BOM by a Windows editor still loads.
        let mut bom = b"\xEF\xBB\xBF".to_vec();
        bom.extend_from_slice(&raw);
        std::fs::write(s.dir().join("chats.json"), bom).unwrap();
        assert_eq!(Store::new(s.dir()).get_chat("c1").unwrap().unwrap().messages[0].text, reply);
    }

    #[test]
    fn tug_credential_custody_keeps_drafts_in_memory_and_session_on_disk() {
        let s = tmp_store("session");
        s.set_draft("m", "half a thought").unwrap();
        assert_eq!(s.load_chats().unwrap().drafts["m"], "half a thought");
        assert!(Store::new(s.dir()).load_chats().unwrap().drafts.is_empty());
        s.update_session(|_| {}).unwrap();
        assert!(!std::fs::read_to_string(s.chats_path()).unwrap().contains("half a thought"));
        s.set_draft("m", "").unwrap();
        assert!(s.load_chats().unwrap().drafts.get("m").is_none());
        s.update_session(|x| {
            x.has_run_before = true;
            x.clean_shutdown = false;
        })
        .unwrap();
        let ses = s.load_chats().unwrap().session;
        assert!(ses.has_run_before && !ses.clean_shutdown);
    }

    #[test]
    fn measure_reads_real_metadata_every_call() {
        let s = tmp_store("measure");
        fs::create_dir_all(s.dir()).unwrap();
        let p = s.dir().join("f.gguf");
        fs::write(&p, b"12345").unwrap();
        let rows = vec![model("f", p.to_str().unwrap()), model("g", "/nowhere/g.gguf")];
        assert_eq!(s.measure_models(&rows), vec![Some(5), None]);
        fs::write(&p, b"1234567").unwrap();
        assert_eq!(s.measure_models(&rows)[0], Some(7), "never cached");
    }

    #[test]
    fn corrupt_file_is_reported_not_silently_reset() {
        let s = tmp_store("corrupt");
        fs::create_dir_all(s.dir()).unwrap();
        fs::write(s.dir().join("library.json"), b"{not json").unwrap();
        assert!(matches!(s.load_library(), Err(StoreError::Corrupt(_))));
    }

    #[test]
    fn iso_timestamp_shape() {
        assert_eq!(iso_from_unix(0), "1970-01-01T00:00:00Z");
        assert_eq!(iso_from_unix(1_790_000_000), "2026-09-21T14:13:20Z");
    }

    /// Recently-deleted dates were blank on the desktop: the store wrote
    /// `deleted_at` while `Library.tsx` reads `deletedAt`. Pin the wire name and
    /// keep reading files written the old way.
    #[test]
    fn deleted_item_serializes_deleted_at_as_camel_case_and_reads_the_old_name() {
        let row = model("m1", "/models/m1.gguf");
        let d = DeletedItem::Model { deleted_at: "2026-09-20T10:00:00Z".into(), item: row };
        let v = serde_json::to_value(&d).unwrap();
        assert_eq!(v["deletedAt"], "2026-09-20T10:00:00Z");
        assert!(v.get("deleted_at").is_none());
        assert_eq!(v["kind"], "model");
        let mut old = v.clone();
        let obj = old.as_object_mut().unwrap();
        let at = obj.remove("deletedAt").unwrap();
        obj.insert("deleted_at".into(), at);
        let back: DeletedItem = serde_json::from_value(old).unwrap();
        assert_eq!(back, d);
    }

}

#[cfg(test)]
mod inside_dir_tests {
    use super::inside_dir;
    use std::fs;

    #[test]
    fn dot_dot_does_not_count_as_inside() {
        let t = tempfile::tempdir().unwrap();
        let models = t.path().join("models");
        fs::create_dir_all(&models).unwrap();
        fs::write(models.join("a.gguf"), b"x").unwrap();
        fs::write(t.path().join("outside.txt"), b"x").unwrap();
        assert!(inside_dir(&models.join("a.gguf"), &models));
        assert!(!inside_dir(&models.join("..").join("outside.txt"), &models));
        assert!(!inside_dir(&models, &models));
        assert!(!inside_dir(&models.join("missing.gguf"), &models));
    }
}

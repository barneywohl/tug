//! The catalog (W2 F2/F3): the program list from Hugging Bay, a local cache with
//! `fetchedAt` (P0-S29: never served as silently fresh), and the NV-5 serve check.
//!
//! Product truth (handoff §6.2, §6.10): the serve check is the REAL
//! `/api/v1/artifacts/{id}/download-plan` document. Its `serve.downloadReady` is
//! the authority on whether catalog GGUF bytes may move. The separately pinned,
//! physically qualified native MLX closure has its own download authority.
//! While a catalog answer is unanswered no GGUF Download
//! button renders; when it answers BLOCKED the W2-002 grammar renders; only a
//! READY answer with a real `downloadUrl` and a real `sha256` arms a download.
//! The app never infers serveability from any other field.

use crate::egress::EgressKind;
use crate::net::{Net, NetError};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::time::Duration;

pub const BASE_URL: &str = "https://huggingbay.xyz";

#[cfg(test)]
pub(crate) static TEST_API_BASE_ENV: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// The origin every catalog request goes to. `HB_API_BASE` overrides it for a
/// local fixture server (end-to-end checks); the journal records whichever
/// host was really used.
/// A community builder can supply a validated TUG_CATALOG_ORIGIN at compile time.
pub fn base_url() -> String {
    #[cfg(any(test, feature = "review-hooks"))]
    // The release qualification also checks this literal in the fixture binary.
    // Keep LLVM from splitting the short key into instruction immediates.
    if let Some(s) = std::env::var(std::hint::black_box("HB_API_BASE")).ok().filter(|s| s.starts_with("http")) {
        return s.trim_end_matches('/').to_string();
    }
    match crate::community_endpoints::catalog() {
        Some(origin) => origin.origin().ascii_serialization(),
        None => BASE_URL.to_string(),
    }
}
pub const CATALOG_LIMIT: u32 = 48;
/// Cache older than this is "stale" (W2-008 [DRAFT] `Program list saved {date}.`).
pub const STALE_AFTER_SECS: u64 = 24 * 3600;

/// Only the latest explicit search/resolve request owns network work. Aborting
/// its future drops the old HTTP response and bounded busy-retry timer.
#[derive(Default)]
pub struct SearchRequests(std::sync::Mutex<Option<futures_util::future::AbortHandle>>);
impl SearchRequests {
    pub async fn latest<T>(&self, request: impl std::future::Future<Output = Result<T, NetError>>) -> Result<T, NetError> {
        let (handle, registration) = futures_util::future::AbortHandle::new_pair();
        if let Some(old) = self.0.lock().unwrap().replace(handle) { old.abort(); }
        futures_util::future::Abortable::new(request, registration).await
            .map_err(|_| NetError::Other("catalog_request_superseded".into()))?
    }
}

fn search_cache_file(data: &std::path::Path, query: &str, mode: &str, cursor: u64) -> std::path::PathBuf {
    use sha2::Digest;
    let identity = serde_json::to_vec(&(mode, query.trim(), cursor)).unwrap();
    data.join("catalog-pages-v1").join(format!("{}.json", hex::encode(sha2::Sha256::digest(identity))))
}

pub fn save_search_page(data: &std::path::Path, query: &str, mode: &str, cursor: u64, page: &Value) {
    if degraded(page) || page.get("retryable").and_then(Value::as_bool) == Some(true) || page.get("rows").and_then(Value::as_array).is_some_and(Vec::is_empty) { return; }
    let file = search_cache_file(data, query, mode, cursor);
    let mut page = page.clone();
    page["savedAt"] = crate::egress::now_rfc3339().into();
    if crate::prefs::write_atomic(&file, &page).is_err() { return; }
    // Bounded, app-owned page cache. No model bytes or mutable Library files.
    let Ok(entries) = std::fs::read_dir(file.parent().unwrap()) else { return };
    let mut files: Vec<_> = entries.flatten().filter_map(|entry| {
        if entry.path().extension().and_then(|s| s.to_str()) != Some("json") || !entry.file_type().ok()?.is_file() { return None; }
        Some((entry.metadata().ok()?.modified().ok()?, entry.path()))
    }).collect();
    files.sort_by_key(|(at, _)| *at);
    let excess = files.len().saturating_sub(20);
    for (_, path) in files.into_iter().take(excess) { let _ = std::fs::remove_file(path); }
}

pub fn saved_search_page(data: &std::path::Path, query: &str, mode: &str, cursor: u64) -> Option<Value> {
    let bytes = std::fs::read(search_cache_file(data, query, mode, cursor)).ok()?;
    if bytes.len() > 2 * 1024 * 1024 { return None; }
    let mut page: Value = serde_json::from_slice(&bytes).ok()?;
    let mut rows: Vec<Program> = serde_json::from_value(page.get("rows")?.clone()).ok()?;
    if rows.len() > CATALOG_LIMIT as usize { return None; }
    let machine = crate::fit::machine_memory_bytes();
    for p in &mut rows { p.fit = Some(crate::fit::fit_for(p.file_size_bytes, machine)); }
    page["rows"] = serde_json::to_value(rows).ok()?;
    page["degraded"] = true.into(); page["stale"] = true.into();
    Some(page)
}

/// Empty degraded pages keep the older native last-good cache as well as its timestamp.
pub fn recover_search_page(data: &std::path::Path, query: &str, mode: &str, cursor: u64, page: Value) -> Value {
    if (degraded(&page) || page.get("retryable").and_then(Value::as_bool) == Some(true))
        && page.get("rows").and_then(Value::as_array).is_some_and(Vec::is_empty) {
        if let Some(mut saved) = saved_search_page(data, query, mode, cursor) {
            if let Some(delay) = page.get("retryAfterSeconds") { saved["retryAfterSeconds"] = delay.clone(); }
            return saved;
        }
    }
    page
}

/// Explicit server answers take precedence over legacy booleans.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum Readiness {
    Ready,
    #[default]
    Unknown,
    Blocked,
}
impl Readiness {
    fn as_str(self) -> &'static str {
        match self { Self::Ready => "ready", Self::Unknown => "unknown", Self::Blocked => "blocked" }
    }
}

fn degraded(v: &Value) -> bool {
    ["partial", "degraded", "stale"].iter().any(|k| v.get(k).and_then(Value::as_bool) == Some(true))
        || stale_verdict(v)
}

fn uncertain_download_plan(v: &Value) -> bool {
    degraded(v)
        || matches!(v.get("status").and_then(Value::as_str), Some("degraded" | "partial" | "stale" | "unknown" | "unconfirmed"))
        || v.get("readiness").and_then(Value::as_str) == Some("unknown")
        || v.get("unconfirmed").and_then(Value::as_bool) == Some(true)
}

/// The serve-verdict v1 wire strips the legacy `stale`/`readiness` flags and
/// rewrites `downloadReady` to false once an observation is older than its
/// window. `freshness: "stale"` means "needs a fresh check", never "blocked".
fn stale_verdict(v: &Value) -> bool {
    v.get("serve_verdict").and_then(|s| s.get("freshness")).and_then(Value::as_str) == Some("stale")
}

fn readiness(row: &Value, envelope: &Value, compact_search: bool) -> Readiness {
    match row.get("readiness").and_then(Value::as_str) {
        Some("ready") => return Readiness::Ready,
        Some("unknown") => return Readiness::Unknown,
        Some("blocked") => return Readiness::Blocked,
        _ => {}
    }
    let flag = row.get("downloadReady").or_else(|| row.get("hosting").and_then(|h| h.get("downloadReady"))).or_else(|| row.get("downloadReadyHint"));
    if flag.is_none() && compact_search {
        // Main's compact serializer projects an explicit decision, never storage
        // counts. An uncertain envelope cannot make that compact hint current.
        return match row.get("downloadable").and_then(Value::as_bool) {
            Some(true) if !degraded(row) && !degraded(envelope) => Readiness::Ready,
            Some(false) if !degraded(row) && !degraded(envelope) => Readiness::Blocked,
            _ => Readiness::Unknown,
        };
    }
    match flag.and_then(Value::as_bool) {
        Some(true) if !degraded(row) && !degraded(envelope) => Readiness::Ready,
        Some(false) if !degraded(row) && !degraded(envelope) => Readiness::Blocked,
        _ => Readiness::Unknown,
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ProgramFile {
    pub path: String,
    pub size_bytes: u64,
    /// Published SHA-256 (lower-case hex) or None — fingerprint-less files get
    /// the S18 grammar and never the run-kit door.
    pub sha256: Option<String>,
    pub format: String,
    /// Present ONLY when the serve decision was READY for this file.
    #[serde(default)]
    pub download_url: Option<String>,
    /// The ONE fit (`fit.rs`), attached by the command layer at call time.
    #[serde(default)]
    pub fit: Option<crate::fit::Fit>,
    /// LABEL only (labels.rs): the server marks this file scan-flagged.
    #[serde(default)]
    pub scan_flagged: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Program {
    pub id: String,
    pub name: String,
    pub owner: String,
    pub repo: String,
    pub task: String,
    /// Plain-words purpose line (verb-first; the locked chat line for chat models).
    pub purpose: String,
    pub license: String,
    /// LABEL only (labels.rs): "License: {x}" / "License: unknown" / "No license listed".
    #[serde(default)]
    pub license_label: String,
    /// LABEL only (labels.rs): some file of this program is scan-flagged.
    #[serde(default)]
    pub scan_flagged: bool,
    /// The catalog row's own size claim (bytes) — the detail screen re-measures
    /// from the download-plan's per-file sizes before it renders a number.
    pub size_bytes: Option<u64>,
    /// The catalog row's live serve signal (display only; the download-plan decides).
    pub download_ready_hint: bool,
    #[serde(default)]
    pub readiness: Readiness,
    /// W4-D1-5D: the program's bytes are on our storage (the catalog row's
    /// `hosting.mirroredFiles > 0 && hosting.mirroredBytes > 0`), evaluated per
    /// row at fetch time — never a catalog-wide flag. Gates the D1-1 clause.
    #[serde(default)]
    pub bytes_on_storage: bool,
    pub tags: Vec<String>,
    /// The novice default GGUF file's size from the row's `sampleFiles` (the
    /// shelf's "Ready to download — {size}"); None = no size claim on the shelf.
    pub file_size_bytes: Option<u64>,
    pub file_name: Option<String>,
    #[serde(default)]
    pub sample_files: Vec<ProgramFile>,
    /// The ONE fit (`fit.rs`) for the default file, attached by the command
    /// layer at call time against memory measured now. Never cached as truth.
    #[serde(default)]
    pub fit: Option<crate::fit::Fit>,
    /// BHD-DESK-LW-1: the epoch at which THIS install first saw the program id in
    /// a program-list answer — read from the local first-seen store
    /// (`catalog_first_seen.json`), attached by the command layer at call time.
    /// Never a server date, never an ETA, never progress.
    #[serde(default)]
    pub first_seen_epoch: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "camelCase")]
pub struct Catalog {
    pub fetched_at: String,
    pub fetched_at_epoch: u64,
    pub total: u64,
    pub programs: Vec<Program>,
    #[serde(default)]
    pub query: Option<String>,
    #[serde(default)]
    pub partial: bool,
    #[serde(default)]
    pub degraded: bool,
    #[serde(default)]
    pub stale: bool,
    #[serde(default)]
    pub retry_after_seconds: Option<u64>,
}

/// The NV-5 answer for one artifact.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ServeCheck {
    /// Full download-plan document from the server (includes per-file chatContract).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_plan: Option<Value>,
    pub artifact_id: String,
    /// "ready" | "blocked" — the server's word, not ours.
    pub state: String,
    pub download_ready: bool,
    pub reason_codes: Vec<String>,
    pub byte_verification_status: String,
    pub files: Vec<ProgramFile>,
    /// The file a novice gets (`selectDefaultQuant`): the sanest GGUF quant.
    pub default_file: Option<ProgramFile>,
    pub evaluated_at: String,
    /// LABEL only: the licence label from the plan's artifact (same rule as rows).
    #[serde(default)]
    pub license_label: Option<String>,
    #[serde(default)]
    pub program: Option<Program>,
}

// ---------------------------------------------------------------- purpose

/// Verb-first purpose lines per task. The chat line is the locked F3 default
/// (W2 proposal §6.8 D2); the others are [DRAFT] plain-words fallbacks.
pub fn purpose_for(task: &str, tags: &[String]) -> String {
    let t = task.to_lowercase();
    let is_code = tags.iter().any(|x| x.contains("code"));
    match t.as_str() {
        "text-generation" | "conversational" if is_code => {
            "Describe what you need. Get code to try.".to_string()
        }
        "text-generation" | "conversational" | "text2text-generation" => {
            "Chat with it. Ask questions, get explanations, draft anything.".to_string()
        }
        "automatic-speech-recognition" => "Turns speech into written words.".to_string(),
        "text-to-image" => "Makes pictures from a few words.".to_string(),
        "feature-extraction" | "sentence-similarity" => {
            "Helps other models search and sort your documents.".to_string()
        }
        _ => "Device compatibility is unknown. Open it to see what it does.".to_string(),
    }
}

// ---------------------------------------------------------------- parsing

fn s(v: &Value, k: &str) -> String {
    v.get(k).and_then(|x| x.as_str()).unwrap_or("").to_string()
}

pub fn parse_catalog(json: &str) -> Result<(u64, Vec<Program>), String> {
    let v: Value = serde_json::from_str(json).map_err(|e| e.to_string())?;
    let rows = v.get("rows").and_then(|r| r.as_array()).ok_or("no rows")?;
    // A DEGRADED answer is not a list. Under load the server can answer a timed-out read
    // with `partial: true, degraded: true, retryable: true, rows: []` (seen live on
    // 2026-09-30 for format=gguf&sort=ready&limit=48). Rendering that as "No programs in
    // the list right now." would be false: treat an empty degraded/partial answer as a
    // failed load, so the saved list (or the honest failure line + Try again) shows.
    let flag = |k: &str| v.get(k).and_then(|x| x.as_bool()).unwrap_or(false);
    if rows.is_empty() && (flag("partial") || flag("degraded") || flag("stale") || flag("retryable")) {
        return Err(format!(
            "degraded catalog answer (retry after {} s)",
            v.get("retryAfterSeconds").and_then(|x| x.as_u64()).unwrap_or(5)
        ));
    }
    let total = v.get("total").and_then(|t| t.as_u64()).unwrap_or(rows.len() as u64);
    let mut programs: Vec<Program> = rows
        .iter()
        .filter_map(|r| {
            let id = s(r, "id");
            if id.is_empty() {
                return None;
            }
            let tags: Vec<String> = r
                .get("tags")
                .and_then(|t| t.as_array())
                .map(|a| a.iter().filter_map(|x| x.as_str().map(|s| s.to_string())).collect())
                .unwrap_or_default();
            let task = s(r, "task");
            let hosting = r.get("hosting");
            let readiness = readiness(r, &v, true);
            let download_ready_hint = readiness == Readiness::Ready;
            let bytes_on_storage = hosting
                .map(|h| {
                    h.get("mirroredFiles").and_then(|x| x.as_u64()).unwrap_or(0) > 0
                        && h.get("mirroredBytes").and_then(|x| x.as_u64()).unwrap_or(0) > 0
                })
                .unwrap_or(false);
            let sample: Vec<ProgramFile> = r
                .get("sampleFiles")
                .and_then(|a| a.as_array())
                .map(|a| {
                    a.iter()
                        .filter_map(|f| {
                            let path = s(f, "path");
                            if path.is_empty() {
                                return None;
                            }
                            Some(ProgramFile {
                                path,
                                size_bytes: f.get("sizeBytes").and_then(|x| x.as_u64()).unwrap_or(0),
                                sha256: None,
                                format: s(f, "format"),
                                download_url: None,
                                fit: None,
                                scan_flagged: crate::labels::scan_flagged(f),
                            })
                        })
                        .collect()
                })
                .unwrap_or_default();
            let default = pick_default_file(&sample).filter(|f| f.size_bytes > 0);
            Some(Program {
                purpose: match r.get("purpose").and_then(Value::as_str).filter(|text| !text.trim().is_empty()) {
                    Some(text) => text.to_string(),
                    None => purpose_for(&task, &tags),
                },
                file_size_bytes: default.as_ref().map(|f| f.size_bytes),
                file_name: default.map(|f| f.path),
                sample_files: sample,
                fit: None,
                first_seen_epoch: None,
                id,
                name: s(r, "name"),
                owner: s(r, "owner"),
                repo: s(r, "repo"),
                task,
                license: s(r, "license"),
                license_label: crate::labels::license_label_of(r),
                scan_flagged: crate::labels::scan_flagged(r)
                    || r.get("scanFlaggedFiles").and_then(|a| a.as_array()).map(|a| !a.is_empty()).unwrap_or(false),
                size_bytes: r.get("sizeBytes").and_then(|x| x.as_u64()),
                download_ready_hint,
                readiness,
                bytes_on_storage,
                tags,
            })
        })
        .collect();
    programs.sort_by_key(|p| match p.readiness { Readiness::Ready => 0, Readiness::Unknown => 1, Readiness::Blocked => 2 });
    Ok((total, programs))
}

/// Rank GGUF quants the way a novice would want them chosen for them: a
/// 4-bit K-quant first (smallest good file), then 5/6/8-bit, then anything.
fn quant_rank(name: &str) -> u32 {
    let n = name.to_uppercase();
    if n.contains("MMPROJ") || n.contains("VOCAB") {
        return 99;
    }
    let order = ["Q4_K_M", "Q4_K_S", "Q4_0", "Q4_1", "Q5_K_M", "Q5_K_S", "Q5_0", "Q6_K", "Q8_0", "IQ4", "Q3_K", "Q2_K", "F16", "BF16", "F32"];
    for (i, q) in order.iter().enumerate() {
        if n.contains(q) {
            return i as u32;
        }
    }
    50
}

pub fn pick_default_file(files: &[ProgramFile]) -> Option<ProgramFile> {
    files
        .iter()
        .filter(|f| f.format.eq_ignore_ascii_case("gguf"))
        .min_by_key(|f| (quant_rank(&f.path), f.size_bytes))
        .cloned()
}

pub fn parse_download_plan(json: &str) -> Result<ServeCheck, String> {
    let v: Value = serde_json::from_str(json).map_err(|e| e.to_string())?;
    // A missing serve decision and an error-derived canonical state are
    // incomplete evidence, even when a stale embedded status says "ready" or
    // "blocked". Keep the full document below so a later check can compare it.
    let empty_serve = Value::Null;
    let serve = v.get("serve").unwrap_or(&empty_serve);
    let canonical_state = v.get("canonicalState");
    let canonical_reason = canonical_state.and_then(|state| state.get("reason")).and_then(Value::as_str);
    let execution_authority_reason = canonical_state.and_then(|state| state.get("executionAuthorityReason")).and_then(Value::as_str);
    let canonical_error = [canonical_reason, execution_authority_reason].into_iter().flatten().any(|reason| matches!(
        reason,
        "canonical-state-temporarily-unavailable"
            | "canonical-state-budget-exhausted"
            | "canonical-snapshot-unavailable"
            | "search-primary-unavailable"
    )) || canonical_state.and_then(|state| state.get("scope")).and_then(Value::as_str)
        == Some("canonical-postgres-snapshot-unavailable");
    let incomplete_evidence = !serve.is_object() || uncertain_download_plan(&v) || uncertain_download_plan(serve) || canonical_error;
    let mut readiness = if incomplete_evidence { Readiness::Unknown } else { readiness(serve, &v, false) };
    let mut download_ready = readiness == Readiness::Ready;
    let codes = |block: &Value| -> Vec<String> {
        block.get("reasonCodes").and_then(|a| a.as_array())
            .map(|a| a.iter().filter_map(|x| x.as_str().map(|s| s.to_string())).collect())
            .unwrap_or_default()
    };
    // The serve block can omit its reasons while the plan's top level still
    // carries them (degraded/stale answers). Never report a refusal as "[]".
    let mut reason_codes = codes(serve);
    if reason_codes.is_empty() { reason_codes = codes(&v); }
    if readiness == Readiness::Unknown && stale_verdict(&v) { reason_codes.push("SERVE_CHECK_STALE".into()); }
    if readiness == Readiness::Unknown && incomplete_evidence && reason_codes.is_empty() {
        reason_codes.push("DOWNLOAD_CHECK_UNAVAILABLE".into());
    }
    let files: Vec<ProgramFile> = v
        .get("files")
        .and_then(|a| a.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|f| {
                    let path = s(f, "path");
                    if path.is_empty() {
                        return None;
                    }
                    let sha = s(f, "sha256").to_lowercase();
                    // `downloadUrl` first: it redirects to storage that honours
                    // Range, so Pause/Resume and a dropped connection pick up
                    // where they stopped. `verifiedDownloadUrl` is whole-file only
                    // (the server answers 416 to ANY Range, by design), which made
                    // every live resume fail (ship audit 2026-09-30). The app runs
                    // its own SHA-256 on the bytes either way.
                    let url = f
                        .get("downloadUrl")
                        .and_then(|x| x.as_str())
                        .or_else(|| f.get("verifiedDownloadUrl").and_then(|x| x.as_str()))
                        .map(|x| x.to_string());
                    Some(ProgramFile {
                        path,
                        size_bytes: f.get("sizeBytes").and_then(|x| x.as_u64()).unwrap_or(0),
                        sha256: if sha.len() == 64 { Some(sha) } else { None },
                        format: s(f, "format"),
                        // A URL is only real when the decision is READY.
                        download_url: if download_ready
                            && !uncertain_download_plan(f)
                            && f.get("downloadReady").and_then(Value::as_bool) != Some(false)
                            && f.get("readiness").and_then(Value::as_str) != Some("blocked") { url } else { None },
                        fit: None,
                        scan_flagged: crate::labels::scan_flagged(f),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    // Contradictory server plans are retryable availability checks, not hardware refusals.
    if download_ready && !files.iter().any(|file| file.download_url.is_some()) {
        readiness = Readiness::Unknown;
        download_ready = false;
        reason_codes.push("DOWNLOAD_CHECK_UNAVAILABLE".into());
    }
    let default_file = pick_default_file(&files);
    Ok(ServeCheck {
        source_plan: Some(v.clone()),
        artifact_id: s(&v, "artifactId"),
        state: readiness.as_str().into(),
        download_ready,
        reason_codes,
        byte_verification_status: s(serve, "byteVerificationStatus"),
        files,
        default_file,
        evaluated_at: s(serve, "evaluatedAt"),
        license_label: v.get("artifact").filter(|a| a.is_object()).map(|a| {
            #[cfg(feature="headless-core")]
            if a.get("license").and_then(Value::as_str) == Some("other") { return "Custom license".to_owned(); }
            crate::labels::license_label_of(a)
        }),
        program: v.get("artifact").cloned().and_then(|mut a| {
            let artifact_id = s(&v, "artifactId");
            if !s(&a, "id").is_empty() && s(&a, "id") != artifact_id { return None; }
            let repo = s(&a, "repo");
            #[cfg(not(feature="headless-core"))]
            let (owner, name) = repo.split_once('/')?;
            #[cfg(feature="headless-core")]
            let (owner, name) = repo.split_once('/').unwrap_or((a.get("owner").and_then(Value::as_str).unwrap_or(""), a.get("name").and_then(Value::as_str).filter(|s| !s.is_empty()).unwrap_or(&repo)));
            if owner.is_empty() || name.is_empty() || repo.contains("://") { return None; }
            let owner = owner.to_owned();
            let name = name.to_owned();
            a["owner"] = owner.into();
            a["name"] = name.into();
            // Plan artifacts are thin identities, not search rows. The fresh
            // serve answer and exact files supply readiness and default size.
            a["id"] = artifact_id.into();
            a["readiness"] = readiness.as_str().into();
            a["sampleFiles"] = v.get("files").cloned().unwrap_or_else(|| serde_json::json!([]));
            if s(&a, "task").is_empty() {
                let kind = s(&a, "type");
                if matches!(kind.as_str(), "vision" | "embedding") { a["task"] = kind.into(); }
            }
            parse_catalog(&serde_json::json!({"rows": [a]}).to_string()).ok()?.1.into_iter().next()
        }),
    })
}

/// Catalog fit is attached in the shared fetch path, including headless CLI.
/// The opt-in service supplies the same estimate as browsing and agent batches.
pub fn with_catalog_fit(mut catalog: Catalog) -> Catalog {
    let machine = crate::fit::machine_memory_bytes();
    let service = std::env::var("HB_FIT_SERVICE").as_deref() == Ok("1");
    for program in &mut catalog.programs {
        if service {
            if program.fit.as_ref().is_none_or(|f| f.machine_bytes != machine || f.source.as_deref() != Some("catalog-fit-service.v1")) {
                program.fit = Some(crate::fit::fit_for(None, machine));
            }
        } else {
            program.fit = Some(crate::fit::fit_for(program.file_size_bytes, machine));
        }
    }
    catalog
}

fn apply_service_fit(programs: &mut [Program], body: &Value, machine: u64) {
    if body.get("qualification").and_then(Value::as_str) != Some("estimated-memory-only") { return; }
    let Some(results) = body.get("results").and_then(Value::as_array) else { return; };
    for program in programs {
        let Some(row) = results.iter().find(|r| r.get("id").and_then(Value::as_str) == Some(program.id.as_str())) else { continue; };
        // A verdict for another quant is not a verdict for this selected file.
        if program.file_name.as_deref().is_some_and(|name| row.get("fileName").and_then(Value::as_str) != Some(name)) { continue; }
        let needs = row.get("requiredBytes").and_then(Value::as_u64).filter(|n| *n > 0);
        let class = match (row.get("verdict").and_then(Value::as_str), needs) {
            (Some("fits"), Some(_)) => crate::fit::FitClass::Fits,
            (Some("tight"), Some(_)) => crate::fit::FitClass::Tight,
            (Some("too-big"), Some(_)) => crate::fit::FitClass::TooBig,
            _ => crate::fit::FitClass::Unknown,
        };
        program.fit = Some(crate::fit::Fit { class, needs_bytes: needs, machine_bytes: machine, source: Some("catalog-fit-service.v1".into()) });
    }
}

/// Headless CLI catalog uses the same batch evaluator as browse when both
/// HB_FIT_SURFACE_WIRING=1 and HB_FIT_SERVICE=1.
pub async fn enrich_programs_fit_from_service(net: &Net, programs: &mut [Program]) {
    if std::env::var("HB_FIT_SURFACE_WIRING").as_deref() != Ok("1") {
        return;
    }
    if std::env::var("HB_FIT_SERVICE").as_deref() != Ok("1") {
        return;
    }
    let machine = crate::fit::machine_memory_bytes();
    for program in programs.iter_mut() {
        program.fit = Some(crate::fit::fit_for(None, machine));
    }
    let _ = tokio::time::timeout(Duration::from_secs(20), attach_service_fit(net, programs)).await;
}

async fn attach_service_fit(net: &Net, programs: &mut [Program]) {
    let machine = crate::fit::machine_memory_bytes();
    if machine == 0 { return; }
    let family = if cfg!(target_os = "macos") { "apple" } else { "cpu" };
    let hardware = format!("{family} {:.2}gb", machine as f64 / crate::fit::GIB as f64);
    for chunk in programs.chunks_mut(12) {
        let ids = chunk.iter().map(|p| p.id.as_str()).collect::<Vec<_>>().join(",");
        let files: std::collections::BTreeMap<_, _> = chunk.iter().filter_map(|p| p.file_name.as_ref().map(|name| (p.id.as_str(), name.as_str()))).collect();
        let url = format!("{}/api/fit/batch?gpu={}&ids={}&files={}", base_url(), urlencode(&hardware), urlencode(&ids), urlencode(&serde_json::to_string(&files).unwrap_or_default()));
        if let Ok(text) = net.get_json_text(&url, EgressKind::Catalog, "memory fit for the program list", Duration::from_secs(10)).await {
            if let Ok(body) = serde_json::from_str::<Value>(&text) { apply_service_fit(chunk, &body, machine); }
        }
    }
}

// ---------------------------------------------------------------- network

pub fn catalog_url(query: Option<&str>) -> String {
    // Desktop needs the full shipped rows; CLI paging keeps main's compact wire format.
    let summary = if cfg!(feature = "headless-core") { "" } else { "&summary=0" };
    let mut url = format!("{}/api/v1/search?format=gguf&sort=ready&limit={CATALOG_LIMIT}{summary}", base_url());
    if let Some(q) = query.filter(|q| !q.trim().is_empty()) {
        url.push_str("&q=");
        url.push_str(&urlencode(q.trim()));
    }
    url
}

pub fn plan_url(artifact_id: &str) -> String {
    format!("{}/api/v1/artifacts/{}/download-plan", base_url(), urlencode(artifact_id))
}

/// The same bounded search API as the web catalog, through the journaled client.
pub fn catalog_page_url(query: &str, mode: &str, cursor: u64) -> Result<String, String> {
    if !matches!(mode, "ready" | "all") || query.len() > 512 || query.chars().any(char::is_control) {
        return Err("invalid_catalog_query".into());
    }
    let mut url = format!("{}/api/v1/search?summary=0&limit={CATALOG_LIMIT}", base_url());
    if mode == "ready" { url.push_str("&format=gguf&sort=ready"); }
    if !query.trim().is_empty() { url.push_str(&format!("&q={}", urlencode(query.trim()))); }
    if cursor > 0 { url.push_str(&format!("&cursor={cursor}")); }
    Ok(url)
}

async fn discover_page_json(net: &Net, url: &str, query: &str) -> Result<String, NetError> {
    // Discover owns visible backoff. One bounded attempt avoids hiding minutes
    // of native retries behind a spinner, and preserves the server's minimum wait.
    let response = net.get(url, EgressKind::Catalog, query)?.timeout(Duration::from_secs(20)).send().await?;
    let code = response.status().as_u16();

    let retry_after = response.headers().get("Retry-After").and_then(|s| s.to_str().ok()).map(str::to_owned);
    let text = response.text().await?;
    if !(200..300).contains(&code) {
        let body: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
        let seconds = body.get("retryAfterSeconds").or_else(|| body.get("retry_after_s"))
            .and_then(Value::as_f64).filter(|s| s.is_finite() && *s >= 0.0)
            .or_else(|| retry_after.and_then(|s| s.parse::<f64>().ok()).filter(|s| s.is_finite() && *s >= 0.0)).unwrap_or(0.0);
        return Err(NetError::Other(format!("status {code}; retryAfterSeconds={seconds}")));
    }
    Ok(text)
}

pub async fn search_page(net: &Net, query: &str, mode: &str, cursor: u64) -> Result<Value, NetError> {
    let url = catalog_page_url(query, mode, cursor).map_err(NetError::Other)?;
    let text = discover_page_json(net, &url, query).await?;
    let result = project_search_page(&text);

    result
}

fn project_search_page(text: &str) -> Result<Value, NetError> {
    // Preserve degradation and paging facts instead of flattening them away.
    let mut envelope: Value = serde_json::from_str(&text).map_err(|e| NetError::Other(e.to_string()))?;

    if envelope.get("rows").and_then(Value::as_array).is_some_and(Vec::is_empty) { return Ok(envelope); }
    let (_, programs) = parse_catalog(&text).map_err(NetError::Other)?;
    let machine = crate::fit::machine_memory_bytes();
    let programs: Vec<_> = programs.into_iter().map(|mut p| {
        p.fit = Some(crate::fit::fit_for(p.file_size_bytes, machine)); p
    }).collect();
    if envelope.get("rows").and_then(Value::as_array).is_some_and(|rows| rows.iter().any(degraded)) {
        envelope["stale"] = true.into();
    }
    envelope["rows"] = serde_json::to_value(programs).map_err(|e| NetError::Other(e.to_string()))?;
    Ok(envelope)
}

pub async fn resolve_repo(net: &Net, repo: &str) -> Result<String, NetError> {
    let parts: Vec<_> = repo.split('/').collect();
    if parts.len() != 2 || parts.iter().any(|p| p.is_empty() || p.len() > 200
        || !p.as_bytes()[0].is_ascii_alphanumeric()
        || !p.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))) {
        return Err(NetError::Other("invalid_model_repo".into()));
    }
    let url = format!("{}/api/v1/resolve?repo={}", base_url(), urlencode(repo));
    let text = catalog_json(net, &url, EgressKind::Catalog, repo, |_| {}).await?;
    let value: Value = serde_json::from_str(&text).map_err(|e| NetError::Other(e.to_string()))?;
    value.get("artifactId").or_else(|| value.get("id")).and_then(Value::as_str)
        .filter(|id| !id.is_empty()).map(str::to_owned)
        .ok_or_else(|| NetError::Other("model_not_resolved".into()))
}

/// Moves 19/20: the access facts of one artifact (gated or not, the maker's
/// page). One bounded read, no retries: a missing answer just hides the line.
/// Only the facts leave this function; never a download link.
pub async fn artifact_access(net: &Net, artifact_id: &str) -> Result<Value, NetError> {
    if artifact_id.is_empty() || artifact_id.len() > 300 || artifact_id.chars().any(char::is_control) {
        return Err(NetError::Other("invalid_artifact_id".into()));
    }
    let url = format!("{}/api/v1/artifacts/{}", base_url(), urlencode(artifact_id));
    let response = net.get(&url, EgressKind::Catalog, artifact_id)?.timeout(Duration::from_secs(10)).send().await?;
    let code = response.status().as_u16();
    let text = response.text().await?;
    if !(200..300).contains(&code) { return Err(NetError::Status(code)); }
    let body: Value = serde_json::from_str(&text).map_err(|e| NetError::Other(e.to_string()))?;
    Ok(project_artifact_access(&body))
}

fn project_artifact_access(body: &Value) -> Value {
    let artifact = body.get("artifact").filter(|a| a.is_object()).unwrap_or(body);
    let upstream = artifact.get("upstream").or_else(|| body.get("upstream")).cloned().unwrap_or(Value::Null);
    let https = |v: Option<&Value>| v.and_then(Value::as_str).filter(|s| s.starts_with("https://")).map(str::to_owned);
    serde_json::json!({
        "upstream": {
            "gated": upstream.get("gated").cloned().unwrap_or(Value::Null),
            "repoUrl": https(upstream.get("repoUrl")),
            "provider": upstream.get("provider").and_then(Value::as_str),
            "repoId": upstream.get("repoId").and_then(Value::as_str),
        },
        "gateStatus": artifact.get("gateStatus").or_else(|| body.get("gateStatus")).and_then(Value::as_str),
        "upstreamUrl": https(artifact.get("upstreamUrl")).or_else(|| https(artifact.get("sourceUrl"))),
        "license": artifact.get("license").and_then(Value::as_str),
    })
}

/// A one-off busy/5xx catalog or plan answer is retried three times, waiting
/// at least 2 s / 5 s / 10 s (longer when the server asks, up to its 30 s cap).
#[cfg(not(feature = "headless-core"))]
const CATALOG_RETRY_FLOOR_SECONDS: [u64; 3] = [2, 5, 10];

/// Never retry earlier than a usable server delay. Refuse delays over the
/// bounded wait budget; missing/malformed delays use one second.
fn busy_retry_delay(body: &str, retry_after: Option<&str>) -> Option<Duration> {
    let body: Value = serde_json::from_str(body).unwrap_or(Value::Null);
    let seconds = body.get("retry_after_s").or_else(|| body.get("retryAfterSeconds"))
        .and_then(Value::as_f64).filter(|s| s.is_finite() && *s >= 0.0)
        .or_else(|| retry_after.and_then(|s| s.parse::<f64>().ok()).filter(|s| s.is_finite() && *s >= 0.0))
        .unwrap_or(1.0);
    if seconds > 30.0 { return None; }
    Some(Duration::from_secs_f64(seconds.max(1.0)))
}

/// Catalog/plan reads only: initial request plus at most three narrated busy
/// retries. Every attempt uses the unchanged journaled Net client.
async fn catalog_json<F:FnMut(&str)>(net:&Net,url:&str,kind:EgressKind,detail:&str,on_phase:F)->Result<String,NetError>{
    catalog_json_with_activity(net,url,kind,detail,on_phase,||{}).await
}

// Attempt/delay transitions are internal activity, not completed UI phases.
// A caller may keep an owned progress stream alive without inventing a ✓.
#[cfg(not(feature = "headless-core"))]
async fn catalog_json_with_activity<F:FnMut(&str),A:FnMut()>(net:&Net,url:&str,kind:EgressKind,detail:&str,mut on_phase:F,mut on_activity:A)->Result<String,NetError>{
    let retries = CATALOG_RETRY_FLOOR_SECONDS.len();
    for attempt in 0..=retries {
        on_activity();
        let response = net.get(url, kind, detail)?.timeout(Duration::from_secs(20)).send().await?;
        let status = response.status();

        if status.is_success() { return Ok(response.text().await?); }
        let code = status.as_u16();
        // 429 = public read capacity momentarily reserved (Retry-After); retry like 503.
        if !matches!(code, 429 | 500 | 502 | 503 | 504) || attempt == retries { return Err(NetError::Status(code)); }
        let retry_after = response.headers().get("Retry-After").and_then(|s| s.to_str().ok()).map(str::to_owned);
        let body = response.text().await?;
        let delay = busy_retry_delay(&body, retry_after.as_deref()).ok_or(NetError::Status(code))?
            .max(Duration::from_secs(CATALOG_RETRY_FLOOR_SECONDS[attempt]));
        on_phase(&format!("Busy. Trying again ({}/{retries})", attempt + 1));
        on_activity();
        tokio::time::sleep(delay).await;
    }
    unreachable!("bounded loop returns on its last attempt")
}

// Standalone callers retain main's shared retry budget and metadata limits.
#[cfg(feature = "headless-core")]
async fn catalog_json_with_activity<F:FnMut(&str),A:FnMut()>(net:&Net,url:&str,kind:EgressKind,detail:&str,_on_phase:F,mut on_activity:A)->Result<String,NetError>{
    on_activity();
    net.get_json_text(url, kind, detail, Duration::from_secs(20)).await
}

pub async fn fetch_catalog(net: &Net, query: Option<&str>) -> Result<Catalog, NetError> {
    let url = catalog_url(query);
    let text = catalog_json(net, &url, EgressKind::Catalog, "", |_| {}).await?;
    let (total, mut programs) = parse_catalog(&text).map_err(|e| {

        NetError::Other(e)
    })?;
    if std::env::var("HB_FIT_SERVICE").as_deref() == Ok("1") {
        let _ = tokio::time::timeout(Duration::from_secs(20), attach_service_fit(net, &mut programs)).await;
    }
    let envelope: Value = serde_json::from_str(&text).map_err(|e| {

        NetError::Other(e.to_string())
    })?;

    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    Ok(with_catalog_fit(Catalog {
        fetched_at: crate::egress::epoch_to_rfc3339(now),
        fetched_at_epoch: now,
        total,
        programs,
        query: query.map(|q| q.to_string()),
        partial: envelope.get("partial").and_then(Value::as_bool).unwrap_or(false),
        degraded: envelope.get("degraded").and_then(Value::as_bool).unwrap_or(false),
        stale: envelope.get("stale").and_then(Value::as_bool).unwrap_or(false),
        retry_after_seconds: envelope.get("retryAfterSeconds").and_then(Value::as_u64),
    }))
}

/// The NV-5 serve check. `on_phase` fires as each REAL step completes
/// (C-A4): a busy response → the retry line; the server answered →
/// `Reaching the download server`; the answer parsed → `Reading the answer`.
pub async fn serve_check<F:FnMut(&str)>(net:&Net,artifact_id:&str,on_phase:F)->Result<ServeCheck,NetError>{
    serve_check_with_activity(net,artifact_id,on_phase,||{}).await
}

/// Internal activity is distinct from completed display phases. Request-start,
/// server-busy and successful metadata completion update an owned setup stream
/// while retaining the existing visible phase order and request/retry bounds.
pub(crate) async fn serve_check_with_activity<F:FnMut(&str),A:FnMut()>(net:&Net,artifact_id:&str,mut on_phase:F,mut on_activity:A)->Result<ServeCheck,NetError>{
    let url=plan_url(artifact_id);
    let text=catalog_json_with_activity(net,&url,EgressKind::ServeCheck,artifact_id,&mut on_phase,&mut on_activity).await?;
    on_activity();
    on_phase("Reaching the download server");
    let check = parse_download_plan(&text).map_err(NetError::Other)?;
    on_phase("Reading the answer");
    Ok(check)
}

pub fn urlencode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// BHD-DESK-LW-1 — the local first-seen store: program id → the epoch this
/// install first saw it in a program-list answer. `record` adds unseen ids at
/// `now` (an entry is NEVER overwritten — the date can only be as old as the
/// first sighting); every program then carries its stored epoch. Returns true
/// when the store gained an entry (the caller persists it).
pub fn attach_first_seen(
    store: &mut std::collections::BTreeMap<String, u64>,
    programs: &mut [Program],
    now: u64,
    record: bool,
) -> bool {
    let mut changed = false;
    for p in programs.iter_mut() {
        if record && !store.contains_key(&p.id) {
            store.insert(p.id.clone(), now);
            changed = true;
        }
        p.first_seen_epoch = store.get(&p.id).copied();
    }
    changed
}

/// Migrate legacy rows before serde supplies the default unknown answer.
pub fn parse_cached_catalog(json: &str, now: u64) -> Result<Catalog, String> {
    let mut v: Value = serde_json::from_str(json).map_err(|e| e.to_string())?;
    let epoch = v.get("fetchedAtEpoch").and_then(Value::as_u64).unwrap_or(0);
    if is_stale(epoch, now) { v["stale"] = Value::Bool(true); }
    let envelope = v.clone();
    if let Some(rows) = v.get_mut("programs").and_then(Value::as_array_mut) {
        for row in rows {
            let answer = readiness(row, &envelope, false);
            row["readiness"] = Value::String(answer.as_str().into());
            row["downloadReadyHint"] = Value::Bool(answer == Readiness::Ready);
        }
    }
    serde_json::from_value(v).map_err(|e| e.to_string())
}

/// A saved unfiltered list is useful even beyond the freshness window.
pub fn saved_catalog(mut c: Catalog, now: u64) -> Option<Catalog> {
    if c.query.is_some() { return None; }
    c.stale |= is_stale(c.fetched_at_epoch, now);
    Some(c)
}

pub fn is_stale(fetched_at_epoch: u64, now: u64) -> bool {
    now.saturating_sub(fetched_at_epoch) > STALE_AFTER_SECS
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn artifact_access_keeps_only_gate_facts() {
        let body = serde_json::json!({"artifact": {"license": "llama3.2", "gateStatus": "gated", "sourceUrl": "https://huggingface.co/meta-llama/x",
            "upstream": {"gated": true, "repoUrl": "https://huggingface.co/meta-llama/x", "provider": "huggingface", "repoId": "meta-llama/x", "token": "secret"}, "files": [{"downloadUrl": "https://x/y"}]}});
        let v = project_artifact_access(&body);
        assert_eq!(v["upstream"]["gated"], true);
        assert_eq!(v["gateStatus"], "gated");
        assert_eq!(v["upstream"]["repoUrl"], "https://huggingface.co/meta-llama/x");
        assert_eq!(v["upstream"]["repoId"], "meta-llama/x");
        assert_eq!(v["upstream"]["provider"], "huggingface");
        assert!(v.get("files").is_none() && v["upstream"].get("token").is_none());
        let plain = project_artifact_access(&serde_json::json!({"upstream": {"gated": false, "repoUrl": "javascript:alert(1)"}}));
        assert_eq!(plain["upstream"]["gated"], false);
        assert!(plain["upstream"]["repoUrl"].is_null());
    }

    #[tokio::test]
    async fn latest_search_cancels_old_network_work() {
        let requests = std::sync::Arc::new(SearchRequests::default());
        let old_requests = requests.clone();
        let (began, started) = tokio::sync::oneshot::channel();
        let old = tokio::spawn(async move {
            old_requests.latest(async {
                let _ = began.send(());
                std::future::pending::<Result<u8, NetError>>().await
            }).await
        });
        started.await.unwrap();
        assert_eq!(requests.latest(async { Ok(2u8) }).await.unwrap(), 2);
        assert!(old.await.unwrap().unwrap_err().to_string().contains("catalog_request_superseded"));
    }

    #[test]
    fn purpose_does_not_claim_unverified_device_compatibility() {
        for task in ["image-text-to-text", "", "new-task"] {
            let body = serde_json::json!({"stale":true,"degraded":true,"rows":[{
                "id":"qwen", "task":task, "readiness":"unknown", "downloadReady":null
            }]}).to_string();
            let (_, rows) = parse_catalog(&body).unwrap();
            assert_eq!(rows[0].readiness, Readiness::Unknown);
            assert!(!rows[0].download_ready_hint);
            assert!(!rows[0].purpose.to_lowercase().contains("runs on this device"));
        }
        assert!(!purpose_for("text-generation", &["code".into()]).contains("runs on this device"));
        assert_eq!(purpose_for("automatic-speech-recognition", &[]), "Turns speech into written words.");
    }


    #[test]
    fn service_fit_binds_to_the_selected_file_and_preserves_missing_evidence() {
        let (_, mut rows) = parse_catalog(r#"{"rows":[{"id":"a","name":"A","sampleFiles":[{"path":"model.gguf","sizeBytes":2000000,"format":"gguf"}]}]}"#).unwrap();
        assert_eq!(rows[0].file_name.as_deref(), Some("model.gguf"));
        let machine = 16 * crate::fit::GIB;
        let body = serde_json::json!({"qualification":"estimated-memory-only","results":[{"id":"a","verdict":"tight","requiredBytes":12000000000u64,"fileName":"model.gguf"}]});
        apply_service_fit(&mut rows, &body, machine);
        assert_eq!(rows[0].fit.as_ref().unwrap().class, crate::fit::FitClass::Tight);
        assert_eq!(rows[0].fit.as_ref().unwrap().needs_bytes, Some(12000000000));
        let mut wrong = body.clone(); wrong["results"][0]["fileName"] = serde_json::json!("other.gguf");
        rows[0].fit = None; apply_service_fit(&mut rows, &wrong, machine);
        assert!(rows[0].fit.is_none());
        let mut absent = body.clone(); absent["results"][0]["requiredBytes"] = Value::Null;
        apply_service_fit(&mut rows, &absent, machine);
        assert_eq!(rows[0].fit.as_ref().unwrap().class, crate::fit::FitClass::Unknown);
        rows[0].fit = None;
        apply_service_fit(&mut rows, &serde_json::json!({"results":[]}), machine);
        assert!(rows[0].fit.is_none());
    }

    #[test]
    fn saved_search_pages_bind_query_mode_cursor_and_never_replace_good_with_degraded() {
        let dir = tempfile::tempdir().unwrap();
        let (_, rows) = parse_catalog(ROWS).unwrap();
        let page = serde_json::json!({ "rows": rows, "total": 100000, "nextCursor": "48" });
        save_search_page(dir.path(), "qwen", "ready", 0, &page);
        assert!(saved_search_page(dir.path(), "llama", "ready", 0).is_none());
        assert!(saved_search_page(dir.path(), "qwen", "all", 0).is_none());
        assert!(saved_search_page(dir.path(), "qwen", "ready", 48).is_none());
        save_search_page(dir.path(), "qwen", "ready", 0, &serde_json::json!({"rows":[],"degraded":true}));
        let saved = saved_search_page(dir.path(), "qwen", "ready", 0).unwrap();
        assert_eq!(saved["rows"].as_array().unwrap().len(), page["rows"].as_array().unwrap().len());
        assert_eq!(saved["degraded"], true); assert_eq!(saved["stale"], true);
        assert!(saved["savedAt"].as_str().is_some());
        assert_eq!(saved["rows"][0]["fit"]["machineBytes"].as_u64(), Some(crate::fit::machine_memory_bytes()));
    }

    #[test]
    fn paged_catalog_bounds_query_and_keeps_the_subset_explicit() {
        let ready = reqwest::Url::parse(&catalog_page_url(" Qwen & chat ", "ready", 48).unwrap()).unwrap();
        let params: std::collections::HashMap<_, _> = ready.query_pairs().collect();
        assert_eq!(params.get("format").map(|s| s.as_ref()), Some("gguf"));
        assert_eq!(params.get("q").map(|s| s.as_ref()), Some("Qwen & chat"));
        assert_eq!(params.get("cursor").map(|s| s.as_ref()), Some("48"));
        assert_eq!(params.get("summary").map(|s| s.as_ref()), Some("0"));
        let all = catalog_page_url("embedding", "all", 0).unwrap();
        assert!(!all.contains("format="));
        assert!(!all.contains("sort=ready"));
        assert!(catalog_page_url(&"a".repeat(513), "all", 0).is_err());
        assert!(catalog_page_url("x\n", "ready", 0).is_err());
        assert!(catalog_page_url("x", "other", 0).is_err());
    }

    #[test]
    fn stale_serve_verdict_is_a_fresh_check_not_a_hardware_refusal() {
        // Live 22 Oct 2026: the same plan, 15 min after evaluation, flips to
        // downloadReady:false with only serve_verdict.freshness = "stale".
        let current = parse_download_plan(include_str!("../tests/fixtures/starter-plan-current-20261022.json")).unwrap();
        assert_eq!(current.state, "ready");
        assert!(current.download_ready);
        assert!(current.files.iter().any(|f| f.download_url.is_some()));
        let stale = parse_download_plan(include_str!("../tests/fixtures/starter-plan-stale-20261022.json")).unwrap();
        assert_eq!(stale.state, "unknown");
        assert!(!stale.download_ready);
        assert!(stale.files.iter().all(|f| f.download_url.is_none()));
        assert!(stale.reason_codes.iter().any(|c| c == "SERVE_CHECK_STALE"));
        // A current refusal stays a refusal.
        let blocked: Value = serde_json::json!({"downloadReady": false,
            "serve_verdict": {"can_download": false, "freshness": "current"}});
        assert_eq!(readiness(&blocked, &serde_json::json!({}), false), Readiness::Blocked);
        let aged: Value = serde_json::json!({"downloadReady": false,
            "serve_verdict": {"can_download": false, "freshness": "stale"}});
        assert_eq!(readiness(&aged, &serde_json::json!({}), false), Readiness::Unknown);
    }

    #[test]
    fn exact_plan_preserves_chat_evidence_and_off_page_identity() {
        let check = parse_download_plan(include_str!("../tests/fixtures/ra-capability-download-plan.json")).unwrap();
        assert_eq!(check.program.as_ref().unwrap().repo, "bartowski/Qwen2.5-0.5B-Instruct-GGUF");
        assert_eq!(check.source_plan.as_ref().unwrap()["files"][0]["run"]["chatContract"]["architecture"], "qwen2");
        assert_eq!(check.artifact_id, check.program.unwrap().id);
    }

    #[test]
    fn discover_empty_degraded_recovers_native_cache_and_keeps_retry_delay() {
        let dir = tempfile::tempdir().unwrap();
        let (_, rows) = parse_catalog(ROWS).unwrap();
        let page = serde_json::json!({"rows": rows, "total": rows.len()});
        save_search_page(dir.path(), "", "ready", 0, &page);
        let before = saved_search_page(dir.path(), "", "ready", 0).unwrap();
        let empty = serde_json::json!({"rows": [], "retryable": true, "retryAfterSeconds": 90});
        save_search_page(dir.path(), "", "ready", 0, &empty);
        let recovered = recover_search_page(dir.path(), "", "ready", 0, empty);
        assert_eq!(recovered["rows"], before["rows"]);
        assert_eq!(recovered["savedAt"], before["savedAt"]);
        assert_eq!(recovered["retryAfterSeconds"], 90);
        assert!(recovered["stale"].as_bool().unwrap());
    }

    #[test]
    fn discover_raw_stale_rows_stay_visible_and_never_replace_native_good_page() {
        let dir = tempfile::tempdir().unwrap();
        let good = project_search_page(r#"{"rows":[{"id":"good","readiness":"ready"}]}"#).unwrap();
        save_search_page(dir.path(), "", "ready", 0, &good);
        let stale = project_search_page(r#"{"rows":[{"id":"stale","readiness":"unknown","serve_verdict":{"freshness":"stale"}}]}"#).unwrap();
        assert_eq!(stale["rows"][0]["id"], "stale");
        assert_eq!(stale["stale"], true);
        save_search_page(dir.path(), "", "ready", 0, &stale);
        assert_eq!(saved_search_page(dir.path(), "", "ready", 0).unwrap()["rows"][0]["id"], "good");
    }

    #[tokio::test]
    async fn discover_busy_page_is_one_attempt_and_preserves_long_server_wait() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        for (body, header, expected) in [
            (r#"{"retryAfterSeconds":90}"#, "1", "90"),
            (r#"{}"#, "75", "75"),
        ] {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let url = format!("http://{}/catalog", listener.local_addr().unwrap());
            let server = tokio::spawn(async move {
                let (mut socket, _) = listener.accept().await.unwrap();
                let mut request = [0u8; 4096];
                assert!(socket.read(&mut request).await.unwrap() > 0);
                socket.write_all(format!("HTTP/1.1 503 Busy\r\nRetry-After: {header}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes()).await.unwrap();
            });
            let dir = tempfile::tempdir().unwrap();
            let net = Net::new(crate::egress::Journal::new(dir.path().join("egress.jsonl")));
            let error = discover_page_json(&net, &url, "").await.unwrap_err().to_string();
            server.await.unwrap();
            assert!(error.contains(&format!("status 503; retryAfterSeconds={expected}")));
            assert_eq!(net.journal().read_all().len(), 1);
        }
    }

    #[cfg(not(feature="headless-core"))]
    #[tokio::test]
    async fn metadata_activity_reports_real_busy_retry_without_changing_visible_phase_order(){
        let _env=crate::catalog::TEST_API_BASE_ENV.lock().await;
        use std::sync::{Arc,Mutex};
        use tokio::io::{AsyncReadExt,AsyncWriteExt};
        struct RestoreBase(Option<std::ffi::OsString>);impl Drop for RestoreBase{fn drop(&mut self){if let Some(old)=self.0.take(){std::env::set_var("HB_API_BASE",old)}else{std::env::remove_var("HB_API_BASE")}}}
        let listener=tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();let _restore=RestoreBase(std::env::var_os("HB_API_BASE"));std::env::set_var("HB_API_BASE",format!("http://{}",listener.local_addr().unwrap()));
        let server=tokio::spawn(async move{for attempt in 0..2{let(mut socket,_)=listener.accept().await.unwrap();let mut request=Vec::new();let mut buf=[0u8;1024];while !request.windows(4).any(|w|w==b"\r\n\r\n"){let n=socket.read(&mut buf).await.unwrap();assert!(n>0&&request.len()+n<=8192);request.extend_from_slice(&buf[..n]);}let(status,body)=if attempt==0{("503 Busy",r#"{"retry_after_s":0}"#)}else{("200 OK",r#"{"artifactId":"fixture","serve":{"downloadReady":true},"files":[{"path":"model.gguf","format":"gguf","downloadUrl":"https://example.test/model"}]}"#)};socket.write_all(format!("HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).as_bytes()).await.unwrap();}});
        let dir=tempfile::tempdir().unwrap();let net=Net::new(crate::egress::Journal::new(dir.path().join("egress.jsonl")));let events=Arc::new(Mutex::new(Vec::new()));let visible=events.clone();let internal=events.clone();
        let answer=serve_check_with_activity(&net,"fixture",move|phase|visible.lock().unwrap().push(format!("phase:{phase}")),move||internal.lock().unwrap().push("activity".to_string())).await.unwrap();server.await.unwrap();assert!(answer.download_ready);
        assert_eq!(*events.lock().unwrap(),["activity","phase:Busy. Trying again (1/3)","activity","activity","activity","phase:Reaching the download server","phase:Reading the answer"],"Request starts, the actual busy transition and successful metadata completion update internal activity; completed visible phases retain their old order.");
        assert_eq!(net.journal().read_all().len(),2,"The real fixture served exactly the bounded initial request and one retry.");
    }

    #[cfg(not(feature="headless-core"))]
    #[tokio::test]
    async fn reserved_public_read_capacity_429_is_retried_not_a_connection_failure(){
        let _env=crate::catalog::TEST_API_BASE_ENV.lock().await;
        use tokio::io::{AsyncReadExt,AsyncWriteExt};
        struct RestoreBase(Option<std::ffi::OsString>);impl Drop for RestoreBase{fn drop(&mut self){if let Some(old)=self.0.take(){std::env::set_var("HB_API_BASE",old)}else{std::env::remove_var("HB_API_BASE")}}}
        let listener=tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();let _restore=RestoreBase(std::env::var_os("HB_API_BASE"));std::env::set_var("HB_API_BASE",format!("http://{}",listener.local_addr().unwrap()));
        // Body shape recorded live on 22 Oct 2026 (code public_read_capacity_reserved).
        let server=tokio::spawn(async move{for attempt in 0..2{let(mut socket,_)=listener.accept().await.unwrap();let mut request=Vec::new();let mut buf=[0u8;1024];while !request.windows(4).any(|w|w==b"\r\n\r\n"){let n=socket.read(&mut buf).await.unwrap();assert!(n>0&&request.len()+n<=8192);request.extend_from_slice(&buf[..n]);}let(status,body)=if attempt==0{("429 Too Many Requests",r#"{"code":"public_read_capacity_reserved","retry_after_s":1,"retryAfterSeconds":1}"#)}else{("200 OK",r#"{"artifactId":"fixture","serve":{"downloadReady":true},"files":[{"path":"model.gguf","format":"gguf","downloadUrl":"https://example.test/model"}]}"#)};socket.write_all(format!("HTTP/1.1 {status}\r\nRetry-After: 1\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).as_bytes()).await.unwrap();}});
        let dir=tempfile::tempdir().unwrap();let net=Net::new(crate::egress::Journal::new(dir.path().join("egress.jsonl")));
        let answer=serve_check(&net,"fixture",|_|{}).await.unwrap();server.await.unwrap();
        assert!(answer.download_ready);
        assert_eq!(net.journal().read_all().len(),2);
    }

    #[test]
    fn busy_delay_honors_server_timing_with_a_bounded_wait() {
        assert_eq!(busy_retry_delay(r#"{"retry_after_s":2}"#, Some("9")), Some(Duration::from_secs(2)));
        assert_eq!(busy_retry_delay(r#"{"retryAfterSeconds":3}"#, None), Some(Duration::from_secs(3)));
        assert_eq!(busy_retry_delay("broken", Some("4")), Some(Duration::from_secs(4)));
        assert_eq!(busy_retry_delay(r#"{"retry_after_s":-1}"#, None), Some(Duration::from_secs(1)));
        assert_eq!(busy_retry_delay(r#"{"retry_after_s":0}"#, None), Some(Duration::from_secs(1)));
        assert_eq!(busy_retry_delay(r#"{"retry_after_s":31}"#, Some("1")), None);
        assert_eq!(busy_retry_delay("{}", Some("31")), None);
    }

    #[test]
    fn v1_url_builders_encode_search_words_and_model_ids() {
        #[cfg(not(feature = "headless-core"))]
        {
            assert!(catalog_url(None).ends_with("/api/v1/search?format=gguf&sort=ready&limit=48&summary=0"));
            assert!(catalog_url(Some("qwen chat")).ends_with("/api/v1/search?format=gguf&sort=ready&limit=48&summary=0&q=qwen%20chat"));
        }
        #[cfg(feature = "headless-core")]
        assert!(catalog_url(Some("qwen chat")).ends_with("/api/v1/search?format=gguf&sort=ready&limit=48&q=qwen%20chat"));
        assert!(plan_url("owner/model").ends_with("/api/v1/artifacts/owner%2Fmodel/download-plan"));
    }
    const ROWS: &str = r#"{"rows":[{"id":"hf-model-x","owner":"Acme","name":"Harbor Chat 8B","repo":"acme/harbor","task":"text-generation","license":"apache-2.0","sizeBytes":4509715660,"tags":["chat"],"hosting":{"downloadReady":false},"sampleFiles":[{"path":"README.md","sizeBytes":10,"format":"md"},{"path":"h-F16.gguf","sizeBytes":9000,"format":"gguf"},{"path":"h-Q4_K_M.gguf","sizeBytes":4200,"format":"gguf"}]},{"id":"","name":"skip"}],"total":47}"#;

    #[test]
    fn legacy_cache_migrates_through_shared_mapping() {
        let (_, rows) = parse_catalog(ROWS).unwrap();
        let mut cache = serde_json::to_value(Catalog { fetched_at_epoch: 100, programs: rows, ..Default::default() }).unwrap();
        cache["programs"][0].as_object_mut().unwrap().remove("readiness");
        for (hint, flags, expected) in [
            (true, serde_json::json!({}), Readiness::Ready),
            (false, serde_json::json!({}), Readiness::Blocked),
            (false, serde_json::json!({"stale":true}), Readiness::Unknown),
            (false, serde_json::json!({"degraded":true}), Readiness::Unknown),
            (false, serde_json::json!({"partial":true}), Readiness::Unknown),
        ] {
            let mut c = cache.clone();
            c["programs"][0]["downloadReadyHint"] = hint.into();
            for (key, value) in flags.as_object().unwrap() { c[key] = value.clone(); }
            let loaded = parse_cached_catalog(&c.to_string(), 101).unwrap();
            assert_eq!(loaded.programs[0].readiness, expected);
            assert_eq!(loaded.programs[0].download_ready_hint, expected == Readiness::Ready);
        }
        assert_eq!(parse_cached_catalog(&cache.to_string(), 100 + STALE_AFTER_SECS + 1).unwrap().programs[0].readiness, Readiness::Unknown);
        cache["programs"][0]["readiness"] = "unknown".into();
        cache["programs"][0]["downloadReadyHint"] = true.into();
        assert_eq!(parse_cached_catalog(&cache.to_string(), 101).unwrap().programs[0].readiness, Readiness::Unknown);
    }

    #[test]
    fn refusal_reasons_fall_back_to_the_plan_top_level() {
        let plan = r#"{"artifactId":"a","readiness":"blocked","reasonCodes":["scan-flagged"],"serve":{"downloadReady":false},"files":[]}"#;
        let check = parse_download_plan(plan).unwrap();
        assert!(!check.download_ready);
        assert_eq!(check.reason_codes, vec!["scan-flagged".to_string()]);
        let ready = r#"{"artifactId":"a","reasonCodes":["top"],"serve":{"readiness":"ready","downloadReady":true,"reasonCodes":["no-tested-run-plan"]},"files":[]}"#;
        let check = parse_download_plan(ready).unwrap();
        assert_eq!(check.reason_codes, vec!["no-tested-run-plan".to_string(), "DOWNLOAD_CHECK_UNAVAILABLE".to_string()]);
        assert_eq!(check.state, "unknown");
    }

    #[test]
    fn readiness_contract_and_legacy_mapping() {
        for (row, envelope, expected) in [
            (r#"{"readiness":"ready","downloadReady":false}"#, "{}", Readiness::Ready),
            (r#"{"readiness":"ready","downloadable":false}"#, "{}", Readiness::Ready),
            (r#"{"readiness":"blocked","downloadable":true}"#, "{}", Readiness::Blocked),
            (r#"{"readiness":"unknown","downloadable":true}"#, "{}", Readiness::Unknown),
            (r#"{"downloadable":true}"#, "{}", Readiness::Ready),
            (r#"{"downloadable":false}"#, "{}", Readiness::Blocked),
            (r#"{"downloadable":null}"#, "{}", Readiness::Unknown),
            (r#"{"downloadReady":null,"downloadable":true}"#, "{}", Readiness::Unknown),
            (r#"{"downloadable":true}"#, r#"{"stale":true}"#, Readiness::Unknown),
            (r#"{"downloadable":true}"#, r#"{"degraded":true}"#, Readiness::Unknown),
            (r#"{"downloadable":false}"#, r#"{"partial":true}"#, Readiness::Unknown),
            (r#"{"downloadable":true,"stale":true}"#, "{}", Readiness::Unknown),
            (r#"{"readiness":"unknown","downloadReady":true}"#, "{}", Readiness::Unknown),
            (r#"{"readiness":"blocked","downloadReady":true}"#, "{}", Readiness::Blocked),
            (r#"{"downloadReady":true}"#, "{}", Readiness::Ready),
            (r#"{"downloadReady":true}"#, r#"{"degraded":true}"#, Readiness::Unknown),
            (r#"{"downloadReady":true,"stale":true}"#, "{}", Readiness::Unknown),
            (r#"{"hosting":{"downloadReady":false}}"#, "{}", Readiness::Blocked),
            (r#"{"downloadReady":null,"hosting":{"downloadReady":true}}"#, "{}", Readiness::Unknown),
            ("{}", "{}", Readiness::Unknown),
            (r#"{"downloadReady":false}"#, r#"{"partial":true}"#, Readiness::Unknown),
            (r#"{"downloadReady":false}"#, r#"{"degraded":true}"#, Readiness::Unknown),
            (r#"{"downloadReady":false}"#, r#"{"stale":true}"#, Readiness::Unknown),
            (r#"{"downloadReady":false,"stale":true}"#, "{}", Readiness::Unknown),
        ] {
            let mut row: Value = serde_json::from_str(row).unwrap();
            row["id"] = Value::String("a".into());
            let mut catalog: Value = serde_json::from_str(envelope).unwrap();
            catalog["rows"] = serde_json::json!([row]);
            let (_, rows) = parse_catalog(&catalog.to_string()).unwrap();
            assert_eq!(rows[0].readiness, expected);
            assert_eq!(rows[0].download_ready_hint, expected == Readiness::Ready);
        }
    }

    #[test]
    fn plan_mapping_strips_unknown_and_blocked_urls() {
        for (serve, envelope, expected) in [
            (serde_json::json!({"readiness":"unknown", "downloadReady":true}), false, "unknown"),
            (serde_json::json!({"readiness":"blocked", "downloadReady":true}), false, "blocked"),
            (serde_json::json!({"readiness":"ready", "downloadReady":false}), false, "ready"),
            (serde_json::json!({"downloadReady":false}), true, "unknown"),
            (serde_json::json!({"downloadReady":true}), true, "unknown"),
            (serde_json::json!({"downloadReady":true,"degraded":true}), false, "unknown"),
            (serde_json::json!({"downloadReady":null}), false, "unknown"),
            (serde_json::json!({"downloadable":true}), false, "unknown"),
            (serde_json::json!({}), false, "unknown"),
        ] {
            let plan = serde_json::json!({"serve":serve, "degraded":envelope, "files":[{"path":"a.gguf", "format":"gguf", "downloadUrl":"https://x/a"}]});
            let check = parse_download_plan(&plan.to_string()).unwrap();
            assert_eq!(check.state, expected);
            assert_eq!(check.files[0].download_url.is_some(), expected == "ready");
        }
    }

    #[test]
    fn missing_serve_plan_is_unknown_and_preserves_exact_evidence_for_retry() {
        let plan = serde_json::json!({
            "artifactId": "off-page",
            "artifact": {"repo": "Owner/Model"},
            "reasonCodes": [],
            "files": [{"path": "model.gguf", "format": "gguf", "sizeBytes": 123,
                "sha256": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
                "downloadReady": true, "downloadUrl": "https://example.invalid/model.gguf"}]
        });
        let check = parse_download_plan(&plan.to_string()).unwrap();
        assert_eq!(check.state, "unknown");
        assert!(!check.download_ready);
        assert_eq!(check.reason_codes, vec!["DOWNLOAD_CHECK_UNAVAILABLE".to_owned()]);
        assert_eq!(check.source_plan, Some(plan));
        assert_eq!(check.files.len(), 1);
        assert_eq!(check.files[0].path, "model.gguf");
        assert_eq!(check.files[0].size_bytes, 123);
        assert!(check.files[0].download_url.is_none());
    }

    #[test]
    fn partial_download_plan_cannot_override_its_ready_serve_block() {
        let plan = serde_json::json!({
            "artifactId": "off-page", "partial": true,
            "serve": {"readiness": "ready", "downloadReady": true},
            "files": [{"path": "model.gguf", "format": "gguf", "sizeBytes": 123,
                "sha256": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
                "downloadUrl": "https://example.invalid/model.gguf"}]
        });
        let check = parse_download_plan(&plan.to_string()).unwrap();
        assert_eq!(check.state, "unknown");
        assert!(!check.download_ready);
        assert_eq!(check.source_plan, Some(plan));
        assert!(check.files[0].download_url.is_none());
    }

    #[test]
    fn degraded_serve_block_cannot_override_its_ready_status() {
        let plan = serde_json::json!({
            "artifactId": "off-page",
            "serve": {"status": "degraded", "readiness": "ready", "downloadReady": true},
            "files": [{"path": "model.gguf", "format": "gguf", "sizeBytes": 123,
                "sha256": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
                "downloadUrl": "https://example.invalid/model.gguf"}]
        });
        let check = parse_download_plan(&plan.to_string()).unwrap();
        assert_eq!(check.state, "unknown");
        assert!(!check.download_ready);
        assert_eq!(check.source_plan, Some(plan));
        assert!(check.files[0].download_url.is_none());
    }

    #[test]
    fn unknown_file_cannot_inherit_a_ready_plan_url() {
        let plan = serde_json::json!({
            "artifactId": "off-page",
            "serve": {"readiness": "ready", "downloadReady": true},
            "files": [{"path": "model.gguf", "format": "gguf", "readiness": "unknown",
                "downloadReady": true, "sizeBytes": 123,
                "sha256": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
                "downloadUrl": "https://example.invalid/model.gguf"}]
        });
        let check = parse_download_plan(&plan.to_string()).unwrap();
        assert_eq!(check.state, "unknown");
        assert!(!check.download_ready);
        assert_eq!(check.source_plan, Some(plan));
        assert!(check.files[0].download_url.is_none());
    }

    #[test]
    fn canonical_read_error_cannot_become_a_blocked_or_ready_decision() {
        let plan = serde_json::json!({
            "artifactId": "off-page",
            "canonicalState": {"reason": "canonical-state-temporarily-unavailable"},
            "serve": {"readiness": "blocked", "downloadReady": false, "reasonCodes": ["no-tested-run-plan"]},
            "files": [{"path": "model.gguf", "format": "gguf", "sizeBytes": 123,
                "sha256": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
                "downloadUrl": "https://example.invalid/model.gguf"}]
        });
        let check = parse_download_plan(&plan.to_string()).unwrap();
        assert_eq!(check.state, "unknown");
        assert!(!check.download_ready);
        assert_eq!(check.source_plan, Some(plan));
        assert!(check.files[0].download_url.is_none());
    }

    #[test]
    fn thin_plan_program_uses_fresh_readiness_and_exact_file_size() {
        for expected in [Readiness::Ready, Readiness::Unknown, Readiness::Blocked] {
            let plan = serde_json::json!({"artifactId":"off-page", "artifact":{"id":"off-page", "repo":"Qwen/Qwen3-0.6B-GGUF"},
                "serve":{"readiness":expected.as_str()}, "files":[{"path":"Qwen3-Q8_0.gguf", "format":"gguf", "sizeBytes":639446688,
                    "sha256":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa", "downloadUrl":"https://x/exact"}]});
            let check = parse_download_plan(&plan.to_string()).unwrap();
            let program = check.program.unwrap();
            assert_eq!(program.readiness, expected);
            assert_eq!(program.download_ready_hint, expected == Readiness::Ready);
            assert_eq!(program.file_size_bytes, Some(639446688));
            assert_eq!(program.file_name.as_deref(), Some("Qwen3-Q8_0.gguf"));
            assert_eq!(program.owner, "Qwen");
            assert_eq!(program.name, "Qwen3-0.6B-GGUF");
        }
    }

    #[test]
    fn readiness_sort_is_stable() {
        let (_, rows) = parse_catalog(r#"{"rows":[{"id":"b","readiness":"blocked"},{"id":"u1"},{"id":"r1","readiness":"ready"},{"id":"u2"},{"id":"r2","readiness":"ready"}]}"#).unwrap();
        assert_eq!(rows.iter().map(|p| p.id.as_str()).collect::<Vec<_>>(), ["r1", "r2", "u1", "u2", "b"]);
    }

    #[test]
    fn parses_rows_and_total() {
        let (total, p) = parse_catalog(ROWS).unwrap();
        assert_eq!(total, 47);
        assert_eq!(p.len(), 1);
        assert_eq!(p[0].name, "Harbor Chat 8B");
        assert_eq!(p[0].purpose, "Chat with it. Ask questions, get explanations, draft anything.");
        assert!(!p[0].download_ready_hint);
        assert_eq!(p[0].file_size_bytes, Some(4200), "shelf size is the default quant, not the repo");
        assert_eq!(p[0].file_name.as_deref(), Some("h-Q4_K_M.gguf"));
    }

    #[test]
    fn missing_purpose_does_not_claim_unknown_models_run_here() {
        let (_, rows) = parse_catalog(r#"{"rows":[{"id":"unknown","repo":"owner/unknown"},{"id":"described","purpose":"A supplied model description."}]}"#).unwrap();
        assert_eq!(rows[0].purpose, "Device compatibility is unknown. Open it to see what it does.");
        assert_eq!(rows[1].purpose, "A supplied model description.");
        let plan = serde_json::json!({"artifactId":"thin", "artifact":{"id":"thin", "repo":"owner/thin", "type":"llm"},
            "serve":{"downloadReady":true}, "files":[]});
        let program = parse_download_plan(&plan.to_string()).unwrap().program.unwrap();
        assert_eq!(program.purpose, "Device compatibility is unknown. Open it to see what it does.");
    }

    /// W4-D1-5D: the storage clause is a per-row fact — one row may carry it while
    /// its neighbour does not; no mirrored bytes (or no hosting block) → false.
    #[test]
    fn bytes_on_storage_is_per_row() {
        let rows = r#"{"rows":[
          {"id":"a","name":"A","task":"text-generation","hosting":{"downloadReady":false,"mirroredFiles":1,"mirroredBytes":495831520}},
          {"id":"b","name":"B","task":"text-generation","hosting":{"downloadReady":false,"mirroredFiles":0,"mirroredBytes":0}},
          {"id":"c","name":"C","task":"text-generation"}],"total":3}"#;
        let (_, p) = parse_catalog(rows).unwrap();
        assert!(p.iter().find(|p| p.id == "a").unwrap().bytes_on_storage);
        assert!(!p.iter().find(|p| p.id == "b").unwrap().bytes_on_storage);
        assert!(!p.iter().find(|p| p.id == "c").unwrap().bytes_on_storage);
    }

    #[test]
    fn blocked_plan_never_yields_a_url() {
        let plan = r#"{"artifactId":"a","serve":{"downloadReady":false,"reasonCodes":["unverified-bytes"],"byteVerificationStatus":"unverified","evaluatedAt":"t"},"files":[{"path":"m-Q4_K_M.gguf","sizeBytes":10,"sha256":"02a8b7e17487d326e46d68ce0ba24211e1b80a14c4cd0597fa73c1cd697f52ed","format":"gguf","downloadUrl":"https://x/y"}]}"#;
        let c = parse_download_plan(plan).unwrap();
        assert!(!c.download_ready);
        assert_eq!(c.state, "blocked");
        assert_eq!(c.reason_codes, vec!["unverified-bytes"]);
        assert!(c.default_file.as_ref().unwrap().download_url.is_none(), "BLOCKED must not carry a URL");
    }

    #[test]
    fn ready_plan_carries_url_and_fingerprint() {
        let plan = r#"{"artifactId":"a","serve":{"downloadReady":true,"reasonCodes":[],"byteVerificationStatus":"verified","evaluatedAt":"t"},"files":[{"path":"m-F16.gguf","sizeBytes":99,"sha256":"02a8b7e17487d326e46d68ce0ba24211e1b80a14c4cd0597fa73c1cd697f52ed","format":"gguf","downloadUrl":"https://x/f16"},{"path":"m-Q4_K_M.gguf","sizeBytes":10,"sha256":"","format":"gguf","verifiedDownloadUrl":"https://x/q4"},{"path":"README.md","sizeBytes":1,"sha256":"","format":"md"}]}"#;
        let c = parse_download_plan(plan).unwrap();
        assert!(c.download_ready);
        let d = c.default_file.unwrap();
        assert_eq!(d.path, "m-Q4_K_M.gguf", "novice default is the Q4 K-quant");
        assert_eq!(d.download_url.as_deref(), Some("https://x/q4"));
        assert!(d.sha256.is_none(), "an empty fingerprint is None, never treated as checkable");
        assert_eq!(c.files.len(), 3);
    }

    #[test]
    fn contradictory_qwen_plan_is_retryable_not_machine_incompatible() {
        let plan = serde_json::json!({
            "artifactId": "hf-model-lmstudio-community-qwen3-0-6b-gguf",
            "serve": { "downloadReady": true, "byteVerificationStatus": "verified" },
            "files": [{ "path": "Qwen3-0.6B-Q4_K_M.gguf", "format": "gguf", "sizeBytes": 484219808,
                "sha256": "cd47557a67d7e8f2891d98b5e1dbf2988544569fdf4f1bdb30e92b71aa61b548",
                "downloadReady": false, "reasonCodes": ["NOT_SERVE_ELIGIBLE"], "downloadUrl": null }]
        });
        let c = parse_download_plan(&plan.to_string()).unwrap();
        assert_eq!(c.state, "unknown");
        assert!(!c.download_ready);
        assert!(c.reason_codes.iter().any(|code| code == "DOWNLOAD_CHECK_UNAVAILABLE"));
        assert!(c.default_file.unwrap().download_url.is_none());
        let mut stale_url = plan;
        stale_url["files"][0]["downloadUrl"] = Value::String("https://example.test/stale".into());
        assert_eq!(parse_download_plan(&stale_url.to_string()).unwrap().state, "unknown");
    }

    #[test]
    fn the_resumable_download_url_wins_over_the_whole_file_verified_lane() {
        let plan = r#"{"artifactId":"a","serve":{"downloadReady":true,"reasonCodes":[],"byteVerificationStatus":"verified","evaluatedAt":"t"},"files":[{"path":"m-Q4_K_M.gguf","sizeBytes":10,"sha256":"02a8b7e17487d326e46d68ce0ba24211e1b80a14c4cd0597fa73c1cd697f52ed","format":"gguf","downloadUrl":"https://x/redirect","verifiedDownloadUrl":"https://x/verified"}]}"#;
        let d = parse_download_plan(plan).unwrap().default_file.unwrap();
        assert_eq!(d.download_url.as_deref(), Some("https://x/redirect"));
    }

    #[test]
    fn rows_and_plan_files_carry_labels_and_labels_never_block() {
        let rows = r#"{"total":3,"rows":[
          {"id":"a","name":"A","license":"apache-2.0","hosting":{"downloadReady":true}},
          {"id":"b","name":"B","license":"other","licenseLabel":"License: unknown","scanState":"flagged","hosting":{"downloadReady":true}},
          {"id":"c","name":"C","license":"","hosting":{"downloadReady":true}}]}"#;
        let (_, p) = parse_catalog(rows).unwrap();
        assert_eq!(p[0].license_label, "Apache-2.0");
        assert!(!p[0].scan_flagged);
        assert_eq!(p[1].license_label, "License: unknown");
        assert!(p[1].scan_flagged);
        assert_eq!(p[2].license_label, "License: unknown");
        assert!(p.iter().all(|x| x.download_ready_hint), "a label never turns a row off");
        let plan = r#"{"artifactId":"b","artifact":{"license":"unknown"},"serve":{"downloadReady":true,"reasonCodes":[],"byteVerificationStatus":"verified","evaluatedAt":"t"},"files":[{"path":"m-Q4_K_M.gguf","sizeBytes":10,"sha256":"02a8b7e17487d326e46d68ce0ba24211e1b80a14c4cd0597fa73c1cd697f52ed","format":"gguf","downloadUrl":"https://x/q4","scanState":"flagged","scanLabel":{"kind":"scan_flagged","text":"Security scan flagged this file","findings":[],"reviewFindings":[]}}]}"#;
        let c = parse_download_plan(plan).unwrap();
        let d = c.default_file.unwrap();
        assert!(d.scan_flagged);
        assert!(c.download_ready && d.download_url.is_some(), "a flagged file is still downloadable");
        assert_eq!(c.license_label.as_deref(), Some("License: unknown"));
    }

    #[test]
    fn an_empty_degraded_answer_is_a_failed_load_not_an_empty_list() {
        let degraded = r#"{"total":0,"rows":[],"degraded":true,"partial":true,"retryable":true,"retryAfterSeconds":5,"warning":"artifacts_api_filtered:x_timeout"}"#;
        assert!(parse_catalog(degraded).is_err());
        // a real empty answer is still an empty list
        let (t, p) = parse_catalog(r#"{"total":0,"rows":[]}"#).unwrap();
        assert_eq!((t, p.len()), (0, 0));
        // a partial answer WITH rows still shows those rows
        let (_, p) = parse_catalog(r#"{"total":9,"partial":true,"rows":[{"id":"a","name":"A","license":"mit"}]}"#).unwrap();
        assert_eq!(p.len(), 1);
    }

    #[test]
    fn saved_list_survives_the_freshness_window_and_relaunch() {
        let c = Catalog { fetched_at: "saved".into(), fetched_at_epoch: 100, ..Default::default() };
        let json = serde_json::to_string(&c).unwrap();
        let reloaded: Catalog = serde_json::from_str(&json).unwrap();
        let old = saved_catalog(reloaded, 100 + STALE_AFTER_SECS + 1).unwrap();
        assert!(old.stale);
        assert_eq!(old.fetched_at, "saved");
        assert!(!saved_catalog(c.clone(), 101).unwrap().stale);
        assert!(saved_catalog(Catalog { query: Some("qwen".into()), ..c }, 101).is_none());
    }

    #[test]
    fn quant_ranking_and_encoding() {
        assert!(quant_rank("a-Q4_K_M.gguf") < quant_rank("a-Q8_0.gguf"));
        assert!(quant_rank("a-Q8_0.gguf") < quant_rank("a-F16.gguf"));
        assert_eq!(quant_rank("mmproj-f16.gguf"), 99);
        assert_eq!(urlencode("qwen 0.5b/x"), "qwen%200.5b%2Fx");
        assert!(is_stale(0, STALE_AFTER_SECS + 1));
        assert!(!is_stale(100, 100 + STALE_AFTER_SECS));
    }

    #[test]
    fn first_seen_is_recorded_once_and_never_moves() {
        let mut store = std::collections::BTreeMap::new();
        let (_, mut p) = parse_catalog(ROWS).unwrap();
        assert!(attach_first_seen(&mut store, &mut p, 1_000, true));
        assert_eq!(p[0].first_seen_epoch, Some(1_000));
        // a later fetch never moves the date forward
        let (_, mut p2) = parse_catalog(ROWS).unwrap();
        assert!(!attach_first_seen(&mut store, &mut p2, 9_000, true));
        assert_eq!(p2[0].first_seen_epoch, Some(1_000));
        // read-only attach (cached answer) records nothing new
        let mut empty = std::collections::BTreeMap::new();
        let (_, mut p3) = parse_catalog(ROWS).unwrap();
        assert!(!attach_first_seen(&mut empty, &mut p3, 5, false));
        assert_eq!(p3[0].first_seen_epoch, None);
    }
}

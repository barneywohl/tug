//! The download rail (W2 F4 S0–S19 + Cycle A/B states) — the REAL state machine
//! behind both the F4 rail and W4's list. Bytes stream from the network to a
//! `.part` file on disk; when the last byte lands the REAL SHA-256 check runs
//! (`verify.rs`) and ONLY `Matched` produces Ready / `✓ Checked`.
//!
//! Laws carried here (handoff §2, §4.2, §7):
//! - Numbers are earned: bytes are the file's real length; speed is measured;
//!   the ETA renders only after ≥15 s of measured throughput and withdraws on a
//!   speed dip (C-A11) — never guessed.
//! - Bytes are never deleted by interrupt/cancel (F12 rule 7): pause, cancel,
//!   failure, disk-full, offline and relaunch all keep the `.part` file.
//! - `nothing was lost` / `saved and safe` render only when the server honored
//!   Range (`resumable`) and the partial bytes are on disk (`bytes_verified_on_disk`).
//! - One download at a time; a queued row never moves until the active one
//!   finishes, fails, or is stopped by the user (C-B8).
//! - Progress is callback-driven from real chunks. There is no timer that
//!   advances a bar.

// Desktop calls may originate outside Tokio; standalone calls own a Tokio runtime.
fn spawn_download_task(future: impl std::future::Future<Output = ()> + Send + 'static) {
    #[cfg(not(feature = "headless-core"))]
    tauri::async_runtime::spawn(future);
    #[cfg(feature = "headless-core")]
    tokio::spawn(future);
}

use crate::disk;
use crate::egress::now_rfc3339;
use crate::net::{Net, NetError};
use crate::prefs::write_atomic;
use crate::verify::{check_file, CheckResult, Verdict};
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, VecDeque};
use std::fs;

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub const STALL_AFTER: Duration = Duration::from_secs(30);
pub const ETA_EARNED_AFTER: Duration = Duration::from_secs(15);
pub const PART_SUFFIX: &str = ".part";
/// Hard ceiling even when the server omits Content-Length. Catalog sizes remain
/// the tighter bound; a response cannot enlarge the user's confirmed download.
pub const MAX_DOWNLOAD_BYTES: u64 = 1 << 40;

/// Bounded automatic retries for a transient answer at download start.
const START_RETRY_SECONDS: [u64; 3] = [2, 5, 10];
/// A server asking for a longer wait than this is not "transient": fail honestly.
const START_RETRY_AFTER_MAX_SECONDS: u64 = 120;
#[cfg(not(test))]
const START_RETRY_UNIT: Duration = Duration::from_secs(1);
#[cfg(test)]
const START_RETRY_UNIT: Duration = Duration::from_millis(1);

/// Busy/overloaded/gateway answers worth one more try; never 4xx client errors.
fn transient_start_status(code: u16) -> bool {
    matches!(code, 429 | 500 | 502 | 503 | 504)
}

/// Seconds to wait before retry `attempt` (0-based), honouring a numeric
/// Retry-After as a floor. None once the budget is spent or the server asks
/// for longer than the bounded wait.
fn start_retry_delay(attempt: usize, retry_after: Option<&str>) -> Option<u64> {
    let base = *START_RETRY_SECONDS.get(attempt)?;
    let server = retry_after_seconds(retry_after);
    if server.is_some_and(|s| s > START_RETRY_AFTER_MAX_SECONDS) { return None; }
    Some(base.max(server.unwrap_or(0)))
}

fn retry_after_seconds(value: Option<&str>) -> Option<u64> {
    let value = value?.trim();
    value.parse::<u64>().ok().or_else(|| httpdate::parse_http_date(value).ok().map(|date|
        date.duration_since(std::time::SystemTime::now()).map(|duration| duration.as_secs().saturating_add(u64::from(duration.subsec_nanos() > 0))).unwrap_or(0)))
}

fn service_failure(response: &reqwest::Response) -> String {
    let code = response.status().as_u16();
    if !transient_start_status(code) { return format!("server answered {code}"); }
    // Retain the actual response host, never a signed URL/query or credentials.
    let host = response.url().host_str().unwrap_or("download service");
    let wait = retry_after_seconds(response.headers().get("retry-after").and_then(|v| v.to_str().ok()));
    format!("server answered {code} from {host}{}", wait.map(|seconds| format!("; retry after {seconds} seconds")).unwrap_or_default())
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum DlState {
    /// C-B8: waits behind the active download.
    Queued,
    /// C-A6: no byte count measurable yet (indeterminate bar).
    Connecting,
    /// S2 downloading (determinate bar).
    Getting,
    /// C-A7: no bytes for STALL_AFTER while connected.
    Stalled,
    /// S6.
    Paused,
    /// W2-009 [DRAFT]: connection lost; auto-resumes when the origin is reachable.
    Offline,
    /// S8: ENOSPC; auto-resumes when room returns.
    DiskFull,
    /// C-A8: user-stopped; bytes kept.
    Cancelled,
    /// C-A9 / W4 failed; C-A5a at three strikes.
    Failed,
    /// W4 interrupted: the app closed mid-download; resuming.
    Interrupted,
    /// S14: the temporary file is gone.
    PartialVanished,
    /// C-B5: the saved part failed its validator on resume; cleared, restart offered.
    HashResume,
    /// S15.
    Checking,
    /// S16: `check.result {verdict: matched}` — the ONLY source of ✓ Checked.
    Ready,
    /// S17 / C-B7.
    Mismatch,
    /// S18.
    CheckFailed,
    /// W4 L9 import: a file the user already had. We did not fetch it, so it
    /// has no rail; `Check it` looks the fingerprint up in the catalog.
    Unwatched,
    /// W4: `Check it` on an unwatched file the catalog has no fingerprint for.
    /// The check was never performed.
    CheckUnavailable,
}

impl DlState {
    /// States that occupy the single download slot.
    pub fn is_active(self) -> bool {
        matches!(self, DlState::Connecting | DlState::Getting | DlState::Stalled | DlState::Checking | DlState::Interrupted)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Job {
    pub id: String,
    pub program_id: String,
    /// F8 canonical display name.
    pub name: String,
    pub file_name: String,
    pub url: String,
    pub expected_sha256: Option<String>,
    pub state: DlState,
    pub bytes_done: u64,
    /// None until the server tells us (Connecting).
    pub bytes_total: Option<u64>,
    pub speed_bps: u64,
    /// Seconds; None = not earned yet or withdrawn.
    pub eta_seconds: Option<u64>,
    /// C-A11: true while withdrawn on a speed dip.
    pub eta_withheld: bool,
    /// The server honored Range on this job.
    pub resumable: bool,
    /// The partial bytes are on disk (measured at the last transition).
    pub bytes_verified_on_disk: bool,
    /// Consecutive failures (3 → C-A5a).
    pub strikes: u32,
    /// S10: percent the relaunch-resume picked up at.
    pub resumed_at_pct: Option<u32>,
    pub queued_behind: Option<String>,
    pub fail_reason: Option<String>,
    pub check_progress: f32,
    pub check: Option<CheckResult>,
    /// C-C11: phone-initiated.
    pub handoff: bool,
    /// S0-newversion: the fingerprint changed since the last download.
    pub new_version: bool,
    pub etag: Option<String>,
    pub part_path: String,
    pub final_path: String,
    /// C-B5: how many bytes were cleared.
    pub cleared_bytes: Option<u64>,
    /// The library row this job produced (set when the check matched) or, for
    /// an unwatched import, the row it was imported as.
    #[serde(default)]
    pub library_model_id: Option<String>,
    /// True when the app fetched the bytes (they live in the models dir and
    /// `Delete` may remove them). False for an unwatched import: the user's
    /// own file is never deleted by this app.
    #[serde(default = "default_true")]
    pub managed: bool,
    pub created_at: String,
    pub updated_at: String,
    /// LABEL only (labels.rs), carried from the program into the Downloads list
    /// and the library row. Never consulted by any download decision.
    #[serde(default)]
    pub license_label: Option<String>,
    #[serde(default)]
    pub scan_flagged: bool,
}

fn default_true() -> bool {
    true
}

/// The window event every job change is emitted on.
pub const JOB_EVENT: &str = "download://job";

impl Job {
    pub fn pct(&self) -> Option<u32> {
        self.bytes_total.filter(|t| *t > 0).map(|t| ((self.bytes_done as f64 / t as f64) * 100.0).floor() as u32)
    }
}

/// The last path component of `raw`, or None when nothing safe is left
/// ("", ".", "..", a hidden name, a NUL). Both separators count, so neither
/// "../x" nor "a\\..\\x" nor "/etc/x" can leave the models folder.
pub fn safe_file_name(raw: &str) -> Option<String> {
    let last = raw.rsplit(['/', '\\']).next().unwrap_or("").trim();
    let stem = last.split('.').next().unwrap_or("").to_ascii_uppercase();
    if last.is_empty() || last.starts_with('.') || last.ends_with('.') || last.len() > 240
        || last.chars().any(|c| c.is_control() || ":<>\"|?*".contains(c))
        || matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (stem.len() == 4 && (stem.starts_with("COM") || stem.starts_with("LPT"))
            && matches!(stem.as_bytes()[3], b'1'..=b'9')) {
        return None;
    }
    Some(last.to_string())
}

fn safe_download_file(file: &fs::File) -> bool {
    let Ok(meta) = file.metadata() else { return false; };
    if !meta.is_file() { return false; }
    #[cfg(unix)]
    { use std::os::unix::fs::MetadataExt; if meta.nlink() != 1 { return false; } }
    #[cfg(windows)]
    {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::Storage::FileSystem::{GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION};
        let mut info = std::mem::MaybeUninit::<BY_HANDLE_FILE_INFORMATION>::zeroed();
        // Read link count/reparse attributes from the held append handle, so
        // a hard link cannot redirect writes to a file outside the model root.
        if unsafe { GetFileInformationByHandle(file.as_raw_handle(), info.as_mut_ptr()) } == 0 { return false; }
        let info = unsafe { info.assume_init() };
        if info.nNumberOfLinks != 1 || info.dwFileAttributes & 0x400 != 0 { return false; }
    }
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StartRequest {
    pub program_id: String,
    pub name: String,
    pub file_name: String,
    pub url: String,
    pub expected_sha256: Option<String>,
    pub expected_size: Option<u64>,
    #[serde(default)]
    pub handoff: bool,
    #[serde(default)]
    pub new_version: bool,
    /// LABEL only: shown next to the file; never gates the download.
    #[serde(default)]
    pub license_label: Option<String>,
    #[serde(default)]
    pub scan_flagged: bool,
}

/// C-A5a / C-A7 "Check what's wrong": a real diagnosis, plain facts only.
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Diagnosis {
    pub server_reachable: bool,
    pub free_bytes: u64,
    pub remaining_bytes: u64,
    pub partial_on_disk: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct Persisted {
    #[serde(default = "one")]
    schema_version: u32,
    #[serde(default)]
    jobs: Vec<Job>,
}
fn one() -> u32 {
    1
}

// ------------------------------------------------------------------ pace

/// Earned-number pace model (pure; unit-tested). Speed is measured over a
/// sliding window; the ETA is earned after `ETA_EARNED_AFTER` of throughput and
/// withdrawn when the instantaneous speed dips below half the average for >10 s,
/// returning after 5 s steady (C-A11).
pub struct Pace {
    start: Instant,
    start_bytes: u64,
    window: VecDeque<(Instant, u64)>,
    dip_since: Option<Instant>,
    steady_since: Option<Instant>,
    pub withheld: bool,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PaceOut {
    pub speed_bps: u64,
    pub eta_seconds: Option<u64>,
    pub withheld: bool,
}

impl Pace {
    pub fn new(now: Instant, bytes: u64) -> Self {
        Pace { start: now, start_bytes: bytes, window: VecDeque::new(), dip_since: None, steady_since: None, withheld: false }
    }

    pub fn tick(&mut self, now: Instant, bytes: u64, remaining: u64) -> PaceOut {
        self.window.push_back((now, bytes));
        while let Some((t, _)) = self.window.front() {
            if now.duration_since(*t) > Duration::from_secs(5) && self.window.len() > 2 {
                self.window.pop_front();
            } else {
                break;
            }
        }
        let elapsed = now.duration_since(self.start).as_secs_f64();
        let avg = if elapsed > 0.0 { (bytes.saturating_sub(self.start_bytes)) as f64 / elapsed } else { 0.0 };
        let inst = match (self.window.front(), self.window.back()) {
            (Some((t0, b0)), Some((t1, b1))) if t1 > t0 => (b1.saturating_sub(*b0)) as f64 / (t1.duration_since(*t0)).as_secs_f64(),
            _ => avg,
        };
        // Dip / steady tracking.
        if avg > 0.0 && inst < 0.5 * avg {
            self.dip_since.get_or_insert(now);
            self.steady_since = None;
        } else {
            self.dip_since = None;
            if inst >= 0.8 * avg {
                self.steady_since.get_or_insert(now);
            }
        }
        if let Some(d) = self.dip_since {
            if now.duration_since(d) > Duration::from_secs(10) {
                self.withheld = true;
            }
        }
        if self.withheld {
            if let Some(s) = self.steady_since {
                if now.duration_since(s) >= Duration::from_secs(5) {
                    self.withheld = false;
                }
            }
        }
        let earned = elapsed >= ETA_EARNED_AFTER.as_secs_f64() && avg > 0.0;
        let eta = if earned && !self.withheld { Some((remaining as f64 / avg).ceil() as u64) } else { None };
        PaceOut { speed_bps: inst.max(0.0) as u64, eta_seconds: eta, withheld: self.withheld && earned }
    }
}

// --------------------------------------------------------------- manager

/// Keep a transfer awake without preventing display sleep. The child also
/// exits if this process crashes; every ordinary return drops the assertion.
struct DownloadWake(Option<std::process::Child>);
impl DownloadWake {
    fn acquire() -> Self {
        #[cfg(all(target_os = "macos", not(test)))]
        return Self(std::process::Command::new("/usr/bin/caffeinate").args(["-i", "-w", &std::process::id().to_string()])
            .stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).spawn().ok());
        #[cfg(any(not(target_os = "macos"), test))]
        Self(None)
    }
}
impl Drop for DownloadWake {
    fn drop(&mut self) { if let Some(child) = self.0.as_mut() { let _ = child.kill(); let _ = child.wait(); } }
}

struct Control {
    pause: AtomicBool,
    cancel: AtomicBool,
}

struct Inner {
    jobs: Vec<Job>,
    file: PathBuf,
    last_save: Option<Instant>,
}

pub type Emit = Arc<dyn Fn(&Job) + Send + Sync>;
/// Called once when a job's check MATCHES (the only source of ✓ Checked).
/// Returns the library row id the job now belongs to.
pub type ReadyHook = Arc<dyn Fn(&Job) -> Option<String> + Send + Sync>;

#[derive(Clone)]
pub struct DownloadManager {
    inner: Arc<Mutex<Inner>>,
    controls: Arc<Mutex<HashMap<String, Arc<Control>>>>,
    net: Net,
    models_dir: Arc<Mutex<PathBuf>>,
    emit: Emit,
    ready_hook: Arc<Mutex<Option<ReadyHook>>>,
    owner: Option<crate::paths::DataDirOwner>,
    shared_store_root: Option<PathBuf>,
    changes: tokio::sync::broadcast::Sender<Job>,
    #[cfg(test)]
    reconnect_after: Duration,
}

impl DownloadManager {
    pub fn new(net: Net, file: PathBuf, models_dir: PathBuf, emit: Emit) -> Self {
        let jobs = fs::read_to_string(&file)
            .ok()
            .and_then(|s| serde_json::from_str::<Persisted>(&s).ok())
            .map(|p| p.jobs)
            .unwrap_or_default();
        Self::from_jobs(net, file, models_dir, emit, jobs)
    }

    fn from_jobs(net: Net, file: PathBuf, models_dir: PathBuf, emit: Emit, jobs: Vec<Job>) -> Self {
        let shared_store_root = crate::blob_store::shared_immutable_store_enabled()
            .then(|| file.parent().map(crate::blob_store::default_shared_root_for_data)).flatten();
        DownloadManager {
            inner: Arc::new(Mutex::new(Inner { jobs, file, last_save: None })),
            controls: Arc::new(Mutex::new(HashMap::new())),
            net,
            models_dir: Arc::new(Mutex::new(models_dir)),
            emit,
            ready_hook: Arc::new(Mutex::new(None)),
            owner: None,
            shared_store_root,
            changes: tokio::sync::broadcast::channel(64).0,
            #[cfg(test)]
            reconnect_after: Duration::from_secs(180),
        }
    }

    fn reconnect_after(&self) -> Duration {
        #[cfg(test)] { self.reconnect_after }
        #[cfg(not(test))] { Duration::from_secs(180) }
    }

    pub fn with_owner(mut self, owner: crate::paths::DataDirOwner) -> Self {
        self.owner = Some(owner);
        self
    }

    /// CLI recovery never starts saved work. Only an exclusive owner may mark
    /// abandoned workers/queued requests as paused; bytes and validators stay.
    /// Reject unreadable/unsupported state instead of replacing it with [].
    pub fn new_for_cli(net: Net, file: PathBuf, models_dir: PathBuf, emit: Emit,
        owner: crate::paths::DataDirOwner) -> std::io::Result<Self> {
        Self::new_for_cli_with_writer(net, file, models_dir, emit, owner, write_atomic::<Persisted>)
    }

    fn new_for_cli_with_writer(net: Net, file: PathBuf, models_dir: PathBuf, emit: Emit,
        owner: crate::paths::DataDirOwner,
        persist: impl FnOnce(&Path, &Persisted) -> std::io::Result<()>) -> std::io::Result<Self> {
        use std::io::{Error, ErrorKind};
        if !file.parent().map(|p| owner.owns(p)).unwrap_or(false) {
            return Err(Error::new(ErrorKind::PermissionDenied, "download recovery requires ownership of its data directory"));
        }
        let mut persisted = match fs::read(&file) {
            Ok(bytes) => serde_json::from_slice::<Persisted>(&bytes)
                .map_err(|e| Error::new(ErrorKind::InvalidData, e))?,
            Err(e) if e.kind() == ErrorKind::NotFound => Persisted { schema_version: 1, jobs: vec![] },
            Err(e) => return Err(e),
        };
        if persisted.schema_version != 1 {
            return Err(Error::new(ErrorKind::InvalidData, "unsupported download state schema"));
        }
        let mut changed = false;
        for j in &mut persisted.jobs {
            if j.state.is_active() || matches!(j.state, DlState::Queued | DlState::Offline | DlState::DiskFull) {
                j.state = DlState::Paused;
                j.queued_behind = None;
                j.speed_bps = 0;
                j.eta_seconds = None;
                j.eta_withheld = false;
                j.bytes_done = fs::metadata(&j.part_path).or_else(|_| fs::metadata(&j.final_path))
                    .map(|m| m.len()).unwrap_or(0);
                j.bytes_verified_on_disk = Path::new(&j.part_path).is_file() || Path::new(&j.final_path).is_file();
                j.updated_at = now_rfc3339();
                changed = true;
            }
        }
        if changed { persist(&file, &persisted)?; }
        Ok(Self::from_jobs(net, file, models_dir, emit, persisted.jobs).with_owner(owner))
    }

    /// Native consumers observe real job transitions without polling or
    /// replacing the window event/Ready-to-Library hooks.
    pub fn subscribe(&self) -> tokio::sync::broadcast::Receiver<Job> {
        self.changes.subscribe()
    }
    fn emit_job(&self, job: &Job) {
        (self.emit)(job);
        let _ = self.changes.send(job.clone());
    }

    /// Assembly seam: what happens when a job reaches Ready (a real match).
    pub fn set_ready_hook(&self, hook: ReadyHook) {
        *self.ready_hook.lock().unwrap() = Some(hook);
    }





    /// W4 L9 door: a file the user already has. No rail, no bytes fetched;
    /// `Check it` asks the catalog for a fingerprint (see `set_expected_sha256`).
    pub fn add_unwatched(&self, name: &str, path: &Path, library_model_id: Option<String>) -> Job {
        let job = Job {
            id: format!("uw-{}", seq()),
            program_id: String::new(),
            name: name.to_string(),
            file_name: path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default(),
            url: String::new(),
            expected_sha256: None,
            state: DlState::Unwatched,
            bytes_done: fs::metadata(path).map(|m| m.len()).unwrap_or(0),
            bytes_total: fs::metadata(path).ok().map(|m| m.len()),
            speed_bps: 0,
            eta_seconds: None,
            eta_withheld: false,
            resumable: false,
            bytes_verified_on_disk: path.exists(),
            strikes: 0,
            resumed_at_pct: None,
            queued_behind: None,
            fail_reason: None,
            check_progress: 0.0,
            check: None,
            handoff: false,
            new_version: false,
            etag: None,
            part_path: String::new(),
            final_path: path.to_string_lossy().to_string(),
            cleared_bytes: None,
            library_model_id,
            managed: false,
            created_at: now_rfc3339(),
            updated_at: now_rfc3339(),
            license_label: None,
            scan_flagged: false,
        };
        {
            let mut inner = self.inner.lock().unwrap();
            inner.jobs.push(job.clone());
            Self::save_locked(&mut inner, true);
        }
        self.emit_job(&job);
        job
    }

    /// `Check it` on an unwatched row. With a catalog fingerprint the REAL
    /// SHA-256 check runs (→ Ready / Mismatch); without one the row moves to
    /// CheckUnavailable — never a performed check.
    pub fn check_unwatched(&self, id: &str, catalog_sha256: Option<String>) -> Option<Job> {
        let job = self.get(id)?;
        if !matches!(job.state, DlState::Unwatched | DlState::CheckUnavailable | DlState::Mismatch | DlState::CheckFailed) {
            return Some(job);
        }
        match catalog_sha256 {
            Some(sha) => {
                self.update(id, true, |j| j.expected_sha256 = Some(sha.to_lowercase()));
                self.recheck(id)
            }
            None => self.set_state(id, DlState::CheckUnavailable),
        }
    }

    /// The caller has confirmed the local SHA against this model's plan.
    pub fn check_matched_import(&self, id: &str, model_id: &str, name: &str, license: String, sha: String) -> Option<Job> {
        let job = self.get(id)?;
        if job.managed { return Some(job); }
        self.update(id, true, |j| {
            j.program_id = model_id.to_string();
            j.name = name.to_string();
            j.license_label = Some(license);
        });
        self.check_unwatched(id, Some(sha))
    }

    pub fn models_dir(&self) -> PathBuf {
        self.models_dir.lock().unwrap().clone()
    }

    fn managed_paths_ok(&self, job: &Job) -> bool {
        if !job.managed { return true; } // Explicit by-reference imports are read-only.
        let root = self.models_dir();
        let final_path = Path::new(&job.final_path);
        let part = Path::new(&job.part_path);
        let Some(name) = final_path.file_name().and_then(|v| v.to_str()) else { return false; };
        if final_path.parent() != Some(root.as_path()) || part.parent() != Some(root.as_path())
            || safe_file_name(name).as_deref() != Some(name)
            || part.file_name().and_then(|v| v.to_str()) != Some(format!("{name}{PART_SUFFIX}").as_str()) {
            return false;
        }
        [final_path, part].iter().all(|path| match fs::symlink_metadata(path) {
            Ok(meta) => {
                #[cfg(unix)]
                { use std::os::unix::fs::MetadataExt; if meta.nlink() != 1 { return false; } }
                #[cfg(windows)]
                { use std::os::windows::fs::MetadataExt; if meta.file_attributes() & 0x400 != 0 { return false; } }
                meta.is_file() && !meta.file_type().is_symlink()
            }
            Err(e) => e.kind() == std::io::ErrorKind::NotFound,
        })
    }

    /// After an atomic move (mover.rs): rebase every job's paths. Files were
    /// verified at the new place before this is called.
    pub fn set_models_dir(&self, new_dir: PathBuf) {
        let _ = self.try_set_models_dir(new_dir);
    }

    pub fn try_set_models_dir(&self, new_dir: PathBuf) -> std::io::Result<()> {
        let old = self.models_dir();
        let mut inner = self.inner.lock().unwrap();
        let mut next = inner.jobs.clone();
        for j in next.iter_mut() {
            for p in [&mut j.part_path, &mut j.final_path] {
                if let Ok(rel) = Path::new(p.as_str()).strip_prefix(&old) {
                    *p = new_dir.join(rel).to_string_lossy().to_string();
                }
            }
        }
        write_atomic(&inner.file, &Persisted { schema_version: 1, jobs: next.clone() })?;
        inner.jobs = next;
        *self.models_dir.lock().unwrap() = new_dir;
        Ok(())
    }

    pub fn list(&self) -> Vec<Job> {
        self.inner.lock().unwrap().jobs.clone()
    }

    pub fn get(&self, id: &str) -> Option<Job> {
        self.inner.lock().unwrap().jobs.iter().find(|j| j.id == id).cloned()
    }

    fn control(&self, id: &str) -> Arc<Control> {
        let mut c = self.controls.lock().unwrap();
        c.entry(id.to_string())
            .or_insert_with(|| Arc::new(Control { pause: AtomicBool::new(false), cancel: AtomicBool::new(false) }))
            .clone()
    }

    fn save_locked(inner: &mut Inner, force: bool) {
        let due = force || inner.last_save.map(|t| t.elapsed() > Duration::from_secs(5)).unwrap_or(true);
        if due {
            let _ = write_atomic(&inner.file, &Persisted { schema_version: 1, jobs: inner.jobs.clone() });
            inner.last_save = Some(Instant::now());
        }
    }

    /// Mutate one job, persist (throttled unless `force`), emit.
    fn update<F: FnOnce(&mut Job)>(&self, id: &str, force_save: bool, f: F) -> Option<Job> {
        let snapshot = {
            let mut inner = self.inner.lock().unwrap();
            let job = inner.jobs.iter_mut().find(|j| j.id == id)?;
            f(job);
            job.updated_at = now_rfc3339();
            let snap = job.clone();
            Self::save_locked(&mut inner, force_save);
            snap
        };
        self.emit_job(&snapshot);
        Some(snapshot)
    }

    fn set_state(&self, id: &str, state: DlState) -> Option<Job> {
        self.update(id, true, |j| {
            j.state = state;
            if !matches!(state, DlState::Getting | DlState::Stalled) {
                j.speed_bps = 0;
                j.eta_seconds = None;
                j.eta_withheld = false;
            }
            // Bytes on disk are the truth (never a cached counter).
            if let Ok(md) = fs::metadata(&j.part_path) {
                j.bytes_done = md.len();
            }
            j.bytes_verified_on_disk = Path::new(&j.part_path).exists() || Path::new(&j.final_path).exists();
        })
    }

    /// True while any download is moving or checking bytes (the move guard).
    /// Also true while a job waits on a watcher that will restart it on its own (Offline,
    /// DiskFull): a folder move under either would copy/delete a .part that is about to be
    /// written again.
    pub fn any_active(&self) -> bool {
        self.inner.lock().unwrap().jobs.iter().any(|j| j.state.is_active() || matches!(j.state, DlState::Queued | DlState::Offline | DlState::DiskFull))
    }

    fn active_job(&self) -> Option<Job> {
        self.inner.lock().unwrap().jobs.iter().find(|j| j.state.is_active()).cloned()
    }

    /// `dir/name`, or `dir/stem-2.ext`, `-3`… when a DIFFERENT program's job
    /// already owns that path (the same program re-downloading keeps its path).
    fn unclaimed_path(&self, dir: &Path, name: &str, program_id: &str, preserve_existing: bool) -> PathBuf {
        let inner = self.inner.lock().unwrap();
        let taken = |p: &Path| {
            let ps = p.to_string_lossy();
            let mut part = p.as_os_str().to_owned();
            part.push(PART_SUFFIX);
            let part = PathBuf::from(part);
            // D2-redownload P2-5: a finished file on disk is never written over
            // by a fresh download (a Recently deleted row may keep it). The
            // same program still reuses its own path for a partial.
            p.exists() || (preserve_existing && part.exists()) ||
                inner.jobs.iter().any(|j| (preserve_existing || j.program_id != program_id) && j.final_path == ps)
        };
        let first = dir.join(name);
        if !taken(&first) {
            return first;
        }
        let (stem, ext) = match name.rfind('.') {
            Some(i) if i > 0 => (&name[..i], &name[i..]),
            _ => (name, ""),
        };
        (2..).map(|n| dir.join(format!("{stem}-{n}{ext}"))).find(|p| !taken(p) && !p.exists()).expect("unbounded")
    }

    /// C-B8: start the first queued job once the slot is free.
    fn advance_queue(&self) {
        if self.active_job().is_some() {
            return;
        }
        let next = self.inner.lock().unwrap().jobs.iter().find(|j| j.state == DlState::Queued).map(|j| j.id.clone());
        if let Some(id) = next {
            self.update(&id, true, |j| j.queued_behind = None);
            self.spawn(&id);
        }
    }

    /// The worker runs on the app's async runtime. NOT `tokio::spawn`: the
    /// Tauri commands that arm a download (`download_start`, `resume`,
    /// `restart_fresh`, `cancel` → `advance_queue`) are plain sync commands on
    /// the main thread, where there is no Tokio reactor — `tokio::spawn` there
    /// aborts the whole app ("there is no reactor running"), which is exactly
    /// what the P1-15 acceptance session found on the first real Download tap
    /// (2026-09-27). `tauri::async_runtime::spawn` works from any thread.
    fn spawn(&self, id: &str) {
        let mgr = self.clone();
        let id = id.to_string();
        spawn_download_task(async move { mgr.run(&id).await });
    }

    /// F3 → F4: arm a download. The caller has already passed the serve check
    /// (a READY decision with a real URL) and the disk preflight.
    pub fn start(&self,req:StartRequest)->Job {self.start_for_preparation(req).0}

    /// Returns whether this caller started/resumed the work. Joining an exact
    /// active GUI job grants observation only, never permission to pause it.
    pub fn start_for_preparation(&self,req:StartRequest)->(Job,bool){
        // Hash-bound chat confirmations reuse the exact active job. A changed
        // generation gets another path, preserving the already verified file.
        if req.expected_sha256.as_ref().is_some_and(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())) {
            let active = self.inner.lock().unwrap().jobs.iter().rev().find(|j| {
                j.managed && j.state.is_active() && j.program_id == req.program_id
                    && j.file_name == req.file_name && j.url == req.url && j.bytes_total == req.expected_size
                    && j.expected_sha256.as_deref().zip(req.expected_sha256.as_deref())
                        .is_some_and(|(a, b)| a.eq_ignore_ascii_case(b))
            }).map(|j| j.clone());
            if let Some(job) = active { return (job,false); }
            return (self.start_cli(req),true);
        }
        (self.start_new(req,false),true)
    }

    /// Resume only the explicitly requested generation. A changed URL, hash or
    /// size gets an unclaimed path, retaining the previous generation's bytes.
    pub fn start_cli(&self, req: StartRequest) -> Job {
        let existing = self.inner.lock().unwrap().jobs.iter().rev().find(|j| {
            j.managed && matches!(j.state, DlState::Paused | DlState::Failed | DlState::Ready)
                && j.program_id == req.program_id && j.file_name == req.file_name && j.url == req.url
                && j.expected_sha256.as_deref().zip(req.expected_sha256.as_deref())
                    .map(|(a, b)| a.eq_ignore_ascii_case(b)).unwrap_or(false)
                && j.bytes_total.zip(req.expected_size).map(|(saved, requested)| saved == requested).unwrap_or(true)
        }).map(|j| j.id.clone());
        if let Some(id) = existing {
            if let Some(j) = self.get(&id) {
                if Path::new(&j.final_path).is_file() {
                    // Rehash saved bytes before reuse; never trust the old Ready label.
                    return self.recheck(&id).expect("saved CLI job");
                }
                if j.state == DlState::Ready {
                    // The finished file is gone (deleted, or removed outside
                    // the app). Forget the stale record without touching any
                    // path and download fresh: no old check, no old Library id.
                    let mut inner = self.inner.lock().unwrap();
                    inner.jobs.retain(|x| x.id != id);
                    Self::save_locked(&mut inner, true);
                    drop(inner);
                    return self.start_new(req, true);
                }
            }
            return self.resume(&id).expect("saved CLI job");
        }
        self.start_new(req, true)
    }

    fn start_new(&self, req: StartRequest, preserve_existing: bool) -> Job {
        let dir = self.models_dir();
        let _ = crate::paths::private_dir(&dir);
        // Never trust a name from the catalog/renderer as a path: keep its last
        // component only (no "..", no absolute path), and never reuse a file
        // another program's download already owns (two programs can ship a file
        // with the same name; the second would overwrite a checked model).
        let safe = safe_file_name(&req.file_name).unwrap_or_else(|| format!("{}.gguf", safe_file_name(&req.program_id).unwrap_or_else(|| "model".into())));
        let final_path = self.unclaimed_path(&dir, &safe, &req.program_id, preserve_existing);
        let part_path = {
            let mut s = final_path.as_os_str().to_owned();
            s.push(PART_SUFFIX);
            PathBuf::from(s)
        };
        let id = format!("dl-{}-{}", req.program_id, seq());
        let active = self.active_job();
        let job = Job {
            id: id.clone(),
            program_id: req.program_id,
            name: req.name,
            file_name: req.file_name,
            url: req.url,
            expected_sha256: req.expected_sha256,
            state: if active.is_some() { DlState::Queued } else { DlState::Connecting },
            bytes_done: 0,
            bytes_total: req.expected_size,
            speed_bps: 0,
            eta_seconds: None,
            eta_withheld: false,
            resumable: false,
            bytes_verified_on_disk: false,
            strikes: 0,
            resumed_at_pct: None,
            queued_behind: active.map(|a| a.name),
            fail_reason: None,
            check_progress: 0.0,
            check: None,
            handoff: req.handoff,
            new_version: req.new_version,
            etag: None,
            part_path: part_path.to_string_lossy().to_string(),
            final_path: final_path.to_string_lossy().to_string(),
            cleared_bytes: None,
            library_model_id: None,
            managed: true,
            created_at: now_rfc3339(),
            updated_at: now_rfc3339(),
            license_label: req.license_label,
            scan_flagged: req.scan_flagged,
        };
        {
            let mut inner = self.inner.lock().unwrap();
            inner.jobs.push(job.clone());
            Self::save_locked(&mut inner, true);
        }
        self.emit_job(&job);
        if job.state == DlState::Connecting {
            self.spawn(&id);
        }
        job
    }

    pub fn pause(&self, id: &str) {
        self.control(id).pause.store(true, Ordering::SeqCst);
        // A queued job has no worker to notice the flag.
        if self.get(id).map(|j| j.state == DlState::Queued).unwrap_or(false) {
            self.set_state(id, DlState::Paused);
        }
    }

    /// Cancel an owned preparation without leaving queued/offline/space
    /// watchers able to restart it later. Partial bytes remain resumable.
    pub fn pause_owned(&self, id: &str) {
        self.pause(id);
        if self.get(id).is_some_and(|j| matches!(j.state, DlState::Queued | DlState::Offline | DlState::DiskFull)) {
            self.set_state(id, DlState::Paused);
        }
    }

    pub fn cancel(&self, id: &str) {
        self.control(id).cancel.store(true, Ordering::SeqCst);
        // A queued job has no worker to notice the flag.
        if self.get(id).is_some_and(|j| !j.state.is_active() && !matches!(j.state, DlState::Ready | DlState::Unwatched | DlState::CheckUnavailable)) {
            self.set_state(id, DlState::Cancelled);
        }
    }

    /// S6/C-A8/C-A9/C-A5a `Resume` / `Try again`: bytes on disk are kept and
    /// the request carries Range.
    pub fn resume(&self, id: &str) -> Option<Job> {
        let job = self.get(id)?;
        if job.state.is_active() {
            return Some(job);
        }
        let c = self.control(id);
        c.pause.store(false, Ordering::SeqCst);
        c.cancel.store(false, Ordering::SeqCst);
        if self.active_job().is_some() {
            let behind = self.active_job().map(|a| a.name);
            return self.update(id, true, |j| {
                j.state = DlState::Queued;
                j.queued_behind = behind;
            });
        }
        let j = self.set_state(id, DlState::Connecting);
        self.spawn(id);
        j
    }

    /// S17 `Delete it and download again` / C-B5 `Download again`: the bytes
    /// that failed are removed (this is the ONE deletion the user asked for),
    /// then the download starts from zero.
    pub fn restart_fresh(&self, id: &str) -> Option<Job> {
        let job = self.get(id)?;
        // An imported file is the person's own: never deleted, and there is no
        // URL to download it again from.
        if !job.managed {
            return Some(job);
        }
        let _ = fs::remove_file(&job.part_path);
        let _ = fs::remove_file(&job.final_path);
        self.update(id, true, |j| {
            j.bytes_done = 0;
            j.etag = None;
            j.resumable = false;
            j.check = None;
            j.check_progress = 0.0;
            j.cleared_bytes = None;
            j.resumed_at_pct = None;
        });
        self.resume(id)
    }

    /// C-A8 `Delete the partial file` / C-A9 `Delete`: removes the partial bytes
    /// and the job. Byte-immediate, user-asked.
    pub fn delete(&self, id: &str) -> bool {
        let Some(job) = self.get(id) else { return false };
        self.control(id).cancel.store(true, Ordering::SeqCst);
        if job.managed {
            let _ = fs::remove_file(&job.part_path);
            if job.state != DlState::Ready {
                let _ = fs::remove_file(&job.final_path);
            }
        }
        let mut inner = self.inner.lock().unwrap();
        inner.jobs.retain(|j| j.id != id);
        Self::save_locked(&mut inner, true);
        drop(inner);
        self.advance_queue();
        true
    }

    /// Called after a model's pinned deletion, under models_gate with no active
    /// downloads. Forget associated job metadata without resolving any paths or
    /// advancing the queue. Stale job paths must never perform a second unlink.
    pub fn forget_deleted_model(&self, model_id: &str) {
        let mut inner=self.inner.lock().unwrap();
        for job in inner.jobs.iter().filter(|j|j.library_model_id.as_deref()==Some(model_id)) {
            self.control(&job.id).cancel.store(true,Ordering::SeqCst);
        }
        inner.jobs.retain(|j|j.library_model_id.as_deref()!=Some(model_id));
        Self::save_locked(&mut inner,true);
    }

    /// S18 `Try the check again` / F3 `Verify again`.
    pub fn recheck(&self, id: &str) -> Option<Job> {
        let job = self.get(id)?;
        if !Path::new(&job.final_path).exists() && !Path::new(&job.part_path).exists() {
            return self.set_state(id, DlState::PartialVanished);
        }
        let control = self.control(id);
        control.pause.store(false, Ordering::SeqCst);
        control.cancel.store(false, Ordering::SeqCst);
        // Publish Checking before the worker can publish Ready (tiny cached files).
        let checking = self.set_state(id, DlState::Checking);
        let mgr = self.clone();
        let id2 = id.to_string();
        spawn_download_task(async move { mgr.run_check(&id2).await });
        checking
    }

    /// Restore progress without starting a network transfer. An older build
    /// may have created a starter job without consent; every relaunch now
    /// waits for an explicit Resume. Existing bytes and validators stay intact.
    pub fn restore_on_launch(&self) {
        // Normalize every saved transfer before a local check can finish and
        // advance the queue. A tiny Checking file must not start a later Queued
        // transfer while restoration is still visiting the saved rows.
        let (changed, checks) = {
            let mut inner = self.inner.lock().unwrap();
            let mut changed = Vec::new();
            let mut checks = Vec::new();
            for job in &mut inner.jobs {
                let state = match job.state {
                    DlState::Connecting | DlState::Getting | DlState::Stalled | DlState::HashResume
                    | DlState::Interrupted | DlState::Offline | DlState::DiskFull => {
                        if Path::new(&job.part_path).exists() { DlState::Paused } else { DlState::PartialVanished }
                    }
                    DlState::Queued => DlState::Paused,
                    DlState::Checking if Path::new(&job.part_path).exists() || Path::new(&job.final_path).exists() => {
                        checks.push(job.id.clone());
                        continue;
                    }
                    DlState::Checking => DlState::PartialVanished,
                    _ => continue,
                };
                self.control(&job.id).pause.store(true, Ordering::SeqCst);
                job.state = state;
                job.queued_behind = None;
                job.speed_bps = 0;
                job.eta_seconds = None;
                job.eta_withheld = false;
                if let Ok(meta) = fs::metadata(&job.part_path) {
                    job.bytes_done = meta.len();
                }
                job.bytes_verified_on_disk = Path::new(&job.part_path).exists() || Path::new(&job.final_path).exists();
                job.updated_at = now_rfc3339();
                changed.push(job.clone());
            }
            if !changed.is_empty() { Self::save_locked(&mut inner, true); }
            (changed, checks)
        };
        for job in changed { self.emit_job(&job); }
        for id in checks { self.recheck(&id); }
    }

    pub async fn diagnose(&self, id: &str) -> Option<Diagnosis> {
        let job = self.get(id)?;
        let reachable = self.net.origin_reachable(&job.url).await;
        let free = disk::space_for(Path::new(&job.part_path)).map(|s| s.free_bytes).unwrap_or(0);
        Some(Diagnosis {
            server_reachable: reachable,
            free_bytes: free,
            remaining_bytes: job.bytes_total.unwrap_or(0).saturating_sub(job.bytes_done),
            partial_on_disk: Path::new(&job.part_path).exists(),
        })
    }

    // ------------------------------------------------------------ worker

    async fn run(&self, id: &str) {
        let _awake = DownloadWake::acquire();
        let Some(job) = self.get(id) else { return };
        if !self.managed_paths_ok(&job) {
            self.fail(id, "Unsafe model file path.".into()).await;
            return;
        }
        if job.bytes_total.is_some_and(|n| n == 0 || n > MAX_DOWNLOAD_BYTES) {
            self.fail(id, "Unsupported download size.".into()).await;
            return;
        }
        let control = self.control(id);
        if self.interrupted(id) { return; }
        let relaunch = job.state == DlState::Interrupted;
        let part = PathBuf::from(&job.part_path);
        let mut start_bytes = fs::metadata(&part).map(|m| m.len()).unwrap_or(0);
        if start_bytes != job.bytes_done {
            self.update(id, false, |j| j.bytes_done = start_bytes);
        }
        // (11) "The app checks this Mac before any download starts": the disk check runs
        // HERE, in the core, before EVERY start and resume (first start, Resume, Try again,
        // Download again, a queued job's turn, launch auto-resume, the offline watcher).
        // Not enough room for what is left (+10 %) → DiskFull; nothing is requested, and the
        // space watcher resumes it once there is room. Unknown size: nothing to compare.
        if let Some(total) = job.bytes_total.filter(|t| *t > 0) {
            let need = total.saturating_sub(start_bytes);
            let free = fs2::available_space(self.models_dir()).unwrap_or(u64::MAX);
            if need > 0 && !crate::disk::preflight_ok(need, free) {
                self.disk_full(id).await;
                return;
            }
        }
        if !relaunch {
            self.set_state(id, DlState::Connecting);
        }

        let shared_root = self.shared_store_root.clone();
        let expected = job.expected_sha256.clone();
        let shared_install = tokio::task::spawn_blocking(move || {
            let store = crate::blob_store::BlobStore::open(shared_root?).ok()?;
            let lock = crate::blob_store::InstallLock::for_blob(&store, expected.as_deref()?).ok()?;
            Some((store, lock))
        }).await.ok().flatten();
        if control.cancel.load(Ordering::SeqCst) || control.pause.load(Ordering::SeqCst) {
            self.set_state(id, if control.cancel.load(Ordering::SeqCst) { DlState::Cancelled } else { DlState::Paused });
            self.advance_queue();
            return;
        }

        // The CLI and app share redirect recovery, Range and If-Range. Only
        // the transport changes; the same whole-file SHA check still gates Ready.
        // A one-off busy/5xx answer or a timeout at download start is retried a
        // bounded number of times (2 s / 5 s / 10 s, never earlier than the
        // server's Retry-After) before the job fails with the honest reason.
        let mut transient_retry = 0usize;
        let resp = loop {
            let delay = match self.net.get_download(&job.url, &job.file_name, start_bytes, job.etag.as_deref()).await {
                Ok(r) => {
                    let retry_after = r.headers().get("retry-after").and_then(|v| v.to_str().ok()).map(str::to_owned);
                    match transient_start_status(r.status().as_u16()).then(|| start_retry_delay(transient_retry, retry_after.as_deref())).flatten() {
                        Some(delay) => {
                            let mut jitter = [0u8];
                            let _ = getrandom::getrandom(&mut jitter);
                            let delay = delay + u64::from(jitter[0] % 2);
                            let host = r.url().host_str().unwrap_or("download service");
                            self.update(id, false, |job| job.fail_reason = Some(format!("HTTP {} from {host}; retrying in {delay} seconds (retry {} of 3)", r.status().as_u16(), transient_retry + 1)));
                            drop(r); delay
                        }
                        None => break r,
                    }
                }
                Err(NetError::Timeout) if transient_retry < START_RETRY_SECONDS.len() => START_RETRY_SECONDS[transient_retry],
                Err(e) => {
                    self.handle_net_error(id, e).await;
                    return;
                }
            };
            transient_retry += 1;
            if !self.wait_before_retry(id, &control, delay).await { return; }
        };
        let status = resp.status().as_u16();
        // Error bodies are not model bytes. A CDN's large HTML rate-limit
        // response must never trigger the payload-size cleanup of a partial.
        if !matches!(status, 200 | 206 | 416) {
            self.fail(id, service_failure(&resp)).await;
            return;
        }
        // The caller's expectation stays authoritative. Content-Length may
        // tighten an unknown transfer, but can never raise a published limit.
        let limit = job.bytes_total.unwrap_or(MAX_DOWNLOAD_BYTES).min(MAX_DOWNLOAD_BYTES);
        let response_start = if status == 206 { start_bytes } else { 0 };
        if start_bytes > limit || resp.content_length().is_some_and(|n| n > limit.saturating_sub(response_start)) {
            let _ = fs::remove_file(&part);
            self.fail(id, "download exceeds the expected or maximum size".into()).await;
            return;
        }
        let resp_etag = resp.headers().get("etag").and_then(|v| v.to_str().ok()).map(|s| s.to_string());
        let content_length = resp.content_length();
        let response_total = content_length.and_then(|n| n.checked_add(if status == 206 { start_bytes } else { 0 }));
        if matches!(status, 200 | 206) && content_length.is_some() && (response_total.is_none()
            || response_total.is_some_and(|n| n > MAX_DOWNLOAD_BYTES || job.bytes_total.is_some_and(|expected| n != expected))) {
            self.fail(id, "The download size does not match the confirmed file.".into()).await;
            return;
        }
        // Reuse only after the normal fresh download authorization succeeds.
        // Partial resumes retain the existing Range/ETag recovery path.
        if matches!(status, 200 | 206) && !part.exists() {
            if let Some((store, _lock)) = shared_install.as_ref() {
                let root = store.root().to_path_buf();
                let sha = job.expected_sha256.clone();
                let dest = part.clone();
                let reused = tokio::task::spawn_blocking(move || {
                    let store = crate::blob_store::BlobStore::open(root).ok()?;
                    store.materialize_blob(sha.as_deref()?, &dest).ok()
                }).await.ok().flatten().is_some();
                if reused {
                    drop(resp);
                    if control.cancel.load(Ordering::SeqCst) || control.pause.load(Ordering::SeqCst) {
                        self.set_state(id, if control.cancel.load(Ordering::SeqCst) { DlState::Cancelled } else { DlState::Paused });
                        self.advance_queue();
                        return;
                    }
                    let bytes = fs::metadata(&part).map(|m| m.len()).unwrap_or(0);
                    self.update(id, true, |j| {
                        j.bytes_done = bytes;
                        j.bytes_total = Some(bytes);
                        j.bytes_verified_on_disk = true;
                    });
                    self.run_check(id).await;
                    return;
                }
            }
        }
        match status {
            206 => {
                let pct = job.bytes_total.filter(|t| *t > 0).map(|t| ((start_bytes as f64 / t as f64) * 100.0).floor() as u32);
                self.update(id, true, |j| {
                    j.resumable = true;
                    j.etag = resp_etag.clone().or(j.etag.clone());
                    if relaunch {
                        j.resumed_at_pct = pct;
                    }
                    if let Some(cl) = content_length {
                        j.bytes_total = job.bytes_total.or(Some(start_bytes.saturating_add(cl)));
                    }
                });
            }
            200 => {
                if start_bytes > 0 {
                    let validator_changed = job.etag.is_some() && resp_etag.is_some() && job.etag != resp_etag;
                    // Either way the saved part cannot continue this response.
                    let _ = fs::remove_file(&part);
                    if validator_changed {
                        // C-B5: the saved part failed its validator — say so, offer a fresh start.
                        self.update(id, true, |j| {
                            j.state = DlState::HashResume;
                            j.cleared_bytes = Some(start_bytes);
                            j.bytes_done = 0;
                            j.etag = None;
                            j.bytes_verified_on_disk = false;
                        });
                        self.advance_queue();
                        return;
                    }
                    start_bytes = 0;
                    self.update(id, true, |j| {
                        j.bytes_done = 0;
                        j.resumable = false;
                        j.resumed_at_pct = None;
                    });
                }
                self.update(id, true, |j| {
                    j.etag = resp_etag.clone();
                    if let Some(cl) = content_length {
                        j.bytes_total = job.bytes_total.or(Some(cl));
                    }
                    j.resumable = j.resumable || resp.headers().get("accept-ranges").map(|v| v == "bytes").unwrap_or(false);
                });
            }
            416 => {
                // Range not satisfiable. That means "everything is already on
                // disk" ONLY when the saved part is the whole file. A server that
                // refuses Range outright (the live verified lane answers 416 to
                // any Range) must not turn a partial file into a fingerprint
                // "mismatch": clear the part and start again from zero.
                let complete = job.bytes_total.map(|t| t > 0 && start_bytes >= t).unwrap_or(false);
                if complete {
                    // The previous attempt may have stopped at sync_all (for
                    // example on a full disk). A complete length and a 416 do
                    // not prove that those bytes were durably saved.
                    let saved = crate::paths::open_owned(&part, true, false).and_then(|file| {
                        if !safe_download_file(&file) {
                            return Err(std::io::Error::new(std::io::ErrorKind::PermissionDenied, "Unsafe model file path."));
                        }
                        file.sync_all()
                    });
                    self.finish_download_write(id, &part, saved).await;
                    return;
                }
                let _ = fs::remove_file(&part);
                self.update(id, true, |j| {
                    j.bytes_done = 0;
                    j.resumable = false;
                    j.resumed_at_pct = None;
                    j.etag = None;
                    j.bytes_verified_on_disk = false;
                });
                if start_bytes > 0 {
                    // One fresh attempt without Range (start_bytes is now 0).
                    self.spawn(id);
                } else {
                    self.fail(id, "server answered 416".into()).await;
                }
                return;
            }
            _ => {
                self.fail(id, service_failure(&resp)).await;
                return;
            }
        }

        self.set_state(id, DlState::Getting);
        self.update(id, false, |job| job.fail_reason = None);
        // Recheck after the network await, and never follow a replaced leaf.
        if !self.managed_paths_ok(&job) {
            self.fail(id, "Unsafe model file path.".into()).await;
            return;
        }
        if let Err(e) = crate::paths::private_dir(&self.models_dir()) {
            self.fail(id, format!("unsafe downloads directory: {e}")).await;
            return;
        }
        let mut file = match crate::paths::open_owned(&part, true, true) {
            Ok(f) => f,
            Err(e) => {
                self.handle_file_error(id, "open", e).await;
                return;
            }
        };
        if !safe_download_file(&file) {
            self.fail(id, "Unsafe model file path.".into()).await;
            return;
        }
        let mut bytes = start_bytes;
        let mut pace = Pace::new(Instant::now(), bytes);
        let mut last_emit = Instant::now();
        let final_url = resp.url().clone();
        let mut stream = resp.bytes_stream();
        let mut last_byte = Instant::now();
        loop {
            if control.cancel.load(Ordering::SeqCst) {
                self.set_state(id, DlState::Cancelled);
                self.advance_queue();
                return;
            }
            if control.pause.load(Ordering::SeqCst) {
                self.set_state(id, DlState::Paused);
                self.advance_queue();
                return;
            }
            let next = tokio::select! {
                next = tokio::time::timeout(STALL_AFTER.min(self.reconnect_after()), stream.next()) => next,
                _ = async { while !control.cancel.load(Ordering::SeqCst) && !control.pause.load(Ordering::SeqCst) { tokio::time::sleep(Duration::from_millis(100)).await; } } => continue,
            };
            match next {
                Err(_elapsed) => {
                    if last_byte.elapsed() >= self.reconnect_after() {
                        // Reopen with the saved Range/If-Range validators. This
                        // is a connection interruption, never a model strike.
                        let _ = file.flush(); drop(file);
                        self.update(id, true, |job| { job.bytes_done = bytes; job.state = DlState::Offline; });
                        self.spawn_offline_watcher(id);
                        return;
                    }
                    // Show stalled progress while waiting for a bounded reconnect.
                    if self.get(id).map(|j| j.state != DlState::Stalled).unwrap_or(false) {
                        self.set_state(id, DlState::Stalled);
                    }
                    continue;
                }
                Ok(None) => break,
                Ok(Some(Err(e))) => {
                    self.handle_net_error(id, crate::net::request_error(e.with_url(final_url.clone()), "download body")).await;
                    return;
                }
                Ok(Some(Ok(chunk))) => {
                    last_byte = Instant::now();
                    if chunk.len() as u64 > limit.saturating_sub(bytes) {
                        drop(file);
                        let _ = fs::remove_file(&part);
                        self.fail(id, "download exceeds the expected or maximum size".into()).await;
                        return;
                    }
                    if let Err(e) = file.write_all(&chunk) {
                        let _ = file.flush();
                        drop(file);
                        self.handle_file_error(id, "write", e).await;
                        return;
                    }
                    bytes += chunk.len() as u64;
                    let now = Instant::now();
                    let total = self.get(id).and_then(|j| j.bytes_total);
                    let out = pace.tick(now, bytes, total.map(|t| t.saturating_sub(bytes)).unwrap_or(0));
                    if now.duration_since(last_emit) >= Duration::from_millis(400) || total.map(|t| bytes >= t).unwrap_or(false) {
                        last_emit = now;
                        self.update(id, false, |j| {
                            j.state = DlState::Getting;
                            j.bytes_done = bytes;
                            j.speed_bps = out.speed_bps;
                            j.eta_seconds = out.eta_seconds;
                            j.eta_withheld = out.withheld;
                            j.bytes_verified_on_disk = true;
                        });
                    }
                }
            }
        }
        let saved = file.flush().and_then(|_| file.sync_all());
        drop(file);
        self.finish_download_write(id, &part, saved).await;
    }

    async fn finish_download_write(&self, id: &str, part: &Path, saved: std::io::Result<()>) {
        if let Err(error) = saved {
            self.handle_file_error(id, "save", error).await;
            return;
        }
        let on_disk = fs::metadata(&part).map(|m| m.len()).unwrap_or(0);
        self.update(id, true, |j| j.bytes_done = on_disk);
        let total = self.get(id).and_then(|j| j.bytes_total);
        if let Some(t) = total {
            if on_disk < t {
                // The server closed early: a plain failure, bytes kept.
                self.fail(id, "the connection broke".into()).await;
                return;
            }
        }
        self.run_check(id).await;
    }

    async fn handle_file_error(&self, id: &str, operation: &str, error: std::io::Error) {
        if disk::is_full_error(&error) {
            self.disk_full(id).await;
        } else {
            self.fail(id, format!("couldn't {operation} the file: {error}")).await;
        }
    }

    async fn run_check(&self, id: &str) {
        let Some(job) = self.get(id) else { return };
        if !self.managed_paths_ok(&job) {
            self.fail(id, "Unsafe model file path.".into()).await;
            return;
        }
        self.update(id, true, |j| {
            j.state = DlState::Checking;
            j.check_progress = 0.0;
        });
        let path = if Path::new(&job.part_path).exists() { PathBuf::from(&job.part_path) } else { PathBuf::from(&job.final_path) };
        if job.managed && !fs::metadata(&path).is_ok_and(|m|
            m.len() <= MAX_DOWNLOAD_BYTES && job.bytes_total.map_or(true, |expected| m.len() == expected)) {
            self.fail(id, "The download size does not match the confirmed file.".into()).await;
            return;
        }
        let before = fs::symlink_metadata(&path).ok();
        let expected = job.expected_sha256.clone();
        let mgr = self.clone();
        let id2 = id.to_string();
        let result = tokio::task::spawn_blocking(move || {
            let mut last = Instant::now();
            check_file(&path, expected.as_deref(), |done, total| {
                if last.elapsed() >= Duration::from_millis(300) && total > 0 {
                    last = Instant::now();
                    let frac = done as f32 / total as f32;
                    mgr.update(&id2, false, |j| j.check_progress = frac);
                }
            })
        })
        .await
        .unwrap_or_else(|_| CheckResult { verdict: Verdict::Failed, actual_sha256: None, expected_sha256: None, bytes_hashed: 0, checked_at: now_rfc3339() });

        // A completed hash check belongs only to this generation. Do not rename
        // or mirror its bytes if a newer check has changed either identity/path.
        if !self.get(id).is_some_and(|j| j.state == DlState::Checking
            && j.expected_sha256 == job.expected_sha256 && j.final_path == job.final_path
            && j.part_path == job.part_path) { return; }
        let control = self.control(id);
        if control.cancel.load(Ordering::SeqCst) || control.pause.load(Ordering::SeqCst) {
            self.set_state(id, if control.cancel.load(Ordering::SeqCst) { DlState::Cancelled } else { DlState::Paused });
            self.advance_queue();
            return;
        }

        match result.verdict {
            Verdict::Matched => {
                if !self.managed_paths_ok(&job) {
                    self.fail(id, "Unsafe model file path.".into()).await;
                    return;
                }
                // Commit only the inode that was verified; a renamed replacement
                // must never inherit its Checked label.
                let current_path = if Path::new(&job.part_path).exists() { &job.part_path } else { &job.final_path };
                let unchanged = before.as_ref().zip(fs::symlink_metadata(current_path).ok().as_ref()).is_some_and(|(a, b)| {
                    #[cfg(unix)] { use std::os::unix::fs::MetadataExt; a.dev() == b.dev() && a.ino() == b.ino() && a.len() == b.len() && a.mtime() == b.mtime() && a.mtime_nsec() == b.mtime_nsec() }
                    #[cfg(not(unix))] { a.len() == b.len() && a.modified().ok() == b.modified().ok() && !b.file_type().is_symlink() }
                });
                if !unchanged { self.fail(id, "file changed during verification".into()).await; return; }
                if Path::new(&job.part_path).exists() {
                    if let Err(e) = fs::rename(&job.part_path, &job.final_path) {
                        self.fail(id, format!("cannot commit verified file: {e}")).await;
                        return;
                    }
                }
                #[cfg(unix)]
                if let Some(parent) = Path::new(&job.final_path).parent() {
                    if fs::File::open(parent).and_then(|f| f.sync_all()).is_err() {
                        self.set_state(id, DlState::CheckFailed);
                        self.advance_queue();
                        return;
                    }
                }
                if let Some(shared_root) = self.shared_store_root.clone() {
                    let mirrored = job.clone();
                    let _ = tokio::task::spawn_blocking(move || {
                        if let (Ok(store), Some(sha)) = (crate::blob_store::BlobStore::open(shared_root), mirrored.expected_sha256.as_deref()) {
                            let _ = store.import_legacy_file(&mirrored.program_id, &format!("sha256-{}", sha.to_ascii_lowercase()),
                                &mirrored.file_name, Path::new(&mirrored.final_path), sha);
                        }
                    }).await;
                }
                if !self.get(id).is_some_and(|j| j.state == DlState::Checking && j.expected_sha256 == job.expected_sha256
                    && j.final_path == job.final_path && j.part_path == job.part_path) { return; }
                if control.cancel.load(Ordering::SeqCst) || control.pause.load(Ordering::SeqCst) {
                    self.set_state(id, if control.cancel.load(Ordering::SeqCst) { DlState::Cancelled } else { DlState::Paused });
                    self.advance_queue();
                    return;
                }
                // Keep Checking (and the storage guard) active until the library
                // path is committed. Ready must never race a models-folder move.
                let mut ready = job.clone();
                ready.state = DlState::Ready;
                ready.check = Some(result.clone());
                ready.check_progress = 1.0;
                ready.strikes = 0;
                ready.bytes_verified_on_disk = true;
                let hook = self.ready_hook.lock().unwrap().clone();
                let model_id = hook.and_then(|hook| hook(&ready));
                self.update(id, true, |j| {
                    j.state = ready.state;
                    j.check = ready.check;
                    j.check_progress = ready.check_progress;
                    j.strikes = ready.strikes;
                    j.bytes_verified_on_disk = true;
                    if model_id.is_some() { j.library_model_id = model_id; }
                });
            }
            Verdict::Mismatched => {
                let mismatch = self.update(id, true, |j| {
                    j.state = DlState::Mismatch;
                    j.check = Some(result.clone());
                });
                // An import's honest "doesn't match" reaches its library row too
                // (the hook ignores app downloads here: those never get a row).
                if !job.managed {
                    let hook = self.ready_hook.lock().unwrap().clone();
                    if let (Some(hook), Some(m)) = (hook, mismatch) {
                        let _ = hook(&m);
                    }
                }
            }
            Verdict::Failed => {
                self.update(id, true, |j| {
                    j.state = DlState::CheckFailed;
                    j.check = Some(result.clone());
                });
            }
        }
        self.advance_queue();
    }

    async fn fail(&self, id: &str, reason: String) {
        self.update(id, true, |j| {
            j.state = DlState::Failed;
            j.strikes += 1;
            j.fail_reason = Some(reason);
            if let Ok(md) = fs::metadata(&j.part_path) {
                j.bytes_done = md.len();
            }
            j.speed_bps = 0;
            j.eta_seconds = None;
            j.eta_withheld = false;
            j.bytes_verified_on_disk = Path::new(&j.part_path).exists();
        });
        self.advance_queue();
    }

    /// Sleep before a transient-failure retry, in short slices so Pause and
    /// Cancel still act at once. False when the job was paused or cancelled.
    async fn wait_before_retry(&self, id: &str, control: &Control, seconds: u64) -> bool {
        let deadline = tokio::time::Instant::now() + START_RETRY_UNIT * seconds as u32;
        loop {
            if control.cancel.load(Ordering::SeqCst) || control.pause.load(Ordering::SeqCst) {
                self.set_state(id, if control.cancel.load(Ordering::SeqCst) { DlState::Cancelled } else { DlState::Paused });
                self.advance_queue();
                return false;
            }
            let now = tokio::time::Instant::now();
            if now >= deadline { return self.get(id).is_some(); }
            tokio::time::sleep((deadline - now).min(Duration::from_millis(100))).await;
        }
    }

    async fn handle_net_error(&self, id: &str, e: NetError) {
        if self.get(id).is_none() { return; }
        #[cfg(feature = "headless-core")]
        {
            self.fail(id, e.to_string()).await;
            return;
        }
        #[cfg(not(feature = "headless-core"))]
        {
            let Some(job) = self.get(id) else { return };
            // An exhausted fallback carries both host failures. Keep that
            // actionable error visible instead of replacing it with Offline.
            let reachable=matches!(e,NetError::Other(_)) || self.net.origin_reachable(&job.url).await;
            if self.interrupted(id){return;}
            if reachable {
                self.fail(id, e.to_string()).await;
            } else {
                // Offline: keep the bytes, wait for the origin, resume on our own.
                self.set_state(id, DlState::Offline);
                self.spawn_offline_watcher(id);
            }
        }
    }

    fn interrupted(&self,id:&str)->bool {
        let control=self.control(id);
        if control.cancel.load(Ordering::SeqCst){self.set_state(id,DlState::Cancelled);true}
        else if control.pause.load(Ordering::SeqCst){self.set_state(id,DlState::Paused);true}
        else{false}
    }

    async fn resume_watched(&self,id:&str,expected:DlState,reachable:impl std::future::Future<Output=bool>)->bool {
        if !reachable.await{return false;}
        let control=self.control(id);
        let snapshot={
            let mut inner=self.inner.lock().unwrap();
            let Some(job)=inner.jobs.iter_mut().find(|j|j.id==id)else{return false};
            if job.state!=expected || control.pause.load(Ordering::SeqCst) || control.cancel.load(Ordering::SeqCst){return false;}
            job.state=DlState::Interrupted;job.updated_at=now_rfc3339();let snapshot=job.clone();Self::save_locked(&mut inner,true);snapshot
        };
        self.emit_job(&snapshot);true
    }

    /// Plain fn (not async) so the re-entrant `run` future has no Send cycle.
    fn spawn_offline_watcher(&self, id: &str) {
        let mgr = self.clone();
        let id = id.to_string();
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_secs(10).min(mgr.reconnect_after())).await;
                let Some(j) = mgr.get(&id) else { return };
                if j.state != DlState::Offline {
                    return;
                }
                if mgr.resume_watched(&id,DlState::Offline,mgr.net.origin_reachable(&j.url)).await {
                    mgr.run(&id).await;
                    return;
                }
            }
        });
    }

    async fn disk_full(&self, id: &str) {
        self.set_state(id, DlState::DiskFull);
        self.spawn_space_watcher(id);
    }

    /// S8: the download continues on its own once there is room.
    fn spawn_space_watcher(&self, id: &str) {
        let mgr = self.clone();
        let id = id.to_string();
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_secs(5)).await;
                let Some(j) = mgr.get(&id) else { return };
                if j.state != DlState::DiskFull {
                    return;
                }
                // Even a fully written file needs space to finish a failed sync
                // or create its final directory entry. Zero free is never recovery.
                let remaining = j.bytes_total.unwrap_or(0).saturating_sub(j.bytes_done).max(1);
                let free = disk::space_for(Path::new(&j.part_path)).map(|s| s.free_bytes).unwrap_or(0);
                if mgr.resume_watched(&id,DlState::DiskFull,async {disk::preflight_ok(remaining,free)}).await {
                    mgr.run(&id).await;
                    return;
                }
            }
        });
    }
}



/// JavaScript encodeURIComponent: everything but A-Z a-z 0-9 - _ . ! ~ * ' ( ) is %XX (UTF-8).
fn encode_uri_component(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&byte) { out.push(byte as char); } else { out.push_str(&format!("%{byte:02X}")); }
    }
    out
}

fn percent_decode(raw: &str) -> Option<String> {
    let (bytes, mut out, mut i) = (raw.as_bytes(), Vec::with_capacity(raw.len()), 0);
    while i < bytes.len() {
        if bytes[i] == b'%' {
            out.push(u8::from_str_radix(raw.get(i + 1..i + 3)?, 16).ok()?);
            i += 3;
        } else { out.push(bytes[i]); i += 1; }
    }
    String::from_utf8(out).ok()
}

fn seq() -> u64 {
    use std::sync::atomic::AtomicU64;
    static N: AtomicU64 = AtomicU64::new(0);
    let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0);
    t * 100 + N.fetch_add(1, Ordering::Relaxed) % 100
}

// ------------------------------------------------------------------ tests

#[cfg(test)]
mod tests {
    use super::*;
    use crate::egress::{EgressKind, Journal};
    use std::sync::Mutex as StdMutex;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    // Explicit transport harness for the actual desktop build (no inference or
    // UI). The Python proxy matrix invokes this test in a separate process so
    // proxy/root environment changes cannot race another Rust test.
    #[tokio::test]
    #[ignore = "run with apps/headless/tests/origin_transport.py"]
    async fn transport_probe() {
        let dir = tempfile::tempdir().unwrap();
        let net = Net::new(Journal::new(dir.path().join("egress.jsonl")));
        let url = std::env::var("HB_PROBE_URL").expect("HB_PROBE_URL");
        if std::env::var("HB_PROBE_CATALOG").is_ok() {
            let result = net.get_json_text(&url, EgressKind::Catalog, "probe", Duration::from_secs(30)).await;
            println!("PROBE_RESULT {}", serde_json::json!({"ok": result.is_ok(), "error": result.err().map(|e| e.to_string())}));
            return;
        }
        let sha = std::env::var("HB_PROBE_SHA").expect("HB_PROBE_SHA");
        let size = std::env::var("HB_PROBE_SIZE").expect("HB_PROBE_SIZE").parse::<u64>().unwrap();
        let mgr = DownloadManager::new(net, dir.path().join("downloads.json"), dir.path().join("models"), Arc::new(|_| {}));
        let job = mgr.start(req(&url, Some(sha), size));
        for _ in 0..12000 {
            let state = mgr.get(&job.id).unwrap();
            if matches!(state.state, DlState::Ready | DlState::Failed | DlState::Mismatch | DlState::Offline | DlState::CheckFailed) {
                println!("PROBE_RESULT {}", serde_json::json!({"ok": state.state == DlState::Ready,
                    "state": state.state, "bytes": state.bytes_done, "error": state.fail_reason}));
                return;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("transport probe timed out");
    }

    /// A tiny real HTTP/1.1 server: serves `payload` with Range support and can
    /// drop the connection after `drop_after` body bytes (to test resume).
    struct TestServer {
        url: String,
        cfg: Arc<StdMutex<Cfg>>,
    }
    struct Cfg {
        payload: Vec<u8>,
        drop_after: Option<usize>,
        honor_range: bool,
        etag: String,
        status_override: Option<u16>,
        /// Like the live verified lane: 416 to ANY Range request.
        refuse_range: bool,
        /// One-off statuses answered (in order) before normal service.
        status_once: Vec<u16>,
        requests: usize,
        /// Send the body in `trickle.0`-byte chunks with `trickle.1` between them.
        trickle: Option<(usize, Duration)>,
        /// Range start of every body request (None = whole file).
        range_starts: Vec<Option<usize>>,
    }

    async fn serve(payload: Vec<u8>) -> TestServer {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let cfg = Arc::new(StdMutex::new(Cfg { payload, drop_after: None, honor_range: true, etag: "\"v1\"".into(), status_override: None, refuse_range: false, status_once: Vec::new(), requests: 0, trickle: None, range_starts: Vec::new() }));
        let cfg2 = cfg.clone();
        tokio::spawn(async move {
            loop {
                let Ok((mut sock, _)) = listener.accept().await else { return };
                let cfg = cfg2.clone();
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 8192];
                    let mut req = Vec::new();
                    loop {
                        let n = match sock.read(&mut buf).await {
                            Ok(0) | Err(_) => return,
                            Ok(n) => n,
                        };
                        req.extend_from_slice(&buf[..n]);
                        if req.windows(4).any(|w| w == b"\r\n\r\n") {
                            break;
                        }
                    }
                    let text = String::from_utf8_lossy(&req).to_string();
                    let (payload, drop_after, honor, etag, status_override, refuse_range) = {
                        let c = cfg.lock().unwrap();
                        (c.payload.clone(), c.drop_after, c.honor_range, c.etag.clone(), c.status_override, c.refuse_range)
                    };
                    let first_line = text.lines().next().unwrap_or("").to_string();
                    if first_line.starts_with("GET / ") {
                        let _ = sock.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok").await;
                        return;
                    }
                    let once = {
                        let mut c = cfg.lock().unwrap();
                        c.requests += 1;
                        (!c.status_once.is_empty()).then(|| c.status_once.remove(0))
                    };
                    if let Some(code) = once {
                        let _ = sock.write_all(format!("HTTP/1.1 {code} X\r\nRetry-After: 1\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").as_bytes()).await;
                        return;
                    }
                    if let Some(code) = status_override {
                        let body = if code == 429 { vec![b'x'; 65_536] } else { Vec::new() };
                        let _ = sock.write_all(format!("HTTP/1.1 {code} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len()).as_bytes()).await;
                        let _ = sock.write_all(&body).await;
                        return;
                    }
                    let range_start = text
                        .lines()
                        .find_map(|l| l.strip_prefix("Range: bytes=").or_else(|| l.strip_prefix("range: bytes=")))
                        .and_then(|r| r.trim_end_matches('-').parse::<usize>().ok());
                    cfg.lock().unwrap().range_starts.push(range_start);
                    let total = payload.len();
                    if refuse_range && range_start.is_some() {
                        let _ = sock.write_all(b"HTTP/1.1 416 Range Not Satisfiable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await;
                        return;
                    }
                    let (status, start) = match range_start {
                        Some(s) if honor && s < total => (206u16, s),
                        Some(s) if honor && s >= total => {
                            let _ = sock.write_all(b"HTTP/1.1 416 Range Not Satisfiable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await;
                            return;
                        }
                        _ => (200u16, 0),
                    };
                    let body = &payload[start..];
                    let mut head = format!("HTTP/1.1 {status} OK\r\nContent-Length: {}\r\nAccept-Ranges: bytes\r\nETag: {etag}\r\nConnection: close\r\n", body.len());
                    if status == 206 {
                        head.push_str(&format!("Content-Range: bytes {start}-{}/{total}\r\n", total - 1));
                    }
                    head.push_str("\r\n");
                    let _ = sock.write_all(head.as_bytes()).await;
                    let limit = drop_after.map(|d| d.min(body.len())).unwrap_or(body.len());
                    let trickle = cfg.lock().unwrap().trickle;
                    if let Some((chunk, gap)) = trickle {
                        for piece in body[..limit].chunks(chunk) {
                            if sock.write_all(piece).await.is_err() { return; }
                            let _ = sock.flush().await;
                            tokio::time::sleep(gap).await;
                        }
                    } else {
                        let _ = sock.write_all(&body[..limit]).await;
                    }
                    let _ = sock.flush().await;
                    // dropping the socket closes the connection (early if limited)
                });
            }
        });
        TestServer { url: format!("http://{addr}/file.gguf"), cfg }
    }

    fn manager(dir: &Path, events: Arc<StdMutex<Vec<Job>>>) -> DownloadManager {
        let net = Net::new(Journal::new(dir.join("egress.jsonl")));
        let ev = events.clone();
        DownloadManager::new(net, dir.join("downloads.json"), dir.join("models"), Arc::new(move |j: &Job| ev.lock().unwrap().push(j.clone())))
    }

    async fn wait_for(mgr: &DownloadManager, id: &str, states: &[DlState]) -> Job {
        for _ in 0..600 {
            if let Some(j) = mgr.get(id) {
                if states.contains(&j.state) {
                    return j;
                }
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("job {id} never reached {states:?}; now {:?}", mgr.get(id).map(|j| j.state));
    }

    fn sha_of(b: &[u8]) -> String {
        use sha2::Digest;
        hex::encode(sha2::Sha256::digest(b))
    }

    fn req(url: &str, sha: Option<String>, size: u64) -> StartRequest {
        StartRequest { program_id: "p".into(), name: "Harbor Chat 8B".into(), file_name: "harbor.gguf".into(), url: url.into(), expected_sha256: sha, expected_size: Some(size), handoff: false, new_version: false, license_label: None, scan_flagged: false }
    }

    fn cli_manager(dir: &Path) -> std::io::Result<DownloadManager> {
        DownloadManager::new_for_cli(Net::new(Journal::new(dir.join("egress.jsonl"))),
            dir.join("downloads.json"), dir.join("models"), Arc::new(|_| {}),
            crate::paths::DataDirOwner::acquire(dir)?)
    }

    #[tokio::test]
    async fn full_disk_during_final_save_keeps_bytes_and_recovers_before_ready() {
        let dir = tempfile::tempdir().unwrap();
        let payload = b"completed download awaiting durable save";
        let part = dir.path().join("model.gguf.part");
        let final_path = dir.path().join("model.gguf");
        fs::write(&part, payload).unwrap();
        let mgr = manager(dir.path(), Arc::new(StdMutex::new(vec![])));
        let job = mgr.add_unwatched("fixture", &part, None);
        mgr.update(&job.id, true, |j| {
            j.state = DlState::Getting;
            j.part_path = part.to_string_lossy().into();
            j.final_path = final_path.to_string_lossy().into();
            j.expected_sha256 = Some(sha_of(payload));
        });
        mgr.set_ready_hook(Arc::new(|_| Some("verified-model".into())));

        let full = if cfg!(windows) { 112 } else { 28 };
        mgr.finish_download_write(&job.id, &part, Err(std::io::Error::from_raw_os_error(full))).await;
        let stopped = mgr.get(&job.id).unwrap();
        assert_eq!(stopped.state, DlState::DiskFull);
        assert_eq!(stopped.bytes_done, payload.len() as u64);
        assert!(stopped.library_model_id.is_none());
        assert!(!final_path.exists());
        assert_eq!(fs::read(&part).unwrap(), payload);

        mgr.finish_download_write(&job.id, &part, Ok(())).await;
        let ready = mgr.get(&job.id).unwrap();
        assert_eq!(ready.state, DlState::Ready);
        assert_eq!(ready.library_model_id.as_deref(), Some("verified-model"));
        assert_eq!(fs::read(final_path).unwrap(), payload);
    }

    #[tokio::test]
    async fn failed_final_save_never_checks_or_publishes_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let part = dir.path().join("model.gguf.part");
        fs::write(&part, b"retained bytes").unwrap();
        let mgr = manager(dir.path(), Arc::new(StdMutex::new(vec![])));
        let job = mgr.add_unwatched("fixture", &part, None);
        mgr.update(&job.id, true, |j| {
            j.state = DlState::Getting;
            j.part_path = part.to_string_lossy().into();
        });
        mgr.finish_download_write(&job.id, &part, Err(std::io::Error::new(std::io::ErrorKind::PermissionDenied, "read only"))).await;
        let failed = mgr.get(&job.id).unwrap();
        assert_eq!(failed.state, DlState::Failed);
        assert!(failed.fail_reason.as_deref().unwrap().starts_with("couldn't save the file:"));
        assert!(failed.check.is_none());
        assert!(failed.library_model_id.is_none());
        assert_eq!(fs::read(part).unwrap(), b"retained bytes");
    }

    #[tokio::test]
    async fn full_disk_when_opening_or_writing_uses_the_same_recovery_state() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = manager(dir.path(), Arc::new(StdMutex::new(vec![])));
        let job = mgr.add_unwatched("fixture", &dir.path().join("not-created.gguf"), None);
        let codes: &[i32] = if cfg!(windows) { &[39, 112] } else { &[28] };
        for operation in ["open", "write"] {
            for code in codes {
                mgr.handle_file_error(&job.id, operation, std::io::Error::from_raw_os_error(*code)).await;
                assert_eq!(mgr.get(&job.id).unwrap().state, DlState::DiskFull);
            }
        }
    }

    #[tokio::test]
    async fn completed_partial_recovers_after_full_disk_without_redownloading() {
        let dir = tempfile::tempdir().unwrap();
        let payload = b"all bytes saved before a failed sync";
        let server = serve(payload.to_vec()).await;
        let models = dir.path().join("models");
        fs::create_dir_all(&models).unwrap();
        let part = models.join("model.gguf.part");
        fs::write(&part, payload).unwrap();
        let mgr = manager(dir.path(), Arc::new(StdMutex::new(vec![])));
        let job = mgr.add_unwatched("Complete partial", &part, None);
        mgr.update(&job.id, true, |j| {
            j.managed = true;
            j.url = server.url.clone();
            j.part_path = part.to_string_lossy().into();
            j.final_path = models.join("model.gguf").to_string_lossy().into();
            j.bytes_total = Some(payload.len() as u64);
            j.expected_sha256 = Some(sha_of(payload));
        });
        let full = if cfg!(windows) { 112 } else { 28 };
        mgr.finish_download_write(&job.id, &part, Err(std::io::Error::from_raw_os_error(full))).await;
        assert_eq!(mgr.get(&job.id).unwrap().state, DlState::DiskFull);

        // The actual server returns 416 for Range at the complete length.
        mgr.resume(&job.id);
        let ready = wait_for(&mgr, &job.id, &[DlState::Ready, DlState::Failed, DlState::Mismatch]).await;
        assert_eq!(ready.state, DlState::Ready);
        assert_eq!(fs::read(&ready.final_path).unwrap(), payload);
        assert_eq!(server.cfg.lock().unwrap().requests, 1);
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn completed_partial_cannot_skip_an_unsaved_file_on_windows() {
        let dir = tempfile::tempdir().unwrap();
        let payload = b"complete but no longer writable";
        let server = serve(payload.to_vec()).await;
        let models = dir.path().join("models");
        fs::create_dir_all(&models).unwrap();
        let part = models.join("model.gguf.part");
        fs::write(&part, payload).unwrap();
        let mgr = manager(dir.path(), Arc::new(StdMutex::new(vec![])));
        let job = mgr.add_unwatched("Complete partial", &part, None);
        mgr.update(&job.id, true, |j| {
            j.managed = true;
            j.url = server.url.clone();
            j.part_path = part.to_string_lossy().into();
            j.final_path = models.join("model.gguf").to_string_lossy().into();
            j.bytes_total = Some(payload.len() as u64);
            j.expected_sha256 = Some(sha_of(payload));
        });
        let mut permissions = fs::metadata(&part).unwrap().permissions();
        permissions.set_readonly(true);
        fs::set_permissions(&part, permissions).unwrap();
        mgr.resume(&job.id);
        let failed = wait_for(&mgr, &job.id, &[DlState::Ready, DlState::Failed, DlState::CheckFailed]).await;
        let mut permissions = fs::metadata(&part).unwrap().permissions();
        permissions.set_readonly(false);
        fs::set_permissions(&part, permissions).unwrap();
        assert_eq!(failed.state, DlState::Failed);
        assert!(failed.fail_reason.as_deref().unwrap().starts_with("couldn't save the file:"));
        assert!(failed.check.is_none());
        assert!(failed.library_model_id.is_none());
        assert_eq!(fs::read(&part).unwrap(), payload);
    }

    #[tokio::test(flavor="multi_thread", worker_threads=2)]
    async fn storage_stays_guarded_until_the_ready_hook_commits_paths() {
        let t=tempfile::tempdir().unwrap(); let payload=b"guarded ready hook".to_vec();
        let server=serve(payload.clone()).await;
        let mgr=manager(t.path(),Arc::new(StdMutex::new(vec![])));
        let (entered_tx,entered_rx)=std::sync::mpsc::channel();
        let (release_tx,release_rx)=std::sync::mpsc::channel();
        let release=Arc::new(StdMutex::new(release_rx));
        mgr.set_ready_hook(Arc::new(move |_| { entered_tx.send(()).unwrap(); release.lock().unwrap().recv_timeout(Duration::from_secs(5)).unwrap(); Some("library-model".into()) }));
        let job=mgr.start(req(&server.url,Some(sha_of(&payload)),payload.len() as u64));
        tokio::task::spawn_blocking(move || entered_rx.recv_timeout(Duration::from_secs(5)).unwrap()).await.unwrap();
        assert!(mgr.any_active()); assert_eq!(mgr.get(&job.id).unwrap().state,DlState::Checking);
        release_tx.send(()).unwrap();
        let ready=wait_for(&mgr,&job.id,&[DlState::Ready]).await;
        assert_eq!(ready.library_model_id.as_deref(),Some("library-model"));
    }

    #[tokio::test]
    async fn shared_store_gui_cli_reuse_still_requires_fresh_authorization_and_hash_check() {
        let d = tempfile::tempdir().unwrap();
        let payload = b"tiny store download fixture".to_vec();
        let server = serve(payload.clone()).await;
        let root = d.path().join("app/shared-store/v1");
        let mut gui = manager(&d.path().join("app"), Arc::new(StdMutex::new(vec![])));
        gui.shared_store_root = Some(root.clone());
        let first = gui.start(req(&server.url, Some(sha_of(&payload)), payload.len() as u64));
        assert_eq!(wait_for(&gui, &first.id, &[DlState::Ready, DlState::Failed]).await.state, DlState::Ready);
        let store = crate::blob_store::BlobStore::open(root.clone()).unwrap();
        assert!(store.resolve_ref("p", &format!("sha256-{}", sha_of(&payload))).is_ok());
        // Authorization headers still succeed; the response body deliberately
        // breaks. The second process must use verified shared bytes to finish.
        server.cfg.lock().unwrap().drop_after = Some(0);
        let cli_dir = d.path().join("app/headless");
        let mut cli = cli_manager(&cli_dir).unwrap(); cli.shared_store_root = Some(root.clone());
        let second = cli.start_cli(req(&server.url, Some(sha_of(&payload).to_uppercase()), payload.len() as u64));
        let ready = wait_for(&cli, &second.id, &[DlState::Ready, DlState::Failed]).await;
        assert_eq!(ready.state, DlState::Ready);
        assert_eq!(ready.bytes_done, payload.len() as u64);
        assert_eq!(fs::read(&ready.final_path).unwrap(), payload);
        assert_ne!(first.final_path, ready.final_path);
        fs::write(&ready.final_path, b"local edit").unwrap();
        assert!(store.blob_present(&sha_of(&payload)));
        server.cfg.lock().unwrap().status_override = Some(403);
        let mut denied = manager(&d.path().join("denied"), Arc::new(StdMutex::new(vec![])));
        denied.shared_store_root = Some(root);
        let third = denied.start(req(&server.url, Some(sha_of(&payload)), payload.len() as u64));
        let result = wait_for(&denied, &third.id, &[DlState::Ready, DlState::Failed, DlState::Offline]).await;
        assert_eq!(result.state, DlState::Failed);
        assert!(!Path::new(&result.final_path).exists());
    }

    #[tokio::test]
    async fn simultaneous_gui_cli_downloads_publish_one_blob_with_isolated_journals() {
        let d = tempfile::tempdir().unwrap(); let payload = b"simultaneous store fixture".to_vec();
        let server = serve(payload.clone()).await;
        let root = d.path().join("app/shared-store/v1");
        let mut gui = manager(&d.path().join("app"), Arc::new(StdMutex::new(vec![])));
        gui.shared_store_root = Some(root.clone());
        let mut cli = cli_manager(&d.path().join("app/headless")).unwrap(); cli.shared_store_root = Some(root.clone());
        let a = gui.start(req(&server.url, Some(sha_of(&payload)), payload.len() as u64));
        let b = cli.start_cli(req(&server.url, Some(sha_of(&payload)), payload.len() as u64));
        assert_eq!(wait_for(&gui, &a.id, &[DlState::Ready, DlState::Failed]).await.state, DlState::Ready);
        assert_eq!(wait_for(&cli, &b.id, &[DlState::Ready, DlState::Failed]).await.state, DlState::Ready);
        assert!(d.path().join("app/downloads.json").is_file());
        assert!(d.path().join("app/headless/downloads.json").is_file());
        let store = crate::blob_store::BlobStore::open(root).unwrap();
        let blob = store.blob_path(&sha_of(&payload)).unwrap();
        assert_eq!(fs::read_dir(blob.parent().unwrap()).unwrap().count(), 1);
    }

    #[tokio::test]
    async fn failed_store_migration_keeps_the_verified_legacy_download_usable() {
        let d = tempfile::tempdir().unwrap();
        let payload = b"legacy rollback fixture".to_vec();
        let server = serve(payload.clone()).await;
        let root = d.path().join("store/v1");
        let store = crate::blob_store::BlobStore::open(root.clone()).unwrap();
        // Store creation and locking work; only blob publication is obstructed.
        fs::write(root.join("blobs"), b"unwritable store fixture").unwrap();
        let mut mgr = manager(&d.path().join("app"), Arc::new(StdMutex::new(vec![])));
        mgr.shared_store_root = Some(root);
        let job = mgr.start(req(&server.url, Some(sha_of(&payload)), payload.len() as u64));
        let ready = wait_for(&mgr, &job.id, &[DlState::Ready, DlState::Failed]).await;
        assert_eq!(ready.state, DlState::Ready);
        assert_eq!(ready.check.as_ref().unwrap().verdict, Verdict::Matched);
        assert_eq!(fs::read(&ready.final_path).unwrap(), payload);
        assert!(store.resolve_ref("p", &format!("sha256-{}", sha_of(&payload))).is_err());
        // A fresh process still opens the old layout after the failed import.
        let reopened = manager(&d.path().join("app"), Arc::new(StdMutex::new(vec![])));
        assert_eq!(reopened.get(&job.id).unwrap().state, DlState::Ready);
        assert_eq!(fs::read(&reopened.get(&job.id).unwrap().final_path).unwrap(), payload);
    }

    #[tokio::test]
    async fn cancelled_store_waiter_never_authorizes_or_publishes() {
        let d = tempfile::tempdir().unwrap(); let payload = b"cancel fixture".to_vec();
        let root = d.path().join("store/v1");
        let store = crate::blob_store::BlobStore::open(root.clone()).unwrap();
        let lock = crate::blob_store::InstallLock::acquire(&store, &sha_of(&payload)).unwrap();
        let mut mgr = manager(&d.path().join("app"), Arc::new(StdMutex::new(vec![])));
        mgr.shared_store_root = Some(root);
        let job = mgr.start(req("http://127.0.0.1:9/denied", Some(sha_of(&payload)), payload.len() as u64));
        // Allow the worker to start waiting before cancelling it.
        tokio::task::yield_now().await;
        mgr.cancel(&job.id);
        drop(lock);
        assert_eq!(wait_for(&mgr, &job.id, &[DlState::Cancelled, DlState::Failed]).await.state, DlState::Cancelled);
        assert!(!d.path().join("app/egress.jsonl").exists());
        assert!(!store.blob_present(&sha_of(&payload)));
    }

    #[tokio::test]
    async fn failed_legacy_commit_never_becomes_ready() {
        let d = tempfile::tempdir().unwrap(); let payload = b"commit fixture";
        let mgr = manager(d.path(), Arc::new(StdMutex::new(vec![])));
        let path = d.path().join("source.gguf"); fs::write(&path, payload).unwrap();
        let job = mgr.add_unwatched("fixture", &path, Some(sha_of(payload)));
        let part = d.path().join("download.part"); fs::write(&part, payload).unwrap();
        let blocked = d.path().join("destination.gguf"); fs::create_dir(&blocked).unwrap();
        mgr.update(&job.id, true, |j| { j.part_path=part.to_string_lossy().into(); j.final_path=blocked.to_string_lossy().into(); });
        mgr.recheck(&job.id);
        assert_eq!(wait_for(&mgr, &job.id, &[DlState::CheckFailed, DlState::Ready]).await.state, DlState::CheckFailed);
        assert_eq!(fs::read(part).unwrap(), payload);
    }

    #[tokio::test]
    async fn stale_hash_completion_cannot_commit_a_newer_generation() {
        let d = tempfile::tempdir().unwrap();
        let payload = b"stale generation fixture";
        let holder = Arc::new(StdMutex::new(None::<DownloadManager>));
        let callback_holder = holder.clone();
        let changed = Arc::new(AtomicBool::new(false));
        let callback_changed = changed.clone();
        let emit: Emit = Arc::new(move |job| {
            if job.state == DlState::Checking && !callback_changed.swap(true, Ordering::SeqCst) {
                let mgr = callback_holder.lock().unwrap().clone().unwrap();
                mgr.update(&job.id, true, |j| j.expected_sha256 = Some(sha_of(b"new generation")));
            }
        });
        let file = d.path().join("downloads.json");
        let mgr = DownloadManager::new(Net::new(Journal::new(d.path().join("egress.jsonl"))),
            file, d.path().join("models"), emit);
        *holder.lock().unwrap() = Some(mgr.clone());
        let source = d.path().join("source.gguf");
        fs::write(&source, payload).unwrap();
        let job = mgr.add_unwatched("fixture", &source, Some(sha_of(payload)));
        let part = d.path().join("download.part"); fs::write(&part, payload).unwrap();
        let final_path = d.path().join("new-generation.gguf");
        mgr.update(&job.id, true, |j| {
            j.state = DlState::Paused;
            j.part_path = part.to_string_lossy().into();
            j.final_path = final_path.to_string_lossy().into();
        });
        mgr.run_check(&job.id).await;
        *holder.lock().unwrap() = None;
        assert!(changed.load(Ordering::SeqCst));
        assert_eq!(fs::read(part).unwrap(), payload);
        assert!(!final_path.exists());
        assert_ne!(mgr.get(&job.id).unwrap().state, DlState::Ready);
    }

    #[tokio::test]
    async fn gui_chat_joins_exact_active_bytes_and_preserves_changed_generations() {
        let dir = tempfile::tempdir().unwrap();
        let payload = b"GGUF first accepted generation".to_vec();
        let server = serve(payload.clone()).await;
        let mgr = manager(dir.path(), Arc::new(StdMutex::new(vec![])));
        let request = req(&server.url, Some(sha_of(&payload)), payload.len() as u64);
        let first = mgr.start(request.clone());
        assert_eq!(mgr.start(request).id, first.id);
        let ready = wait_for(&mgr, &first.id, &[DlState::Ready, DlState::Failed]).await;
        assert_eq!(ready.state, DlState::Ready);
        let changed = mgr.start(req(&server.url, Some("a".repeat(64)), payload.len() as u64));
        assert_ne!(changed.id, first.id);
        assert_ne!(changed.final_path, ready.final_path);
        assert_ne!(changed.part_path, ready.part_path);
        let failed = wait_for(&mgr, &changed.id, &[DlState::Mismatch, DlState::Failed]).await;
        assert_eq!(failed.state, DlState::Mismatch);
        assert_eq!(fs::read(ready.final_path).unwrap(), payload);
    }

    #[test]
    fn cli_recovery_pauses_abandoned_work_without_touching_bytes_or_validators() {
        let dir = tempfile::tempdir().unwrap();
        let part = dir.path().join("saved.gguf.part");
        fs::write(&part, b"partial bytes").unwrap();
        let mgr = manager(dir.path(), Arc::new(StdMutex::new(vec![])));
        let mut template = mgr.add_unwatched("saved", &part, None);
        template.part_path = part.to_string_lossy().into();
        template.final_path = dir.path().join("saved.gguf").to_string_lossy().into();
        template.managed = true;
        template.expected_sha256 = Some("a".repeat(64));
        template.url = "http://127.0.0.1:1/generation-7".into();
        template.etag = Some("generation-7".into());
        template.bytes_done = 1; // Last journal flush predates actual bytes.
        let abandoned = [DlState::Connecting, DlState::Getting, DlState::Stalled,
            DlState::Checking, DlState::Interrupted, DlState::Queued, DlState::Offline, DlState::DiskFull];
        let terminal = [DlState::Ready, DlState::Cancelled, DlState::Mismatch, DlState::Failed, DlState::Paused];
        let jobs: Vec<_> = abandoned.iter().chain(terminal.iter()).enumerate().map(|(i, state)| {
            let mut j = template.clone(); j.id = i.to_string(); j.state = *state;
            j.queued_behind = Some("dead owner".into()); j
        }).collect();
        write_atomic(&dir.path().join("downloads.json"), &Persisted { schema_version: 1, jobs: jobs.clone() }).unwrap();
        drop(mgr);
        let recovered = cli_manager(dir.path()).unwrap();
        for (i, j) in recovered.list().iter().enumerate() {
            if i < abandoned.len() {
                assert_eq!(j.state, DlState::Paused);
                assert_eq!(j.bytes_done, 13);
                assert!(j.bytes_verified_on_disk);
                assert!(j.queued_behind.is_none());
                assert_eq!(j.expected_sha256, template.expected_sha256);
                assert_eq!(j.etag, template.etag);
                assert_eq!(j.url, template.url);
            } else { assert_eq!(j, &jobs[i]); }
        }
        assert_eq!(fs::read(&part).unwrap(), b"partial bytes");
        assert!(recovered.controls.lock().unwrap().is_empty());
        assert!(!recovered.any_active());
        assert!(!dir.path().join("egress.jsonl").exists());
        drop(recovered);
        // A recovery journal that cannot be committed must not start a worker
        // or silently discard the old journal. The writer now uses random temp
        // names, so a predictable .json.tmp entry cannot simulate an I/O error.
        let file = dir.path().join("downloads.json");
        write_atomic(&file, &Persisted { schema_version: 1, jobs }).unwrap();
        let before = fs::read(&file).unwrap();
        // Persistence now uses unpredictable private temporary names. Inject
        // a real commit-boundary I/O failure instead of obstructing a retired
        // fixed temporary name; the old journal must still remain untouched.
        let failed = DownloadManager::new_for_cli_with_writer(
            Net::new(Journal::new(dir.path().join("egress.jsonl"))), file.clone(),
            dir.path().join("models"), Arc::new(|_| {}),
            crate::paths::DataDirOwner::acquire(dir.path()).unwrap(),
            |_, _| Err(std::io::Error::new(std::io::ErrorKind::PermissionDenied, "fixture: commit refused")));
        assert!(failed.is_err());
        assert_eq!(fs::read(&file).unwrap(), before);
        assert_eq!(fs::read(&part).unwrap(), b"partial bytes");
    }

    #[test]
    fn cli_recovery_fails_closed_for_corrupt_future_or_unowned_state() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("downloads.json");
        for bytes in [b"not json".as_slice(), br#"{"schemaVersion":2,"jobs":[]}"#] {
            fs::write(&file, bytes).unwrap();
            assert!(cli_manager(dir.path()).is_err());
            assert_eq!(fs::read(&file).unwrap(), bytes);
        }
        let other = tempfile::tempdir().unwrap();
        assert!(DownloadManager::new_for_cli(Net::new(Journal::new(dir.path().join("egress.jsonl"))),
            file, dir.path().join("models"), Arc::new(|_| {}),
            crate::paths::DataDirOwner::acquire(other.path()).unwrap()).is_err());
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn sec2_content_length_cannot_raise_the_callers_size() {
        let payload = vec![1u8; 8000];
        let srv = serve(payload.clone()).await;
        let dir = tempfile::tempdir().unwrap();
        let mgr = manager(dir.path(), Arc::new(StdMutex::new(Vec::new())));
        let job = mgr.start(req(&srv.url, Some(sha_of(&payload)), 4));
        let failed = wait_for(&mgr, &job.id, &[DlState::Failed]).await;
        assert_eq!(failed.bytes_total, Some(4));
        assert!(!Path::new(&job.part_path).exists());
        assert!(!Path::new(&job.final_path).exists());
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn sec2_chunked_oversize_aborts_before_write_and_removes_partial() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/model.gguf", listener.local_addr().unwrap());
        let peer = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut request = [0u8; 8192];
            let _ = socket.read(&mut request).await;
            socket.write_all(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n3\r\nabc\r\n3\r\ndef\r\n").await.unwrap();
            // Never send the terminal chunk. The client must abort on its own.
            let n = tokio::time::timeout(Duration::from_secs(3), socket.read(&mut request)).await.unwrap();
            assert!(matches!(n, Ok(0) | Err(_)), "oversized stream stayed open");
        });
        let dir = tempfile::tempdir().unwrap();
        let mgr = manager(dir.path(), Arc::new(StdMutex::new(Vec::new())));
        let job = mgr.start(req(&url, Some(sha_of(b"abcd")), 4));
        let failed = wait_for(&mgr, &job.id, &[DlState::Failed]).await;
        assert!(failed.fail_reason.as_deref().is_some_and(|r| r.contains("size")), "failure: {:?}", failed.fail_reason);
        assert_eq!(failed.bytes_total, Some(4));
        assert!(!Path::new(&job.part_path).exists());
        peer.await.unwrap();
    }

    #[tokio::test]
    async fn cli_changed_generation_preserves_old_partial_and_downloads_fresh() {
        for changed in ["url", "hash", "size"] {
            let dir = tempfile::tempdir().unwrap();
            let payload = b"GGUF local generation fixture".to_vec();
            let server = serve(payload.clone()).await;
            let mgr = cli_manager(dir.path()).unwrap();
            let old_path = dir.path().join("models/harbor.gguf.part");
            fs::create_dir_all(old_path.parent().unwrap()).unwrap();
            fs::write(&old_path, b"old generation").unwrap();
            let old = mgr.add_unwatched("old", &old_path, None);
            mgr.update(&old.id, true, |j| {
                j.state = DlState::Paused; j.managed = true; j.program_id = "p".into();
                j.file_name = "harbor.gguf".into();
                j.url = if changed == "url" { format!("{}?old", server.url) } else { server.url.clone() };
                j.expected_sha256 = Some(if changed == "hash" { "a".repeat(64) } else { sha_of(&payload) });
                j.bytes_total = Some(payload.len() as u64 + u64::from(changed == "size"));
                j.part_path = old_path.to_string_lossy().into();
                j.final_path = dir.path().join("models/harbor.gguf").to_string_lossy().into();
            });
            let started = mgr.start_cli(req(&server.url, Some(sha_of(&payload)), payload.len() as u64));
            assert_ne!(old.id, started.id);
            assert_ne!(started.part_path, old_path.to_string_lossy());
            let ready = wait_for(&mgr, &started.id, &[DlState::Ready, DlState::Failed]).await;
            assert_eq!(ready.state, DlState::Ready);
            assert_eq!(fs::read(&old_path).unwrap(), b"old generation");
            assert_eq!(fs::read(&ready.final_path).unwrap(), payload);
        }
    }

    // D-redownload: after Delete forever the old Ready record must not claim the
    // file is still there. A new click downloads fresh: new record, no old check.
    #[tokio::test]
    async fn ready_record_whose_file_is_gone_downloads_fresh_instead_of_reusing_it() {
        let dir = tempfile::tempdir().unwrap();
        let payload = b"GGUF redownload after delete fixture".to_vec();
        let server = serve(payload.clone()).await;
        let mgr = manager(dir.path(), Arc::new(StdMutex::new(vec![])));
        let first = mgr.start(req(&server.url, Some(sha_of(&payload)), payload.len() as u64));
        let ready = wait_for(&mgr, &first.id, &[DlState::Ready, DlState::Failed]).await;
        assert_eq!(ready.state, DlState::Ready);
        mgr.update(&first.id, true, |j| j.library_model_id = Some("deleted-model".into()));
        fs::remove_file(&ready.final_path).unwrap();
        let again = mgr.start(req(&server.url, Some(sha_of(&payload)), payload.len() as u64));
        assert_ne!(again.id, first.id, "the stale Ready record is not reused");
        assert!(again.check.is_none(), "a fresh download carries no old check");
        assert!(again.library_model_id.is_none(), "a fresh download is not bound to the deleted model");
        assert!(mgr.get(&first.id).is_none(), "the stale Ready record is forgotten");
        let done = wait_for(&mgr, &again.id, &[DlState::Ready, DlState::Failed, DlState::Mismatch]).await;
        assert_eq!(done.state, DlState::Ready);
        assert_eq!(fs::read(&done.final_path).unwrap(), payload);
    }

    fn hooked(dir: &Path) -> (DownloadManager, crate::store::Store) {
        let store = crate::store::Store::new(dir.join("data")).with_models_dir(dir.join("models"));
        let mgr = manager(dir, Arc::new(StdMutex::new(vec![])));
        mgr.set_ready_hook(crate::commands::ready_hook(store.clone()));
        (mgr, store)
    }

    // D2-redownload P1-1(a) + P2-4: a model in Recently deleted keeps its
    // download record. Downloading it again rechecks the kept file and puts the
    // same row back: never a live row and a trash row for one file.
    #[tokio::test]
    async fn redownload_of_a_recently_deleted_model_puts_its_row_back() {
        let dir = tempfile::tempdir().unwrap();
        let payload = b"GGUF put back by redownload fixture".to_vec();
        let server = serve(payload.clone()).await;
        let (mgr, store) = hooked(dir.path());
        let first = mgr.start(req(&server.url, Some(sha_of(&payload)), payload.len() as u64));
        let ready = wait_for(&mgr, &first.id, &[DlState::Ready, DlState::Failed]).await;
        assert_eq!(ready.state, DlState::Ready);
        let id = store.load_library().unwrap().models[0].id.clone();
        store.delete_to_recently_deleted(&id).unwrap();
        let again = mgr.start(req(&server.url, Some(sha_of(&payload)), payload.len() as u64));
        let done = wait_for(&mgr, &again.id, &[DlState::Ready, DlState::Failed, DlState::Mismatch]).await;
        assert_eq!(done.state, DlState::Ready);
        for _ in 0..100 { if store.load_library().unwrap().deleted.is_empty() { break; } tokio::time::sleep(Duration::from_millis(20)).await; }
        let lib = store.load_library().unwrap();
        assert_eq!(lib.models.len(), 1);
        assert_eq!(lib.models[0].id, id);
        assert_eq!(lib.models[0].path, ready.final_path);
        assert!(lib.deleted.is_empty(), "the trash entry was put back, not duplicated");
        assert!(store.delete_forever(&id).is_err(), "nothing left in Recently deleted to delete");
        assert_eq!(fs::read(&ready.final_path).unwrap(), payload, "the live model keeps its file");
    }

    // D2-redownload P2-5: a download without a recorded checksum never writes
    // over the file a Recently deleted row keeps.
    #[tokio::test]
    async fn download_without_a_checksum_never_overwrites_a_recently_deleted_file() {
        let dir = tempfile::tempdir().unwrap();
        let payload = b"GGUF unhashed fixture".to_vec();
        let server = serve(payload.clone()).await;
        let (mgr, store) = hooked(dir.path());
        let first = mgr.start(req(&server.url, Some(sha_of(&payload)), payload.len() as u64));
        let ready = wait_for(&mgr, &first.id, &[DlState::Ready, DlState::Failed]).await;
        assert_eq!(ready.state, DlState::Ready);
        let id = store.load_library().unwrap().models[0].id.clone();
        store.delete_to_recently_deleted(&id).unwrap();
        #[cfg(unix)]
        let inode = { use std::os::unix::fs::MetadataExt; fs::metadata(&ready.final_path).unwrap().ino() };
        let again = mgr.start(req(&server.url, None, payload.len() as u64));
        assert_ne!(again.final_path, ready.final_path, "a fresh download takes a new path");
        wait_for(&mgr, &again.id, &[DlState::Ready, DlState::Failed, DlState::Mismatch, DlState::CheckFailed, DlState::CheckUnavailable]).await;
        #[cfg(unix)]
        { use std::os::unix::fs::MetadataExt; assert_eq!(fs::metadata(&ready.final_path).unwrap().ino(), inode, "the kept file was not replaced"); }
        let lib = store.load_library().unwrap();
        assert_eq!(lib.deleted.len(), 1);
        assert!(lib.models.iter().all(|m| m.path != ready.final_path));
    }

    // Stop and delete keeps the bytes in Recently deleted. Once that model's
    // download record is forgotten, a new click downloads fresh to a new path
    // and never touches the kept bytes.
    #[tokio::test]
    async fn redownload_after_recently_deleted_keeps_the_kept_bytes_and_downloads_fresh() {
        let dir = tempfile::tempdir().unwrap();
        let payload = b"GGUF recently deleted fixture".to_vec();
        let server = serve(payload.clone()).await;
        let mgr = manager(dir.path(), Arc::new(StdMutex::new(vec![])));
        let first = mgr.start(req(&server.url, Some(sha_of(&payload)), payload.len() as u64));
        let ready = wait_for(&mgr, &first.id, &[DlState::Ready, DlState::Failed]).await;
        assert_eq!(ready.state, DlState::Ready);
        mgr.update(&first.id, true, |j| j.library_model_id = Some("m".into()));
        mgr.forget_deleted_model("m");
        let again = mgr.start(req(&server.url, Some(sha_of(&payload)), payload.len() as u64));
        assert_ne!(again.id, first.id);
        assert_ne!(again.final_path, ready.final_path);
        let done = wait_for(&mgr, &again.id, &[DlState::Ready, DlState::Failed, DlState::Mismatch]).await;
        assert_eq!(done.state, DlState::Ready);
        assert_eq!(fs::read(&ready.final_path).unwrap(), payload, "Recently deleted bytes stay");
    }

    #[tokio::test]
    async fn cli_request_without_size_resumes_the_size_learned_from_http() {
        let dir = tempfile::tempdir().unwrap();
        let payload = b"GGUF local resume fixture".to_vec();
        let server = serve(payload.clone()).await;
        let mgr = cli_manager(dir.path()).unwrap();
        let part = dir.path().join("models/harbor.gguf.part");
        fs::create_dir_all(part.parent().unwrap()).unwrap();
        fs::write(&part, &payload[..8]).unwrap();
        let old = mgr.add_unwatched("saved", &part, None);
        mgr.update(&old.id, true, |j| {
            j.state = DlState::Paused; j.managed = true; j.program_id = "p".into();
            j.file_name = "harbor.gguf".into(); j.url = server.url.clone();
            j.expected_sha256 = Some(sha_of(&payload)); j.bytes_total = Some(payload.len() as u64);
            j.etag = Some("\"v1\"".into()); j.part_path = part.to_string_lossy().into();
            j.final_path = dir.path().join("models/harbor.gguf").to_string_lossy().into();
        });
        let mut request = req(&server.url, Some(sha_of(&payload)), payload.len() as u64);
        request.expected_size = None;
        let resumed = mgr.start_cli(request);
        assert_eq!(resumed.id, old.id);
        let ready = wait_for(&mgr, &resumed.id, &[DlState::Ready, DlState::Mismatch, DlState::Failed]).await;
        assert_eq!(ready.state, DlState::Ready);
        assert_eq!(fs::read(ready.final_path).unwrap(), payload);
    }

    #[test]
    fn cli_fresh_paths_preserve_untracked_files_and_parts() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = cli_manager(dir.path()).unwrap();
        fs::write(dir.path().join("model.gguf.part"), b"orphan partial").unwrap();
        fs::write(dir.path().join("model-2.gguf"), b"untracked final").unwrap();
        assert_eq!(mgr.unclaimed_path(dir.path(), "model.gguf", "p", true), dir.path().join("model-3.gguf"));
    }

    #[test]
    fn file_names_from_the_catalog_cannot_leave_the_models_folder() {
        assert_eq!(safe_file_name("harbor.gguf").as_deref(), Some("harbor.gguf"));
        assert_eq!(safe_file_name("Qwen/Qwen2.5-GGUF/q4.gguf").as_deref(), Some("q4.gguf"));
        assert_eq!(safe_file_name("../../Library/LaunchAgents/x.plist").as_deref(), Some("x.plist"));
        assert_eq!(safe_file_name("/etc/hosts").as_deref(), Some("hosts"));
        assert_eq!(safe_file_name("a\\..\\evil.gguf").as_deref(), Some("evil.gguf"));
        for bad in ["", "..", ".", "a/..", "dir/", ".hidden", "x\0y", "x:stream.gguf", "NUL.gguf", "CON", "COM1.gguf", "LPT9.gguf", "x\n.gguf", "x."] {
            assert_eq!(safe_file_name(bad), None, "{bad:?}");
        }
    }

    #[tokio::test]
    async fn hardening_server_cannot_change_a_confirmed_size() {
        let t = tempfile::tempdir().unwrap();
        let mgr = manager(t.path(), Arc::new(StdMutex::new(Vec::new())));
        let srv = serve(b"too many bytes".to_vec()).await;
        let job = mgr.start(req(&srv.url, Some(sha_of(b"too many bytes")), 3));
        let failed = wait_for(&mgr, &job.id, &[DlState::Failed]).await;
        assert!(failed.fail_reason.unwrap().contains("size"));
        assert_eq!(failed.bytes_total, Some(3));
        assert!(!Path::new(&failed.final_path).exists());
        assert!(!Path::new(&failed.part_path).exists());
    }

    #[tokio::test]
    async fn hardening_chunked_body_stops_before_writing_past_the_pin() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/file.gguf", listener.local_addr().unwrap());
        tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut request = [0; 4096]; let _ = socket.read(&mut request).await;
            let _ = socket.write_all(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n3\r\nabc\r\n4\r\ndefg\r\n0\r\n\r\n").await;
        });
        let t = tempfile::tempdir().unwrap();
        let mgr = manager(t.path(), Arc::new(StdMutex::new(Vec::new())));
        let job = mgr.start(req(&url, Some(sha_of(b"abcdefg")), 3));
        let failed = wait_for(&mgr, &job.id, &[DlState::Failed]).await;
        assert!(failed.fail_reason.unwrap().contains("exceeds"));
        assert!(fs::metadata(&failed.part_path).map(|m| m.len()).unwrap_or(0) <= 3);
        assert!(!Path::new(&failed.final_path).exists());
    }

    #[tokio::test]
    async fn hardening_absurd_sizes_fail_before_network_or_file_creation() {
        let t = tempfile::tempdir().unwrap();
        let mgr = manager(t.path(), Arc::new(StdMutex::new(Vec::new())));
        for size in [0, MAX_DOWNLOAD_BYTES + 1, u64::MAX] {
            let job = mgr.start(req("http://127.0.0.1:9/file", None, size));
            let failed = wait_for(&mgr, &job.id, &[DlState::Failed]).await;
            assert_eq!(failed.fail_reason.as_deref(), Some("Unsupported download size."));
            assert!(!Path::new(&failed.part_path).exists());
        }
        assert!(!t.path().join("egress.jsonl").exists());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn hardening_symlink_and_hardlink_part_files_cannot_write_outside_models() {
        let t = tempfile::tempdir().unwrap();
        let models = t.path().join("models"); fs::create_dir_all(&models).unwrap();
        let outside = t.path().join("outside"); fs::write(&outside, b"keep me").unwrap();
        let part = models.join("harbor.gguf.part");
        let srv = serve(b"model bytes".to_vec()).await;
        let mgr = manager(t.path(), Arc::new(StdMutex::new(Vec::new())));
        for symlink in [true, false] {
            if symlink { std::os::unix::fs::symlink(&outside, &part).unwrap(); }
            else { fs::hard_link(&outside, &part).unwrap(); }
            let job = mgr.start(req(&srv.url, None, 11));
            let failed = wait_for(&mgr, &job.id, &[DlState::Failed]).await;
            assert_eq!(failed.fail_reason.as_deref(), Some("Unsafe model file path."));
            assert_eq!(fs::read(&outside).unwrap(), b"keep me");
            fs::remove_file(&part).unwrap();
        }
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn hardening_windows_hardlink_part_cannot_modify_an_outside_file() {
        let dir = tempfile::tempdir().unwrap();
        let models = dir.path().join("models"); fs::create_dir_all(&models).unwrap();
        let outside = dir.path().join("outside"); fs::write(&outside, b"keep me").unwrap();
        fs::hard_link(&outside, models.join("harbor.gguf.part")).unwrap();
        let server = serve(b"model bytes".to_vec()).await;
        let mgr = manager(dir.path(), Arc::new(StdMutex::new(Vec::new())));
        let job = mgr.start(req(&server.url, None, 11));
        let failed = wait_for(&mgr, &job.id, &[DlState::Failed]).await;
        assert_eq!(failed.fail_reason.as_deref(), Some("Unsafe model file path."));
        assert_eq!(fs::read(outside).unwrap(), b"keep me");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn start_keeps_every_file_inside_the_models_folder_and_never_shares_a_path() {
        let t = tempfile::tempdir().unwrap();
        let mgr = manager(t.path(), Arc::new(StdMutex::new(Vec::new())));
        let models = mgr.models_dir();
        let dead = "http://127.0.0.1:9/never.gguf";
        let mut r = req(dead, None, 10);
        r.file_name = "../../escape.gguf".into();
        let a = mgr.start(r);
        assert_eq!(Path::new(&a.final_path), models.join("escape.gguf"));
        let mut r = req(dead, None, 10);
        r.file_name = "/tmp/abs.gguf".into();
        assert_eq!(Path::new(&mgr.start(r).final_path), models.join("abs.gguf"));
        // Two different programs, same file name: the second gets its own path.
        let mut one = req(dead, None, 10);
        one.program_id = "prog-one".into();
        one.file_name = "model.gguf".into();
        let mut two = one.clone();
        two.program_id = "prog-two".into();
        let j1 = mgr.start(one.clone());
        let j2 = mgr.start(two);
        assert_eq!(Path::new(&j1.final_path), models.join("model.gguf"));
        assert_eq!(Path::new(&j2.final_path), models.join("model-2.gguf"));
        // The same program again keeps its path (resume/replace semantics).
        assert_eq!(mgr.start(one).final_path, j1.final_path);
        for j in mgr.list() {
            assert!(Path::new(&j.final_path).starts_with(&models), "{}", j.final_path);
        }
    }

    /// A disk shortage remains recoverable and sends no request.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn disk_shortage_blocks_start_and_resume_before_network() {
        let t = tempfile::tempdir().unwrap();
        let mgr = manager(t.path(), Arc::new(StdMutex::new(Vec::new())));
        // Exercise the disk gate with a size inside the format ceiling. Sizes
        // beyond that ceiling now have a separate fail-closed test above.
        let huge = MAX_DOWNLOAD_BYTES;
        if crate::disk::preflight_ok(huge, fs2::available_space(t.path()).unwrap()) {
            eprintln!("SKIP disk-shortage fixture: this volume has over 1 TiB available");
            return;
        }
        let job = mgr.start(req("http://127.0.0.1:9/never.gguf", None, huge));
        let j = wait_for(&mgr, &job.id, &[DlState::DiskFull, DlState::Failed, DlState::Offline]).await;
        assert_eq!(j.state, DlState::DiskFull);
        let journal = fs::read_to_string(t.path().join("egress.jsonl")).unwrap_or_default();
        assert!(!journal.contains("\"download\""), "nothing was requested: {journal}");
        assert!(mgr.any_active(), "a disk-full download remains recoverable");
        // Resume goes through the same check.
        assert_eq!(mgr.resume(&job.id).unwrap().state, DlState::Connecting);
        let j = wait_for(&mgr, &job.id, &[DlState::DiskFull, DlState::Failed, DlState::Offline]).await;
        assert_eq!(j.state, DlState::DiskFull);
        let journal = fs::read_to_string(t.path().join("egress.jsonl")).unwrap_or_default();
        assert!(!journal.contains("\"download\""), "resume sent no request: {journal}");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn any_active_is_true_only_while_a_download_runs() {
        let payload: Vec<u8> = vec![5u8; 150_000];
        let srv = serve(payload.clone()).await;
        let t = tempfile::tempdir().unwrap();
        let mgr = manager(t.path(), Arc::new(StdMutex::new(Vec::new())));
        assert!(!mgr.any_active());
        let job = mgr.start(req(&srv.url, Some(sha_of(&payload)), payload.len() as u64));
        assert!(mgr.any_active(), "a started download blocks the folder move");
        let done = wait_for(&mgr, &job.id, &[DlState::Ready, DlState::Mismatch, DlState::Failed]).await;
        assert_eq!(done.state, DlState::Ready);
        assert!(!mgr.any_active());
    }

    /// Imports: a REAL comparison only. Matching catalog SHA -> the row says
    /// matched (checked); a different one -> mismatched; no fingerprint ->
    /// CheckUnavailable and the row stays "not checked" (import_check None).
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    #[cfg(not(feature = "headless-core"))]
    async fn import_checks_are_real_and_reach_the_library_row() {
        let t = tempfile::tempdir().unwrap();
        let mgr = manager(t.path(), Arc::new(StdMutex::new(Vec::new())));
        let store = crate::store::Store::new(t.path().join("data")).with_models_dir(mgr.models_dir());
        mgr.set_ready_hook(crate::commands::ready_hook(store.clone()));
        let bytes = b"the user's own model bytes".to_vec();
        let mut ids = Vec::new();
        for (i, name) in ["good.gguf", "bad.gguf", "unknown.gguf"].iter().enumerate() {
            let f = t.path().join(name);
            fs::write(&f, &bytes).unwrap();
            let row_id = format!("row-{i}");
            store
                .add_model(crate::store::ModelRow {
                    id: row_id.clone(), name: name.to_string(), path: f.to_string_lossy().to_string(), added_at: "t".into(),
                    checked: false, app_managed: false, purpose: String::new(), license_label: None, scan_flagged: false,
                    sha256: Some(sha_of(&bytes)), expected_sha256: Some(sha_of(&bytes)), import_check: None,
                })
                .unwrap();
            ids.push(mgr.add_unwatched(name, &f, Some(row_id)).id);
        }
        let matched = mgr.check_matched_import(&ids[0], "catalog-id", "owner/model", "MIT".into(), sha_of(&bytes)).unwrap();
        assert_eq!(matched.program_id, "catalog-id");
        assert_eq!(matched.name, "owner/model");
        // Wait for the persisted hook, not just Ready: it runs after the job
        // state changes. Serial checks also match the GUI's one-check flow.
        let until = Instant::now() + Duration::from_secs(5);
        loop {
            let lib = store.load_library().unwrap();
            if lib.models.iter().any(|m| m.id == "row-0" && m.import_check.as_deref() == Some("matched") && m.name == "owner/model") { break; }
            assert!(Instant::now() < until, "matched hook did not persist");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        mgr.check_unwatched(&ids[1], Some("0".repeat(64)));
        let none = mgr.check_unwatched(&ids[2], None).unwrap();
        assert_eq!(none.state, DlState::CheckUnavailable);
        wait_for(&mgr, &ids[0], &[DlState::Ready]).await;
        wait_for(&mgr, &ids[1], &[DlState::Mismatch]).await;
        let until = Instant::now() + Duration::from_secs(5);
        loop {
            let lib = store.load_library().unwrap();
            if lib.models.iter().any(|m| m.id == "row-1" && m.import_check.as_deref() == Some("mismatched")) { break; }
            assert!(Instant::now() < until, "mismatched hook did not persist");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let lib = store.load_library().unwrap();
        let row = |id: &str| lib.models.iter().find(|m| m.id == id).unwrap().clone();
        assert_eq!(row("row-0").import_check.as_deref(), Some("matched"));
        assert_eq!(row("row-0").name, "owner/model");
        assert!(row("row-0").checked);
        assert_eq!(row("row-1").import_check.as_deref(), Some("mismatched"));
        assert!(!row("row-1").checked);
        assert_eq!(row("row-2").import_check, None, "no fingerprint: not checked, no fake verdict");
        assert!(!row("row-2").checked);
        assert_eq!(row("row-2").sha256.as_deref(), Some(sha_of(&bytes).as_str()), "the computed SHA is kept and shown");
        // The user's file is never moved or deleted by a check.
        assert!(t.path().join("bad.gguf").exists());
    }

    #[test]
    fn deleted_model_cleanup_forgets_jobs_without_touching_their_paths() {
        let t=tempfile::tempdir().unwrap();
        let mgr=manager(t.path(),Arc::new(StdMutex::new(Vec::new())));
        let outside=tempfile::tempdir().unwrap();
        let final_path=outside.path().join("model.gguf");
        let part_path=outside.path().join("model.gguf.part");
        fs::write(&final_path,b"outside final").unwrap();
        fs::write(&part_path,b"outside partial").unwrap();
        let job=mgr.add_unwatched("Fixture",&final_path,Some("m".into()));
        {
            let mut inner=mgr.inner.lock().unwrap();
            let row=inner.jobs.iter_mut().find(|j|j.id==job.id).unwrap();
            row.managed=true;
            row.state=DlState::Failed;
            row.part_path=part_path.to_string_lossy().into();
        }
        mgr.forget_deleted_model("m");
        assert!(mgr.get(&job.id).is_none());
        assert!(mgr.control(&job.id).cancel.load(Ordering::SeqCst));
        assert_eq!(fs::read(final_path).unwrap(),b"outside final");
        assert_eq!(fs::read(part_path).unwrap(),b"outside partial");
        assert!(manager(t.path(),Arc::new(StdMutex::new(Vec::new()))).list().is_empty());
    }

    #[test]
    fn restart_fresh_never_deletes_an_imported_file() {
        let t = tempfile::tempdir().unwrap();
        let mgr = manager(t.path(), Arc::new(StdMutex::new(Vec::new())));
        let user_file = t.path().join("mine.gguf");
        fs::write(&user_file, b"the user's own bytes").unwrap();
        let uw = mgr.add_unwatched("Mine", &user_file, None);
        let after = mgr.restart_fresh(&uw.id).unwrap();
        assert!(!after.managed);
        assert_eq!(fs::read(&user_file).unwrap(), b"the user's own bytes");
    }

    /// Assembly seam: a matched download becomes a library row through the
    /// ready hook (`checked: true`), the row id lands on the job, and an
    /// unwatched import is one record in the same list whose file `Delete`
    /// never touches.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    #[cfg(not(feature = "headless-core"))]
    async fn ready_hook_binds_the_library_row_and_unwatched_files_are_never_deleted() {
        let payload: Vec<u8> = (0..120_000u32).map(|i| (i % 241) as u8).collect();
        let srv = serve(payload.clone()).await;
        let t = tempfile::tempdir().unwrap();
        let events = Arc::new(StdMutex::new(Vec::new()));
        let mgr = manager(t.path(), events.clone());
        let store = crate::store::Store::new(t.path().join("data")).with_models_dir(mgr.models_dir());
        mgr.set_ready_hook(crate::commands::ready_hook(store.clone()));
        let mut labelled = req(&srv.url, Some(sha_of(&payload)), payload.len() as u64);
        labelled.license_label = Some("License: unknown".into());
        labelled.scan_flagged = true;
        let job = mgr.start(labelled);
        let done = wait_for(&mgr, &job.id, &[DlState::Ready, DlState::Mismatch, DlState::CheckFailed, DlState::Failed]).await;
        assert_eq!(done.state, DlState::Ready, "labels never block a download");
        assert_eq!(done.license_label.as_deref(), Some("License: unknown"));
        assert!(done.scan_flagged);
        // The hook ran after the match: the job carries the row id (may land one event later).
        let mut bound = mgr.get(&job.id).unwrap();
        for _ in 0..50 {
            if bound.library_model_id.is_some() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
            bound = mgr.get(&job.id).unwrap();
        }
        let row_id = bound.library_model_id.clone().expect("job bound to a library row");
        let lib = store.load_library().unwrap();
        let row = lib.models.iter().find(|m| m.id == row_id).expect("row in library.json");
        assert!(row.checked, "a matched download is the ONLY source of checked: true");
        assert_eq!(row.license_label.as_deref(), Some("License: unknown"), "the label follows the file into the Library");
        assert!(row.scan_flagged);
        assert!(row.app_managed);
        assert_eq!(row.path, done.final_path);
        assert_eq!(lib.models.len(), 1);

        // Unwatched import: same list, no bytes fetched, file never deleted.
        let user_file = t.path().join("mine.gguf");
        fs::write(&user_file, b"the user's own bytes").unwrap();
        let uw = mgr.add_unwatched("Mine", &user_file, Some("row-x".into()));
        assert_eq!(uw.state, DlState::Unwatched);
        assert!(!uw.managed);
        assert_eq!(mgr.list().len(), 2);
        // No catalog fingerprint -> honest CheckUnavailable, never a performed check.
        let no_fp = mgr.check_unwatched(&uw.id, None).unwrap();
        assert_eq!(no_fp.state, DlState::CheckUnavailable);
        assert!(no_fp.check.is_none());
        // With the catalog fingerprint -> the REAL check runs.
        let real = sha_of(b"the user's own bytes");
        mgr.check_unwatched(&uw.id, Some(real));
        let checked = wait_for(&mgr, &uw.id, &[DlState::Ready, DlState::Mismatch, DlState::CheckFailed]).await;
        assert_eq!(checked.state, DlState::Ready);
        assert!(mgr.delete(&uw.id));
        assert!(user_file.exists(), "an unwatched import's file is the user's; Delete removes the row only");
        assert_eq!(mgr.list().len(), 1);
    }

    #[tokio::test]
    async fn cluster_download_pause_wins_over_inflight_watcher_and_worker_start(){
        let dir=tempfile::tempdir().unwrap();let mgr=manager(dir.path(),Arc::new(StdMutex::new(Vec::new())));let path=dir.path().join("owned.gguf");fs::write(&path,b"partial").unwrap();let job=mgr.add_unwatched("Synthetic",&path,None);
        for state in [DlState::Offline,DlState::DiskFull]{
            let control=mgr.control(&job.id);control.pause.store(false,Ordering::SeqCst);mgr.set_state(&job.id,state);
            let (entered,started)=tokio::sync::oneshot::channel();let (release,finish)=tokio::sync::oneshot::channel();let watcher=mgr.clone();let id=job.id.clone();
            let task=tokio::spawn(async move{watcher.resume_watched(&id,state,async{entered.send(()).unwrap();finish.await.unwrap();true}).await});
            started.await.unwrap();mgr.pause_owned(&job.id);release.send(()).unwrap();assert!(!task.await.unwrap());assert_eq!(mgr.get(&job.id).unwrap().state,DlState::Paused);
            // A worker already scheduled before pause cannot clear that pause.
            mgr.run(&job.id).await;assert_eq!(mgr.get(&job.id).unwrap().state,DlState::Paused);
        }
        assert_eq!(fs::read(path).unwrap(),b"partial");assert!(mgr.net.journal().read_all().is_empty());
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn cluster_download_events_resume_and_hash_gate() {
        let payload:Vec<u8>=(0..200_000u32).map(|i|(i%251)as u8).collect();let server=serve(payload.clone()).await;server.cfg.lock().unwrap().drop_after=Some(80_000);
        let dir=tempfile::tempdir().unwrap();let mgr=manager(dir.path(),Arc::new(StdMutex::new(Vec::new())));let mut changes=mgr.subscribe();let job=mgr.start(req(&server.url,Some(sha_of(&payload)),payload.len()as u64));
        let failed=tokio::time::timeout(Duration::from_secs(5),async {loop{let next=changes.recv().await.unwrap();if next.id==job.id&&matches!(next.state,DlState::Failed|DlState::Offline){break next;}}}).await.unwrap();
        assert!(failed.bytes_done>0);assert_eq!(fs::metadata(&failed.part_path).unwrap().len(),failed.bytes_done);
        // Owned cancellation must stop even a watcher/queued job immediately.
        for state in [DlState::Offline,DlState::DiskFull,DlState::Queued]{mgr.set_state(&job.id,state);mgr.pause_owned(&job.id);assert_eq!(mgr.get(&job.id).unwrap().state,DlState::Paused);}
        server.cfg.lock().unwrap().drop_after=None;mgr.resume(&job.id);
        let mut checked=false;
        let ready=tokio::time::timeout(Duration::from_secs(5),async{loop{let next=changes.recv().await.unwrap();if next.id!=job.id{continue;}if next.state==DlState::Checking{checked=true;}if next.state==DlState::Ready{break next;}}}).await.unwrap();
        assert!(checked);assert!(ready.resumable);assert_eq!(ready.check.unwrap().verdict,Verdict::Matched);assert_eq!(fs::read(ready.final_path).unwrap(),payload);
        let persisted:Persisted=serde_json::from_slice(&fs::read(dir.path().join("downloads.json")).unwrap()).unwrap();assert_eq!(persisted.jobs[0].state,DlState::Ready);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn full_download_is_checked_then_ready() {
        let payload: Vec<u8> = (0..300_000u32).map(|i| (i % 251) as u8).collect();
        let srv = serve(payload.clone()).await;
        let t = tempfile::tempdir().unwrap();
        let events = Arc::new(StdMutex::new(Vec::new()));
        let mgr = manager(t.path(), events.clone());
        let mut changes = mgr.subscribe();
        let job = mgr.start(req(&srv.url, Some(sha_of(&payload)), payload.len() as u64));
        // The state is committed before emission. Observe the terminal event
        // before asserting the complete event trail, rather than racing get().
        let done = tokio::time::timeout(Duration::from_secs(12), async {
            loop {
                let next = changes.recv().await.unwrap();
                if next.id == job.id && matches!(next.state, DlState::Ready | DlState::Mismatch | DlState::CheckFailed | DlState::Failed) { break next; }
            }
        }).await.unwrap();
        assert_eq!(done.state, DlState::Ready);
        assert_eq!(done.check.as_ref().unwrap().verdict, Verdict::Matched);
        assert_eq!(done.bytes_done, payload.len() as u64);
        assert_eq!(fs::read(&done.final_path).unwrap(), payload);
        assert!(!Path::new(&done.part_path).exists());
        let seen: Vec<DlState> = events.lock().unwrap().iter().map(|j| j.state).collect();
        assert!(seen.contains(&DlState::Connecting));
        assert!(seen.contains(&DlState::Getting));
        assert!(seen.contains(&DlState::Checking));
        assert_eq!(*seen.last().unwrap(), DlState::Ready);
        // Persisted truth on disk agrees.
        let p: Persisted = serde_json::from_str(&fs::read_to_string(t.path().join("downloads.json")).unwrap()).unwrap();
        assert_eq!(p.jobs[0].state, DlState::Ready);
        // The egress journal recorded the download.
        assert!(mgr.net.journal().read_all().iter().any(|e| e.kind == EgressKind::Download));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn wrong_fingerprint_is_mismatch_never_ready() {
        let payload = vec![9u8; 50_000];
        let correct = vec![7u8; payload.len()];
        let srv = serve(payload.clone()).await;
        let t = tempfile::tempdir().unwrap();
        let mgr = manager(t.path(), Arc::new(StdMutex::new(Vec::new())));
        let job = mgr.start(req(&srv.url, Some(sha_of(&correct)), payload.len() as u64));
        let done = wait_for(&mgr, &job.id, &[DlState::Ready, DlState::Mismatch, DlState::CheckFailed, DlState::Failed]).await;
        assert_eq!(done.state, DlState::Mismatch);
        assert!(Path::new(&done.part_path).exists(), "bytes kept until the user says delete");
        // S17 -> "Delete it and download again" -> a fresh, correct download.
        srv.cfg.lock().unwrap().payload = correct;
        mgr.restart_fresh(&job.id);
        let again = wait_for(&mgr, &job.id, &[DlState::Ready, DlState::Mismatch, DlState::Failed]).await;
        assert_eq!(again.state, DlState::Ready);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn no_fingerprint_is_check_failed() {
        let payload = vec![1u8; 10_000];
        let srv = serve(payload.clone()).await;
        let t = tempfile::tempdir().unwrap();
        let mgr = manager(t.path(), Arc::new(StdMutex::new(Vec::new())));
        let job = mgr.start(req(&srv.url, None, payload.len() as u64));
        let done = wait_for(&mgr, &job.id, &[DlState::Ready, DlState::Mismatch, DlState::CheckFailed]).await;
        assert_eq!(done.state, DlState::CheckFailed);
        assert!(done.check.is_none() || done.check.as_ref().unwrap().verdict == Verdict::Failed);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn dropped_connection_fails_keeps_bytes_and_resumes_with_range() {
        let payload: Vec<u8> = (0..200_000u32).map(|i| (i * 7 % 256) as u8).collect();
        let srv = serve(payload.clone()).await;
        srv.cfg.lock().unwrap().drop_after = Some(80_000);
        let t = tempfile::tempdir().unwrap();
        let mgr = manager(t.path(), Arc::new(StdMutex::new(Vec::new())));
        let job = mgr.start(req(&srv.url, Some(sha_of(&payload)), payload.len() as u64));
        let failed = wait_for(&mgr, &job.id, &[DlState::Failed, DlState::Ready, DlState::Offline]).await;
        assert_eq!(failed.state, DlState::Failed);
        assert_eq!(failed.strikes, 1);
        assert!(failed.bytes_done > 0 && failed.bytes_done < payload.len() as u64);
        assert!(failed.bytes_verified_on_disk);
        assert_eq!(fs::metadata(&failed.part_path).unwrap().len(), failed.bytes_done, "bytes on disk are the truth");
        // Try again: the server now serves the rest via Range.
        srv.cfg.lock().unwrap().drop_after = None;
        mgr.resume(&job.id);
        let done = wait_for(&mgr, &job.id, &[DlState::Ready, DlState::Mismatch, DlState::Failed]).await;
        assert_eq!(done.state, DlState::Ready);
        assert!(done.resumable, "server honored Range");
        assert_eq!(fs::read(&done.final_path).unwrap(), payload);
    }

    /// xl-enable (founder 2026-11-05: files over 32 GiB may go live). The old
    /// 12 h request lifetime would cut a 110 GB download on a 2.5 MB/s link;
    /// downloads now have no total lifetime (STALL_AFTER/reconnect_after bound a
    /// silent body), so a long, slow body finishes in its first request.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_long_slow_body_finishes_in_one_request_without_a_lifetime_cut() {
        let payload: Vec<u8> = (0..60_000u32).map(|i| (i * 13 % 251) as u8).collect();
        let srv = serve(payload.clone()).await;
        srv.cfg.lock().unwrap().trickle = Some((10_000, Duration::from_millis(1000)));
        let t = tempfile::tempdir().unwrap();
        let events = Arc::new(StdMutex::new(Vec::new()));
        let mgr = manager(t.path(), events.clone());
        let job = mgr.start(req(&srv.url, Some(sha_of(&payload)), payload.len() as u64));
        let done = wait_for(&mgr, &job.id, &[DlState::Ready, DlState::Mismatch, DlState::Failed, DlState::Offline]).await;
        assert_eq!(done.state, DlState::Ready);
        assert_eq!(done.strikes, 0);
        assert_eq!(fs::read(&done.final_path).unwrap(), payload);
        assert!(!events.lock().unwrap().iter().any(|j| matches!(j.state, DlState::Interrupted | DlState::Failed | DlState::Offline)));
        assert_eq!(srv.cfg.lock().unwrap().range_starts, vec![None], "one whole-file request, no continuation");
    }

    #[test]
    fn xl_sizes_fit_the_download_cap_and_four_gb_free_space_edges() {
        let xl: u64 = 110_595_290_816; // largest stored XL GGUF (DeepSeek-V4.1-Flash Engram IQ4_NL)
        let giant: u64 = 464_600_000_000; // antirez/deepseek-v4-gguf class
        assert!(xl <= MAX_DOWNLOAD_BYTES && giant <= MAX_DOWNLOAD_BYTES);
        let four_gb: u64 = 4_000_000_000;
        assert!(!crate::disk::preflight_ok(xl, four_gb), "fresh XL start on a 4 GB-free disk is refused");
        // Resume with 3.5 GB left: 3.85 GB needed fits in 4 GB free.
        assert!(crate::disk::preflight_ok(3_500_000_000, four_gb));
        // 3.7 GB left: 4.07 GB needed does not.
        assert!(!crate::disk::preflight_ok(3_700_000_000, four_gb));
        assert!(crate::disk::preflight_ok(xl, xl + xl / 10));
        assert!(!crate::disk::preflight_ok(xl, xl + xl / 10 - 1));
        assert!(crate::disk::preflight_ok(giant, u64::MAX));
    }

    /// Ship audit 2026-09-30: the live verified lane answers 416 to every
    /// Range. A paused/broken download then hashed its PARTIAL file and showed
    /// "This file isn't the one we expected. Don't use it." Now a 416 on a
    /// partial part starts over from zero and ends Ready, never Mismatch.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_server_that_refuses_range_restarts_from_zero_instead_of_a_false_mismatch() {
        let payload: Vec<u8> = (0..200_000u32).map(|i| (i * 13 % 251) as u8).collect();
        let srv = serve(payload.clone()).await;
        srv.cfg.lock().unwrap().drop_after = Some(80_000);
        srv.cfg.lock().unwrap().refuse_range = true;
        let t = tempfile::tempdir().unwrap();
        let mgr = manager(t.path(), Arc::new(StdMutex::new(Vec::new())));
        let job = mgr.start(req(&srv.url, Some(sha_of(&payload)), payload.len() as u64));
        let failed = wait_for(&mgr, &job.id, &[DlState::Failed, DlState::Ready, DlState::Offline]).await;
        assert_eq!(failed.state, DlState::Failed);
        srv.cfg.lock().unwrap().drop_after = None;
        mgr.resume(&job.id);
        let done = wait_for(&mgr, &job.id, &[DlState::Ready, DlState::Mismatch, DlState::Failed]).await;
        assert_eq!(done.state, DlState::Ready, "a refused Range is not a fingerprint mismatch");
        assert_eq!(fs::read(&done.final_path).unwrap(), payload);
    }

    #[test]
    fn transient_start_retry_is_bounded_and_honours_retry_after() {
        assert_eq!(start_retry_delay(0, None), Some(2));
        assert_eq!(start_retry_delay(1, None), Some(5));
        assert_eq!(start_retry_delay(2, None), Some(10));
        assert_eq!(start_retry_delay(3, None), None, "three retries, then the honest failure");
        assert_eq!(start_retry_delay(0, Some("7")), Some(7), "never earlier than the server asked");
        assert_eq!(start_retry_delay(0, Some("60")), Some(60), "a full API rate window must be honored");
        let date = httpdate::fmt_http_date(std::time::SystemTime::now() + Duration::from_secs(90));
        assert!(start_retry_delay(0, Some(&date)).unwrap() >= 89, "HTTP-date Retry-After must not retry early");
        assert_eq!(start_retry_delay(2, Some("3")), Some(10));
        assert_eq!(start_retry_delay(0, Some("Wed, 21 Oct 2026 07:28:00 GMT")), Some(2));
        assert_eq!(start_retry_delay(0, Some("121")), None, "a long server wait is not transient");
        assert!([429, 500, 502, 503, 504].iter().all(|c| transient_start_status(*c)));
        assert!([400, 401, 403, 404, 410, 416].iter().all(|c| !transient_start_status(*c)));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn download_429_retries_then_preserves_response_host_and_resume_bytes() {
        let payload = vec![7u8; 40_000];
        let server = serve(payload.clone()).await;
        server.cfg.lock().unwrap().status_once = vec![429, 429];
        let dir = tempfile::tempdir().unwrap();
        let mgr = manager(dir.path(), Arc::new(StdMutex::new(Vec::new())));
        let started = mgr.start(req(&server.url, Some(sha_of(&payload)), payload.len() as u64));
        let ready = wait_for(&mgr, &started.id, &[DlState::Ready, DlState::Failed]).await;
        assert_eq!(ready.state, DlState::Ready);
        assert_eq!(server.cfg.lock().unwrap().requests, 3);
        assert_eq!(fs::read(&ready.final_path).unwrap(), payload);
        server.cfg.lock().unwrap().drop_after = Some(8192);
        let mut next = req(&server.url, Some(sha_of(&payload)), payload.len() as u64);
        next.file_name = "resume-429.gguf".into();
        let second = mgr.start(next);
        let partial = wait_for(&mgr, &second.id, &[DlState::Failed]).await;
        assert!(partial.bytes_done > 0);
        let saved_bytes = fs::read(&partial.part_path).unwrap();
        server.cfg.lock().unwrap().status_override = Some(429);
        mgr.resume(&second.id);
        let failed = wait_for(&mgr, &second.id, &[DlState::Failed, DlState::Ready]).await;
        assert_eq!(failed.state, DlState::Failed);
        assert!(failed.fail_reason.unwrap().contains("server answered 429 from 127.0.0.1"));
        assert_eq!(failed.bytes_done, partial.bytes_done);
        assert_eq!(fs::read(&failed.part_path).unwrap(), saved_bytes, "oversized HTTP error pages are not oversized model payloads");
        assert_eq!(server.cfg.lock().unwrap().requests, 8, "three retries, then one honest refusal preserves the partial file");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_one_off_503_at_download_start_is_retried_without_a_strike() {
        let payload = vec![4u8; 40_000];
        let srv = serve(payload.clone()).await;
        srv.cfg.lock().unwrap().status_once = vec![503, 502];
        let t = tempfile::tempdir().unwrap();
        let mgr = manager(t.path(), Arc::new(StdMutex::new(Vec::new())));
        let job = mgr.start(req(&srv.url, Some(sha_of(&payload)), payload.len() as u64));
        let done = wait_for(&mgr, &job.id, &[DlState::Ready, DlState::Failed]).await;
        assert_eq!(done.state, DlState::Ready);
        assert_eq!(done.strikes, 0);
        assert_eq!(done.fail_reason, None);
        assert_eq!(srv.cfg.lock().unwrap().requests, 3);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_client_error_at_download_start_is_not_retried() {
        let payload = vec![5u8; 40_000];
        let srv = serve(payload.clone()).await;
        srv.cfg.lock().unwrap().status_once = vec![404];
        let t = tempfile::tempdir().unwrap();
        let mgr = manager(t.path(), Arc::new(StdMutex::new(Vec::new())));
        let job = mgr.start(req(&srv.url, Some(sha_of(&payload)), payload.len() as u64));
        let failed = wait_for(&mgr, &job.id, &[DlState::Ready, DlState::Failed]).await;
        assert_eq!(failed.state, DlState::Failed);
        assert_eq!(failed.fail_reason.as_deref(), Some("server answered 404"));
        assert_eq!(srv.cfg.lock().unwrap().requests, 1);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn three_strikes_count_and_server_error_is_named() {
        let payload = vec![2u8; 40_000];
        let srv = serve(payload.clone()).await;
        srv.cfg.lock().unwrap().status_override = Some(503);
        let t = tempfile::tempdir().unwrap();
        let mgr = manager(t.path(), Arc::new(StdMutex::new(Vec::new())));
        let job = mgr.start(req(&srv.url, Some(sha_of(&payload)), payload.len() as u64));
        for n in 1..=3u32 {
            let f = wait_for(&mgr, &job.id, &[DlState::Failed]).await;
            assert_eq!(f.strikes, n);
            assert!(f.fail_reason.as_deref().unwrap().starts_with("server answered 503 from 127.0.0.1"));
            if n < 3 {
                mgr.resume(&job.id);
                wait_for(&mgr, &job.id, &[DlState::Connecting, DlState::Failed]).await;
            }
        }
        let d = mgr.diagnose(&job.id).await.unwrap();
        assert!(d.server_reachable);
        assert!(!d.partial_on_disk);
        // Each strike is the initial request plus three bounded retries.
        assert!(srv.cfg.lock().unwrap().requests >= 12);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn cancel_keeps_bytes_and_delete_removes_them() {
        let payload = vec![5u8; 2_000_000];
        let srv = serve(payload.clone()).await;
        let t = tempfile::tempdir().unwrap();
        let mgr = manager(t.path(), Arc::new(StdMutex::new(Vec::new())));
        let job = mgr.start(req(&srv.url, Some(sha_of(&payload)), payload.len() as u64));
        mgr.cancel(&job.id);
        let c = wait_for(&mgr, &job.id, &[DlState::Cancelled, DlState::Ready]).await;
        if c.state == DlState::Cancelled {
            assert!(Path::new(&c.part_path).exists() || c.bytes_done == 0);
        }
        assert!(mgr.delete(&job.id));
        assert!(mgr.get(&job.id).is_none());
        assert!(!Path::new(&c.part_path).exists());
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn second_download_queues_behind_the_first_then_starts() {
        let payload = vec![3u8; 30_000];
        let srv = serve(payload.clone()).await;
        let t = tempfile::tempdir().unwrap();
        let mgr = manager(t.path(), Arc::new(StdMutex::new(Vec::new())));
        let a = mgr.start(req(&srv.url, Some(sha_of(&payload)), payload.len() as u64));
        let mut rb = req(&srv.url, Some(sha_of(&payload)), payload.len() as u64);
        rb.file_name = "second.gguf".into();
        rb.name = "Mistral 7B".into();
        let b = mgr.start(rb);
        assert!(b.state == DlState::Queued || a.state != DlState::Connecting);
        if b.state == DlState::Queued {
            assert_eq!(b.queued_behind.as_deref(), Some("Harbor Chat 8B"));
        }
        wait_for(&mgr, &a.id, &[DlState::Ready]).await;
        let bd = wait_for(&mgr, &b.id, &[DlState::Ready, DlState::Failed, DlState::Mismatch]).await;
        assert_eq!(bd.state, DlState::Ready);
        assert!(bd.queued_behind.is_none());
    }

    #[test]
    fn pausing_a_queued_download_persists_before_its_turn() {
        let t = tempfile::tempdir().unwrap();
        let models = t.path().join("models");
        fs::create_dir_all(&models).unwrap();
        let part = models.join("queued.gguf.part");
        let saved_bytes = b"saved partial bytes";
        fs::write(&part, saved_bytes).unwrap();
        let events = Arc::new(StdMutex::new(Vec::new()));
        let mgr = manager(t.path(), events.clone());
        let job = mgr.add_unwatched("Queued model", &part, None);
        mgr.update(&job.id, true, |j| {
            j.state = DlState::Queued;
            j.managed = true;
            j.part_path = part.to_string_lossy().into();
            j.final_path = models.join("queued.gguf").to_string_lossy().into();
            j.expected_sha256 = Some("a".repeat(64));
            j.etag = Some("\"saved-generation\"".into());
            j.queued_behind = Some("Earlier model".into());
        });

        mgr.pause(&job.id);

        let paused = mgr.get(&job.id).unwrap();
        assert_eq!(paused.state, DlState::Paused);
        assert_eq!(paused.bytes_done, saved_bytes.len() as u64);
        assert!(paused.bytes_verified_on_disk);
        assert_eq!(fs::read(&part).unwrap(), saved_bytes.to_vec());
        assert_eq!(events.lock().unwrap().last().unwrap().state, DlState::Paused);
        let reopened = manager(t.path(), Arc::new(StdMutex::new(Vec::new())));
        let saved = reopened.get(&job.id).unwrap();
        assert_eq!(saved.state, DlState::Paused);
        assert_eq!(saved.expected_sha256, paused.expected_sha256);
        assert_eq!(saved.etag, paused.etag);
        // Releasing the previous slot must not start a paused queued request.
        mgr.advance_queue();
        assert_eq!(mgr.get(&job.id).unwrap().state, DlState::Paused);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn relaunch_keeps_interrupted_and_queued_downloads_paused_until_consent() {
        let payload: Vec<u8> = (0..120_000u32).map(|i| (i % 13) as u8).collect();
        let srv = serve(payload.clone()).await;
        let t = tempfile::tempdir().unwrap();
        // Simulate an app that died mid-download: a Getting job with a partial file.
        let models = t.path().join("models");
        fs::create_dir_all(&models).unwrap();
        let part = models.join("harbor.gguf.part");
        fs::write(&part, &payload[..50_000]).unwrap();
        let job = Job {
            id: "dl-x".into(), program_id: "p".into(), name: "Harbor Chat 8B".into(), file_name: "harbor.gguf".into(), url: srv.url.clone(),
            expected_sha256: Some(sha_of(&payload)), state: DlState::Getting, bytes_done: 50_000, bytes_total: Some(payload.len() as u64),
            speed_bps: 0, eta_seconds: None, eta_withheld: false, resumable: true, bytes_verified_on_disk: true, strikes: 0, resumed_at_pct: None,
            queued_behind: None, fail_reason: None, check_progress: 0.0, check: None, handoff: false, new_version: false, etag: Some("\"v1\"".into()),
            part_path: part.to_string_lossy().to_string(), final_path: models.join("harbor.gguf").to_string_lossy().to_string(), cleared_bytes: None, library_model_id: None, managed: true,
            created_at: now_rfc3339(), updated_at: now_rfc3339(), license_label: None, scan_flagged: false,
        };
        let queued = Job { id: "dl-queued".into(), state: DlState::Queued, bytes_done: 0,
            bytes_verified_on_disk: false, part_path: models.join("queued.gguf.part").to_string_lossy().into(),
            final_path: models.join("queued.gguf").to_string_lossy().into(), ..job.clone() };
        write_atomic(&t.path().join("downloads.json"), &Persisted { schema_version: 1, jobs: vec![job, queued] }).unwrap();
        let events = Arc::new(StdMutex::new(Vec::new()));
        let mgr = manager(t.path(), events.clone());
        mgr.restore_on_launch();
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(mgr.get("dl-x").unwrap().state, DlState::Paused);
        assert_eq!(mgr.get("dl-queued").unwrap().state, DlState::Paused);
        assert_eq!(fs::read(&part).unwrap(), payload[..50_000]);
        mgr.resume("dl-x");
        let done = wait_for(&mgr, "dl-x", &[DlState::Ready, DlState::Failed, DlState::Mismatch]).await;
        assert_eq!(done.state, DlState::Ready);
        assert_eq!(mgr.get("dl-queued").unwrap().state, DlState::Paused);
        assert_eq!(fs::read(&done.final_path).unwrap(), payload);
        let seen: Vec<DlState> = events.lock().unwrap().iter().map(|j| j.state).collect();
        assert_eq!(seen[0], DlState::Paused);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn relaunch_finishes_local_checks_without_starting_saved_queued_transfers() {
        let payload = b"small completed local check";
        let server = serve(payload.to_vec()).await;
        let dir = tempfile::tempdir().unwrap();
        let seed = manager(dir.path(), Arc::new(StdMutex::new(Vec::new())));
        fs::create_dir_all(seed.models_dir()).unwrap();
        let final_path = seed.models_dir().join("checked.gguf");
        fs::write(&final_path, payload).unwrap();
        let mut checking = seed.add_unwatched("Local check", &final_path, None);
        checking.id = "dl-checking".into();
        checking.state = DlState::Checking;
        checking.managed = true;
        checking.expected_sha256 = Some(sha_of(payload));
        checking.bytes_total = Some(payload.len() as u64);
        checking.part_path = seed.models_dir().join("checked.gguf.part").to_string_lossy().into();
        let queued = Job {
            id: "dl-queued".into(), program_id: "queued".into(), state: DlState::Queued,
            file_name: "queued.gguf".into(), url: server.url.clone(), bytes_done: 0,
            bytes_verified_on_disk: false,
            part_path: seed.models_dir().join("queued.gguf.part").to_string_lossy().into(),
            final_path: seed.models_dir().join("queued.gguf").to_string_lossy().into(),
            ..checking.clone()
        };
        write_atomic(&dir.path().join("downloads.json"), &Persisted {
            schema_version: 1, jobs: vec![checking, queued.clone()],
        }).unwrap();
        let holder = Arc::new(StdMutex::new(None::<DownloadManager>));
        let observed = Arc::new(StdMutex::new(Vec::new()));
        let (callback_holder, callback_observed) = (holder.clone(), observed.clone());
        let mgr = DownloadManager::new(
            Net::new(Journal::new(dir.path().join("egress.jsonl"))),
            dir.path().join("downloads.json"), seed.models_dir(),
            Arc::new(move |job| {
                if job.id == "dl-checking" && job.state == DlState::Checking {
                    let mgr = callback_holder.lock().unwrap().as_ref().unwrap().clone();
                    callback_observed.lock().unwrap().push(mgr.get("dl-queued").unwrap().state);
                }
            }),
        );
        *holder.lock().unwrap() = Some(mgr.clone());
        mgr.restore_on_launch();
        let checked = wait_for(&mgr, "dl-checking", &[DlState::Ready, DlState::Failed, DlState::CheckFailed]).await;
        assert_eq!(checked.state, DlState::Ready);
        // The first Checking publication is a deterministic interleaving point:
        // a completion/advance is safe even before restore_on_launch returns.
        let states = observed.lock().unwrap().clone();
        assert!(!states.is_empty());
        assert!(states.iter().all(|state| *state == DlState::Paused));
        assert_eq!(mgr.get("dl-queued").unwrap().state, DlState::Paused);
        // A queue worker scheduled before normalization must also obey consent.
        mgr.run("dl-queued").await;
        assert_eq!(server.cfg.lock().unwrap().requests, 0);
        assert!(mgr.net.journal().read_all().is_empty());
        assert!(!Path::new(&queued.part_path).exists());
        assert_eq!(fs::read(final_path).unwrap(), payload);
        *holder.lock().unwrap() = None;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn validator_change_on_resume_is_hash_resume_and_clears() {
        let payload = vec![4u8; 60_000];
        let srv = serve(payload.clone()).await;
        srv.cfg.lock().unwrap().honor_range = false; // server answers 200 to a Range request
        srv.cfg.lock().unwrap().etag = "\"v2\"".into();
        let t = tempfile::tempdir().unwrap();
        let models = t.path().join("models");
        fs::create_dir_all(&models).unwrap();
        let part = models.join("harbor.gguf.part");
        fs::write(&part, vec![0u8; 20_000]).unwrap();
        let mut job = Job {
            id: "dl-y".into(), program_id: "p".into(), name: "H".into(), file_name: "harbor.gguf".into(), url: srv.url.clone(),
            expected_sha256: Some(sha_of(&payload)), state: DlState::Paused, bytes_done: 20_000, bytes_total: Some(payload.len() as u64),
            speed_bps: 0, eta_seconds: None, eta_withheld: false, resumable: true, bytes_verified_on_disk: true, strikes: 0, resumed_at_pct: None,
            queued_behind: None, fail_reason: None, check_progress: 0.0, check: None, handoff: false, new_version: false, etag: Some("\"v1\"".into()),
            part_path: part.to_string_lossy().to_string(), final_path: models.join("harbor.gguf").to_string_lossy().to_string(), cleared_bytes: None, library_model_id: None, managed: true,
            created_at: now_rfc3339(), updated_at: now_rfc3339(), license_label: None, scan_flagged: false,
        };
        job.state = DlState::Paused;
        write_atomic(&t.path().join("downloads.json"), &Persisted { schema_version: 1, jobs: vec![job] }).unwrap();
        let mgr = manager(t.path(), Arc::new(StdMutex::new(Vec::new())));
        mgr.resume("dl-y");
        let h = wait_for(&mgr, "dl-y", &[DlState::HashResume, DlState::Ready, DlState::Failed]).await;
        assert_eq!(h.state, DlState::HashResume);
        assert_eq!(h.cleared_bytes, Some(20_000));
        assert!(!part.exists());
        // "Download again" starts fresh and completes.
        mgr.restart_fresh("dl-y");
        let done = wait_for(&mgr, "dl-y", &[DlState::Ready, DlState::Failed, DlState::Mismatch]).await;
        assert_eq!(done.state, DlState::Ready);
    }

    #[test]
    fn eta_is_earned_late_and_withdrawn_on_a_dip() {
        let t0 = Instant::now();
        let mut p = Pace::new(t0, 0);
        // 1 MB/s steady for 14 s: no ETA yet.
        let mut out = PaceOut { speed_bps: 0, eta_seconds: None, withheld: false };
        for s in 1..=14u64 {
            out = p.tick(t0 + Duration::from_secs(s), s * 1_000_000, 100_000_000 - s * 1_000_000);
        }
        assert!(out.eta_seconds.is_none(), "not earned before 15 s");
        out = p.tick(t0 + Duration::from_secs(15), 15_000_000, 85_000_000);
        assert_eq!(out.eta_seconds, Some(85));
        assert!(!out.withheld);
        // Speed collapses to 0.1 MB/s for 20 s (the 5 s window must turn over,
        // then the dip must hold >10 s) → withdrawn.
        let mut b = 15_000_000u64;
        for s in 16..=35u64 {
            b += 100_000;
            out = p.tick(t0 + Duration::from_secs(s), b, 100_000_000 - b);
        }
        assert!(out.withheld);
        assert!(out.eta_seconds.is_none());
        // Back to full speed, steady ≥5 s → returns.
        for s in 36..=50u64 {
            b += 1_000_000;
            out = p.tick(t0 + Duration::from_secs(s), b, 100_000_000 - b);
        }
        assert!(!out.withheld);
        assert!(out.eta_seconds.is_some());
    }

    #[test]
    fn pct_floors_and_needs_a_total() {
        let mut j = Job {
            id: "x".into(), program_id: "p".into(), name: "n".into(), file_name: "f".into(), url: "u".into(), expected_sha256: None,
            state: DlState::Getting, bytes_done: 2_600_000_000, bytes_total: Some(4_200_000_000), speed_bps: 0, eta_seconds: None, eta_withheld: false,
            resumable: false, bytes_verified_on_disk: false, strikes: 0, resumed_at_pct: None, queued_behind: None, fail_reason: None,
            check_progress: 0.0, check: None, handoff: false, new_version: false, etag: None, part_path: "".into(), final_path: "".into(),
            cleared_bytes: None, library_model_id: None, managed: true, created_at: "".into(), updated_at: "".into(), license_label: None, scan_flagged: false,
        };
        assert_eq!(j.pct(), Some(61));
        j.bytes_total = None;
        assert_eq!(j.pct(), None);
    }
}

/// desk-0277 XL proof (run on a build box, not the 16 GB Mac): a multi-GB
/// download over a local Range server survives a forced body stall and a
/// SIGKILLed app process, then finishes with the whole-file SHA check.
/// `cargo test --release --lib xl_resume_proof -- --ignored --nocapture`;
/// HB_XL_PROOF_BYTES sets the size (default 5 GiB, past the u32 offset edge).
#[cfg(all(test, unix))]
mod xl_resume_proof {
    use super::*;
    use std::sync::atomic::{AtomicBool, AtomicU64};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    const BLOCK: usize = 1 << 20;
    const CHILD_ENV: &str = "HB_XL_PROOF_CHILD";
    const TEST_PATH: &str = "download::xl_resume_proof::multi_gb_download_resumes_after_a_forced_stall_and_an_app_kill";

    fn block() -> Vec<u8> {
        let mut x: u64 = 0x9E37_79B9_7F4A_7C15;
        (0..BLOCK).map(|_| { x ^= x << 13; x ^= x >> 7; x ^= x << 17; (x >> 24) as u8 }).collect()
    }

    /// Byte i of the payload is block[i % BLOCK] ^ (i / BLOCK): no 1 MiB repeat.
    fn fill(block: &[u8], offset: u64, out: &mut [u8]) {
        for (k, b) in out.iter_mut().enumerate() {
            let i = offset + k as u64;
            *b = block[(i % BLOCK as u64) as usize] ^ (i / BLOCK as u64) as u8;
        }
    }

    fn payload_sha(block: &[u8], total: u64) -> String {
        use sha2::Digest;
        let mut h = sha2::Sha256::new();
        let mut buf = vec![0u8; BLOCK];
        let mut at = 0u64;
        while at < total {
            let n = (total - at).min(BLOCK as u64) as usize;
            fill(block, at, &mut buf[..n]);
            h.update(&buf[..n]);
            at += n as u64;
        }
        hex::encode(h.finalize())
    }

    struct Fixture {
        total: u64,
        /// One-shot: hold the body silent here for `stall_for`, then drop.
        stall_at: u64,
        stall_for: Duration,
        stalled: AtomicBool,
        /// One-shot: stop here and keep the socket open; the app is killed now.
        kill_at: u64,
        holding: AtomicBool,
        released: AtomicBool,
        range_starts: Mutex<Vec<Option<u64>>>,
        served: AtomicU64,
    }

    async fn serve(fx: Arc<Fixture>) -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/xl.gguf", listener.local_addr().unwrap());
        let block = Arc::new(block());
        tokio::spawn(async move {
            loop {
                let Ok((mut sock, _)) = listener.accept().await else { return };
                let (fx, block) = (fx.clone(), block.clone());
                tokio::spawn(async move {
                    let mut head = Vec::new();
                    let mut buf = [0u8; 4096];
                    while !head.windows(4).any(|w| w == b"\r\n\r\n") {
                        match sock.read(&mut buf).await { Ok(0) | Err(_) => return, Ok(n) => head.extend_from_slice(&buf[..n]) }
                    }
                    let text = String::from_utf8_lossy(&head).to_ascii_lowercase();
                    if !text.starts_with("get /xl.gguf ") {
                        let _ = sock.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok").await;
                        return;
                    }
                    // While the killed app's socket is held, a racing reconnect waits.
                    while fx.holding.load(Ordering::SeqCst) && !fx.released.load(Ordering::SeqCst) {
                        tokio::time::sleep(Duration::from_millis(50)).await;
                    }
                    let start = text.lines().find_map(|l| l.strip_prefix("range: bytes="))
                        .and_then(|r| r.trim().trim_end_matches('-').parse::<u64>().ok());
                    fx.range_starts.lock().unwrap().push(start);
                    let from = start.unwrap_or(0);
                    let mut out = if start.is_some() {
                        format!("HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {from}-{}/{}\r\n", fx.total - 1, fx.total)
                    } else { "HTTP/1.1 200 OK\r\n".to_string() };
                    out.push_str(&format!("Content-Length: {}\r\nAccept-Ranges: bytes\r\nETag: \"xl1\"\r\nConnection: close\r\n\r\n", fx.total - from));
                    if sock.write_all(out.as_bytes()).await.is_err() { return; }
                    let mut chunk = vec![0u8; 256 * 1024];
                    let mut at = from;
                    while at < fx.total {
                        let mut end = (at + chunk.len() as u64).min(fx.total);
                        let stall = !fx.stalled.load(Ordering::SeqCst) && at <= fx.stall_at && fx.stall_at < end;
                        let kill = !fx.holding.load(Ordering::SeqCst) && at <= fx.kill_at && fx.kill_at < end;
                        if stall { end = fx.stall_at; }
                        if kill { end = fx.kill_at; }
                        let n = (end - at) as usize;
                        fill(&block, at, &mut chunk[..n]);
                        if sock.write_all(&chunk[..n]).await.is_err() { return; }
                        at = end;
                        fx.served.fetch_add(n as u64, Ordering::SeqCst);
                        if stall {
                            let _ = sock.flush().await;
                            fx.stalled.store(true, Ordering::SeqCst);
                            tokio::time::sleep(fx.stall_for).await;
                            return; // silent, then gone
                        }
                        if kill {
                            let _ = sock.flush().await;
                            fx.holding.store(true, Ordering::SeqCst);
                            let _keep = sock;
                            return std::future::pending::<()>().await;
                        }
                    }
                    let _ = sock.flush().await;
                });
            }
        });
        url
    }

    fn manager(dir: &Path) -> DownloadManager {
        let mut m = DownloadManager::new(Net::new(crate::egress::Journal::new(dir.join("egress.jsonl"))),
            dir.join("downloads.json"), dir.join("models"), Arc::new(|_| {}));
        m.reconnect_after = Duration::from_secs(1);
        m
    }

    fn start_request(url: &str, sha: &str, total: u64) -> StartRequest {
        StartRequest { program_id: "xl-proof".into(), name: "XL proof".into(), file_name: "xl.gguf".into(), url: url.into(),
            expected_sha256: Some(sha.into()), expected_size: Some(total), handoff: false, new_version: false, license_label: None, scan_flagged: false }
    }

    /// The "app": starts the download and runs until the parent SIGKILLs it.
    fn child() {
        let dir = PathBuf::from(std::env::var("HB_XL_PROOF_DIR").unwrap());
        let total: u64 = std::env::var("HB_XL_PROOF_TOTAL").unwrap().parse().unwrap();
        let (url, sha) = (std::env::var("HB_XL_PROOF_URL").unwrap(), std::env::var("HB_XL_PROOF_SHA").unwrap());
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let mgr = manager(&dir);
            let job = mgr.start(start_request(&url, &sha, total));
            let mut last = None;
            loop {
                let j = mgr.get(&job.id).unwrap();
                if last != Some(j.state) { eprintln!("child state={:?} bytes={}", j.state, j.bytes_done); last = Some(j.state); }
                assert!(!matches!(j.state, DlState::Failed | DlState::Mismatch | DlState::Ready), "child ended early: {j:?}");
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        });
    }

    #[test]
    #[ignore = "multi-GB proof; run on a build box"]
    fn multi_gb_download_resumes_after_a_forced_stall_and_an_app_kill() {
        if std::env::var_os(CHILD_ENV).is_some() { return child(); }
        let total: u64 = std::env::var("HB_XL_PROOF_BYTES").ok().and_then(|v| v.parse().ok()).unwrap_or(5 << 30);
        let t0 = Instant::now();
        let sha = payload_sha(&block(), total);
        eprintln!("payload {total} bytes sha256 {sha} ({:.1}s)", t0.elapsed().as_secs_f64());
        let fx = Arc::new(Fixture {
            total, stall_at: total * 2 / 5 + 12_345, stall_for: Duration::from_secs(4), stalled: AtomicBool::new(false),
            kill_at: total * 17 / 20 + 6_789, holding: AtomicBool::new(false), released: AtomicBool::new(false),
            range_starts: Mutex::new(Vec::new()), served: AtomicU64::new(0),
        });
        let rt = tokio::runtime::Runtime::new().unwrap();
        let url = rt.block_on(serve(fx.clone()));
        let dir = tempfile::tempdir().unwrap();

        // 1. The app process downloads, stalls once (reconnects with Range), and is killed.
        let mut app = std::process::Command::new(std::env::current_exe().unwrap())
            .args([TEST_PATH, "--exact", "--ignored", "--nocapture", "--test-threads=1"])
            .env(CHILD_ENV, "1").env("HB_XL_PROOF_DIR", dir.path()).env("HB_XL_PROOF_TOTAL", total.to_string())
            .env("HB_XL_PROOF_URL", &url).env("HB_XL_PROOF_SHA", &sha)
            .spawn().unwrap();
        let deadline = Instant::now() + Duration::from_secs(1800);
        while !fx.holding.load(Ordering::SeqCst) {
            assert!(app.try_wait().unwrap().is_none(), "app exited before the kill point");
            assert!(Instant::now() < deadline, "never reached the kill point");
            std::thread::sleep(Duration::from_millis(20));
        }
        std::thread::sleep(Duration::from_millis(1500)); // let it drain the socket and save
        app.kill().unwrap(); // SIGKILL: no pause, no final save
        let status = app.wait().unwrap();
        eprintln!("app killed ({status}) at {:.1}s", t0.elapsed().as_secs_f64());
        let after_kill = fx.range_starts.lock().unwrap().clone();
        assert_eq!(after_kill.len(), 2, "whole file, then one Range reconnect after the stall: {after_kill:?}");
        assert_eq!(after_kill[0], None);
        let reconnect = after_kill[1].expect("the stall reconnect asked for Range");
        assert!(reconnect > 0 && reconnect <= fx.stall_at, "reconnect resumed from saved bytes: {reconnect}");
        let part = fs::read_dir(dir.path().join("models")).unwrap().filter_map(|e| e.ok().map(|e| e.path()))
            .find(|p| p.to_string_lossy().ends_with(PART_SUFFIX)).expect("partial file kept");
        let on_disk = fs::metadata(&part).unwrap().len();
        assert!(on_disk > fx.stall_at && on_disk <= fx.kill_at, "partial bytes past the stall survive the kill: {on_disk}");
        assert!(on_disk > u32::MAX as u64 || total <= u32::MAX as u64, "restart offset is past 4 GiB");
        fx.released.store(true, Ordering::SeqCst);

        // 2. Relaunch: restore waits for Resume, then continues with Range to Ready.
        rt.block_on(async {
            let mgr = manager(dir.path());
            mgr.restore_on_launch();
            let job = mgr.list().into_iter().next().expect("saved job survives the kill");
            assert_eq!(job.state, DlState::Paused, "relaunch never starts a transfer by itself");
            assert_eq!(job.bytes_done, on_disk, "bytes on disk are the truth");
            mgr.resume(&job.id);
            let deadline = Instant::now() + Duration::from_secs(1800);
            let done = loop {
                let j = mgr.get(&job.id).unwrap();
                if matches!(j.state, DlState::Ready | DlState::Failed | DlState::Mismatch | DlState::CheckFailed) { break j; }
                assert!(Instant::now() < deadline, "never finished: {j:?}");
                tokio::time::sleep(Duration::from_millis(100)).await;
            };
            assert_eq!(done.state, DlState::Ready, "{done:?}");
            assert_eq!(done.strikes, 0);
            assert_eq!(fs::metadata(&done.final_path).unwrap().len(), total);
            assert!(matches!(done.check.as_ref().map(|c| &c.verdict), Some(Verdict::Matched)), "whole-file SHA matched");
        });
        let starts = fx.range_starts.lock().unwrap().clone();
        assert_eq!(starts, vec![None, Some(reconnect), Some(on_disk)], "relaunch resumed exactly at the bytes on disk");
        eprintln!("PASS total={total} stall_reconnect={reconnect} kill_resume={on_disk} sha={sha} served={} in {:.1}s",
            fx.served.load(Ordering::SeqCst), t0.elapsed().as_secs_f64());
    }
}

#[cfg(test)]
mod review_bug_tests {
    use super::*;
    #[tokio::test]
    async fn b3_22_cancel_settles_non_active_download_and_keeps_partial_bytes() {
        let temp = tempfile::tempdir().unwrap();
        let manager = DownloadManager::new(Net::new(crate::egress::Journal::new(temp.path().join("egress.jsonl"))), temp.path().join("downloads.json"), temp.path().join("models"), Arc::new(|_| {}));
        let file = temp.path().join("partial.gguf"); fs::write(&file, b"saved bytes").unwrap();
        let job = manager.add_unwatched("Test", &file, None);
        for state in [DlState::Paused, DlState::Offline, DlState::DiskFull, DlState::Failed] {
            manager.control(&job.id).cancel.store(false, Ordering::SeqCst);
            manager.set_state(&job.id, state); manager.cancel(&job.id);
            assert_eq!(manager.get(&job.id).unwrap().state, DlState::Cancelled);
            assert_eq!(fs::read(&file).unwrap(), b"saved bytes");
        }
    }
    #[tokio::test]
    async fn b3_24_stalled_body_reconnects_with_range_and_keeps_its_bytes() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use std::sync::atomic::AtomicUsize;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/file.gguf", listener.local_addr().unwrap());
        let requests = Arc::new(Mutex::new(Vec::new()));
        let seen = requests.clone(); let count = Arc::new(AtomicUsize::new(0));
        let server = tokio::spawn(async move {
            loop {
                let (mut socket, _) = listener.accept().await.unwrap();
                let seen = seen.clone(); let count = count.clone();
                tokio::spawn(async move {
                    let mut bytes = Vec::new(); let mut buffer = [0; 4096];
                    while !bytes.windows(4).any(|end| end == b"\r\n\r\n") {
                        let n = socket.read(&mut buffer).await.unwrap(); if n == 0 { return; } bytes.extend_from_slice(&buffer[..n]);
                    }
                    let request = String::from_utf8(bytes).unwrap().to_lowercase();
                    if !request.starts_with("get /file.gguf ") { socket.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await.unwrap(); return; }
                    seen.lock().unwrap().push(request);
                    if count.fetch_add(1, Ordering::SeqCst) == 0 {
                        socket.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nAccept-Ranges: bytes\r\nETag: \"v1\"\r\n\r\na").await.unwrap();
                        // Keep the connection open forever, without delivering its tail.
                        let _socket = socket; std::future::pending::<()>().await;
                    } else {
                        socket.write_all(b"HTTP/1.1 206 OK\r\nContent-Length: 1\r\nContent-Range: bytes 1-1/2\r\nAccept-Ranges: bytes\r\nETag: \"v1\"\r\nConnection: close\r\n\r\nb").await.unwrap();
                    }
                });
            }
        });
        let temp = tempfile::tempdir().unwrap();
        let mut manager = DownloadManager::new(Net::new(crate::egress::Journal::new(temp.path().join("egress.jsonl"))), temp.path().join("downloads.json"), temp.path().join("models"), Arc::new(|_| {}));
        manager.reconnect_after = Duration::from_millis(100);
        use sha2::{Digest, Sha256};
        let job = manager.start(StartRequest { program_id: "stall-fixture".into(), name: "Test".into(), file_name: "model.gguf".into(), url,
            expected_sha256: Some(hex::encode(Sha256::digest(b"ab"))), expected_size: Some(2), new_version: false, license_label: None, scan_flagged: false, handoff: false });
        let deadline = Instant::now() + Duration::from_secs(12);
        loop {
            if manager.get(&job.id).unwrap().state == DlState::Ready { break; }
            assert!(Instant::now() < deadline, "stalled download never resumed: {:?}", manager.get(&job.id));
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert_eq!(fs::read(&manager.get(&job.id).unwrap().final_path).unwrap(), b"ab");
        let requests = requests.lock().unwrap();
        assert_eq!(requests.len(), 2);
        assert!(requests[1].contains("range: bytes=1-"));
        assert!(requests[1].contains("if-range: \"v1\""));
        server.abort();
    }

}

//! Apple's on-device model (Foundation Models, macOS 26) as a local engine.
//!
//! The model runs in the `hb-apple-llm` sidecar (apps/desktop/apple-llm),
//! which speaks JSON lines over stdio. This adapter implements the same
//! `Engine` trait as llama.cpp, so the runtime persists, completes and stops
//! Apple answers exactly like any other local model.
//!
//! On by default from 0.2.62 (`ONE_MINUTE_DEFAULT_ON`; `HB_ONE_MINUTE=0` or Settings turn it off). When off, the id
//! `apple:builtin` is refused before anything is spawned.

use super::*;
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::Ordering;
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

pub const APPLE_MODEL_ID: &str = "apple:builtin";
pub const APPLE_MODEL_NAME: &str = "Apple's built-in model";
/// Apple's on-device context window, prompt and answer together.
pub const CONTEXT_TOKENS: u32 = 4096;
/// Room kept for the answer inside the window.
const ANSWER_RESERVE: u32 = 1024;
const SIDECAR: &str = "hb-apple-llm";
const REPLY_WAIT: Duration = Duration::from_secs(3);

/// The one-minute path is on by default from 0.2.62.
/// Set to false to ship it off again; Settings > Advanced and `HB_ONE_MINUTE=0` still turn it off.
/// On every system (d-tug-chat-xplat, 0.2.79): Linux and Windows have no Apple model, so
/// `availability` says `unsupportedOS` without a spawn and the path starts the llama starter (Path B).
pub const ONE_MINUTE_DEFAULT_ON: bool = true;

/// Settings > Advanced "Answer first on this Mac" off, read from prefs once at startup.
static SETTINGS_OFF: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
pub fn set_settings_off(off: bool) { SETTINGS_OFF.store(off, std::sync::atomic::Ordering::SeqCst); }

/// Build and runtime gate. `HB_ONE_MINUTE=1`/`0` forces it; otherwise the default above
/// (every system) unless the person turned it off in Settings. Read the same way everywhere.
pub fn one_minute_enabled() -> bool {
    gate(std::env::var("HB_ONE_MINUTE").ok().as_deref(), SETTINGS_OFF.load(std::sync::atomic::Ordering::SeqCst))
}
fn gate(env: Option<&str>, settings_off: bool) -> bool {
    match env {
        Some("1") => true,
        Some("0") => false,
        _ => ONE_MINUTE_DEFAULT_ON && !settings_off,
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Availability {
    pub available: bool,
    /// `deviceNotEligible`, `appleIntelligenceNotEnabled`, `modelNotReady`,
    /// `unsupportedOS`, or `sidecarMissing` / `sidecarFailed` for this app's own faults.
    pub reason: Option<String>,
    pub ms: u64,
}

impl Availability {
    fn no(reason: &str, started: Instant) -> Self {
        Availability { available: false, reason: Some(reason.into()), ms: started.elapsed().as_millis() as u64 }
    }
}

/// Answers without spawning anything when the platform rules Apple out.
/// This is what keeps macOS 15 and Intel under 50 ms.
pub fn platform_reason(os: &str, arch: &str, os_version: &str) -> Option<&'static str> {
    if os != "macos" { return Some("unsupportedOS"); }
    let major = os_version.split('.').next().and_then(|s| s.trim().parse::<u32>().ok()).unwrap_or(0);
    if major < 26 { return Some("unsupportedOS"); }
    if arch != "aarch64" { return Some("deviceNotEligible"); }
    None
}

fn this_platform_reason() -> Option<&'static str> {
    let version = sysinfo::System::os_version().unwrap_or_default();
    platform_reason(std::env::consts::OS, std::env::consts::ARCH, &version)
}

/// `HB_APPLE_LLM_BIN` overrides; otherwise the externalBin next to the app binary.
pub fn sidecar_path() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("HB_APPLE_LLM_BIN") { return Some(PathBuf::from(p)); }
    let exe = std::env::current_exe().ok()?;
    let p = exe.parent()?.join(SIDECAR);
    p.is_file().then_some(p)
}

/// One availability check. Safe to call often (the F10 recheck runs it every 60 s).
pub fn availability() -> Availability {
    let started = Instant::now();
    if let Some(r) = this_platform_reason() { return Availability::no(r, started); }
    let Some(bin) = sidecar_path() else { return Availability::no("sidecarMissing", started) };
    availability_with(&bin, started)
}

pub fn availability_with(bin: &Path, started: Instant) -> Availability {
    let Ok(mut side) = Sidecar::spawn(bin) else { return Availability::no("sidecarFailed", started) };
    let out = side.availability().unwrap_or_else(|_| Availability::no("sidecarFailed", started));
    Availability { ms: started.elapsed().as_millis() as u64, ..out }
}

/// Rough token count. Apple exposes no tokenizer here, so count three
/// characters per token (English averages about four) plus framing.
pub fn estimate_tokens(text: &str) -> u32 {
    (text.chars().count() as u32).div_ceil(3) + 4
}

fn total(messages: &[GenMessage]) -> u32 {
    messages.iter().map(|m| estimate_tokens(&m.content)).sum()
}

/// Keep the history inside `budget` tokens: system text stays, the oldest
/// turns go first, the newest message from the person always stays. If that
/// one message alone is too long, its end is kept (closest to the question).
/// Never refuses. Returns the trimmed list and whether anything was cut.
pub fn trim_history(messages: &[GenMessage], budget: u32) -> (Vec<GenMessage>, bool) {
    let mut out: Vec<GenMessage> = messages.to_vec();
    // Nothing to answer without a final person turn; leave it to the sidecar to say so.
    let Some(last_user) = out.iter().rposition(|m| m.role == "user") else { return (out, false) };
    out.truncate(last_user + 1);
    let mut trimmed = out.len() != messages.len();
    let cap_text = |m: &mut GenMessage, tokens: u32| {
        let keep = (tokens.saturating_sub(4) as usize) * 3;
        let n = m.content.chars().count();
        if n > keep {
            m.content = m.content.chars().skip(n - keep).collect();
            true
        } else { false }
    };
    // System text never takes more than a quarter of the window.
    let system_cap = budget / 4;
    for m in out.iter_mut().filter(|m| m.role == "system") {
        if estimate_tokens(&m.content) > system_cap { trimmed |= cap_text(m, system_cap); }
    }
    while total(&out) > budget {
        let oldest = out.iter().position(|m| m.role != "system");
        match oldest {
            Some(i) if i < out.len() - 1 => { out.remove(i); trimmed = true; }
            _ => break,
        }
    }
    if total(&out) > budget {
        let others: u32 = out[..out.len() - 1].iter().map(|m| estimate_tokens(&m.content)).sum();
        let last = out.last_mut().unwrap();
        trimmed |= cap_text(last, budget.saturating_sub(others).max(16));
    }
    (out, trimmed)
}

struct Sidecar {
    child: Child,
    stdin: ChildStdin,
    lines: Receiver<Value>,
}

impl Sidecar {
    fn spawn(bin: &Path) -> std::io::Result<Self> {
        let mut child = Command::new(bin)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let stdin = child.stdin.take().ok_or_else(|| std::io::Error::other("no stdin"))?;
        let stdout = child.stdout.take().ok_or_else(|| std::io::Error::other("no stdout"))?;
        let (tx, lines) = channel();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines() {
                let Ok(line) = line else { break };
                if let Ok(v) = serde_json::from_str::<Value>(&line) {
                    if tx.send(v).is_err() { break; }
                }
            }
        });
        Ok(Sidecar { child, stdin, lines })
    }

    fn send(&mut self, v: Value) -> Result<(), String> {
        let mut line = v.to_string();
        line.push('\n');
        self.stdin.write_all(line.as_bytes()).and_then(|_| self.stdin.flush()).map_err(|e| e.to_string())
    }

    fn reply(&self, key: &str) -> Result<Value, String> {
        let until = Instant::now() + REPLY_WAIT;
        loop {
            let left = until.saturating_duration_since(Instant::now());
            match self.lines.recv_timeout(left) {
                Ok(v) if v.get(key).is_some() => return Ok(v),
                Ok(_) => continue,
                Err(_) => return Err("sidecar did not answer".into()),
            }
        }
    }

    fn availability(&mut self) -> Result<Availability, String> {
        let started = Instant::now();
        self.send(json!({"cmd": "availability"}))?;
        let v = self.reply("availability")?;
        let available = v["availability"] == "available";
        Ok(Availability {
            available,
            reason: if available { None } else { Some(v["reason"].as_str().unwrap_or("modelNotReady").to_string()) },
            ms: started.elapsed().as_millis() as u64,
        })
    }
}

impl Drop for Sidecar {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

enum Turn {
    Done { tokens: u32, stopped: bool },
    Error { code: String, reason: String, tokens: u32 },
}

pub struct AppleEngine {
    bin: Option<PathBuf>,
    side: Option<Sidecar>,
    model_id: Option<String>,
    generating: bool,
}

impl AppleEngine {
    pub fn new() -> Self { AppleEngine { bin: None, side: None, model_id: None, generating: false } }
    /// Tests and review builds point at a specific sidecar.
    pub fn with_binary(bin: PathBuf) -> Self { AppleEngine { bin: Some(bin), ..Self::new() } }

    fn turn(&mut self, req: &GenerateRequest, messages: &[GenMessage], answer: u32, sink: &Arc<dyn EngineSink>, stop: &AtomicBool,
        tokens: &mut u32, first_token_ms: &mut Option<u64>, started: Instant) -> Result<Turn, EngineError> {
        let side = self.side.as_mut().ok_or(EngineError::NotLoaded)?;
        side.send(json!({"cmd": "chat", "messages": messages, "maxTokens": answer}))
            .map_err(|reason| EngineError::Crashed { reason, oom: false })?;
        let mut stop_sent = false;
        loop {
            if stop.load(Ordering::SeqCst) && !stop_sent {
                stop_sent = true;
                let _ = side.send(json!({"cmd": "stop"}));
            }
            let v = match side.lines.recv_timeout(Duration::from_millis(100)) {
                Ok(v) => v,
                Err(RecvTimeoutError::Timeout) => continue,
                Err(RecvTimeoutError::Disconnected) => {
                    return Err(EngineError::Crashed { reason: "Apple's built-in model stopped unexpectedly.".into(), oom: false });
                }
            };
            if let Some(text) = v.get("token").and_then(Value::as_str) {
                if stop_sent { continue; }
                if first_token_ms.is_none() { *first_token_ms = Some(started.elapsed().as_millis() as u64); }
                *tokens += 1;
                sink.emit(EngineEvent::Token { chat_id: req.chat_id.clone(), message_id: req.message_id.clone(), text: text.to_string() });
            } else if v.get("done").is_some() {
                return Ok(Turn::Done { tokens: *tokens, stopped: stop_sent || v["stopped"] == true });
            } else if let Some(reason) = v.get("error").and_then(Value::as_str) {
                return Ok(Turn::Error { code: v["code"].as_str().unwrap_or("other").into(), reason: reason.into(), tokens: *tokens });
            }
        }
    }
}

impl Default for AppleEngine { fn default() -> Self { Self::new() } }

impl Engine for AppleEngine {
    fn name(&self) -> &'static str { "apple" }

    fn load(&mut self, req: &LoadRequest, sink: Arc<dyn EngineSink>, cancel: &AtomicBool) -> Result<Loaded, EngineError> {
        self.unload();
        let started = Instant::now();
        let not_available = |reason: String| {
            sink.emit(EngineEvent::NotAvailable { model_id: req.model_id.clone(), reason: reason.clone() });
            EngineError::NotAvailable(reason)
        };
        if req.model_id != APPLE_MODEL_ID { return Err(not_available("not Apple's built-in model".into())); }
        if self.bin.is_none() {
            if let Some(r) = this_platform_reason() { return Err(not_available(r.into())); }
        }
        let Some(bin) = self.bin.clone().or_else(sidecar_path) else { return Err(not_available("sidecarMissing".into())) };
        let mut side = Sidecar::spawn(&bin).map_err(|_| not_available("sidecarFailed".into()))?;
        let a = side.availability().map_err(|_| not_available("sidecarFailed".into()))?;
        if !a.available { return Err(not_available(a.reason.unwrap_or_else(|| "modelNotReady".into()))); }
        if cancel.load(Ordering::SeqCst) { return Err(EngineError::NotLoaded); }
        sink.emit(EngineEvent::LoadPhase { model_id: req.model_id.clone(), phase: LoadPhase::WarmingUp });
        // Prewarm brings the first word under a second. Not fatal if it is slow.
        if side.send(json!({"cmd": "prewarm"})).is_ok() { let _ = side.reply("prewarmed"); }
        self.side = Some(side);
        self.model_id = Some(req.model_id.clone());
        Ok(Loaded { device: Device::Gpu, gpu_layers: 0, gpu_expected: true, load_ms: started.elapsed().as_millis() as u64 })
    }

    fn generate(&mut self, req: &GenerateRequest, sink: Arc<dyn EngineSink>, stop: &AtomicBool) -> Result<GenerateOutcome, EngineError> {
        if self.side.is_none() { return Err(EngineError::NotLoaded); }
        if !req.images.is_empty() {
            return Err(EngineError::NotAvailable("Apple's built-in model cannot read images. Choose a downloaded vision model.".into()));
        }
        self.generating = true;
        let answer = req.max_tokens.clamp(16, ANSWER_RESERVE);
        let started = Instant::now();
        let mut tokens = 0u32;
        let mut first_token_ms = None;
        let mut budget = CONTEXT_TOKENS - answer;
        let result;
        // Our estimate can be short of Apple's real count. On a context error
        // before any word, trim harder and try again, never refuse.
        let mut tries = 0;
        loop {
            let (messages, trimmed) = trim_history(&req.messages, budget);
            let fill = |t: u32| Some((((total(&messages) + t) * 100) / CONTEXT_TOKENS).min(100) as u8);
            let turn = self.turn(req, &messages, answer, &sink, stop, &mut tokens, &mut first_token_ms, started);
            result = match turn {
                Ok(Turn::Done { tokens, stopped: true }) => Ok(GenerateOutcome::Stopped { tokens }),
                Ok(Turn::Done { tokens, .. }) if tokens >= answer => Ok(GenerateOutcome::LengthLimited { tokens, first_token_ms, history_complete: !trimmed, context_fill_pct: fill(tokens) }),
                Ok(Turn::Done { tokens, .. }) => Ok(GenerateOutcome::Complete { tokens, first_token_ms, history_complete: !trimmed, context_fill_pct: fill(tokens) }),
                Ok(Turn::Error { code, tokens: 0, .. }) if code == "contextWindow" && tries < 3 => {
                    tries += 1;
                    budget /= 2;
                    continue;
                }
                Ok(Turn::Error { code, tokens, .. }) if code == "contextWindow" => Ok(GenerateOutcome::LengthLimited { tokens, first_token_ms, history_complete: false, context_fill_pct: Some(100) }),
                Ok(Turn::Error { code, reason, .. }) if code == "unavailable" => Err(EngineError::NotAvailable(reason)),
                Ok(Turn::Error { reason, .. }) => { let oom = looks_like_oom(&reason); Err(EngineError::Crashed { reason, oom }) }
                Err(e) => Err(e),
            };
            break;
        }
        self.generating = false;
        if matches!(result, Err(EngineError::Crashed { .. })) && self.side.as_mut().is_some_and(|s| s.child.try_wait().ok().flatten().is_some()) {
            self.side = None;
        }
        result
    }

    fn unload(&mut self) {
        self.side = None;
        self.model_id = None;
        self.generating = false;
    }

    fn status(&self) -> EngineStatus {
        let mut s = EngineStatus::idle(self.name());
        if self.side.is_some() {
            s.state = if self.generating { EngineStateKind::Generating } else { EngineStateKind::Ready };
            s.model_id = self.model_id.clone();
            s.model_name = Some(APPLE_MODEL_NAME.into());
            s.device = Some(Device::Gpu);
            s.gpu_expected = true;
            s.context_tokens = Some(CONTEXT_TOKENS);
        }
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn desk0262_one_minute_is_on_by_default_with_env_and_settings_off_switches() {
        assert!(gate(None, false));
        assert!(!gate(None, true));
        assert!(!gate(Some("0"), false));
        assert!(gate(Some("1"), true));
        assert!(gate(Some(""), false));
    }
    #[cfg(unix)]
    use std::os::unix::fs::PermissionsExt;

    fn msg(role: &str, content: String) -> GenMessage { GenMessage { role: role.into(), content } }

    /// A stand-in sidecar: answers availability, streams three words, honours stop.
    #[cfg(unix)]
    fn fake(dir: &Path, availability: &str, chat: &str) -> PathBuf {
        let p = dir.join("hb-apple-llm");
        let script = format!(r#"#!/bin/sh
while IFS= read -r line; do
  case "$line" in
    *availability*) echo '{availability}' ;;
    *prewarm*) echo '{{"prewarmed":true,"ms":1}}' ;;
    *chat*) {chat} ;;
    *stop*) ;;
  esac
done
"#);
        std::fs::write(&p, script).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        p
    }

    #[cfg(unix)]
    const STREAM: &str = r#"echo '{"token":"I can "}'; echo '{"token":"answer "}'; echo '{"token":"offline."}'; echo '{"done":true,"ttft_ms":5,"tokens":3,"ms":9,"stopped":false}'"#;

    fn load_req() -> LoadRequest {
        LoadRequest { model_id: APPLE_MODEL_ID.into(), model_name: APPLE_MODEL_NAME.into(), path: APPLE_MODEL_ID.into(), expected_sha256: None }
    }

    fn gen_req(messages: Vec<GenMessage>) -> GenerateRequest {
        GenerateRequest { images: vec![], local_only: true, chat_id: "c".into(), message_id: "a".into(), messages, max_tokens: CONTEXT_TOKENS, deterministic: false }
    }

    #[test]
    fn platform_rules_out_old_macos_intel_and_other_systems_without_a_spawn() {
        assert_eq!(platform_reason("macos", "aarch64", "15.6"), Some("unsupportedOS"));
        assert_eq!(platform_reason("macos", "aarch64", "11.7.10"), Some("unsupportedOS"));
        assert_eq!(platform_reason("macos", "x86_64", "26.1"), Some("deviceNotEligible"));
        assert_eq!(platform_reason("linux", "x86_64", "6.8"), Some("unsupportedOS"));
        assert_eq!(platform_reason("macos", "aarch64", "26.6.2"), None);
        assert_eq!(platform_reason("macos", "aarch64", ""), Some("unsupportedOS"));
    }

    #[test]
    fn a_6000_token_history_is_trimmed_from_the_oldest_turn_and_keeps_the_question() {
        let mut history = vec![msg("system", "Write in short plain words.".into())];
        for i in 0..30 {
            history.push(msg("user", format!("question {i} {}", "x".repeat(300))));
            history.push(msg("assistant", format!("answer {i} {}", "y".repeat(300))));
        }
        history.push(msg("user", "What can you do offline?".into()));
        assert!(total(&history) >= 6000, "fixture is {} tokens", total(&history));
        let budget = CONTEXT_TOKENS - ANSWER_RESERVE;
        let (out, trimmed) = trim_history(&history, budget);
        assert!(trimmed);
        assert!(total(&out) <= budget);
        assert_eq!(out[0].role, "system");
        assert_eq!(out.last().unwrap().content, "What can you do offline?");
        // Oldest turns went first: the newest earlier answer is still there.
        assert!(out.iter().any(|m| m.content.starts_with("answer 29 ")));
        assert!(!out.iter().any(|m| m.content.starts_with("question 0 ")));
    }

    #[test]
    fn one_huge_message_keeps_its_end_instead_of_refusing() {
        let long = format!("{}THE QUESTION", "z".repeat(40_000));
        let (out, trimmed) = trim_history(&[msg("user", long)], 3000);
        assert!(trimmed);
        assert!(total(&out) <= 3000);
        assert!(out[0].content.ends_with("THE QUESTION"));
    }

    #[test]
    fn short_history_is_untouched() {
        let h = vec![msg("user", "hi".into()), msg("assistant", "Hello.".into()), msg("user", "Thanks".into())];
        assert_eq!(trim_history(&h, 3000), (h.clone(), false));
    }

    #[cfg(unix)]
    #[test]
    fn streams_tokens_in_order_then_completes_with_a_measured_first_token() {
        let dir = tempfile::tempdir().unwrap();
        let mut eng = AppleEngine::with_binary(fake(dir.path(), r#"{"availability":"available","ms":1}"#, STREAM));
        let sink = Arc::new(RecordingSink::default());
        let loaded = eng.load(&load_req(), sink.clone(), &AtomicBool::new(false)).unwrap();
        assert_eq!(loaded.device, Device::Gpu);
        assert_eq!(eng.status().state, EngineStateKind::Ready);
        assert_eq!(eng.status().context_tokens, Some(CONTEXT_TOKENS));
        let out = eng.generate(&gen_req(vec![msg("user", "What can you do offline?".into())]), sink.clone(), &AtomicBool::new(false)).unwrap();
        let GenerateOutcome::Complete { tokens, first_token_ms, history_complete, .. } = out else { panic!("{out:?}") };
        assert_eq!(tokens, 3);
        assert!(first_token_ms.is_some());
        assert!(history_complete);
        let text: String = sink.snapshot().into_iter().filter_map(|e| match e { EngineEvent::Token { text, .. } => Some(text), _ => None }).collect();
        assert_eq!(text, "I can answer offline.");
    }

    #[cfg(unix)]
    #[test]
    fn a_trimmed_history_is_reported_and_still_answers() {
        let dir = tempfile::tempdir().unwrap();
        let mut eng = AppleEngine::with_binary(fake(dir.path(), r#"{"availability":"available","ms":1}"#, STREAM));
        let sink = Arc::new(RecordingSink::default());
        eng.load(&load_req(), sink.clone(), &AtomicBool::new(false)).unwrap();
        let mut h: Vec<GenMessage> = (0..40).map(|i| msg(if i % 2 == 0 { "user" } else { "assistant" }, "w ".repeat(400))).collect();
        h.push(msg("user", "last".into()));
        let out = eng.generate(&gen_req(h), sink, &AtomicBool::new(false)).unwrap();
        assert!(matches!(out, GenerateOutcome::Complete { history_complete: false, .. }), "{out:?}");
    }

    #[cfg(unix)]
    #[test]
    fn a_context_error_retries_with_a_tighter_trim() {
        let dir = tempfile::tempdir().unwrap();
        // First chat fails on context, the next one streams.
        let chat = format!(r#"if [ -f "{0}/once" ]; then {STREAM}; else touch "{0}/once"; echo '{{"error":"too long","code":"contextWindow","tokens":0}}'; fi"#, dir.path().display());
        let mut eng = AppleEngine::with_binary(fake(dir.path(), r#"{"availability":"available","ms":1}"#, &chat));
        let sink = Arc::new(RecordingSink::default());
        eng.load(&load_req(), sink.clone(), &AtomicBool::new(false)).unwrap();
        let out = eng.generate(&gen_req(vec![msg("user", "hi".into())]), sink, &AtomicBool::new(false)).unwrap();
        assert!(matches!(out, GenerateOutcome::Complete { tokens: 3, .. }), "{out:?}");
    }

    #[cfg(unix)]
    #[test]
    fn unavailable_reports_the_reason_and_never_claims_ready() {
        for reason in ["appleIntelligenceNotEnabled", "modelNotReady", "deviceNotEligible"] {
            let dir = tempfile::tempdir().unwrap();
            let avail = format!(r#"{{"availability":"unavailable","reason":"{reason}","ms":1}}"#);
            let mut eng = AppleEngine::with_binary(fake(dir.path(), &avail, STREAM));
            let sink = Arc::new(RecordingSink::default());
            let r = eng.load(&load_req(), sink.clone(), &AtomicBool::new(false));
            assert_eq!(r, Err(EngineError::NotAvailable(reason.into())));
            let ev = sink.snapshot();
            assert!(matches!(&ev[..], [EngineEvent::NotAvailable { reason: r, .. }] if r == reason), "{ev:?}");
            assert_eq!(eng.status().state, EngineStateKind::Idle);
            assert_eq!(availability_with(&dir.path().join("hb-apple-llm"), Instant::now()).reason.as_deref(), Some(reason));
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_missing_or_dead_sidecar_is_a_clean_unavailable() {
        let a = availability_with(Path::new("/nonexistent/hb-apple-llm"), Instant::now());
        assert_eq!(a.reason.as_deref(), Some("sidecarFailed"));
        let dir = tempfile::tempdir().unwrap();
        let mut eng = AppleEngine::with_binary(fake(dir.path(), r#"{"availability":"available","ms":1}"#, "exit 3"));
        let sink = Arc::new(RecordingSink::default());
        eng.load(&load_req(), sink.clone(), &AtomicBool::new(false)).unwrap();
        let out = eng.generate(&gen_req(vec![msg("user", "hi".into())]), sink, &AtomicBool::new(false));
        assert!(matches!(out, Err(EngineError::Crashed { .. })), "{out:?}");
    }

    #[cfg(unix)]
    #[test]
    fn stop_ends_the_turn_as_stopped() {
        let dir = tempfile::tempdir().unwrap();
        let slow = r#"echo '{"token":"one "}'; sleep 1; echo '{"token":"two"}'; echo '{"done":true,"ttft_ms":1,"tokens":2,"ms":1000,"stopped":true}'"#;
        let mut eng = AppleEngine::with_binary(fake(dir.path(), r#"{"availability":"available","ms":1}"#, slow));
        let sink = Arc::new(RecordingSink::default());
        eng.load(&load_req(), sink.clone(), &AtomicBool::new(false)).unwrap();
        let out = eng.generate(&gen_req(vec![msg("user", "hi".into())]), sink, &AtomicBool::new(true)).unwrap();
        assert!(matches!(out, GenerateOutcome::Stopped { .. }), "{out:?}");
    }

    /// Real model on this Mac: `HB_APPLE_LLM_REAL=/path/to/hb-apple-llm cargo test apple -- --ignored`.
    #[test]
    #[ignore]
    fn real_apple_model_first_token_under_one_second() {
        let Some(bin) = std::env::var_os("HB_APPLE_LLM_REAL") else { return };
        let mut eng = AppleEngine::with_binary(bin.into());
        let sink = Arc::new(RecordingSink::default());
        eng.load(&load_req(), sink.clone(), &AtomicBool::new(false)).unwrap();
        let out = eng.generate(&gen_req(vec![msg("user", "What can you do offline?".into())]), sink.clone(), &AtomicBool::new(false)).unwrap();
        let GenerateOutcome::Complete { first_token_ms: Some(ms), tokens, .. } = out else { panic!("{out:?}") };
        eprintln!("apple first token {ms} ms, {tokens} pieces");
        assert!(ms < 1000, "first token {ms} ms");
    }
}

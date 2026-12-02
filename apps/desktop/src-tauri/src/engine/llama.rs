//! The real engine: llama.cpp through the `llama-cpp-2` crate.
//!
//! On macOS/arm64 the sys crate compiles the Metal backend itself; whether the
//! layers actually went to the GPU is read back from the backend
//! (`supports_gpu_offload`), never assumed from the spec sheet.
//!
//! Honesty contracts (handoff §2, §4.3):
//! - `LoadPhase::LoadingFile` is emitted when the file load really begins and
//!   `LoadProgress` comes from llama.cpp's own progress callback (0..1);
//! - `LoadPhase::WarmingUp` is emitted when the context (KV cache) is being
//!   created — the second real step;
//! - `Loaded` is returned ONLY once a context exists and Mac GPU warm-up finishes;
//! - `Token` carries sampled text plus an explicitly labelled Tug boundary
//!   when the thinking budget expires (excluded from sampled counts);
//!   the first real text is the only
//!   proof of life the UI may use;
//! - the conversational history is handed to the model. Qwen3 assistant history
//!   excludes thinking as its official template requires; saved replies remain
//!   raw. If the history cannot fit the context
//!   window the OLDEST turns are dropped and `history_complete: false` is
//!   reported so the UI withholds the C-B2 line (binding).

use super::*;
use llama_cpp_2::context::params::LlamaContextParams;
use llama_cpp_2::context::LlamaContext;
use llama_cpp_2::llama_backend::LlamaBackend;
use llama_cpp_2::llama_batch::LlamaBatch;
use llama_cpp_2::model::params::LlamaModelParams;
use llama_cpp_2::model::{AddBos, LlamaChatMessage, LlamaModel};
use llama_cpp_2::sampling::LlamaSampler;
use llama_cpp_2::token::LlamaToken;
use std::num::NonZeroU32;
use std::sync::atomic::Ordering;
use std::sync::{Mutex, OnceLock, Weak};
use std::time::Instant;

/// Maximum context window. A model with a shorter training window uses that
/// smaller bound; larger windows stay capped to keep the KV cache small.
pub const N_CTX: u32 = 4096;
pub const N_BATCH: u32 = 512;

fn prefill_microbatch(apple_silicon: bool, memory_bytes: u64) -> u32 {
    if apple_silicon && memory_bytes <= 16 * 1024u64.pow(3) { 128 } else { N_BATCH }
}

fn bounded_context_tokens(training_context: u32) -> Option<NonZeroU32> {
    NonZeroU32::new(N_CTX.min(training_context))
}

/// Only local Metal loads with eligible layer offload need Metal graph warm-up.
/// CPU and RPC loads retain their existing context-only load behavior.
fn metal_warmup_eligible(apple_silicon: bool, cpu_only: bool, cluster_active: bool,
    requested_gpu_layers: u32, supports_gpu_offload: bool) -> bool {
    apple_silicon && !cpu_only && !cluster_active && requested_gpu_layers > 0 && supports_gpu_offload
}

/// Exercise both prompt and single-token graphs before Ready. Context creation
/// alone leaves lazy Metal pipeline setup on the first real question. Never
/// emit synthetic text, retain warm-up KV, or charge this work to user TTFT.
fn warm_up_context(model: &LlamaModel, ctx: &mut LlamaContext<'_>, cancel: &AtomicBool) -> Result<(), EngineError> {
    let result = (|| {
        let tokens = model.str_to_token("Hello from Tug", AddBos::Never)
            .map_err(|e| EngineError::LoadFailed { reason: format!("warm-up tokenize: {e}"), oom: false })?;
        if tokens.is_empty() { return Err(EngineError::LoadFailed { reason: "The model could not tokenize its warm-up.".into(), oom: false }); }
        let count = tokens.len().min(16).min(ctx.n_ctx().saturating_sub(1) as usize);
        if count == 0 { return Err(EngineError::LoadFailed { reason: "The warm-up context is too small.".into(), oom: false }); }
        let mut batch = LlamaBatch::new(16, 1);
        for single in [false, true] {
            if cancel.load(Ordering::Relaxed) { return Err(EngineError::NotLoaded); }
            batch.clear();
            let items: Vec<_> = if single { vec![(tokens[0], count as i32)] }
                else { tokens[..count].iter().enumerate().map(|(i, t)| (*t, i as i32)).collect() };
            for (i, (token, pos)) in items.iter().enumerate() {
                batch.add(*token, *pos, &[0], i + 1 == items.len())
                    .map_err(|e| EngineError::LoadFailed { reason: format!("warm-up batch: {e}"), oom: false })?;
            }
            ctx.decode(&mut batch).map_err(|e| {
                let reason = format!("warm-up decode: {e}");
                EngineError::LoadFailed { oom: looks_like_oom(&reason), reason }
            })?;
            // Synchronize asynchronous GPU work before reporting Ready.
            let _ = ctx.get_logits_ith(batch.n_tokens() - 1);
        }
        if cancel.load(Ordering::Relaxed) { return Err(EngineError::NotLoaded); }
        Ok(())
    })();
    ctx.clear_kv_cache();
    result
}

/// Reserve prompt and sampling room inside the context the engine loaded.
fn generation_limits(n_ctx: usize, requested_tokens: u32) -> Option<(usize, usize)> {
    let minimum_prompt = n_ctx.saturating_sub(9).min(64);
    if minimum_prompt == 0 { return None; }
    let max_tokens = (requested_tokens.max(1) as usize).min(n_ctx - minimum_prompt - 8);
    // Preserve history first; actual output room is computed after tokenization.
    Some((max_tokens, n_ctx.saturating_sub(max_tokens.min(256).min(n_ctx / 4) + 8)))
}

/// The C API recognizes Qwen3 as ChatML; it does not execute its Jinja history
/// filtering. Follow Qwen3's final-answer-only history rule at the prompt seam.
/// https://huggingface.co/Qwen/Qwen3-0.6B#best-practices
/// This projection never changes saved replies, user text, or another model.
/// A thinking-only assistant turn remains an empty assistant turn, preserving
/// message order without inventing an answer. Excluding model thinking does
/// not mark conversational history incomplete; dropping turns for space does.
fn prompt_history_content<'a>(architecture: &str, role: &str, raw: &'a str) -> &'a str {
    if !matches!(architecture, "qwen3" | "qwen35" | "qwen35moe") || role != "assistant" { return raw; }
    let answer = raw.rsplit_once("</think>")
        .map_or(raw, |(_, answer)| answer.trim_start_matches('\n'));
    // A stopped/thinking-only reply has no final answer to replay. Preserve
    // any visible prefix, but never feed an unfinished thinking block back.
    answer.split_once("<think>").map_or(answer, |(visible, _)| visible)
}

/// The builtin Mistral and Gemma formatters omit the original Jinja template's
/// BOS. Mistral GGUFs report the `llama` architecture. Honor their declared BOS
/// without duplicating a BOS already present in the formatted token stream.
fn ensure_prompt_bos(tokens: &mut Vec<LlamaToken>, architecture: &str, declared_add_bos: Option<&str>, bos: LlamaToken) -> Result<(), EngineError> {
    if !matches!(architecture, "gemma3" | "llama") || declared_add_bos != Some("true") { return Ok(()); }
    if bos.0 < 0 {
        return Err(EngineError::Crashed { reason: "The model declares a BOS token but no valid token is available.".into(), oom: false });
    }
    if tokens.first() != Some(&bos) { tokens.insert(0, bos); }
    Ok(())
}

/// An immediate EOG, or control tokens without emitted text, is not a reply.
fn completed_generation(tokens: u32, first_token_ms: Option<u64>, history_complete: bool, context_fill_pct: Option<u8>) -> Result<GenerateOutcome, EngineError> {
    if tokens == 0 || first_token_ms.is_none() {
        return Err(EngineError::Crashed { reason: "The model ended its reply before producing any text.".into(), oom: false });
    }
    Ok(GenerateOutcome::Complete { tokens, first_token_ms, history_complete, context_fill_pct })
}



static BACKEND: OnceLock<Mutex<Weak<LlamaBackend>>> = OnceLock::new();

/// Share initialization while models exist, then release it after the final
/// model. All strong references stay inside this lease so init and final Drop
/// use the same mutex, including concurrent runtimes in native tests.
pub(crate) struct BackendLease(Option<Arc<LlamaBackend>>);

impl BackendLease {
    pub(crate) fn get(&self) -> &LlamaBackend { self.0.as_ref().unwrap() }
}

impl Drop for BackendLease {
    fn drop(&mut self) {
        let _guard = BACKEND.get().unwrap().lock().unwrap();
        drop(self.0.take());
    }
}

pub(crate) fn backend() -> Result<BackendLease, EngineError> {
    let cell = BACKEND.get_or_init(|| Mutex::new(Weak::new()));
    let mut guard = cell.lock().unwrap();
    let backend = if let Some(backend) = guard.upgrade() {
        backend
    } else {
        #[cfg(feature="headless-core")]
        if std::env::var("HBAY_LOG").as_deref() != Ok("debug") {
            unsafe extern "C" fn silent_log(_: llama_cpp_sys_2::ggml_log_level, _: *const std::ffi::c_char, _: *mut std::ffi::c_void) {}
            unsafe { llama_cpp_sys_2::llama_log_set(Some(silent_log), std::ptr::null_mut()); }
        }
        let mut b = LlamaBackend::init().map_err(|e| EngineError::LoadFailed {
            reason: format!("backend init: {e}"),
            oom: false,
        })?;
        // Native logs include arbitrary model metadata and do not pass through
        // the Rust diagnostic redactor. Keep them out of shipped stderr/crash
        // diagnostics; explicitly armed review runs retain fitter evidence.
        #[cfg(not(feature = "headless-core"))]
        b.void_logs();
        let backend = Arc::new(b);
        *guard = Arc::downgrade(&backend);
        backend
    };
    Ok(BackendLease(Some(backend)))
}

struct LoadedModel {
    /// Boxed so its address is stable for the context that borrows it.
    model: Box<LlamaModel>,
    /// Borrows `model`. Declared AFTER `model` but dropped FIRST (see `Drop`).
    ctx: Option<LlamaContext<'static>>,
    /// Dropped after context and model; no process-lifetime native leak.
    _backend: BackendLease,
    model_id: String,
    model_name: String,
    device: Device,
    gpu_layers: u32,
    gpu_expected: bool,
    threads: i32,
    context_tokens: u32,
    run_plan: super::run_plan::RunPlan,
    weight_sha256: Option<String>,
    /// File name only (never the folder), for the quant in a proven-fit report.
    file_name: String,
    /// HB_TUG_SPEED_PROFILE only: sequence-state snapshots of the evaluated prompt start (empty with the flag off).
    snapshots: Vec<super::prefix_reuse::Snapshot<LlamaToken, llama_cpp_2::SeqState>>,
}

fn default_run_plan(gpu_expected: bool) -> super::run_plan::RunPlan {
    super::run_plan::legacy_plan(gpu_expected)
}

// SAFETY: `LoadedModel` is created, used and dropped on the single `hb-engine`
// thread (engine/runtime.rs). The `Engine` box is moved to that thread once,
// before any model is loaded, and never leaves it. llama.cpp contexts are not
// thread-safe to SHARE, but they may be owned by one thread — which is all
// this marker asserts.
unsafe impl Send for LoadedModel {}

impl Drop for LoadedModel {
    fn drop(&mut self) {
        // Context first, then the model it borrows.
        self.ctx.take();
    }
}

#[derive(Default)]
pub struct LlamaEngine {
    loaded: Option<LoadedModel>,
    failed: bool,
}

impl LlamaEngine {
    pub fn new() -> Self {
        Self::default()
    }

    /// Decode threads. Token generation is memory-bandwidth bound, so one thread
    /// per PHYSICAL core is the right count (hyper-threads add nothing).
    fn threads() -> i32 {
        thread_plan(logical_cpus(), physical_cpus(), cfg!(target_os = "macos")).0
    }

    /// Prompt-processing threads: compute bound, so all logical CPUs help.
    fn prefill_threads() -> i32 {
        thread_plan(logical_cpus(), physical_cpus(), cfg!(target_os = "macos")).1
    }
}

fn logical_cpus() -> usize {
    std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4)
}

fn physical_cpus() -> Option<usize> {
    sysinfo::System::new().physical_core_count().filter(|n| *n > 0)
}

/// (decode_threads, prefill_threads).
/// macOS keeps the tuned `logical / 2` rule. Elsewhere: physical cores when the
/// OS reports them (fixes CPUs without hyper-threading, where `logical / 2`
/// used half the cores), else `logical / 2` only when it looks like SMT.
/// Measured on i7-10700 (8C/16T, single-channel DDR4) with Qwen2.5-7B Q4_K_M:
/// decode is flat from 4 to 16 threads (~4.2 tok/s), prefill keeps scaling
/// (19.5 tok/s at 4, 35.8 at 8, 38.8 at 16).
fn thread_plan(logical: usize, physical: Option<usize>, apple: bool) -> (i32, i32) {
    let logical = logical.max(1);
    if apple {
        let t = (logical.max(2) / 2).clamp(2, 8) as i32;
        return (t, t);
    }
    let decode = match physical {
        Some(p) => p.min(logical),
        None if logical >= 4 => logical / 2,
        None => logical,
    }
    .clamp(2, 16);
    let prefill = logical.clamp(decode, 16);
    (decode as i32, prefill as i32)
}

/// DA-12a: prompt + answer tokens over the prompt budget, as a 0–100 percentage.
/// The next turn's prompt is at least this long, so ≥80 means the drop-oldest
/// policy is close to firing.
pub fn fill_pct(used_tokens: usize, budget: usize) -> u8 {
    if budget == 0 {
        return 100;
    }
    ((used_tokens.saturating_mul(100) / budget).min(100)) as u8
}

#[path = "gemma4_prompt.rs"]
mod gemma4_prompt;

/// Build the prompt from conversational history with the model's own chat
/// template and Qwen3's final-answer-only assistant projection. Returns
/// (tokens, history_complete). If the history cannot fit in
/// `budget` tokens, the oldest turns are dropped (never the last user turn)
/// and `history_complete` is false.
fn build_prompt(
    model: &LlamaModel,
    messages: &[GenMessage],
    budget: usize,
) -> Result<(Vec<LlamaToken>, bool), EngineError> {
    let architecture = model.meta_val_str("general.architecture").unwrap_or_default();
    let declared_add_bos = model.meta_val_str("tokenizer.ggml.add_bos_token").ok();
    let tmpl = model.chat_template(None).map_err(|e| EngineError::Crashed {
        reason: format!("chat template: {e}"),
        oom: false,
    })?;
    let mut start = 0usize;
    loop {
        let chat: Vec<LlamaChatMessage> = messages[start..]
            .iter()
            .map(|m| LlamaChatMessage::new(m.role.clone(), prompt_history_content(&architecture, &m.role, &m.content).to_owned()))
            .collect::<Result<_, _>>()
            .map_err(|e| EngineError::Crashed {
                reason: format!("message: {e}"),
                oom: false,
            })?;
        let formatted = if architecture == "gemma4" {
            gemma4_prompt::text_prompt_with_mode(&messages[start..].iter().map(|m| (m.role.as_str(), m.content.as_str())).collect::<Vec<_>>(), messages.iter().any(|m| m.role == "system" && super::thinking::enabled(&m.content)))
                .map_err(|e| format!("{e}"))
        } else { model.apply_chat_template(&tmpl, &chat, true).map_err(|e| e.to_string()) };
        let mut prompt = formatted
            .map_err(|e| EngineError::Crashed {
                reason: format!("apply template: {e}"),
                oom: false,
            })?;
        // Mode belongs to the full request, even after the system instruction
        // leaves the token window while old turns are dropped.
        finish_nonthinking_prompt(&mut prompt, &architecture, messages);
        let mut tokens = model
            .str_to_token(&prompt, AddBos::Never)
            .map_err(|e| EngineError::Crashed {
                reason: format!("tokenize: {e}"),
                oom: false,
            })?;
        ensure_prompt_bos(&mut tokens, &architecture, declared_add_bos.as_deref(), model.token_bos())?;
        if tokens.len() <= budget {
            return Ok((tokens, start == 0));
        }
        if start + 1 >= messages.len() {
            return Err(EngineError::Crashed {
                reason: "This message is too long for the model’s context window.".into(), oom: false,
            });
        }
        // Drop the oldest turn and try again (reported, never silent).
        start += 1;
    }
}

/// Tokens of the chat template over `messages` WITHOUT the generation prompt: the part of the next prompt that
/// does not change when the assistant starts to answer (speed profile snapshot cut points).
fn template_prefix_tokens(model: &LlamaModel, messages: &[GenMessage]) -> Option<Vec<LlamaToken>> {
    let architecture = model.meta_val_str("general.architecture").unwrap_or_default();
    if architecture == "gemma4" || messages.is_empty() { return None; }
    let declared_add_bos = model.meta_val_str("tokenizer.ggml.add_bos_token").ok();
    let tmpl = model.chat_template(None).ok()?;
    let chat: Vec<LlamaChatMessage> = messages
        .iter()
        .map(|m| LlamaChatMessage::new(m.role.clone(), prompt_history_content(&architecture, &m.role, &m.content).to_owned()))
        .collect::<Result<_, _>>()
        .ok()?;
    let text = model.apply_chat_template(&tmpl, &chat, false).ok()?;
    let mut tokens = model.str_to_token(&text, AddBos::Never).ok()?;
    ensure_prompt_bos(&mut tokens, &architecture, declared_add_bos.as_deref(), model.token_bos()).ok()?;
    Some(tokens)
}

/// The C formatter cannot pass Qwen's Jinja enable_thinking flag. Reproduce
/// the upstream non-thinking generation prefix when the saved mode requests it.
fn finish_nonthinking_prompt(prompt: &mut String, architecture: &str, messages: &[GenMessage]) {
    if matches!(architecture, "qwen3" | "qwen35" | "qwen35moe")
        && messages.iter().any(|m| m.role == "system"
            && m.content.lines().rev().find(|line| !line.trim().is_empty()).map(str::trim) == Some("/no_think"))
        && !prompt.ends_with("</think>\n\n") {
        prompt.push_str("<think>\n\n</think>\n\n");
    }
}

/// The cached, forced or freshly measured backend for this model on this machine.
/// Returns the choice and whether the CPU was chosen because it measured faster.
fn measured_choice(backend: &LlamaBackend, file: &std::fs::File, verified_sha256: &str, threads: i32, cancel: &AtomicBool) -> (super::backend_choice::Choice, bool) {
    use super::backend_choice::{self as bc, Choice, Decision};
    let force = bc::forced(std::env::var("HB_BACKEND").ok().as_deref());
    if cfg!(target_os = "windows") && force.is_none() {
        let (adapter, _) = crate::default_model_hardware::cached_gpu();
        if bc::prefer_cpu_for_uhd_630(adapter.as_deref(), verified_sha256) {
            // Avoid loading the model twice just to remeasure the qualified GPU.
            return (Choice::Cpu, false);
        }
    }
    let bytes = file.metadata().map(|m| m.len()).unwrap_or(0);
    let key = bc::cache_key(&bc::machine_fingerprint(), bytes);
    match bc::decide(bc::cache_dir(), &key, force) {
        Decision::Use(choice) => (choice, force.is_none() && choice == Choice::Cpu),
        Decision::Measure => {
            // Fresh install, small first model: answer on the CPU now, measure on the next load (first_load.rs).
            if let Some(dir) = bc::cache_dir() {
                if super::first_load::defer_benchmark(super::first_load::enabled(), force.is_some(), dir.join(bc::CACHE_FILE).exists(), bytes) {
                    let _ = bc::defer(dir, &key);
                    eprintln!("backend benchmark: deferred until after the first answer -> Cpu");
                    return (Choice::Cpu, false);
                }
            }
            let cpu = bench_backend(backend, file, threads, false);
            if cancel.load(Ordering::Relaxed) { return (Choice::Gpu, false); }
            let gpu = bench_backend(backend, file, threads, true);
            match (gpu, cpu) {
                (Ok(gpu), Ok(cpu)) => {
                    let choice = bc::choose(gpu, cpu);
                    eprintln!("backend benchmark: gpu {gpu:?} cpu {cpu:?} -> {choice:?}");
                    if let Some(dir) = bc::cache_dir() { let _ = bc::remember(dir, &key, choice, Some(gpu), Some(cpu)); }
                    (choice, choice == Choice::Cpu)
                }
                // The GPU could not run it at all: CPU, measured again next time.
                (Err(error), Ok(_)) => { eprintln!("backend benchmark: gpu failed: {error}"); (Choice::Cpu, false) }
                // CPU measurement failed: keep the existing GPU behaviour, uncached.
                (_, Err(error)) => { eprintln!("backend benchmark: cpu failed: {error}"); (Choice::Gpu, false) }
            }
        }
    }
}

/// Load the model on one backend and time a 64-token prompt and 8 single-token
/// steps after a warm-up step. Nothing is sampled or shown.
fn bench_backend(backend: &LlamaBackend, file: &std::fs::File, threads: i32, gpu: bool) -> Result<super::backend_choice::Bench, String> {
    let mut params = LlamaModelParams::default().with_n_gpu_layers(if gpu { 999 } else { 0 });
    if !gpu { params = params.with_devices(&[]).map_err(|e| e.to_string())?; }
    use std::io::Seek;
    let mut verified = file.try_clone().map_err(|e| e.to_string())?;
    verified.rewind().map_err(|e| e.to_string())?;
    let parser = crate::verify::ParserFile::new(verified).map_err(|e| e.to_string())?;
    // The benchmark parses the same verified inode as the final model load.
    let model = unsafe { LlamaModel::load_from_file_ptr(backend, parser.as_ptr(), &params) }.map_err(|e| e.to_string())?;
    let ctx_params = LlamaContextParams::default()
        .with_n_ctx(NonZeroU32::new(256)).with_n_batch(256).with_n_ubatch(256)
        .with_n_threads(threads).with_n_threads_batch(threads);
    let mut ctx = model.new_context(backend, ctx_params).map_err(|e| e.to_string())?;
    let text = "The Hugging Bay runs AI models on your own computer, so your words stay with you. ".repeat(8);
    let mut tokens = model.str_to_token(&text, AddBos::Always).map_err(|e| e.to_string())?;
    tokens.truncate(64);
    if tokens.len() < 8 { return Err("benchmark prompt too short".into()); }
    let mut batch = LlamaBatch::new(256, 1);
    fn step(ctx: &mut LlamaContext<'_>, batch: &mut LlamaBatch, items: &[(LlamaToken, i32)]) -> Result<(), String> {
        batch.clear();
        for (i, (token, pos)) in items.iter().enumerate() {
            batch.add(*token, *pos, &[0], i + 1 == items.len()).map_err(|e| e.to_string())?;
        }
        ctx.decode(batch).map_err(|e| e.to_string())?;
        // Reading the logits waits for the backend to finish (async GPU queues).
        let _ = ctx.get_logits_ith(batch.n_tokens() - 1);
        Ok(())
    }
    step(&mut ctx, &mut batch, &[(tokens[0], 0)])?; // warm-up (shader/pipeline setup)
    ctx.clear_kv_cache();
    let prompt: Vec<(LlamaToken, i32)> = tokens.iter().enumerate().map(|(i, t)| (*t, i as i32)).collect();
    let t = Instant::now();
    step(&mut ctx, &mut batch, &prompt)?;
    let prefill_ms = t.elapsed().as_secs_f64() * 1000.0;
    let last = *tokens.last().unwrap();
    let t = Instant::now();
    for i in 0..8 { step(&mut ctx, &mut batch, &[(last, tokens.len() as i32 + i)])?; }
    let decode_ms = t.elapsed().as_secs_f64() * 1000.0 / 8.0;
    Ok(super::backend_choice::Bench { prefill_ms, decode_ms })
}

impl Engine for LlamaEngine {
    fn name(&self) -> &'static str {
        "llama.cpp"
    }

    fn load(
        &mut self,
        req: &LoadRequest,
        sink: Arc<dyn EngineSink>,
        cancel: &AtomicBool,
    ) -> Result<Loaded, EngineError> {
        self.loaded = None;
        self.failed = false;
        let load_failure = |engine: &mut Self, reason: String| {
            engine.failed = true;
            sink.emit(EngineEvent::LoadFailed { model_id: req.model_id.clone(), reason: reason.clone(), oom: false });
            EngineError::LoadFailed { reason, oom: false }
        };
        let mut file = crate::paths::open_owned(std::path::Path::new(&req.path), false, false)
            .map_err(|e| load_failure(self, format!("cannot safely open model: {e}")))?;
        if let Err(reason) = super::model_format::validate_chat_handle(&file) {
            self.failed = true;
            sink.emit(EngineEvent::LoadFailed { model_id: req.model_id.clone(), reason: reason.clone(), oom: false });
            return Err(EngineError::LoadFailed { reason, oom: false });
        }
        let t0 = Instant::now();

        // Open once, verify this descriptor, then give that descriptor to native
        // parsing. Renaming/symlinking the pathname after hashing has no effect.
        sink.emit(EngineEvent::LoadPhase { model_id: req.model_id.clone(), phase: LoadPhase::LoadingFile });
        let mut last_hash_progress = Instant::now();
        let (actual, hashed_bytes) = crate::verify::cached_sha256_handle(&mut file, super::backend_choice::cache_dir().map(|dir| dir.join("verified-files")).as_deref(), req.expected_sha256.as_deref(), false, |done, total| {
            if total > 0 && (last_hash_progress.elapsed() >= std::time::Duration::from_millis(300) || done == total) {
                sink.emit(EngineEvent::LoadProgress { model_id: req.model_id.clone(), fraction: (done as f32 / total as f32).clamp(0.0, 1.0) * 0.25 });
                last_hash_progress = Instant::now();
            }
        }, || cancel.load(Ordering::Relaxed))
            .map_err(|e| if cancel.load(Ordering::Relaxed) { EngineError::NotLoaded } else { load_failure(self, e.to_string()) })?;
        if let Some(expected) = &req.expected_sha256 {
            if !actual.eq_ignore_ascii_case(expected.trim_start_matches("sha256:")) {
                return Err(load_failure(self, "model SHA-256 did not match; inference refused".into()));
            }
        }

        let _ = hashed_bytes;
        let backend_lease = backend()?;
        let backend = backend_lease.get();
        let gpu_expected = if cfg!(feature = "headless-core") {
            false
        } else if cfg!(target_os = "macos") {
            crate::probe::detect_gpu_libs("macos")
        } else if cfg!(any(target_os = "windows", target_os = "linux")) {
            super::gpu_runtime::select_runtime_backend(&super::gpu_runtime::probe_accelerators())
                != super::gpu_runtime::GpuBackendKind::Cpu
        } else {
            false
        };
        // Windows/Linux: a usable GPU is not proof it is faster. Measure once per
        // machine and model size, then keep the faster backend (backend_choice.rs).
        let mut gpu_expected = gpu_expected;
        let mut cpu_only = false;


        let cluster_active = false;
        let mut cpu_faster = false;
        if gpu_expected && !cfg!(target_os = "macos") && !cluster_active {
            let (choice, measured_faster) = measured_choice(backend, &file, &actual, Self::threads(), cancel);
            if choice == super::backend_choice::Choice::Cpu {
                // A deliberate, measured CPU choice is not the L-W3-25 fallback.
                gpu_expected = false;
                cpu_only = true;
                cpu_faster = measured_faster;
            }
            if cancel.load(Ordering::Relaxed) { return Err(EngineError::NotLoaded); }
        }
        super::backend_choice::set_last_cpu_faster(cpu_faster);
        use std::io::Seek;
        file.rewind().map_err(|e| load_failure(self, e.to_string()))?;
        let parser_file = crate::verify::ParserFile::new(file)
            .map_err(|e| load_failure(self, e.to_string()))?;
        let run_plan = super::run_plan::take_plan(&req.model_id)
            .unwrap_or_else(|| default_run_plan(gpu_expected));
        // A shared (RPC) load lets fit_params choose placement across machines;
        // never combine it with the single-machine expert override.

        if run_plan.streaming_experts {
            sink.emit(EngineEvent::LoadPhase {
                model_id: req.model_id.clone(),
                phase: LoadPhase::StreamingExperts,
            });
        }
        // Only an experts-on-CPU plan changes GPU layers; every other plan keeps
        // the engine's own choice (all layers when the GPU is expected).
        let requested_gpu_layers = match (gpu_expected, run_plan.experts_on_cpu) {
            (false, _) => 0,
            (true, true) => run_plan.n_gpu_layers,
            (true, false) => 999,
        };

        let cancel_flag = Arc::new(AtomicBool::new(false));
        let cancel_for_cb = cancel_flag.clone();
        // Mirror the caller's cancel flag into an owned Arc for the 'static callback.
        // (The loader polls `cancel` between progress callbacks.)
        let sink_cb = sink.clone();
        let model_id_cb = req.model_id.clone();
        let mut last_emit = -1.0f32;
        let mut params = super::plan_apply::base_model_params(&run_plan, cluster_active).with_progress_callback(move |p: f32| {
                // Emit at most every 2% — the UI derives the earned ETA from these.
                if p - last_emit >= 0.02 || p >= 1.0 {
                    last_emit = p;
                    sink_cb.emit(EngineEvent::LoadProgress {
                        model_id: model_id_cb.clone(),
                        fraction: 0.25 + p.clamp(0.0, 1.0) * 0.75,
                    });
                }
                // Returning false aborts the load at the next callback.
                !cancel_for_cb.load(Ordering::Relaxed)
            });


        { params = params.with_n_gpu_layers(requested_gpu_layers); }
        // No GPU devices at all: with only n_gpu_layers=0 llama.cpp may still
        // send large prompt batches to the (slower) GPU.
        if cpu_only {
            params = params.with_devices(&[]).map_err(|e| EngineError::LoadFailed { reason: e.to_string(), oom: false })?;
        }



        // Poll the caller's cancel flag on a helper thread while the (blocking)
        // load runs so a Cancel press reaches llama.cpp's callback.
        let stop_poll = Arc::new(AtomicBool::new(false));
        let poller = {
            let stop_poll = stop_poll.clone();
            let cancel_flag = cancel_flag.clone();
            // The caller's flag lives at least as long as this call; copy its
            // pointer into a scoped thread instead — simpler: sample it here.
            let cancel_ptr = cancel as *const AtomicBool as usize;
            std::thread::spawn(move || {
                while !stop_poll.load(Ordering::Relaxed) {
                    // SAFETY: `cancel` outlives `load` (the runtime owns it for
                    // the whole call) and we stop polling before returning.
                    let c = unsafe { &*(cancel_ptr as *const AtomicBool) };
                    if c.load(Ordering::Relaxed) {
                        cancel_flag.store(true, Ordering::Relaxed);
                        break;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(50));
                }
            })
        };

        // SAFETY: ParserFile owns a live readable FILE until native load returns.
        let model = unsafe { LlamaModel::load_from_file_ptr(backend, parser_file.as_ptr(), &params) };
        stop_poll.store(true, Ordering::Relaxed);
        let _ = poller.join();

        let model = match model {
            Ok(m) => Box::new(m),
            Err(e) => {
                if cancel.load(Ordering::Relaxed) {
                    // A cancelled load is not a failure — the runtime emits Unloaded.
                    return Err(EngineError::NotLoaded);
                }
                self.failed = true;
                let reason = e.to_string();
                let oom = looks_like_oom(&reason);
                sink.emit(EngineEvent::LoadFailed {
                    model_id: req.model_id.clone(),
                    reason: reason.clone(),
                    oom,
                });
                return Err(EngineError::LoadFailed { reason, oom });
            }
        };
        if cancel.load(Ordering::Relaxed) {
            return Err(EngineError::NotLoaded);
        }

        // --- real step 2: the context (KV cache, graph) is created --------
        sink.emit(EngineEvent::LoadPhase {
            model_id: req.model_id.clone(),
            phase: LoadPhase::WarmingUp,
        });
        let threads = Self::threads();
        let Some(context_tokens) = bounded_context_tokens(model.n_ctx_train().min(run_plan.n_ctx)) else {
            self.failed = true;
            let reason = "The model does not declare a valid context window.".to_string();
            sink.emit(EngineEvent::LoadFailed { model_id: req.model_id.clone(), reason: reason.clone(), oom: false });
            return Err(EngineError::LoadFailed { reason, oom: false });
        };
        let ctx_params = LlamaContextParams::default()
            .with_n_ctx(Some(context_tokens))
            .with_n_batch(N_BATCH)
            // Bound transient Metal prefill buffers on the 16 GiB machines; a
            // streaming plan may lower it further to bound page-fault bursts.
            .with_n_ubatch(prefill_microbatch(cfg!(all(target_os="macos",target_arch="aarch64")), crate::fit::machine_memory_bytes()).min(run_plan.prefill_ubatch.max(1)))
            .with_n_threads(threads)
            .with_n_threads_batch(Self::prefill_threads());
        // SAFETY: `model` is boxed (stable address) and outlives `ctx`; the
        // `LoadedModel` drop order guarantees the context is dropped first.
        let model_ref: &'static LlamaModel = unsafe { &*(&*model as *const LlamaModel) };
        let mut ctx = match model_ref.new_context(backend, ctx_params) {
            Ok(c) => c,
            Err(e) => {
                self.failed = true;
                let reason = format!("context: {e}");
                let oom = looks_like_oom(&reason);
                sink.emit(EngineEvent::LoadFailed {
                    model_id: req.model_id.clone(),
                    reason: reason.clone(),
                    oom,
                });
                return Err(EngineError::LoadFailed { reason, oom });
            }
        };

        let warmup = metal_warmup_eligible(cfg!(all(target_os = "macos", target_arch = "aarch64")),
            cpu_only, cluster_active, requested_gpu_layers, backend.supports_gpu_offload());
        if warmup {
            if let Err(error) = warm_up_context(model_ref, &mut ctx, cancel) {
                if let EngineError::LoadFailed { reason, oom } = &error {
                    self.failed = true;
                    sink.emit(EngineEvent::LoadFailed { model_id: req.model_id.clone(), reason: reason.clone(), oom: *oom });
                }
                return Err(error);
            }
        }

        // Measured offload: the backend says whether it can put layers on the
        // GPU at all; with Metal compiled in and layers requested that is what
        // llama.cpp did. Requested 0 or an unsupported backend = CPU.
        let n_layer = model.n_layer();
        let gpu_layers = if requested_gpu_layers > 0 && backend.supports_gpu_offload() {
            requested_gpu_layers.min(n_layer + 1)
        } else {
            0
        };
        let device = if gpu_layers > 0 { Device::Gpu } else { Device::Cpu };
        let load_ms = t0.elapsed().as_millis() as u64;

        self.loaded = Some(LoadedModel {
            model,
            ctx: Some(ctx),
            _backend: backend_lease,
            model_id: req.model_id.clone(),
            model_name: req.model_name.clone(),
            device,
            gpu_layers,
            gpu_expected,
            threads,
            context_tokens: context_tokens.get(),
            run_plan: run_plan.clone(),
            weight_sha256: req.expected_sha256.clone(),
            file_name: std::path::Path::new(&req.path).file_name().and_then(|n| n.to_str()).unwrap_or("").to_string(),
            snapshots: Vec::new(),
        });
        Ok(Loaded {
            device,
            gpu_layers,
            gpu_expected,
            load_ms,
        })
    }

    fn generate(
        &mut self,
        req: &GenerateRequest,
        sink: Arc<dyn EngineSink>,
        stop: &AtomicBool,
    ) -> Result<GenerateOutcome, EngineError> {
        let lm = self.loaded.as_mut().ok_or(EngineError::NotLoaded)?;
        let model: &LlamaModel = &lm.model;
        let ctx = lm.ctx.as_mut().ok_or(EngineError::NotLoaded)?;
        let _ = lm.threads;
        let t0 = Instant::now();

        let n_ctx = ctx.n_ctx().min(lm.context_tokens) as usize;
        let (requested_max, budget) = generation_limits(n_ctx, req.max_tokens).ok_or_else(|| EngineError::Crashed {
            reason: "The loaded context window is too small for chat.".into(), oom: false,
        })?;
        let mut messages = req.messages.clone();
        if let Some(system) = messages.iter_mut().find(|m| m.role == "system") {
            system.content = super::thinking::parameter_system(model.n_params(), &system.content);
        } else {
            let system = super::thinking::parameter_system(model.n_params(), "");
            if !system.is_empty() { messages.insert(0, GenMessage { role: "system".into(), content: system }); }
        }
        let (tokens, history_complete) = build_prompt(model, &messages, budget)?;
        if tokens.is_empty() {
            return Err(EngineError::Crashed {
                reason: "empty prompt".into(),
                oom: false,
            });
        }

        let max_tokens = requested_max.min(n_ctx.saturating_sub(tokens.len() + 8));
        ctx.clear_kv_cache();

        // Speed profile (default off): restore the longest evaluated prompt start, snapshot new cut points.
        let reuse = super::prefix_reuse::enabled();
        let mut pos: i32 = 0;
        let mut cuts: Vec<usize> = Vec::new();
        if reuse {
            if let Some(i) = super::prefix_reuse::pick(&lm.snapshots, &tokens) {
                if ctx.state_seq_set(&lm.snapshots[i].state, 0).is_ok() {
                    pos = lm.snapshots[i].tokens.len() as i32;
                } else {
                    ctx.clear_kv_cache();
                }
            }
            let mut candidates: Vec<Vec<LlamaToken>> = Vec::new();
            if messages.first().is_some_and(|m| m.role == "system") {
                candidates.extend(template_prefix_tokens(model, &messages[..1]));
            }
            candidates.extend(template_prefix_tokens(model, &messages));
            cuts = super::prefix_reuse::cut_points(&tokens, &candidates, pos as usize);
        }

        // Prompt processing in n_batch chunks; logits only for the last token.
        let mut batch = LlamaBatch::new(N_BATCH as usize, 1);
        let n_prompt = tokens.len();
        let prompt_started = Instant::now();
        while (pos as usize) < n_prompt {
            let mut end = (pos as usize + N_BATCH as usize).min(n_prompt);
            if let Some(c) = cuts.iter().copied().find(|c| *c > pos as usize && *c < end) { end = c; }
            batch.clear();
            for i in pos as usize..end {
                batch
                    .add(tokens[i], i as i32, &[0], i + 1 == n_prompt)
                    .map_err(|e| EngineError::Crashed {
                        reason: format!("batch: {e}"),
                        oom: false,
                    })?;
            }
            if stop.load(Ordering::Relaxed) {
                return Ok(GenerateOutcome::Stopped { tokens: 0 });
            }
            ctx.decode(&mut batch).map_err(|e| {
                let reason = format!("decode (prompt): {e}");
                let oom = looks_like_oom(&reason);
                EngineError::Crashed { reason, oom }
            })?;
            pos = end as i32;
            if reuse && cuts.contains(&end) {
                if let Ok(state) = ctx.state_seq_get(0, llama_cpp_2::LlamaStateSeqFlags::default()) {
                    let bytes = state.byte_len();
                    super::prefix_reuse::remember(&mut lm.snapshots, super::prefix_reuse::Snapshot { tokens: tokens[..end].to_vec(), state, bytes });
                }
            }
        }

        let prompt_ms = prompt_started.elapsed().as_millis() as u64;
        let mut sampler = if req.deterministic { LlamaSampler::greedy() } else { LlamaSampler::chain_simple([
            LlamaSampler::top_k(40),
            LlamaSampler::top_p(0.9, 1),
            LlamaSampler::temp(0.7),
            LlamaSampler::dist(seed_from_clock()),
        ]) };

        let mut produced: u32 = 0;
        let mut first_token_ms: Option<u64> = None;
        let mut speed_sample: Option<(Instant, u32)> = None;
        // Byte accumulator so a multi-byte character split across tokens is
        // never emitted as a broken piece.
        let mut pending: Vec<u8> = Vec::new();
        let mut stops = crate::stops::StopBuffer::new((0..model.n_vocab()).map(LlamaToken::new).filter_map(|t| {
            if model.is_eog_token(t) || t == model.token_eos() {
                model.token_to_piece_bytes(t, 512, true, None).ok().and_then(|b| String::from_utf8(b).ok())
            } else { None }
        }).collect());
        let mut length_limited = false;
        let architecture = model.meta_val_str("general.architecture").unwrap_or_default();
        let supported_thinking = matches!(architecture.as_str(), "qwen3" | "qwen35" | "qwen35moe" | "gemma4");
        let mut thought_text = String::new();
        let mut thought_started: Option<Instant> = None;
        let mut thought_tokens = 0u32;
        let mut budget_used = false;
        loop {
            if stop.load(Ordering::Relaxed) { return Ok(GenerateOutcome::Stopped { tokens: produced }); }
            let pending_thought = if architecture == "gemma4" {
                thought_text.rfind("<|channel>thought").is_some_and(|open| thought_text.rfind("<channel|>").map_or(true, |close| close < open))
            } else {
                thought_text.rfind("<think>").is_some_and(|open| thought_text.rfind("</think>").map_or(true, |close| close < open))
            };
            if supported_thinking && pending_thought && !budget_used &&
                (super::thinking::exhausted(thought_tokens, thought_started.map_or(0, |t| t.elapsed().as_millis() as u64), true)
                    || (produced as usize + 256 >= max_tokens)) {
                // Continue the same KV history in the answer channel, reserving
                // output space. These are injected control tokens, not sampled tokens.
                let bridge = super::thinking::answer_bridge(&architecture);

                let forced = model.str_to_token(bridge, AddBos::Never).map_err(|e| EngineError::Crashed { reason: e.to_string(), oom: false })?;
                for token in forced {
                    if stop.load(Ordering::Relaxed) { return Ok(GenerateOutcome::Stopped { tokens: produced }); }
                    if pos as usize >= n_ctx - 1 { break; }
                    batch.clear();
                    batch.add(token, pos, &[0], true).map_err(|e| EngineError::Crashed { reason: e.to_string(), oom: false })?;
                    ctx.decode(&mut batch).map_err(|e| EngineError::Crashed { reason: e.to_string(), oom: false })?;
                    pos += 1;
                }
                sink.emit(EngineEvent::Token { chat_id: req.chat_id.clone(), message_id: req.message_id.clone(), text: bridge.into() });
                thought_text.push_str(bridge);
                budget_used = true;
            }
            if produced as usize >= max_tokens || pos as usize >= n_ctx - 1 {
                length_limited = true;
                break;
            }
            if pending_thought { thought_tokens += 1; }
            let token = sampler.sample(ctx, -1);
            if model.is_eog_token(token) {
                break;
            }
            let bytes = model
                .token_to_piece_bytes(token, 64, architecture == "gemma4", None)
                .or_else(|_| model.token_to_piece_bytes(token, 512, architecture == "gemma4", None))
                .unwrap_or_default();
            pending.extend_from_slice(&bytes);
            if let Some(text) = take_valid_utf8(&mut pending) {
                let text = stops.push(&text);
                thought_text.push_str(&text);
                if supported_thinking && (thought_text.contains("<think>") || thought_text.contains("<|channel>thought")) {
                    thought_started.get_or_insert_with(Instant::now);
                }
                if !text.is_empty() {
                    if first_token_ms.is_none() {
                        first_token_ms = Some(t0.elapsed().as_millis() as u64);
                    }
                    sink.emit(EngineEvent::Token {
                        chat_id: req.chat_id.clone(),
                        message_id: req.message_id.clone(),
                        text,
                    });
                }
            }
            // Count the real sampled token even when its text ends the reply.
            // StopBuffer may emit a visible prefix before finding the marker.
            produced += 1;
            if cfg!(target_os = "windows") && first_token_ms.is_some() && !stops.stopped {
                let (started, count) = *speed_sample.get_or_insert_with(|| (Instant::now(), produced));
                let elapsed = started.elapsed();
                if elapsed >= std::time::Duration::from_secs(1) && produced > count {
                    sink.emit(EngineEvent::GenerationSpeed {
                        chat_id: req.chat_id.clone(),
                        message_id: req.message_id.clone(),
                        tokens_per_sec: f64::from(produced - count) / elapsed.as_secs_f64(),
                    });
                    speed_sample = Some((Instant::now(), produced));
                }
            }
            if stops.stopped { break; }
            if stop.load(Ordering::Relaxed) {
                return Ok(GenerateOutcome::Stopped { tokens: produced });
            }
            batch.clear();
            batch
                .add(token, pos, &[0], true)
                .map_err(|e| EngineError::Crashed {
                    reason: format!("batch: {e}"),
                    oom: false,
                })?;
            ctx.decode(&mut batch).map_err(|e| {
                let reason = format!("decode: {e}");
                let oom = looks_like_oom(&reason);
                EngineError::Crashed { reason, oom }
            })?;
            pos += 1;
        }
        if !pending.is_empty() {
            let text = String::from_utf8_lossy(&pending).to_string();
            let text = stops.push(&text);
            if !text.is_empty() {
                if first_token_ms.is_none() { first_token_ms = Some(t0.elapsed().as_millis() as u64); }
                sink.emit(EngineEvent::Token {
                    chat_id: req.chat_id.clone(),
                    message_id: req.message_id.clone(),
                    text,
                });
            }
        }
        if produced > 0 {
            let gen_ms = first_token_ms
                .map(|f| (t0.elapsed().as_millis() as u64).saturating_sub(f))
                .unwrap_or(1)
                .max(1);
            if let Some(dir) = super::backend_choice::cache_dir() {
                let sha = lm.weight_sha256.clone().unwrap_or_else(|| lm.model_id.clone());
                let plan_hash = super::run_plan::plan_hash(&lm.run_plan);
                let key = super::backend_choice::speed_receipt_key(&sha, &plan_hash);
                let decode = (produced.max(1) as f64) / (gen_ms.max(1) as f64 / 1000.0);
                let _ = super::backend_choice::remember_speed_receipt(
                    dir,
                    &key,
                    super::backend_choice::SpeedReceipt {
                        sha256: sha,
                        plan_hash,
                        prefill_ms: prompt_ms,
                        decode_tok_s: decode,
                        cold_start_s: first_token_ms.map(|f| f as f64 / 1000.0),
                        ssd_mbps: 0.0,
                        recorded_at: crate::store::now_iso(),
                    },
                );
            }
        }
        let outcome = completed_generation(produced, first_token_ms, history_complete, Some(fill_pct(pos.max(0) as usize, n_ctx)))?;
        if length_limited { Ok(GenerateOutcome::LengthLimited { tokens: produced, first_token_ms, history_complete, context_fill_pct: Some(fill_pct(pos.max(0) as usize, n_ctx)) }) } else { Ok(outcome) }
    }

    fn unload(&mut self) {
        self.loaded = None;
        self.failed = false;
    }

    fn status(&self) -> EngineStatus {
        let mut s = EngineStatus::idle(self.name());
        if let Some(lm) = &self.loaded {
            s.context_tokens = Some(lm.context_tokens);
            s.state = EngineStateKind::Ready;
            s.model_id = Some(lm.model_id.clone());
            s.model_name = Some(lm.model_name.clone());
            s.device = Some(lm.device);
            s.gpu_expected = lm.gpu_expected;
            let _ = lm.gpu_layers;
        } else if self.failed {
            s.state = EngineStateKind::Failed;
        }
        s
    }
}

/// Split off the longest valid UTF-8 prefix of `buf`, leaving any trailing
/// partial character for the next token.
fn take_valid_utf8(buf: &mut Vec<u8>) -> Option<String> {
    match std::str::from_utf8(buf) {
        Ok(s) => {
            let out = s.to_string();
            buf.clear();
            Some(out)
        }
        Err(e) => {
            let ok = e.valid_up_to();
            if e.error_len().is_some() {
                // Genuinely invalid byte: replace and move on.
                let out = String::from_utf8_lossy(buf).to_string();
                buf.clear();
                return Some(out);
            }
            if ok == 0 {
                return None;
            }
            let out = String::from_utf8(buf[..ok].to_vec()).ok()?;
            buf.drain(..ok);
            Some(out)
        }
    }
}

fn seed_from_clock() -> u32 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| (d.as_nanos() & 0xffff_ffff) as u32)
        .unwrap_or(42)
}

#[cfg(test)]
mod tests {
    #[test]
    fn metal_warmup_requires_eligible_local_offload() {
        assert!(metal_warmup_eligible(true, false, false, 1, true));
        for (apple, cpu, cluster, layers, supported) in [
            (false, false, false, 999, true),
            (true, true, false, 999, true),
            (true, false, true, 999, true),
            (true, false, false, 0, true),
            (true, false, false, 999, false),
        ] {
            assert!(!metal_warmup_eligible(apple, cpu, cluster, layers, supported));
        }
    }

    #[test]
    #[ignore = "requires HB_TEST_GGUF inside the lane"]
    fn mac_warmup_cancellation_leaves_context_usable() {
        let path = std::env::var("HB_TEST_GGUF").expect("explicit lane-local GGUF required");
        let sink = Arc::new(RecordingSink::default());
        let mut engine = LlamaEngine::new();
        engine.load(&LoadRequest { model_id: "starter".into(), model_name: "Qwen 3".into(), path, expected_sha256: None }, sink.clone(), &AtomicBool::new(false)).unwrap();
        assert!(!sink.snapshot().iter().any(|e| matches!(e, EngineEvent::Token { .. })));
        let lm = engine.loaded.as_mut().unwrap();
        assert!(matches!(warm_up_context(&lm.model, lm.ctx.as_mut().unwrap(), &AtomicBool::new(true)), Err(EngineError::NotLoaded)));
        warm_up_context(&lm.model, lm.ctx.as_mut().unwrap(), &AtomicBool::new(false)).unwrap();
        assert_eq!(engine.status().state, EngineStateKind::Ready);
    }

    #[test]
    fn safety_output_budget_preserves_history_and_exposes_free_context() {
        let (maximum, prompt_budget) = generation_limits(4096, 4096).unwrap();
        assert_eq!(prompt_budget, 3832);
        assert_eq!(maximum.min(4096usize.saturating_sub(1000 + 8)), 3088);
        assert!(maximum > 768);
    }
    #[test]
    fn thread_plan_uses_physical_cores_and_all_logical_for_prefill() {
        use super::thread_plan;
        assert_eq!(thread_plan(16, Some(8), false), (8, 16)); // i7-10700, SMT
        assert_eq!(thread_plan(8, Some(8), false), (8, 8)); // no SMT: was 4 before
        assert_eq!(thread_plan(20, Some(12), false), (12, 16)); // hybrid P+E, prefill capped
        assert_eq!(thread_plan(64, Some(32), false), (16, 16)); // capped
        assert_eq!(thread_plan(16, None, false), (8, 16)); // unknown: SMT guess
        assert_eq!(thread_plan(2, None, false), (2, 2));
        assert_eq!(thread_plan(1, None, false), (2, 2));
        assert_eq!(thread_plan(10, Some(10), true), (5, 5)); // macOS unchanged
        assert_eq!(thread_plan(16, Some(16), true), (8, 8));
    }

    use super::*;

    #[test]
    fn small_apple_silicon_hosts_bound_prefill_workspace() {
        assert_eq!(prefill_microbatch(true,16 * 1024u64.pow(3)),128);
        assert_eq!(prefill_microbatch(true,8 * 1024u64.pow(3)),128);
        assert_eq!(prefill_microbatch(true,32 * 1024u64.pow(3)),512);
        assert_eq!(prefill_microbatch(false,16 * 1024u64.pow(3)),512);
    }

    #[test]
    fn qwen_nonthinking_prefix_matches_the_template_without_changing_user_messages() {
        let messages = vec![GenMessage {role:"system".into(),content:"/no_think".into()},
            GenMessage {role:"user".into(),content:"hello".into()}];
        let mut prompt = "<|im_start|>assistant\n".to_string();
        finish_nonthinking_prompt(&mut prompt,"qwen3",&messages);
        assert_eq!(prompt,"<|im_start|>assistant\n<think>\n\n</think>\n\n");
        let once = prompt.clone(); finish_nonthinking_prompt(&mut prompt,"qwen3",&messages); assert_eq!(prompt,once);
        for (arch, history) in [("llama",messages.as_slice()),("qwen3",&messages[1..])] {
            let mut prompt = "assistant\n".to_string(); finish_nonthinking_prompt(&mut prompt,arch,history);
            assert_eq!(prompt,"assistant\n");
        }
        assert_eq!(messages[1].content,"hello");
    }

    #[test]
    fn qwen35_nonthinking_honors_the_actual_tug_system_prompt_suffix() {
        for architecture in ["qwen3", "qwen35", "qwen35moe"] {
            let messages = vec![GenMessage { role: "system".into(),
                content: "You are Tug, a helper that runs on this computer.\n\n/no_think\n".into() },
                GenMessage { role: "user".into(), content: "Write a short email.".into() }];
            let mut prompt = "<|im_start|>assistant\n".to_string();
            finish_nonthinking_prompt(&mut prompt, architecture, &messages);
            assert_eq!(prompt, "<|im_start|>assistant\n<think>\n\n</think>\n\n");
            let once = prompt.clone();
            finish_nonthinking_prompt(&mut prompt, architecture, &messages);
            assert_eq!(prompt, once);
            assert_eq!(prompt_history_content(architecture, "assistant", "<think>private reasoning</think>\nAnswer"), "Answer");
        }
        for (architecture, role, content) in [("llama", "system", "/no_think"),
            ("qwen35", "user", "/no_think"), ("qwen35", "system", "Explain /no_think"),
            ("qwen35", "system", "/no_think\n/think")] {
            let messages = vec![GenMessage { role: role.into(), content: content.into() }];
            let mut prompt = "assistant\n".to_string();
            finish_nonthinking_prompt(&mut prompt, architecture, &messages);
            assert_eq!(prompt, "assistant\n");
        }
    }

    #[test]
    fn qwen35_nonthinking_mode_survives_a_trimmed_prompt_window() {
        let messages = vec![GenMessage { role: "system".into(), content: "You are Tug.\n/no_think".into() },
            GenMessage { role: "user".into(), content: "An earlier question".into() },
            GenMessage { role: "assistant".into(), content: "An earlier answer".into() },
            GenMessage { role: "user".into(), content: "The latest question".into() }];
        let mut prompt = "<|im_start|>user\nThe latest question<|im_end|>\n<|im_start|>assistant\n".to_string();
        finish_nonthinking_prompt(&mut prompt, "qwen35", &messages);
        assert!(prompt.ends_with("<think>\n\n</think>\n\n"));
        assert!(!prompt.contains("An earlier"));
        assert!(!prompt.contains("You are Tug"));
    }

    #[test]
    fn backend_lease_releases_last_owner_and_can_reinitialize() {
        let first = backend().unwrap();
        let second = backend().unwrap();
        assert!(Arc::ptr_eq(first.0.as_ref().unwrap(), second.0.as_ref().unwrap()));
        let weak = Arc::downgrade(first.0.as_ref().unwrap());
        drop(first);
        assert!(weak.upgrade().is_some());
        drop(second);
        // This targeted lifecycle test runs without a concurrent model load.
        assert!(weak.upgrade().is_none(), "the final model must release its backend");
        let next = backend().expect("backend may initialize after ordered release");
        drop(next);
        assert!(BACKEND.get().unwrap().lock().unwrap().upgrade().is_none());
    }

    #[test]
    fn unsupported_chat_architecture_reports_actionable_load_failure_without_weights() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("friendly-name.gguf");
        // One valid tensor and t5 architecture metadata, no native allocation.
        let mut bytes = b"GGUF".to_vec(); bytes.extend(3u32.to_le_bytes());
        bytes.extend(1u64.to_le_bytes()); bytes.extend(1u64.to_le_bytes());
        bytes.extend(20u64.to_le_bytes()); bytes.extend(b"general.architecture"); bytes.extend(8u32.to_le_bytes());
        bytes.extend(2u64.to_le_bytes()); bytes.extend(b"t5");
        bytes.extend(1u64.to_le_bytes()); bytes.push(b'w'); bytes.extend(1u32.to_le_bytes());
        bytes.extend(8u64.to_le_bytes()); bytes.extend(0u32.to_le_bytes()); bytes.extend(0u64.to_le_bytes());
        bytes.resize(160, 0); std::fs::write(&path, bytes).unwrap();
        let sink = Arc::new(RecordingSink::default());
        let mut engine = LlamaEngine::new();
        let error = engine.load(&LoadRequest { model_id: "m".into(), model_name: "Synthetic".into(), path: path.to_string_lossy().into(), expected_sha256: None, }, sink.clone(), &AtomicBool::new(false)).unwrap_err();
        assert!(error.to_string().contains("Qwen"));
        assert_eq!(engine.status().state, EngineStateKind::Failed);
        assert!(matches!(&sink.snapshot()[..], [EngineEvent::LoadFailed { reason, oom: false, .. }] if reason.contains("cannot chat")));
    }

    #[test]
    fn context_window_never_exceeds_training_or_the_app_cap() {
        assert_eq!(bounded_context_tokens(2048).map(NonZeroU32::get), Some(2048));
        assert_eq!(bounded_context_tokens(32768).map(NonZeroU32::get), Some(N_CTX));
        assert_eq!(bounded_context_tokens(0), None);
    }

    #[test]
    fn generation_uses_the_loaded_context_and_reserves_prompt_room() {
        assert_eq!(generation_limits(2048, 1024), Some((1024, 1784)));
        assert_eq!(generation_limits(4096, 1024), Some((1024, 3832)));
        assert_eq!(generation_limits(2048, u32::MAX), Some((1976, 1784)));
        assert_eq!(generation_limits(32, 1024), Some((1, 23)));
        assert_eq!(generation_limits(9, 1), None);
        assert_eq!(generation_limits(0, 1), None);
    }

    #[test]
    fn qwen3_prompt_history_excludes_completed_and_unfinished_thinking() {
        for (raw, expected) in [
            ("<think>Private work.</think>\n\nFinal answer.", "Final answer."),
            ("Template-opened thinking.</think>\nFinal answer.", "Final answer."),
            ("<think>Stopped without a final answer.", ""),
            ("<think>First.</think>Visible answer.<think>Unfinished follow-up", "Visible answer."),
        ] {
            assert_eq!(prompt_history_content("qwen3", "assistant", raw), expected);
        }
    }

    #[test]
    fn prompt_history_preserves_user_system_and_other_model_content() {
        let raw = "<think>Literal text.</think>\nAnswer.";
        for role in ["user", "system"] {
            assert_eq!(prompt_history_content("qwen3", role, raw), raw);
        }
        for architecture in ["qwen2", "llama", ""] {
            assert_eq!(prompt_history_content(architecture, "assistant", raw), raw);
        }
        let plain = "  Ordinary answer.\n<b>Literal markup.</b>\n";
        assert_eq!(prompt_history_content("qwen3", "assistant", plain), plain);
    }

    #[test]
    fn gemma3_prompt_adds_declared_bos_exactly_once() {
        let bos = LlamaToken::new(2);
        let body = vec![LlamaToken::new(105), LlamaToken::new(10)];
        let mut tokens = body.clone();
        ensure_prompt_bos(&mut tokens, "gemma3", Some("true"), bos).unwrap();
        assert_eq!(tokens, [vec![bos], body].concat());
        let once = tokens.clone();
        ensure_prompt_bos(&mut tokens, "gemma3", Some("true"), bos).unwrap();
        assert_eq!(tokens, once);
        assert!(ensure_prompt_bos(&mut tokens, "gemma3", Some("true"), LlamaToken::new(-1)).is_err());
    }

    #[test]
    fn mistral_prompt_adds_declared_bos_without_duplicating_existing_bos() {
        // Mistral-Small-24B-Instruct-2501: architecture=llama, add_bos=true,
        // BOS=1. The pinned Mistral C formatter starts directly with [INST].
        let bos = LlamaToken::new(1);
        let body = vec![LlamaToken::new(3), LlamaToken::new(100)];
        let mut tokens = body.clone();
        ensure_prompt_bos(&mut tokens, "llama", Some("true"), bos).unwrap();
        assert_eq!(tokens, [vec![bos], body].concat());
        // A formatted token stream that already supplies BOS keeps one copy.
        let once = tokens.clone();
        ensure_prompt_bos(&mut tokens, "llama", Some("true"), bos).unwrap();
        assert_eq!(tokens, once);
        assert!(ensure_prompt_bos(&mut tokens, "llama", Some("true"), LlamaToken::new(-1)).is_err());
        let llama3_bos = LlamaToken::new(128000);
        let mut llama3 = vec![llama3_bos, LlamaToken::new(128006)];
        let unchanged = llama3.clone();
        ensure_prompt_bos(&mut llama3, "llama", Some("true"), llama3_bos).unwrap();
        assert_eq!(llama3, unchanged);
    }

    #[test]
    fn prompt_bos_preserves_other_architectures_and_missing_metadata() {
        let original = vec![LlamaToken::new(105), LlamaToken::new(10)];
        for (architecture, declared) in [("qwen3", Some("true")), ("", Some("true")),
            ("gemma3", None), ("gemma3", Some("false")), ("gemma3", Some("unknown")),
            ("llama", None), ("llama", Some("false")), ("llama", Some("unknown"))] {
            let mut tokens = original.clone();
            ensure_prompt_bos(&mut tokens, architecture, declared, LlamaToken::new(2)).unwrap();
            assert_eq!(tokens, original);
        }
    }

    #[test]
    fn empty_generation_is_an_error_without_fabricated_first_token() {
        assert!(matches!(completed_generation(0, None, true, Some(1)), Err(EngineError::Crashed { oom: false, .. })));
        assert!(completed_generation(1, None, true, Some(1)).is_err());
        assert_eq!(completed_generation(1, Some(0), true, Some(1)).unwrap(), GenerateOutcome::Complete {
            tokens: 1, first_token_ms: Some(0), history_complete: true, context_fill_pct: Some(1),
        });
}



    /// DA-12a threshold arithmetic: a measured fill, clamped, never invented.
    #[test]
    fn fill_pct_is_measured_and_clamped() {
        assert_eq!(fill_pct(0, 3000), 0);
        assert_eq!(fill_pct(2400, 3000), 80);
        assert_eq!(fill_pct(9000, 3000), 100);
        assert_eq!(fill_pct(10, 0), 100);
    }

    /// The known local copy of Qwen2.5 0.5B Instruct (Q4_K_M). Override with
    /// HB_TEST_GGUF. If neither exists the test SKIPS honestly (it prints why)
    /// rather than pretending a token was produced.
    fn model_path() -> Option<String> {
        let p = std::env::var("HB_TEST_GGUF").unwrap_or_else(|_| {
            "/tmp/tug-local-engine-fixture.gguf"
                .to_string()
        });
        std::path::Path::new(&p).is_file().then_some(p)
    }

    #[cfg(unix)]
    #[test]
    fn sec2_real_parser_uses_verified_inode_after_path_swap() {
        let Some(source) = model_path() else {
            eprintln!("SKIP native pathname-swap proof: set HB_TEST_GGUF");
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("model.gguf");
        std::fs::copy(source, &path).unwrap();
        let mut file = crate::paths::open_owned(&path, false, false).unwrap();
        let (_, bytes) = crate::verify::sha256_handle(&mut file, |_, _| {}, || false).unwrap();
        assert!(bytes > 0);
        std::fs::rename(&path, dir.path().join("verified.gguf")).unwrap();
        std::fs::write(&path, b"hostile replacement, not a GGUF").unwrap();
        let parser = crate::verify::ParserFile::new(file).unwrap();
        let params = LlamaModelParams::default().with_n_gpu_layers(0);
        let lease = backend().unwrap();
        let model = unsafe { LlamaModel::load_from_file_ptr(lease.get(), parser.as_ptr(), &params) }
            .expect("native parser must load the verified inode, not the replacement pathname");
        assert!(model.n_vocab() > 0);
    }

    #[test]
    fn utf8_accumulator_holds_partial_characters() {
        let mut buf = vec![0xE2, 0x80]; // first two bytes of "…"
        assert_eq!(take_valid_utf8(&mut buf), None);
        buf.push(0xA6);
        assert_eq!(take_valid_utf8(&mut buf).as_deref(), Some("…"));
        assert!(buf.is_empty());
        let mut buf2 = b"ab\xE2\x80".to_vec();
        assert_eq!(take_valid_utf8(&mut buf2).as_deref(), Some("ab"));
        assert_eq!(buf2, vec![0xE2, 0x80]);
    }

    /// THE proof: a real model, a real first token, measured on this machine.
    #[test]
    #[ignore = "requires local exact-file model and case packet; run under the heavy-build lock"]
    fn starter_task_quality() {
        let path = std::env::var("HB_TEST_GGUF").expect("exact model path required");
        let cases: Vec<serde_json::Value> = serde_json::from_str(&std::fs::read_to_string(std::env::var("HB_STARTER_CASES").unwrap()).unwrap()).unwrap();
        let mut eng = LlamaEngine::new();
        let loaded = eng.load(&LoadRequest { model_id: "starter".into(), model_name: "Qwen 3".into(), path, expected_sha256: None, }, Arc::new(RecordingSink::default()), &AtomicBool::new(false)).unwrap();
        let mut rows = Vec::new();
        for repeat in 0..3 {
            for case in &cases {
                let sink = Arc::new(RecordingSink::default());
                let start = Instant::now();
                eng.generate(&GenerateRequest { images: vec![], local_only: true, deterministic: true, chat_id: format!("task-{repeat}"), message_id: "answer".into(),
                    messages: vec![GenMessage { role: "system".into(), content: "/no_think".into() }, GenMessage { role: "user".into(), content: case["prompt"].as_str().unwrap().into() }], max_tokens: 160 }, sink.clone(), &AtomicBool::new(false)).unwrap();
                let answer = sink.snapshot().into_iter().filter_map(|e| match e { EngineEvent::Token { text, .. } => Some(text), _ => None }).collect::<Vec<_>>().concat();
                rows.push(serde_json::json!({"id":case["id"],"tone":case["tone"],"repeat":repeat,"answer":answer,"seconds":start.elapsed().as_secs_f64(),"loadMs":loaded.load_ms}));
            }
        }
        std::fs::write(std::env::var("HB_STARTER_RESULT").unwrap(), serde_json::to_string_pretty(&rows).unwrap()).unwrap();
    }

    #[test]
    fn real_first_token_from_qwen_0_5b() {
        let Some(path) = model_path() else {
            eprintln!("SKIP real_first_token: no GGUF at the known path / HB_TEST_GGUF");
            return;
        };
        let sink = Arc::new(RecordingSink::default());
        let mut eng = LlamaEngine::new();
        let cancel = AtomicBool::new(false);
        let loaded = eng
            .load(
                &LoadRequest {
                    model_id: "qwen2.5-0.5b".into(),
                    model_name: "Qwen2.5 0.5B".into(),
                    path: path.clone(), expected_sha256: None,
                },
                sink.clone(),
                &cancel,
            )
            .expect("model loads");
        let ev = sink.snapshot();
        assert!(matches!(ev[0], EngineEvent::LoadPhase { phase: LoadPhase::LoadingFile, .. }));
        assert!(ev.iter().any(|e| matches!(e, EngineEvent::LoadProgress { fraction, .. } if *fraction >= 0.99)));
        assert!(ev.iter().any(|e| matches!(e, EngineEvent::LoadPhase { phase: LoadPhase::WarmingUp, .. })));
        assert_eq!(eng.status().state, EngineStateKind::Ready);
        eprintln!(
            "loaded in {} ms · device {:?} · gpu_layers {} · gpu_expected {}",
            loaded.load_ms, loaded.device, loaded.gpu_layers, loaded.gpu_expected
        );

        let stop = AtomicBool::new(false);
        let t0 = Instant::now();
        let out = eng
            .generate(
                &GenerateRequest { images: vec![], local_only: false,
                    chat_id: "c".into(),
                    message_id: "a1".into(),
                    messages: vec![GenMessage {
                        role: "user".into(),
                        content: "Say hello and name the planet we live on.".into(),
                    }],
                    max_tokens: 24,
                    deterministic: false,
                },
                sink.clone(),
                &stop,
            )
            .expect("generation runs");
        let tokens: Vec<String> = sink
            .snapshot()
            .into_iter()
            .filter_map(|e| match e {
                EngineEvent::Token { text, .. } => Some(text),
                _ => None,
            })
            .collect();
        let answer = tokens.concat();
        eprintln!("first token in {:?} · {} pieces · answer: {answer:?}", out, tokens.len());
        assert!(!tokens.is_empty(), "a REAL token must have been emitted");
        match out {
            GenerateOutcome::Complete { tokens: n, first_token_ms, history_complete, .. } => {
                assert!(n >= 1);
                assert!(first_token_ms.is_some(), "first token time is measured");
                assert!(history_complete);
            }
            GenerateOutcome::Stopped { .. } => panic!("not stopped"),
            GenerateOutcome::LengthLimited { tokens:n, .. } => assert!(n > 0),
        }
        assert!(t0.elapsed().as_secs() < 120);

        // Stop between tokens is honoured.
        let stop = AtomicBool::new(true);
        let out = eng
            .generate(
                &GenerateRequest { images: vec![], local_only: false,
                    chat_id: "c".into(),
                    message_id: "a2".into(),
                    messages: vec![GenMessage {
                        role: "user".into(),
                        content: "Count to one hundred.".into(),
                    }],
                    max_tokens: 64,
                    deterministic: false,
                },
                sink.clone(),
                &stop,
            )
            .expect("generation runs");
        assert!(matches!(out, GenerateOutcome::Stopped { .. }));

        eng.unload();
        assert_eq!(eng.status().state, EngineStateKind::Idle);
    }
}

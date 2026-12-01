//! llama.cpp behind the scheduler: one model, one context with N sequences.
//!
//! The backend choice is the app's: Metal on macOS, and on Windows/Linux the
//! measured CPU-vs-GPU decision cached by engine/backend_choice.rs (or
//! `HB_BACKEND`). The model is loaded once; every slot is a llama.cpp sequence
//! with its own KV cells and sampler.

use super::scheduler::{Backend, Item, Prompt, Sampling, Tok};
use super::{choose_slots, SlotPlanInput};
use crate::engine::backend_choice as bc;
use crate::engine::llama::{backend, BackendLease};
use crate::engine::GenMessage;
use llama_cpp_2::context::params::LlamaContextParams;
use llama_cpp_2::context::LlamaContext;
use llama_cpp_2::llama_batch::LlamaBatch;
use llama_cpp_2::model::params::LlamaModelParams;
use llama_cpp_2::model::{AddBos, LlamaChatMessage, LlamaModel};
use llama_cpp_2::sampling::LlamaSampler;
use llama_cpp_2::token::LlamaToken;
use std::num::NonZeroU32;
use std::time::Instant;

pub const N_BATCH: u32 = 512;

#[derive(Debug, Clone)]
pub struct LoadOptions {
    pub path: String,
    /// Tokens per slot (prompt + reply).
    pub slot_ctx: u32,
    /// Force a slot count (tests, `HB_RUNTIME_SLOTS`); None = plan from memory.
    pub slots: Option<u32>,
    /// `slots` is the user's explicit choice (see `choose_slots`).
    pub slots_explicit: bool,
}

#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LoadInfo {
    pub device: &'static str,
    pub slots: u32,
    pub slot_ctx: u32,
    pub kv_bytes_per_token: u64,
}

pub struct LlamaSlots {
    // Field order matters: the context borrows the model and must drop first.
    ctx: Option<LlamaContext<'static>>,
    samplers: Vec<LlamaSampler>,
    batch: LlamaBatch<'static>,
    model: Box<LlamaModel>,
    _lease: BackendLease,
    slots: usize,
    slot_ctx: usize,
    markers: Vec<String>,
    pub info: LoadInfo,
}

impl Drop for LlamaSlots {
    fn drop(&mut self) { self.ctx.take(); }
}

/// Generation threads: the chat engine's plan (physical cores, up to 16).
fn threads() -> i32 { super::threads::machine().0 }

/// Prompt-processing threads: every logical CPU, up to 16, like chat.
fn prefill_threads() -> i32 { super::threads::machine().1 }

fn seed_from_clock() -> u32 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.subsec_nanos() ^ d.as_secs() as u32).unwrap_or(42)
}

/// Same rule as the chat engine: is a GPU usable here, and on Windows/Linux
/// did it measure faster than the CPU for this model size?
fn offload(lease: &BackendLease, path: &str) -> (bool, bool) {
    let gpu_expected = if cfg!(target_os = "macos") {
        crate::probe::detect_gpu_libs("macos")
    } else if cfg!(any(target_os = "windows", target_os = "linux")) {
        use crate::engine::gpu_runtime as g;
        g::select_runtime_backend(&g::probe_accelerators()) != g::GpuBackendKind::Cpu
    } else {
        false
    };
    if gpu_expected && !cfg!(target_os = "macos") && measured_choice(lease, path) == bc::Choice::Cpu {
        return (false, true);
    }
    (gpu_expected, false)
}

/// The cached (or forced) CPU/GPU decision for this machine and model size;
/// measured once and cached exactly like the chat engine does when missing.
/// (engine/llama.rs is not touched: its bytes are pinned by MLX evidence.)
fn measured_choice(lease: &BackendLease, path: &str) -> bc::Choice {
    let force = bc::forced(std::env::var("HB_BACKEND").ok().as_deref());
    let bytes = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    let key = bc::cache_key(&bc::machine_fingerprint(), bytes);
    match bc::decide(bc::cache_dir(), &key, force) {
        bc::Decision::Use(choice) => choice,
        bc::Decision::Measure => match (bench(lease, path, true), bench(lease, path, false)) {
            (Ok(gpu), Ok(cpu)) => {
                let choice = bc::choose(gpu, cpu);
                if let Some(dir) = bc::cache_dir() { let _ = bc::remember(dir, &key, choice, Some(gpu), Some(cpu)); }
                choice
            }
            (Err(_), Ok(_)) => bc::Choice::Cpu,
            _ => bc::Choice::Gpu,
        },
    }
}

/// Same benchmark as the chat engine: a 64-token prompt, then 8 single-token steps.
fn bench(lease: &BackendLease, path: &str, gpu: bool) -> Result<bc::Bench, String> {
    let mut params = LlamaModelParams::default().with_n_gpu_layers(if gpu { 999 } else { 0 });
    if !gpu { params = params.with_devices(&[]).map_err(|e| e.to_string())?; }
    let model = LlamaModel::load_from_file(lease.get(), path, &params).map_err(|e| e.to_string())?;
    let ctx_params = LlamaContextParams::default().with_n_ctx(NonZeroU32::new(256)).with_n_batch(256).with_n_ubatch(256).with_n_threads(threads()).with_n_threads_batch(prefill_threads());
    let mut ctx = model.new_context(lease.get(), ctx_params).map_err(|e| e.to_string())?;
    let text = "The Hugging Bay runs AI models on your own computer, so your words stay with you. ".repeat(8);
    let mut tokens = model.str_to_token(&text, AddBos::Always).map_err(|e| e.to_string())?;
    tokens.truncate(64);
    if tokens.len() < 8 { return Err("benchmark prompt too short".into()); }
    let mut batch = LlamaBatch::new(256, 1);
    let mut step = |ctx: &mut LlamaContext<'_>, items: &[(LlamaToken, i32)]| -> Result<(), String> {
        batch.clear();
        for (i, (t, pos)) in items.iter().enumerate() { batch.add(*t, *pos, &[0], i + 1 == items.len()).map_err(|e| e.to_string())?; }
        ctx.decode(&mut batch).map_err(|e| e.to_string())?;
        let _ = ctx.get_logits_ith(batch.n_tokens() - 1);
        Ok(())
    };
    step(&mut ctx, &[(tokens[0], 0)])?;
    ctx.clear_kv_cache();
    let prompt: Vec<(LlamaToken, i32)> = tokens.iter().enumerate().map(|(i, t)| (*t, i as i32)).collect();
    let t = Instant::now();
    step(&mut ctx, &prompt)?;
    let prefill_ms = t.elapsed().as_secs_f64() * 1000.0;
    let last = *tokens.last().unwrap();
    let t = Instant::now();
    for i in 0..8 { step(&mut ctx, &[(last, tokens.len() as i32 + i)])?; }
    Ok(bc::Bench { prefill_ms, decode_ms: t.elapsed().as_secs_f64() * 1000.0 / 8.0 })
}

/// Chat prompt with the model's own template. Mirrors the chat engine's
/// template quirks (Qwen final-answer-only history, the small-model
/// `/no_think` default with a pre-closed think block, Gemma3 BOS) but never
/// drops turns: a prompt that does not fit is an error.
fn chat_tokens(model: &LlamaModel, messages: &[GenMessage], thinking: Option<bool>, budget: usize) -> Result<Vec<LlamaToken>, String> {
    let arch = model.meta_val_str("general.architecture").unwrap_or_default();
    let qwen = crate::engine::thinking::API_THINKING_ARCHS.contains(&arch.as_str());
    let mut messages = messages.to_vec();
    let preclose = crate::engine::thinking::api_messages(&arch, model.n_params(), thinking, &mut messages);
    let tmpl = model.chat_template(None).map_err(|e| format!("This model has no chat template ({e}). Use /v1/completions instead."))?;
    let chat: Vec<LlamaChatMessage> = messages.iter().map(|m| {
        let mut content = m.content.as_str();
        if qwen && m.role == "assistant" {
            content = content.rsplit_once("</think>").map_or(content, |(_, a)| a.trim_start_matches('\n'));
            content = content.split_once("<think>").map_or(content, |(v, _)| v);
        }
        LlamaChatMessage::new(m.role.clone(), content.to_owned())
    }).collect::<Result<_, _>>().map_err(|e| format!("message: {e}"))?;
    let mut prompt = model.apply_chat_template(&tmpl, &chat, true).map_err(|e| format!("chat template: {e}"))?;
    if preclose {
        // A template that already opened the block (Qwen3.5) only needs closing.
        if prompt.ends_with("<think>\n") { prompt.push_str("\n</think>\n\n"); }
        else if !prompt.ends_with("</think>\n\n") { prompt.push_str("<think>\n\n</think>\n\n"); }
    }
    let mut tokens = model.str_to_token(&prompt, AddBos::Never).map_err(|e| format!("tokenize: {e}"))?;
    if arch == "gemma3" && model.meta_val_str("tokenizer.ggml.add_bos_token").ok().as_deref() == Some("true") {
        let bos = model.token_bos();
        if bos.0 >= 0 && tokens.first() != Some(&bos) { tokens.insert(0, bos); }
    }
    if tokens.len() > budget {
        return Err(format!("The messages are {} tokens; this server allows {budget} per request. Send fewer or shorter messages.", tokens.len()));
    }
    Ok(tokens)
}

impl LlamaSlots {
    pub fn load(opts: &LoadOptions) -> Result<Self, String> {
        crate::engine::model_format::validate_chat_file(std::path::Path::new(&opts.path))?;
        let lease = backend().map_err(|e| e.to_string())?;
        let (gpu, cpu_only) = offload(&lease, &opts.path);
        // A shape the header walker cannot read keeps the pre-planner load path.
        let plan = match crate::engine::model_shape::model_shape(std::path::Path::new(&opts.path)) {
            Ok(shape) => crate::engine::run_plan::plan_for_shape(
                &crate::engine::run_plan::gated_shape(&shape),
                &crate::engine::run_plan::machine_input(gpu, std::path::Path::new(&opts.path), threads()),
            ),
            Err(_) => crate::engine::run_plan::legacy_plan(gpu),
        };
        let n_gpu = if gpu { plan.n_gpu_layers } else { 0 };
        let mut params = crate::engine::plan_apply::base_model_params(&plan, false).with_n_gpu_layers(n_gpu);
        if cpu_only { params = params.with_devices(&[]).map_err(|e| e.to_string())?; }
        let model = Box::new(LlamaModel::load_from_file(lease.get(), &opts.path, &params).map_err(|e| e.to_string())?);
        let slot_ctx = opts.slot_ctx.min(model.n_ctx_train().max(256)).max(256);
        let head_dim = (model.n_embd() as u64) / u64::from(model.n_head().max(1));
        // K and V, f16, every layer.
        let kv_per_token = 2 * u64::from(model.n_layer()) * head_dim * u64::from(model.n_head_kv().max(1)) * 2;
        let plan_input = SlotPlanInput {
            memory_bytes: crate::fit::machine_memory_bytes(),
            model_bytes: model.size(),
            kv_bytes_per_token: kv_per_token,
            slot_ctx,
            // Only Metal and CUDA batch many streams well; Vulkan/DirectML
            // GPUs (often integrated) get the CPU default.
            gpu: gpu && (cfg!(target_os = "macos") || crate::engine::gpu_runtime::probe_accelerators().cuda_available),
        };
        let planned = choose_slots(opts.slots, opts.slots_explicit, &plan_input);
        let (n_threads, n_threads_batch) = (threads(), prefill_threads());
        let legacy_ubatch = if cfg!(all(target_os = "macos", target_arch = "aarch64")) && crate::fit::machine_memory_bytes() <= 16 * 1024u64.pow(3) { 128 } else { N_BATCH };
        let ubatch = legacy_ubatch.min(plan.prefill_ubatch);
        // SAFETY: `model` is boxed (stable address) and outlives the context;
        // Drop takes the context first.
        let model_ref: &'static LlamaModel = unsafe { &*(&*model as *const LlamaModel) };
        let mut slots = planned.max(1);
        let ctx = loop {
            let params = LlamaContextParams::default()
                .with_n_ctx(NonZeroU32::new(slots * slot_ctx))
                .with_n_seq_max(slots)
                .with_kv_unified(false)
                .with_n_batch(N_BATCH)
                .with_n_ubatch(ubatch)
                .with_n_threads(n_threads)
                .with_n_threads_batch(n_threads_batch);
            match model_ref.new_context(lease.get(), params) {
                Ok(c) => break c,
                // Not enough memory for this many KV caches: halve and retry.
                Err(_) if slots > 1 => slots /= 2,
                Err(e) => return Err(format!("context: {e}")),
            }
        };
        let gpu_used = gpu && lease.get().supports_gpu_offload();
        let markers = (0..model.n_vocab()).map(LlamaToken::new)
            .filter(|t| model.is_eog_token(*t) || *t == model.token_eos())
            .filter_map(|t| model.token_to_piece_bytes(t, 512, true, None).ok().and_then(|b| String::from_utf8(b).ok()))
            .collect();
        let info = LoadInfo { device: if gpu_used { "gpu" } else { "cpu" }, slots, slot_ctx, kv_bytes_per_token: kv_per_token };
        Ok(LlamaSlots {
            ctx: Some(ctx),
            samplers: (0..slots).map(|_| LlamaSampler::greedy()).collect(),
            batch: LlamaBatch::new(N_BATCH as usize, 1),
            model,
            _lease: lease,
            slots: slots as usize,
            slot_ctx: slot_ctx as usize,
            markers,
            info,
        })
    }

    fn ctx(&mut self) -> &mut LlamaContext<'static> { self.ctx.as_mut().expect("context") }
}

impl Backend for LlamaSlots {
    fn slots(&self) -> usize { self.slots }
    fn slot_ctx(&self) -> usize { self.slot_ctx }
    fn n_batch(&self) -> usize { N_BATCH as usize }

    fn tokenize(&self, prompt: &Prompt, budget: usize) -> Result<Vec<Tok>, String> {
        let tokens = match prompt {
            Prompt::Chat(messages, thinking) => chat_tokens(&self.model, messages, *thinking, budget)?,
            Prompt::Text(text) => {
                let tokens = self.model.str_to_token(text, AddBos::Always).map_err(|e| e.to_string())?;
                if tokens.len() > budget {
                    return Err(format!("The prompt is {} tokens; this server allows {budget} per request.", tokens.len()));
                }
                tokens
            }
        };
        Ok(tokens.into_iter().map(|t| t.0).collect())
    }

    fn reset_slot(&mut self, slot: usize, s: &Sampling) {
        let _ = self.ctx().clear_kv_cache_seq(Some(slot as u32), None, None);
        self.samplers[slot] = if s.temperature <= 0.0 {
            LlamaSampler::greedy()
        } else {
            LlamaSampler::chain_simple([
                LlamaSampler::top_k(s.top_k.max(1)),
                LlamaSampler::top_p(s.top_p.clamp(0.01, 1.0), 1),
                LlamaSampler::temp(s.temperature),
                LlamaSampler::dist(if s.seed == 0 { seed_from_clock() } else { s.seed }),
            ])
        };
    }

    fn decode(&mut self, items: &[Item]) -> Result<(), String> {
        self.batch.clear();
        for it in items {
            self.batch.add(LlamaToken(it.token), it.pos, &[it.slot as i32], it.logits).map_err(|e| e.to_string())?;
        }
        let ctx = self.ctx.as_mut().expect("context");
        ctx.decode(&mut self.batch).map_err(|e| e.to_string())
    }

    fn sample(&mut self, slot: usize, row: i32) -> Tok {
        let ctx = self.ctx.as_ref().expect("context");
        self.samplers[slot].sample(ctx, row).0
    }

    fn is_eog(&self, token: Tok) -> bool { self.model.is_eog_token(LlamaToken(token)) }

    fn piece(&self, token: Tok) -> Vec<u8> {
        let t = LlamaToken(token);
        self.model.token_to_piece_bytes(t, 64, false, None)
            .or_else(|_| self.model.token_to_piece_bytes(t, 512, false, None))
            .unwrap_or_default()
    }

    fn end_markers(&self) -> Vec<String> { self.markers.clone() }

    fn opens_thinking(&self, tokens: &[Tok]) -> bool {
        let tail = &tokens[tokens.len().saturating_sub(4)..];
        let text: Vec<u8> = tail.iter()
            .flat_map(|t| self.model.token_to_piece_bytes(LlamaToken(*t), 64, true, None).unwrap_or_default())
            .collect();
        String::from_utf8_lossy(&text).trim_end().ends_with("<think>")
    }
}

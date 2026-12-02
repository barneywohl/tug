//! The Engine interface (W3 · F8 owns every engine/running state).
//!
//! F8 = this module. The chat surface (F6, the React side) renders the events
//! below VERBATIM — it never invents a state, never computes fit, and never
//! claims `running` before a real `Ready`, nor an answer before a real `Token`.
//!
//! Two implementations:
//! - `llama::LlamaEngine` (feature `llama-engine`, DEFAULT) — llama.cpp via the
//!   `llama-cpp-2` crate with Metal on macOS. A real first token was measured
//!   on this Mac (see `llama.rs` tests).
//! - `not_wired::NotWiredEngine` — HONESTLY reports `NotAvailable` on load and
//!   never fakes a running/answer state. Used when the feature is off.

pub mod backend_choice;
pub mod first_load;
pub mod inference_port;
pub mod ollama;
/// Apple's on-device model through the hb-apple-llm sidecar (HB_ONE_MINUTE).
pub mod apple;
pub mod model_format;
pub mod model_shape;
pub mod run_plan;
#[cfg(feature = "llama-engine")]
pub mod plan_apply;
pub mod prefix_reuse;
pub mod not_wired;
pub mod runtime;
// MLX is opt-in through the local, receipt-bound selector below.
pub mod mlx;
pub mod selection;
pub mod automatic;


#[cfg(feature = "llama-engine")]
pub mod llama;

pub mod gpu_runtime;

use serde::{Deserialize, Serialize};
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

/// Which chip actually ran the model — bound to measured offload, never the spec sheet.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum Device {
    Gpu,
    Cpu,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum LoadPhase {
    /// L-W3-16 `Loading the file into memory…`
    LoadingFile,
    /// MoE experts stream from SSD; first reply may be slow.
    StreamingExperts,
    /// L-W3-16 `Warming up…`
    WarmingUp,
}

/// Every event F8 can emit. The front end's state machine is a pure function
/// of these events plus a real clock.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", tag = "type")]
pub enum EngineEvent {
    /// A real load phase began (callback-driven, never timed).
    #[serde(rename_all = "camelCase")]
    LoadPhase { model_id: String, phase: LoadPhase },
    /// Real loader progress, 0..1 (drives the earned ETA after ≥3s).
    #[serde(rename_all = "camelCase")]
    LoadProgress { model_id: String, fraction: f32 },
    /// The model is loaded and a context exists. ONLY after this may the UI say "running".
    #[serde(rename_all = "camelCase")]
    Ready {
        model_id: String,
        model_name: String,
        device: Device,
        /// Measured: layers offloaded to the GPU backend.
        gpu_layers: u32,
        /// The probe/backend reported a usable GPU — with `device: Cpu` this is the
        /// L-W3-25 narrated fallback (silent fallback is forbidden).
        gpu_expected: bool,
        load_ms: u64,
    },
    /// This build has no engine (NotWiredEngine). Never rendered as a crash.
    #[serde(rename_all = "camelCase")]
    NotAvailable { model_id: String, reason: String },
    /// The file passed its check but the engine could not open it (C-A5b), or
    /// ran out of memory while loading (`oom: true`).
    #[serde(rename_all = "camelCase")]
    LoadFailed { model_id: String, reason: String, oom: bool },
    /// A real token. The FIRST one is the only proof of life the UI may use.
    #[serde(rename_all = "camelCase")]
    Token { chat_id: String, message_id: String, text: String },
    /// Rate from a window of sampled tokens. Does not contribute to reply text.
    #[serde(rename_all = "camelCase")]
    GenerationSpeed { chat_id: String, message_id: String, tokens_per_sec: f64 },
    /// Emitted ONLY after the thread was flushed to disk (persist-before-complete).
    #[serde(rename_all = "camelCase")]
    Complete {
        /// Host-added source footer, after persistence. Never a sampled token.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        final_text: Option<String>,
        #[serde(default)]
        length_limited: bool,
        chat_id: String,
        message_id: String,
        persisted: bool,
        tokens: u32,
        first_token_ms: Option<u64>,
        /// C-B2 binding: the complete history was handed to the engine (no trimming).
        history_complete: bool,
        /// DA-12a binding: how full the prompt window is after this answer (prompt
        /// + answer tokens over the prompt budget, 0–100). `None` = not measured.
        context_fill_pct: Option<u8>,
        /// HB_TUG_SPEED_PROFILE only: measured answer speed in tokens per second (absent with the flag off).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tokens_per_sec: Option<f64>,
    },
    /// Stop pressed; the partial stays (L-W3-08). Also flushed before emit.
    #[serde(rename_all = "camelCase")]
    Stopped {
        chat_id: String,
        message_id: String,
        persisted: bool,
        /// Set when the device guard stopped the answer to keep the computer responsive (plain words).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        guard_reason: Option<String>,
    },
    /// The engine died mid-session (L-W3-12) or ran out of memory (L-W3-22).
    #[serde(rename_all = "camelCase")]
    Crashed { model_id: String, reason: String, oom: bool },
    /// Measured memory pressure (L-W3-26 quiet row; self-clears with `active: false`).
    #[serde(rename_all = "camelCase")]
    MemoryPressure { active: bool, available_bytes: u64, total_bytes: u64 },
    /// The engine unloaded on request (W6 `○ No model running`).
    Unloaded,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum EngineStateKind {
    Idle,
    Loading,
    Ready,
    Generating,
    NotAvailable,
    Failed,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct EngineStatus {
    /// Prompt window actually allocated/configured by the loaded runtime.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_tokens: Option<u32>,
    pub engine: String,
    pub state: EngineStateKind,
    pub model_id: Option<String>,
    pub model_name: Option<String>,
    pub device: Option<Device>,
    pub gpu_expected: bool,
}

impl EngineStatus {
    pub fn idle(engine: &str) -> Self {
        EngineStatus {
            context_tokens: None,
            engine: engine.to_string(),
            state: EngineStateKind::Idle,
            model_id: None,
            model_name: None,
            device: None,
            gpu_expected: false,
        }
    }
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct LoadRequest {
    pub model_id: String,
    pub model_name: String,
    pub path: String,
    #[serde(default)]
    pub expected_sha256: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct GenMessage {
    pub role: String,
    pub content: String,
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct GenerateRequest {
    /// Base64 image bytes from the bounded, local attachment store.
    #[serde(default)]
    pub images: Vec<String>,
    /// File-chat turns must never be routed to another computer.
    #[serde(default)]
    pub local_only: bool,
    pub chat_id: String,
    pub message_id: String,
    /// The COMPLETE history (C-B2 binding) — the engine reports if it had to trim.
    pub messages: Vec<GenMessage>,
    pub max_tokens: u32,
    #[serde(default)]
    pub deterministic: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Loaded {
    pub device: Device,
    pub gpu_layers: u32,
    pub gpu_expected: bool,
    pub load_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GenerateOutcome {
    /// Reached end-of-generation.
    Complete { tokens: u32, first_token_ms: Option<u64>, history_complete: bool, context_fill_pct: Option<u8> },
    /// Output or context capacity exhausted before end-of-generation.
    LengthLimited { tokens: u32, first_token_ms: Option<u64>, history_complete: bool, context_fill_pct: Option<u8> },
    /// Stopped by the stop flag.
    Stopped { tokens: u32 },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EngineError {
    /// This build has no engine.
    NotAvailable(String),
    /// Model could not be opened (C-A5b).
    LoadFailed { reason: String, oom: bool },
    /// Decode failed mid-generation (L-W3-12 / L-W3-22).
    Crashed { reason: String, oom: bool },
    /// generate() called before Ready.
    NotLoaded,
}

impl std::fmt::Display for EngineError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            EngineError::NotAvailable(r) => write!(f, "engine not available: {r}"),
            EngineError::LoadFailed { reason, .. } => write!(f, "load failed: {reason}"),
            EngineError::Crashed { reason, .. } => write!(f, "crashed: {reason}"),
            EngineError::NotLoaded => write!(f, "no model loaded"),
        }
    }
}

/// Where events go. The Tauri runtime forwards to the window; tests collect.
pub trait EngineSink: Send + Sync {
    fn emit(&self, event: EngineEvent);
}

impl<F: Fn(EngineEvent) + Send + Sync> EngineSink for F {
    fn emit(&self, event: EngineEvent) {
        self(event)
    }
}

/// A sink that records every event (tests + the runtime's ordering checks).
#[derive(Default)]
pub struct RecordingSink {
    pub events: std::sync::Mutex<Vec<EngineEvent>>,
}

impl RecordingSink {
    pub fn snapshot(&self) -> Vec<EngineEvent> {
        self.events.lock().unwrap().clone()
    }
}

impl EngineSink for RecordingSink {
    fn emit(&self, event: EngineEvent) {
        self.events.lock().unwrap().push(event);
    }
}

/// The Engine trait — the whole command surface F8 exposes.
pub trait Engine: Send {
    /// File-backed conversations may only run on this machine.
    fn is_local(&self) -> bool { true }

    fn name(&self) -> &'static str;

    /// Load a model. Emits LoadPhase/LoadProgress as REAL steps happen; returns
    /// `Loaded` only when a context exists (the runtime then emits `Ready`).
    /// `cancel` set → the loader stops at the next real progress callback.
    fn load(
        &mut self,
        req: &LoadRequest,
        sink: Arc<dyn EngineSink>,
        cancel: &AtomicBool,
    ) -> Result<Loaded, EngineError>;

    /// Stream tokens for the given history. Emits `Token` per real token; checks
    /// `stop` between tokens. Never emits Complete/Stopped itself — the runtime
    /// does, AFTER flushing the chat to disk.
    fn generate(
        &mut self,
        req: &GenerateRequest,
        sink: Arc<dyn EngineSink>,
        stop: &AtomicBool,
    ) -> Result<GenerateOutcome, EngineError>;

    fn unload(&mut self);

    fn status(&self) -> EngineStatus;
}

/// Heuristic used by both engines to attribute a failure to memory (L-W3-22 vs
/// L-W3-12). Only attributes when the backend's own message says so.
pub fn looks_like_oom(reason: &str) -> bool {
    let r = reason.to_ascii_lowercase();
    r.contains("out of memory")
        || r.contains("failed to allocate")
        || r.contains("insufficient memory")
        || r.contains("not enough memory")
        || r.contains("oom")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn events_serialize_with_a_type_tag_for_the_front_end() {
        let ev = EngineEvent::Ready {
            model_id: "m".into(),
            model_name: "M".into(),
            device: Device::Cpu,
            gpu_layers: 0,
            gpu_expected: true,
            load_ms: 1234,
        };
        let json = serde_json::to_value(&ev).unwrap();
        assert_eq!(json["type"], "ready");
        assert_eq!(json["device"], "cpu");
        assert_eq!(json["gpuExpected"], true);
        let back: EngineEvent = serde_json::from_value(json).unwrap();
        assert_eq!(back, ev);
    }

    #[test]
    fn oom_attribution_is_conservative() {
        assert!(looks_like_oom("ggml_metal: failed to allocate buffer"));
        assert!(!looks_like_oom("decode returned -1"));
    }
}

pub mod thinking;

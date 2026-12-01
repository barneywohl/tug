//! Pluggable inference surface for loopback HTTP and future MLX backends.
//!
//! Today the llama.cpp `EngineRuntime` is the only implementation. A future
//! MLX runtime can implement the same port without changing the HTTP layer.

use super::{EngineError, EngineStatus, GenMessage, GenerateOutcome};
use crate::engine::runtime::EngineRuntime;
use std::sync::{Arc, Mutex};

pub trait InferencePort: Send + Sync {
    fn status(&self) -> EngineStatus;
    fn complete(
        &self,
        messages: Vec<GenMessage>,
        max_tokens: u32,
        on_token: Option<&mut dyn FnMut(&str)>,
    ) -> Result<(GenerateOutcome, String), EngineError>;
}

pub struct RuntimeInferencePort {
    runtime: Arc<Mutex<Option<EngineRuntime>>>,
}

impl RuntimeInferencePort {
    pub fn new(runtime: Arc<Mutex<Option<EngineRuntime>>>) -> Self {
        RuntimeInferencePort { runtime }
    }
}

impl InferencePort for RuntimeInferencePort {
    fn status(&self) -> EngineStatus {
        let guard = self.runtime.lock().unwrap();
        guard
            .as_ref()
            .map(|r| r.status())
            .unwrap_or_else(|| EngineStatus::idle("none"))
    }

    fn complete(
        &self,
        messages: Vec<GenMessage>,
        max_tokens: u32,
        on_token: Option<&mut dyn FnMut(&str)>,
    ) -> Result<(GenerateOutcome, String), EngineError> {
        let guard = self.runtime.lock().unwrap();
        let rt = guard.as_ref().ok_or(EngineError::NotAvailable("no runtime".into()))?;
        rt.generate_api(messages, max_tokens, on_token)
    }
}

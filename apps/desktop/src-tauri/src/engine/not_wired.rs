//! The honest no-engine implementation.
//!
//! `load` emits `NotAvailable` and returns `Err(NotAvailable)`; `generate`
//! returns `Err(NotLoaded)`. It NEVER emits `Ready`, a `Token`, or `Complete` —
//! so the UI can never say "running" or show an answer from this engine.
//! Builds without the `llama-engine` feature use it.

use super::*;

pub const NOT_WIRED_REASON: &str = "engine not available in this build";

#[derive(Debug, Default)]
pub struct NotWiredEngine {
    last_model: Option<String>,
}

impl NotWiredEngine {
    pub fn new() -> Self {
        Self::default()
    }
}

impl Engine for NotWiredEngine {
    fn name(&self) -> &'static str {
        "not-wired"
    }

    fn load(
        &mut self,
        req: &LoadRequest,
        sink: Arc<dyn EngineSink>,
        _cancel: &AtomicBool,
    ) -> Result<Loaded, EngineError> {
        self.last_model = Some(req.model_id.clone());
        sink.emit(EngineEvent::NotAvailable {
            model_id: req.model_id.clone(),
            reason: NOT_WIRED_REASON.to_string(),
        });
        Err(EngineError::NotAvailable(NOT_WIRED_REASON.to_string()))
    }

    fn generate(
        &mut self,
        _req: &GenerateRequest,
        _sink: Arc<dyn EngineSink>,
        _stop: &AtomicBool,
    ) -> Result<GenerateOutcome, EngineError> {
        Err(EngineError::NotLoaded)
    }

    fn unload(&mut self) {
        self.last_model = None;
    }

    fn status(&self) -> EngineStatus {
        let mut s = EngineStatus::idle(self.name());
        s.state = EngineStateKind::NotAvailable;
        s.model_id = self.last_model.clone();
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn not_wired_never_claims_ready_or_answers() {
        let sink = Arc::new(RecordingSink::default());
        let mut eng = NotWiredEngine::new();
        let req = LoadRequest {
            model_id: "m".into(),
            model_name: "M".into(),
            path: "/nowhere.gguf".into(), expected_sha256: None,
        };
        let r = eng.load(&req, sink.clone(), &AtomicBool::new(false));
        assert!(matches!(r, Err(EngineError::NotAvailable(_))));
        let ev = sink.snapshot();
        assert_eq!(ev.len(), 1);
        assert!(matches!(ev[0], EngineEvent::NotAvailable { .. }));
        assert!(!ev.iter().any(|e| matches!(e, EngineEvent::Ready { .. } | EngineEvent::Token { .. })));
        let g = eng.generate(
            &GenerateRequest { images: vec![], local_only: false,
                chat_id: "c".into(),
                message_id: "a".into(),
                messages: vec![],
                max_tokens: 8,
                deterministic: false,
            },
            sink.clone(),
            &AtomicBool::new(false),
        );
        assert_eq!(g, Err(EngineError::NotLoaded));
        assert_eq!(eng.status().state, EngineStateKind::NotAvailable);
    }
}

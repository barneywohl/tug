//! Armed review-only driver. Runs the exact desktop engines from the packaged
//! executable, with no HTTP server, training, conversion or model discovery.
use super::*;
use serde_json::{json, Value};
use std::io::{BufRead, Write};
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::Instant;

#[derive(Default)]
struct Sink(Mutex<String>);
impl EngineSink for Sink {
    fn emit(&self, event: EngineEvent) {
        if let EngineEvent::Token { text, .. } = event { self.0.lock().unwrap().push_str(&text); }
    }
}
fn send(value: Value) { println!("{}", value); std::io::stdout().flush().unwrap(); }

pub fn main() -> i32 {
    let result = run();
    if let Err(e) = result { send(json!({"type":"error","reason":e})); return 1; }
    0
}
fn run() -> Result<(), String> {
    let input = std::io::stdin();
    let mut lines = input.lock().lines();
    let config: Value = serde_json::from_str(&lines.next().ok_or("missing_config")?.map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    let mlx = config["runtime"] == "mlx";
    let req: LoadRequest = serde_json::from_value(config["load"].clone()).map_err(|e| e.to_string())?;
    let mut model = if mlx {
        Some(mlx::MlxEngine::new(super::selection::install(&PathBuf::from(config["data"].as_str().ok_or("data_required")?))?,
            mlx::MlxSnapshot { path:PathBuf::from(&req.path), manifest:PathBuf::from(config["manifest"].as_str().ok_or("manifest_required")?),
                manifest_sha256:config["manifestSha256"].as_str().ok_or("digest_required")?.into(),
                revision:config["revision"].as_str().ok_or("revision_required")?.into(), task:"text-generation".into() }))
    } else { None };
    #[cfg(feature = "llama-engine")]
    let mut gguf = super::llama::LlamaEngine::new();
    #[cfg(not(feature = "llama-engine"))]
    let mut gguf = super::not_wired::NotWiredEngine::new();
    let sink = Arc::new(Sink::default());
    let cancel = AtomicBool::new(false);
    let started = Instant::now();
    let loaded = if let Some(m) = &mut model { m.load(&req, sink.clone(), &cancel) } else { gguf.load(&req, sink.clone(), &cancel) }.map_err(|e| e.to_string())?;
    send(json!({"type":"ready","loadSeconds":started.elapsed().as_secs_f64(),"device":loaded.device,"gpuLayers":loaded.gpu_layers,
        "mlx":model.as_ref().map(|m| m.measurements.clone())}));
    for line in lines {
        let request: GenerateRequest = serde_json::from_str(&line.map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
        sink.0.lock().unwrap().clear();
        let started = Instant::now();
        let outcome = if let Some(m) = &mut model { m.generate(&request, sink.clone(), &cancel) } else { gguf.generate(&request, sink.clone(), &cancel) }.map_err(|e| e.to_string())?;
        let elapsed = started.elapsed().as_secs_f64();
        let length_limited = matches!(&outcome, GenerateOutcome::LengthLimited { .. });
        if let GenerateOutcome::Complete { tokens, first_token_ms:Some(first), history_complete, .. } | GenerateOutcome::LengthLimited { tokens, first_token_ms:Some(first), history_complete, .. } = outcome {
            send(json!({"type":"answer","answer":sink.0.lock().unwrap().clone(),"tokens":tokens,"ttftSeconds":first as f64 / 1000.0,
                "wallSeconds":elapsed,"tokensPerSecond":tokens.saturating_sub(1) as f64 / (elapsed - first as f64 / 1000.0).max(0.000001),
                "historyComplete":history_complete,"lengthLimited":length_limited,"sidecar":model.as_ref().map(|m| m.measurements.clone())}));
        } else { return Err("incomplete_generation".into()); }
    }
    if let Some(m) = &mut model { m.unload(); } else { gguf.unload(); }
    Ok(())
}

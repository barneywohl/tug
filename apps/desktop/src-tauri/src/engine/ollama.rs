//! Local, installed Ollama models only. There is no configurable host, proxy,
//! redirect, model pull or cloud fallback in this adapter.
use super::*;
use futures_util::StreamExt;
use serde_json::{json, Value};
use std::{
    sync::atomic::Ordering,
    time::{Duration, Instant},
};

const BASE: &str = "http://127.0.0.1:11434";
pub const CONTEXT: u32 = 4096;
const MAX_OUTPUT_TOKENS: u32 = 1024;

fn client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(2))
        .timeout(Duration::from_secs(300))
        .build()
        .map_err(|_| "Could not connect to local Ollama.".into())
}
pub fn model_name(id: &str) -> Result<&str, String> {
    let name = id
        .strip_prefix("ollama:")
        .ok_or("Choose an installed local model.")?;
    if name.is_empty()
        || name.len() > 240
        || name.contains("cloud")
        || !name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-:/".contains(&b))
    {
        return Err(
            "Only installed local Ollama models are supported; cloud models are unavailable."
                .into(),
        );
    }
    Ok(name)
}
pub fn local_details(value: &Value) -> Result<bool, String> {
    if value.get("remote_model").is_some_and(|v| !v.is_null())
        || value.get("remote_host").is_some_and(|v| !v.is_null())
    {
        return Err(
            "Cloud models cannot receive local attachments. Choose a downloaded model.".into(),
        );
    }
    let caps = value["capabilities"]
        .as_array()
        .ok_or("Update Ollama to report model capabilities.")?;
    if !caps.iter().any(|v| v == "completion") {
        return Err("Choose a local chat model.".into());
    }
    Ok(caps.iter().any(|v| v == "vision"))
}
async fn json_response(response: reqwest::Response) -> Result<Value, String> {
    if !response.status().is_success() {
        return Err(
            "Local Ollama could not open this model. Check that it is downloaded and running."
                .into(),
        );
    }
    // Capability metadata is bounded independently from model files.
    let mut stream = response.bytes_stream();
    let mut bytes = Vec::new();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|_| "Local Ollama disconnected.")?;
        if bytes.len() + chunk.len() > 2_000_000 {
            return Err("Local model metadata is too large.".into());
        }
        bytes.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&bytes).map_err(|_| "Local Ollama returned invalid metadata.".into())
}
pub async fn details(id: &str) -> Result<Value, String> {
    let name = model_name(id)?;
    let response = client()?
        .post(format!("{BASE}/api/show"))
        .timeout(Duration::from_secs(5))
        .json(&json!({"model":name}))
        .send()
        .await
        .map_err(|_| "Start Ollama on this computer to use its downloaded models.")?;
    let value = json_response(response).await?;
    local_details(&value)?;
    Ok(value)
}

#[tauri::command]
pub async fn local_chat_models() -> Result<Vec<Value>, String> {
    let response = client()?
        .get(format!("{BASE}/api/tags"))
        .timeout(Duration::from_secs(3))
        .send()
        .await
        .map_err(|_| "Start Ollama locally to use downloaded text or vision models.")?;
    let tags = json_response(response).await?;
    let mut models = Vec::new();
    for row in tags["models"].as_array().into_iter().flatten().take(100) {
        let name = row["name"].as_str().unwrap_or("");
        let id = format!("ollama:{name}");
        let Ok(info) = details(&id).await else {
            continue;
        };
        let vision = local_details(&info)?;
        let size = row["size"].as_u64().unwrap_or(0);
        models.push(
            json!({"id":id,"name":format!("{name} · Ollama"),"path":id,"sizeBytes":size,
            "addedAt":row["modified_at"],"checked":true,"appManaged":false,"purpose":"chat",
            "chatCandidate":true,"vision":vision,"contextTokens":CONTEXT,
            "fit":crate::fit::fit_for(Some(size),crate::fit::machine_memory_bytes())}),
        );
    }
    Ok(models)
}

/// The API can otherwise truncate silently. Keep a conservative prompt budget
/// and reserve output space; the UI explicitly labels this an estimate.
pub fn check_context(messages: &[GenMessage], image_count: usize) -> Result<(), String> {
    let estimate: usize = messages
        .iter()
        .map(|m| crate::file_chat::estimate_tokens(&m.content) + 16)
        .sum();
    if estimate + image_count * 1024 > CONTEXT as usize - 1024 {
        return Err("This conversation exceeds the estimated local context budget. Start a new chat or remove attachments before sending.".into());
    }
    Ok(())
}

pub struct OllamaEngine {
    status: EngineStatus,
    vision: bool,
    runtime: tokio::runtime::Runtime,
}
impl OllamaEngine {
    pub fn new() -> Result<Self, EngineError> {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|_| {
                EngineError::NotAvailable("Could not start the local model connection.".into())
            })?;
        Ok(Self {
            status: EngineStatus::idle("ollama-local"),
            vision: false,
            runtime,
        })
    }
}
async fn cancelable<T>(
    future: impl std::future::Future<Output = Result<T, String>>,
    flag: &AtomicBool,
) -> Result<T, String> {
    if flag.load(Ordering::SeqCst) {
        return Err("cancelled".into());
    }
    tokio::pin!(future);
    loop {
        tokio::select! {
            result = &mut future => return if flag.load(Ordering::SeqCst) { Err("cancelled".into()) } else { result },
            _ = tokio::time::sleep(Duration::from_millis(40)) => if flag.load(Ordering::SeqCst) { return Err("cancelled".into()); }
        }
    }
}
impl Engine for OllamaEngine {
    fn name(&self) -> &'static str {
        "ollama-local"
    }
    fn load(
        &mut self,
        req: &LoadRequest,
        sink: Arc<dyn EngineSink>,
        cancel: &AtomicBool,
    ) -> Result<Loaded, EngineError> {
        let start = Instant::now();
        let result = self.runtime.block_on(cancelable(async {
            let info = details(&req.model_id).await?;
            let vision = local_details(&info)?;
            sink.emit(EngineEvent::LoadPhase { model_id:req.model_id.clone(),phase:LoadPhase::WarmingUp });
            let name = model_name(&req.model_id)?;
            let warm = client()?.post(format!("{BASE}/api/chat")).json(&json!({"model":name,"messages":[],"stream":false,"keep_alive":"5m","options":{"num_ctx":CONTEXT}})).send().await.map_err(|_| "Local model load failed.")?;
            json_response(warm).await?;
            let ps = client()?.get(format!("{BASE}/api/ps")).send().await.map_err(|_| "Could not confirm the loaded local model.")?;
            let ps = json_response(ps).await?;
            let loaded = ps["models"].as_array().and_then(|rows| rows.iter().find(|r| r["name"] == name || r["model"] == name)).ok_or("Ollama did not confirm the model is loaded.")?;
            Ok((vision, loaded["size_vram"].as_u64().unwrap_or(0) > 0))
        }, cancel));
        let (vision, gpu) = match result {
            Ok(value) => value,
            Err(_reason) if cancel.load(Ordering::SeqCst) => return Err(EngineError::NotLoaded),
            Err(reason) => {
                self.status = EngineStatus::idle(self.name());
                self.status.state = EngineStateKind::Failed;
                sink.emit(EngineEvent::LoadFailed {
                    model_id: req.model_id.clone(),
                    reason: reason.clone(),
                    oom: false,
                });
                return Err(EngineError::LoadFailed { reason, oom: false });
            }
        };
        self.vision = vision;
        let device = if gpu { Device::Gpu } else { Device::Cpu };
        self.status = EngineStatus {
            context_tokens: Some(CONTEXT),
            engine: self.name().into(),
            state: EngineStateKind::Ready,
            model_id: Some(req.model_id.clone()),
            model_name: Some(req.model_name.clone()),
            device: Some(device),
            gpu_expected: gpu,
        };
        Ok(Loaded {
            device,
            gpu_layers: 0,
            gpu_expected: gpu,
            load_ms: start.elapsed().as_millis() as u64,
        })
    }
    fn generate(
        &mut self,
        req: &GenerateRequest,
        sink: Arc<dyn EngineSink>,
        stop: &AtomicBool,
    ) -> Result<GenerateOutcome, EngineError> {
        let id = self
            .status
            .model_id
            .as_deref()
            .ok_or(EngineError::NotLoaded)?;
        if !req.images.is_empty() && !self.vision {
            return Err(EngineError::NotAvailable(
                "This model cannot read images. Choose a downloaded vision model.".into(),
            ));
        }
        check_context(&req.messages, req.images.len()).map_err(EngineError::NotAvailable)?;
        let start = Instant::now();
        let mut tokens = 0;
        let result = self.runtime.block_on(cancelable(async {
            // Re-check immediately before disclosing content: local aliases can change.
            let info = details(id).await?;
            if !req.images.is_empty() && !local_details(&info)? { return Err("This model no longer supports images.".into()); }
            if stop.load(Ordering::SeqCst) { return Err("cancelled".into()); }
            let mut messages:Vec<Value> = req.messages.iter().map(|m| json!({"role":m.role,"content":m.content})).collect();
            if let Some(user) = messages.iter_mut().rev().find(|m| m["role"] == "user") {
                if !req.images.is_empty() { user["images"] = json!(req.images); }
            }
            let response = client()?.post(format!("{BASE}/api/chat")).json(&json!({"model":model_name(id)?,"messages":messages,"stream":true,"keep_alive":"5m","options":{"num_ctx":CONTEXT,"num_predict":req.max_tokens.clamp(1, MAX_OUTPUT_TOKENS),"temperature":if req.deterministic {0.0} else {0.7}}})).send().await.map_err(|_| "Local Ollama disconnected.")?;
            if !response.status().is_success() { return Err("Local Ollama rejected this prompt. Check model memory and context.".into()); }
            let mut stream = response.bytes_stream();
            let mut pending = Vec::new();
            let mut first = None;
            while let Some(chunk) = stream.next().await {
                let chunk = chunk.map_err(|_| "Local Ollama disconnected during the reply.")?;
                if pending.len() + chunk.len() > 2_000_000 { return Err("Local model stream exceeded its limit.".into()); }
                pending.extend_from_slice(&chunk);
                while let Some(n) = pending.iter().position(|b| *b == b'\n') {
                    if stop.load(Ordering::SeqCst) { return Err("cancelled".into()); }
                    let line:Vec<_> = pending.drain(..=n).collect();
                    if line.iter().all(|b| b.is_ascii_whitespace()) { continue; }
                    let row:Value = serde_json::from_slice(&line).map_err(|_| "Invalid local model stream.")?;
                    if row.get("error").is_some() { return Err("The local model could not finish the reply.".into()); }
                    if let Some(text) = row["message"]["content"].as_str().filter(|s| !s.is_empty()) {
                        first.get_or_insert(start.elapsed().as_millis() as u64); tokens += 1;
                        sink.emit(EngineEvent::Token { chat_id:req.chat_id.clone(),message_id:req.message_id.clone(),text:text.into() });
                    }
                    if row["done"] == true {
                        let count = row["eval_count"].as_u64().unwrap_or(tokens as u64) as u32;
                        let fill = row["prompt_eval_count"].as_u64().map(|p| (((p + count as u64)*100/CONTEXT as u64).min(100)) as u8);
                        // True means this adapter forwarded every supplied turn. Ollama
                        // does not report whether its tokenizer truncated that history;
                        // the estimate and server fill count cannot verify retention.
                        return Ok(if row["done_reason"] == "length" { GenerateOutcome::LengthLimited { tokens:count, first_token_ms:first,history_complete:true,context_fill_pct:fill } } else { GenerateOutcome::Complete { tokens:count, first_token_ms:first,history_complete:true,context_fill_pct:fill } });
                    }
                }
            }
            Err("Local model connection ended before the reply completed.".into())
        },stop));
        if stop.load(Ordering::SeqCst) {
            return Ok(GenerateOutcome::Stopped { tokens });
        }
        result.map_err(|reason| EngineError::Crashed { reason, oom: false })
    }
    fn unload(&mut self) {
        if let Some(id) = self.status.model_id.as_deref() {
            if let Ok(name) = model_name(id) {
                let _ = self.runtime.block_on(async {
                    client()?
                        .post(format!("{BASE}/api/chat"))
                        .timeout(Duration::from_secs(3))
                        .json(&json!({"model":name,"messages":[],"stream":false,"keep_alive":0}))
                        .send()
                        .await
                        .map_err(|_| "Local unload failed.".to_owned())
                });
            }
        }
        self.status = EngineStatus::idle(self.name());
    }
    fn status(&self) -> EngineStatus {
        self.status.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn an_already_cancelled_operation_never_polls_its_network_future() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let called = AtomicBool::new(false);
        let cancelled = AtomicBool::new(true);
        let result = runtime.block_on(cancelable(
            async {
                called.store(true, Ordering::SeqCst);
                Ok(())
            },
            &cancelled,
        ));
        assert!(result.is_err());
        assert!(!called.load(Ordering::SeqCst));
    }
    #[test]
    fn rejects_cloud_and_unreported_capabilities() {
        assert!(model_name("ollama:qwen3:cloud").is_err());
        assert!(model_name("https://remote/model").is_err());
        assert!(local_details(
            &json!({"capabilities":["completion","vision"],"remote_host":"https://ollama.com"})
        )
        .is_err());
        assert!(
            local_details(&json!({"capabilities":["completion"],"remote_model":"alias"})).is_err()
        );
        assert!(local_details(&json!({})).is_err());
        assert!(!local_details(&json!({"capabilities":["completion"]})).unwrap());
        assert!(local_details(&json!({"capabilities":["completion","vision"]})).unwrap());
    }
}

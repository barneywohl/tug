//! Inference only. A separate small CPU model, released after each job. Never
//! invokes an embedding service, Python environment, training or model routing.
use super::{check_cancel, normalize, MODEL_SHA, MODEL_SIZE};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
    sync::atomic::AtomicBool,
};

/// The file search model's context: longer inputs do not fit.
pub const MAX_TOKENS: usize = 512;

pub fn model_path(data: &Path) -> PathBuf {
    data.join("file-chat-model")
        .join(format!("{MODEL_SHA}.gguf"))
}
pub fn verify(path: &Path, cancel: &AtomicBool) -> Result<(), String> {
    let mut f = fs::File::open(path)
        .map_err(|_| "Download the local file search model first.".to_string())?;
    if f.metadata().map_err(|e| e.to_string())?.len() != MODEL_SIZE {
        return Err("The file search model has the wrong size. Download it again.".into());
    }
    let mut sha = Sha256::new();
    let mut buf = [0; 65536];
    loop {
        check_cancel(cancel)?;
        let n = f.read(&mut buf).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        sha.update(&buf[..n]);
    }
    if hex::encode(sha.finalize()) != MODEL_SHA {
        return Err("The file search model failed its SHA-256 check. Download it again.".into());
    }
    Ok(())
}

#[cfg(feature = "llama-engine")]
pub struct Embedder {
    model: llama_cpp_2::model::LlamaModel,
    // Drop the native model before releasing the shared backend lease.
    _backend: crate::engine::llama::BackendLease,
}
#[cfg(feature = "llama-engine")]
impl Embedder {
    pub fn load(data: &Path, cancel: &AtomicBool) -> Result<Self, String> {
        use llama_cpp_2::model::{params::LlamaModelParams, LlamaModel};
        let path = model_path(data);
        verify(&path, cancel)?;
        let backend = crate::engine::llama::backend().map_err(|e| format!("{e:?}"))?;
        let model = LlamaModel::load_from_file(
            backend.get(),
            path,
            &LlamaModelParams::default().with_n_gpu_layers(0),
        )
        .map_err(|e| format!("The file search model could not load: {e}"))?;
        check_cancel(cancel)?;
        Ok(Self { model, _backend: backend })
    }
    pub fn embed(&self, text: &str, cancel: &AtomicBool) -> Result<Vec<f32>, String> {
        check_cancel(cancel)?;
        let tokens = self
            .model
            .str_to_token(text, llama_cpp_2::model::AddBos::Always)
            .map_err(|e| e.to_string())?;
        if tokens.is_empty() || tokens.len() > MAX_TOKENS {
            return Err(
                "A passage is too long for the file search model. Split the source text.".into(),
            );
        }
        self.embed_tokens(&tokens, cancel)
    }
    /// Local API: an input over the 512-token limit is cut to its first 512
    /// tokens instead of failing the whole batch. Returns (vector, tokens
    /// used, truncated).
    pub fn embed_api(&self, text: &str, cancel: &AtomicBool) -> Result<(Vec<f32>, u32, bool), String> {
        check_cancel(cancel)?;
        let mut tokens = self
            .model
            .str_to_token(text, llama_cpp_2::model::AddBos::Always)
            .map_err(|e| e.to_string())?;
        if tokens.is_empty() {
            return Err("An embedding input is empty.".into());
        }
        let truncated = tokens.len() > MAX_TOKENS;
        tokens.truncate(MAX_TOKENS);
        Ok((self.embed_tokens(&tokens, cancel)?, tokens.len() as u32, truncated))
    }
    fn embed_tokens(
        &self,
        tokens: &[llama_cpp_2::token::LlamaToken],
        cancel: &AtomicBool,
    ) -> Result<Vec<f32>, String> {
        use llama_cpp_2::{
            context::params::{LlamaContextParams, LlamaPoolingType},
            llama_batch::LlamaBatch,
        };
        let params = LlamaContextParams::default()
            .with_n_ctx(std::num::NonZeroU32::new(512))
            .with_n_batch(512)
            .with_n_ubatch(512)
            .with_n_threads(2)
            .with_n_threads_batch(2)
            .with_embeddings(true)
            .with_pooling_type(LlamaPoolingType::Mean);
        let mut ctx = self
            .model
            .new_context(self._backend.get(), params)
            .map_err(|e| format!("File search context: {e}"))?;
        let mut batch = LlamaBatch::new(512, 1);
        for (i, token) in tokens.iter().enumerate() {
            batch
                .add(*token, i as i32, &[0], true)
                .map_err(|e| e.to_string())?;
        }
        ctx.encode(&mut batch)
            .map_err(|e| format!("Local embedding failed: {e}"))?;
        check_cancel(cancel)?;
        let mut v = ctx
            .embeddings_seq_ith(0)
            .map_err(|e| e.to_string())?
            .to_vec();
        normalize(&mut v)?;
        Ok(v)
    }
}
#[cfg(not(feature = "llama-engine"))]
pub struct Embedder;
#[cfg(not(feature = "llama-engine"))]
impl Embedder {
    pub fn load(_: &Path, _: &AtomicBool) -> Result<Self, String> {
        Err("This build does not include the local embedding engine.".into())
    }
    pub fn embed(&self, _: &str, _: &AtomicBool) -> Result<Vec<f32>, String> {
        Err("This build does not include the local embedding engine.".into())
    }    pub fn embed_api(&self, _: &str, _: &AtomicBool) -> Result<(Vec<f32>, u32, bool), String> {
        Err("This build does not include the local embedding engine.".into())
    }
}

//! Receipt-bound local MLX selection. A registry is local install metadata, never a
//! catalog response. Each load gets a private copy of its exact file closure.
//! The app embeds a build-time pin for its bundled runtime, including Python,
//! wheels and Metal resources. No ambient Python installation is executed.
use super::mlx::{hash_file, load_error, MlxEngine, MlxInstall, MlxSnapshot};
use super::*;
use crate::prefs::PrefsStore;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;

const LIMIT: u64 = 4_000_000_000;
const BUNDLE_PIN: &str = include_str!("../../../../../packages/mlx-runtime/runtime-pin.json");

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Registration {
    pub artifact_id: String,
    pub repo: String,
    pub revision: String,
    pub manifest_sha256: String,
    pub primary_weight: String,
}

fn hex(s: &str, n: usize) -> bool {
    s.len() == n && s.bytes().all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
}
fn filename(s: &str) -> bool {
    !s.is_empty() && s.len() <= 160 && s != "." && s != ".."
        && s.bytes().all(|c| c.is_ascii_alphanumeric() || b"_.-".contains(&c))
}
fn read_json(path: &Path) -> Result<Value, String> {
    let md = fs::symlink_metadata(path).map_err(|_| "metadata_missing")?;
    if !md.is_file() || md.len() > 1024 * 1024 { return Err("metadata_invalid".into()); }
    serde_json::from_slice(&fs::read(path).map_err(|_| "metadata_missing")?).map_err(|_| "metadata_invalid".into())
}

pub fn registration(data: &Path, id: &str) -> Result<Option<Registration>, String> {
    let path = data.join("mlx/models.json");
    if !path.exists() { return Ok(None); }
    let rows: Vec<Registration> = serde_json::from_value(read_json(&path)?).map_err(|_| "registry_invalid")?;
    if rows.len() > 128 { return Err("registry_limit".into()); }
    let mut ids = HashSet::new();
    for row in &rows {
        if row.artifact_id.is_empty() || !ids.insert(&row.artifact_id)
            || !hex(&row.manifest_sha256, 64) || !hex(&row.revision, 40)
            || !filename(&row.primary_weight) || !row.primary_weight.ends_with(".safetensors") {
            return Err("registry_invalid".into());
        }
    }
    Ok(rows.into_iter().find(|r| r.artifact_id == id))
}

fn gguf_path(path: &Path) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("gguf"))
        || (path.file_name().and_then(|name| name.to_str()).and_then(crate::model_storage::ollama_blob_hash).is_some()
            && crate::model_storage::is_gguf_file(path))
}

/// Navigation evidence only. Full closure/runtime verification still happens
/// on load; an arbitrary downloaded safetensors file is not an MLX snapshot.
pub fn chat_candidate(data: &Path, id: &str, path: &Path) -> bool {
    if gguf_path(path) {
        if path.extension().is_none() {
            return crate::paths::open_owned(path, false, false)
                .is_ok_and(|file| super::model_format::validate_chat_handle(&file).is_ok());
        }
        return !super::model_format::unavailable_for_chat(path);
    }
    registration(data, id).ok().flatten()
        .is_some_and(|row| path == row.library_path(data))
}

pub fn install(data: &Path) -> Result<MlxInstall, String> {
    crate::mlx_runtime::try_install(data)
}

pub fn availability(data: &Path) -> Value {
    match install(data) {
        Ok(i) => i.capabilities(),
        Err(reason) => json!({"id":"mlx-lm", "available":false, "reason":reason}),
    }
}

impl Registration {
    pub fn root(&self, data: &Path) -> PathBuf {
        let legacy = data.join("mlx/models").join(&self.manifest_sha256);
        if legacy.exists() { legacy } else { models_root(data).join(&self.manifest_sha256) }
    }
    pub fn library_path(&self, data: &Path) -> PathBuf { self.root(data).join("files").join(&self.primary_weight) }

    pub fn manifest(&self, data: &Path, cancel: &AtomicBool) -> Result<(PathBuf, Vec<(String, String, u64)>), String> {
        let root = self.root(data);
        // No symlink can redirect a registered closure outside the install.
        for p in [data.join("mlx"), root.parent().ok_or("snapshot_missing")?.to_path_buf(), root.clone(), root.join("files")] {
            if !fs::symlink_metadata(p).map(|m| m.is_dir() && !m.file_type().is_symlink()).unwrap_or(false) {
                return Err("snapshot_missing".into());
            }
        }
        let manifest = root.join("manifest.json");
        let doc = read_json(&manifest)?;
        if hash_file(&manifest, cancel)? != self.manifest_sha256
            || doc["schemaVersion"] != "hugging-bay.model-manifest.v1"
            || doc["runtimeId"] != "mlx-lm" || doc["artifactId"] != self.artifact_id
            || doc["revision"] != self.revision { return Err("snapshot_identity_mismatch".into()); }
        let rows = doc["files"].as_array().ok_or("snapshot_files_missing")?;
        if rows.is_empty() || rows.len() > 128 { return Err("snapshot_file_limit".into()); }
        let mut seen = HashSet::new();
        let mut total = 0u64;
        let mut files = Vec::new();
        for row in rows {
            let name = row["relativePath"].as_str().unwrap_or("");
            let sha = row["sha256"].as_str().unwrap_or("");
            let size = row["sizeBytes"].as_u64().ok_or("snapshot_size_invalid")?;
            if !filename(name) || !seen.insert(name) || !hex(sha, 64) || size == 0 || size > LIMIT - total {
                return Err("snapshot_file_invalid".into());
            }
            total += size;
            let path = root.join("files").join(name);
            let md = fs::symlink_metadata(&path).map_err(|_| "snapshot_file_missing")?;
            if !md.is_file() || md.len() != size { return Err("snapshot_file_invalid".into()); }
            files.push((name.into(), sha.into(), size));
        }
        if !seen.contains(self.primary_weight.as_str()) { return Err("snapshot_weight_missing".into()); }
        Ok((root, files))
    }
}

/// Keep shipping snapshots in the same movable models folder as GGUF. Runtime
/// binaries and the registry remain app data; the mover already rebases paths.
pub fn models_root(data: &Path) -> PathBuf {
    let models = PrefsStore::new(data.join("prefs.json")).read().downloads_dir
        .map(PathBuf::from).unwrap_or_else(|| data.join("models"));
    models.join(".mlx")
}

/// The native half of the capability planner. This chooses an installed local
/// candidate, not a download URL or a claim of successful inference.
pub fn local_plan(data: &Path, prefs: &PrefsStore, id: &str, repo: &str, context: u32) -> Result<Option<Value>, String> {
    let preference = prefs.read();
    let Some(row) = registration(data, id)? else { return Ok(None) };
    if !preference.prefer_mlx && !(preference.automatic_mlx && super::automatic::automatic_registration(&row)) { return Ok(None); }
    if row.repo != repo || context != 4096 { return Err("snapshot_identity_mismatch".into()); }
    let caps = availability(data);
    if caps["available"] != true { return Err(caps["reason"].as_str().unwrap_or("runtime_unavailable").into()); }
    let (_, files) = row.manifest(data, &AtomicBool::new(false))?;
    let size: u64 = files.iter().map(|f| f.2).sum();
    let fit = crate::fit::fit_for(Some(size), crate::fit::machine_memory_bytes());
    if fit.class != crate::fit::FitClass::Fits { return Err("snapshot_does_not_fit".into()); }
    Ok(Some(json!({"schemaVersion":"hugging-bay.desktop-run-plan.v1", "status":"ready_local",
        "reason":"installed-mlx-candidate", "selection":{"artifactId":id, "repo":repo,
        "libraryModelId":id, "runtime":{"id":"mlx-lm","version":"0.32.0"},
        "path":row.primary_weight, "sha256":row.manifest_sha256, "revision":row.revision,
        "sizeBytes":size, "contextTokens":context,
        "fit":{"class":"fits", "needsBytes":fit.needs_bytes, "machineBytes":fit.machine_bytes}}})))
}

struct PrivateSnapshot { root: PathBuf, snapshot: MlxSnapshot }
impl Drop for PrivateSnapshot {
    fn drop(&mut self) { let _ = fs::remove_dir_all(&self.root); }
}
impl PrivateSnapshot {
    fn prepare(data: &Path, row: &Registration, cancel: &AtomicBool) -> Result<Self, String> {
        let (source, files) = row.manifest(data, cancel)?;
        let parent = data.join("mlx/sessions");
        fs::create_dir_all(&parent).map_err(|_| "snapshot_stage_failed")?;
        if fs::symlink_metadata(&parent).map_err(|_| "snapshot_stage_failed")?.file_type().is_symlink() {
            return Err("snapshot_stage_failed".into());
        }
        let root = parent.join(crate::store::new_id());
        fs::create_dir(&root).map_err(|_| "snapshot_stage_failed")?;
        #[cfg(unix)] { use std::os::unix::fs::PermissionsExt; fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).map_err(|_| "snapshot_stage_failed")?; }
        let lease = Self { snapshot: MlxSnapshot { path:root.join("files"), manifest:root.join("manifest.json"),
            manifest_sha256:row.manifest_sha256.clone(), revision:row.revision.clone(), task:"text-generation".into() }, root };
        fs::create_dir(&lease.snapshot.path).map_err(|_| "snapshot_stage_failed")?;
        fs::copy(source.join("manifest.json"), &lease.snapshot.manifest).map_err(|_| "snapshot_stage_failed")?;
        for (name, sha, size) in files {
            if cancel.load(Ordering::SeqCst) { return Err("cancelled".into()); }
            let destination = lease.snapshot.path.join(&name);
            let input = fs::File::open(source.join("files").join(&name)).map_err(|_| "snapshot_file_missing")?;
            let mut output = fs::OpenOptions::new().write(true).create_new(true).open(&destination).map_err(|_| "snapshot_stage_failed")?;
            // Bound bytes even if the source changes while being copied.
            let mut input = input.take(size + 1);
            let mut copied = 0u64;
            let mut buffer = [0u8; 65536];
            loop {
                if cancel.load(Ordering::SeqCst) { return Err("cancelled".into()); }
                let n = input.read(&mut buffer).map_err(|_| "snapshot_stage_failed")?;
                if n == 0 { break; }
                output.write_all(&buffer[..n]).map_err(|_| "snapshot_stage_failed")?;
                copied += n as u64;
            }
            output.sync_all().map_err(|_| "snapshot_stage_failed")?;
            if copied != size || hash_file(&destination, cancel)? != sha { return Err("snapshot_digest_mismatch".into()); }
            let mut permissions = output.metadata().map_err(|_| "snapshot_stage_failed")?.permissions();
            permissions.set_readonly(true);
            fs::set_permissions(destination, permissions).map_err(|_| "snapshot_stage_failed")?;
        }
        Ok(lease)
    }
}

/// One worker still owns one active engine. The existing runtime persists every
/// completed/stopped answer. Settings changes affect the next load only.
pub struct SelectingEngine {
    data: PathBuf,
    prefs: PrefsStore,
    fallback: Box<dyn Engine>,
    mlx: Option<MlxEngine>,
    ollama: Option<super::ollama::OllamaEngine>,
    apple: Option<super::apple::AppleEngine>,
    lease: Option<PrivateSnapshot>,
}
impl SelectingEngine {
    pub fn new(data: PathBuf, prefs: PrefsStore, fallback: Box<dyn Engine>) -> Self {
        Self { data, prefs, fallback, mlx:None, ollama:None, apple:None, lease:None }
    }
}
impl Engine for SelectingEngine {
    fn is_local(&self) -> bool { self.apple.is_some() || self.ollama.is_some() || self.mlx.is_some() || self.fallback.is_local() }
    fn name(&self) -> &'static str { if self.apple.is_some() { return "apple"; } if self.ollama.is_some() { return "ollama-local"; } self.mlx.as_ref().map(|m| m.name()).unwrap_or(self.fallback.name()) }
    fn load(&mut self, req: &LoadRequest, sink: Arc<dyn EngineSink>, cancel: &AtomicBool) -> Result<Loaded, EngineError> {
        self.unload();
        if cancel.load(Ordering::SeqCst) { return Err(EngineError::NotLoaded); }
        if req.model_id == super::apple::APPLE_MODEL_ID {
            if !super::apple::one_minute_enabled() { return Err(EngineError::NotAvailable("not enabled in this build".into())); }
            let mut engine = super::apple::AppleEngine::new();
            let loaded = engine.load(req, sink, cancel)?;
            self.apple = Some(engine);
            return Ok(loaded);
        }
        if req.model_id.starts_with("ollama:") {
            let mut engine = super::ollama::OllamaEngine::new()?;
            let loaded = engine.load(req, sink, cancel)?;
            self.ollama = Some(engine);
            return Ok(loaded);
        }
        // An explicit GGUF selection remains llama.cpp, even with MLX enabled
        // or a damaged MLX registry. Never substitute another representation.
        if gguf_path(Path::new(&req.path)) {
            return self.fallback.load(req, sink, cancel);
        }
        let choose = || -> Result<Option<(MlxInstall, Registration)>, String> {
            let Some(row) = registration(&self.data, &req.model_id)? else { return Ok(None) };
            if Path::new(&req.path) != row.library_path(&self.data) { return Err("snapshot_identity_mismatch".into()); }
            let preference = self.prefs.read();
            // A Library tap is an explicit snapshot choice. Turning automatic
            // selection off governs future defaults, not an installed model.
            if !preference.prefer_mlx && !super::automatic::qualified_registration(&row) { return Err("mlx_disabled".into()); }
            Ok(Some((install(&self.data)?, row)))
        };
        let choice = choose().map_err(|reason| load_error(reason, &req.model_id, sink.as_ref()))?;
        let Some((install, row)) = choice else { return self.fallback.load(req, sink, cancel) };
        let lease = PrivateSnapshot::prepare(&self.data, &row, cancel)
            .map_err(|reason| load_error(reason, &req.model_id, sink.as_ref()))?;
        let mut engine = MlxEngine::new(install, lease.snapshot.clone());
        let load = LoadRequest { path:lease.snapshot.path.to_string_lossy().into(), ..req.clone() };
        let loaded = engine.load(&load, sink, cancel)?;
        self.mlx = Some(engine);
        self.lease = Some(lease);
        Ok(loaded)
    }
    fn generate(&mut self, req: &GenerateRequest, sink: Arc<dyn EngineSink>, stop: &AtomicBool) -> Result<GenerateOutcome, EngineError> {
        if let Some(engine) = &mut self.apple { return engine.generate(req, sink, stop); }
        if let Some(engine) = &mut self.ollama { return engine.generate(req, sink, stop); }
        if !req.images.is_empty() { return Err(EngineError::NotAvailable("This model cannot read images. Choose a downloaded vision model.".into())); }
        if let Some(engine) = &mut self.mlx {
            let result = engine.generate(req, sink, stop);
            if engine.status().state == EngineStateKind::Idle { self.lease.take(); }
            result
        } else { self.fallback.generate(req, sink, stop) }
    }
    fn unload(&mut self) {
        if let Some(mut engine) = self.apple.take() { engine.unload(); }
        if let Some(mut engine) = self.ollama.take() { engine.unload(); }
        if let Some(mut engine) = self.mlx.take() { engine.unload(); }
        self.lease.take();
        self.fallback.unload();
    }
    fn status(&self) -> EngineStatus { if let Some(engine) = &self.apple { return engine.status(); } if let Some(engine) = &self.ollama { return engine.status(); } self.mlx.as_ref().map(|e| e.status()).unwrap_or_else(|| self.fallback.status()) }
}
impl Drop for SelectingEngine { fn drop(&mut self) { self.unload(); } }

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::{Digest, Sha256};
    fn fixture() -> (tempfile::TempDir, Registration) {
        let data = tempfile::tempdir().unwrap();
        fs::create_dir_all(data.path().join("mlx")).unwrap();
        let sha = hex::encode(Sha256::digest(b"weights"));
        let manifest = serde_json::to_vec(&json!({"schemaVersion":"hugging-bay.model-manifest.v1", "artifactId":"m1", "revision":"a".repeat(40), "runtimeId":"mlx-lm",
            "files":[{"relativePath":"model.safetensors","sizeBytes":7,"sha256":sha}]})).unwrap();
        let row = Registration { artifact_id:"m1".into(), repo:"owner/model".into(), revision:"a".repeat(40), manifest_sha256:hex::encode(Sha256::digest(&manifest)), primary_weight:"model.safetensors".into() };
        fs::create_dir_all(row.root(data.path()).join("files")).unwrap();
        fs::write(row.root(data.path()).join("manifest.json"), manifest).unwrap();
        fs::write(row.library_path(data.path()), b"weights").unwrap();
        fs::write(data.path().join("mlx/models.json"), serde_json::to_vec(&json!([{"artifactId":"m1", "repo":"owner/model", "revision":row.revision,
            "manifestSha256":row.manifest_sha256, "primaryWeight":"model.safetensors"}])).unwrap()).unwrap();
        (data, row)
    }
    #[test]
    fn chat_candidates_require_gguf_or_the_exact_registered_mlx_path() {
        let (data, row) = fixture();
        assert!(chat_candidate(data.path(), "m1", &row.library_path(data.path())));
        assert!(chat_candidate(data.path(), "unregistered", Path::new("/models/chat.GGUF")));
        assert!(!chat_candidate(data.path(), "m1", Path::new("/downloads/model.safetensors")));
        assert!(!chat_candidate(data.path(), "different-id", &row.library_path(data.path())));
        let empty = tempfile::tempdir().unwrap();
        assert!(!chat_candidate(empty.path(), "m1", Path::new("/downloads/model.safetensors")));
    }
    #[test]
    fn chat_candidates_fail_closed_for_a_malformed_mlx_registry() {
        let (data, _) = fixture();
        let path = data.path().join("mlx/models.json");
        fs::write(&path, b"broken").unwrap();
        assert!(!chat_candidate(data.path(), "m1", Path::new("/downloads/model.safetensors")));
        assert!(chat_candidate(data.path(), "m1", Path::new("/models/chat.gguf")));
        fs::write(&path, serde_json::to_vec(&json!([{"artifactId":"m1", "repo":"owner/model", "revision":"a".repeat(40),
            "manifestSha256":"b".repeat(64), "primaryWeight":"../model.safetensors"}])).unwrap()).unwrap();
        assert!(!chat_candidate(data.path(), "m1", Path::new("/downloads/model.safetensors")));
    }
    #[test]
    fn private_copy_is_hash_bound_and_lives_until_unload() {
        let (data, row) = fixture();
        let lease = PrivateSnapshot::prepare(data.path(), &row, &AtomicBool::new(false)).unwrap();
        let root = lease.root.clone();
        fs::write(row.library_path(data.path()), b"changed").unwrap();
        assert_eq!(fs::read(lease.snapshot.path.join("model.safetensors")).unwrap(), b"weights");
        assert!(PrivateSnapshot::prepare(data.path(), &row, &AtomicBool::new(false)).is_err());
        drop(lease);
        assert!(!root.exists());
        assert_eq!(fs::read_dir(data.path().join("mlx/sessions")).unwrap().count(), 0);
    }
    #[test]
    fn disabled_mlx_never_falls_through_to_llama() {
        let (data, row) = fixture();
        let prefs = PrefsStore::new(data.path().join("prefs.json"));
        assert!(local_plan(data.path(), &prefs, "m1", "owner/model", 4096).unwrap().is_none());
        let mut engine = SelectingEngine::new(data.path().into(), prefs, Box::new(super::super::not_wired::NotWiredEngine::new()));
        let req = LoadRequest { model_id:"m1".into(), model_name:"M".into(), path:row.library_path(data.path()).to_string_lossy().into(), expected_sha256: None, };
        let sink = Arc::new(RecordingSink::default());
        assert!(matches!(engine.load(&req, sink.clone(), &AtomicBool::new(false)), Err(EngineError::LoadFailed { reason, .. }) if reason == "mlx_disabled"));
        assert!(matches!(sink.snapshot().as_slice(), [EngineEvent::LoadFailed { model_id, reason, .. }] if model_id == "m1" && reason == "mlx_disabled"));
    }

    #[test]
    fn rejects_identity_changes_and_cancelled_copy() {
        let (data, mut row) = fixture();
        assert!(PrivateSnapshot::prepare(data.path(), &row, &AtomicBool::new(true)).is_err());
        row.revision = "b".repeat(40);
        assert!(PrivateSnapshot::prepare(data.path(), &row, &AtomicBool::new(false)).is_err());
    }
    #[test]
    fn explicit_gguf_ignores_a_broken_mlx_registry() {
        let (data, _) = fixture();
        fs::write(data.path().join("mlx/models.json"), b"broken").unwrap();
        let prefs = PrefsStore::new(data.path().join("prefs.json"));
        prefs.update(("On", "Off"), |p| p.prefer_mlx = true).unwrap();
        let mut engine = SelectingEngine::new(data.path().into(), prefs, Box::new(super::super::not_wired::NotWiredEngine::new()));
        let sink = Arc::new(RecordingSink::default());
        let req = LoadRequest { model_id:"m1".into(), model_name:"M".into(), path:"/exact/model.gguf".into(), expected_sha256: None, };
        assert!(matches!(engine.load(&req, sink.clone(), &AtomicBool::new(false)), Err(EngineError::NotAvailable(_))));
        assert!(matches!(sink.snapshot().as_slice(), [EngineEvent::NotAvailable { .. }]));
    }
    #[cfg(unix)]
    #[test]
    fn refuses_symlinked_snapshot_files() {
        let (data, row) = fixture();
        let weight = row.library_path(data.path());
        fs::remove_file(&weight).unwrap();
        let other = data.path().join("outside");
        fs::write(&other, b"weights").unwrap();
        std::os::unix::fs::symlink(other, weight).unwrap();
        assert!(PrivateSnapshot::prepare(data.path(), &row, &AtomicBool::new(false)).is_err());
    }
    #[test]
    fn registry_rejects_duplicates_traversal_and_unknown_fields() {
        let (data, _) = fixture();
        let path = data.path().join("mlx/models.json");
        let mut rows = read_json(&path).unwrap();
        let duplicate = rows[0].clone();
        rows.as_array_mut().unwrap().push(duplicate);
        fs::write(&path, serde_json::to_vec(&rows).unwrap()).unwrap();
        assert!(registration(data.path(), "m1").is_err());
        rows.as_array_mut().unwrap().pop();
        rows[0]["primaryWeight"] = json!("../model.safetensors");
        fs::write(&path, serde_json::to_vec(&rows).unwrap()).unwrap();
        assert!(registration(data.path(), "m1").is_err());
        rows[0]["primaryWeight"] = json!("model.safetensors");
        rows[0]["runtimePath"] = json!("/untrusted/python");
        fs::write(&path, serde_json::to_vec(&rows).unwrap()).unwrap();
        assert!(registration(data.path(), "m1").is_err());
    }
}

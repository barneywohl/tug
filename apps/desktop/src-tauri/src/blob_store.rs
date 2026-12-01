//! Shared immutable bytes. GUI and CLI retain independent mutable data directories.
//! All mutations use a stable OS lock; temporary files never become loadable.
//! Migration copies and reads back before publishing a ref and never removes legacy bytes.
use crate::verify::sha256_file;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

pub const STORE_LAYOUT_VERSION: &str = "v1";
pub const MANIFEST_SCHEMA: &str = "hugging-bay.model-manifest.v1";
pub const REF_SCHEMA: &str = "hugging-bay.model-ref.v1";
const RELEASE_FLAGS_JSON: &str = include_str!("release-flags.json");
static TEMP_ID: AtomicU64 = AtomicU64::new(0);

pub fn shared_immutable_store_enabled() -> bool {
    serde_json::from_str::<serde_json::Value>(RELEASE_FLAGS_JSON)
        .ok()
        .and_then(|v| v.get("sharedImmutableStore").and_then(|b| b.as_bool()))
        .unwrap_or(false)
}

/// Default GUI is `<app-data>`; the CLI uses `<app-data>/headless`.
/// Custom data directories follow the same convention, without sharing mutable JSON.
pub fn default_shared_root_for_data(data: &Path) -> PathBuf {
    let app = if data.file_name().is_some_and(|n| n == "headless") {
        data.parent().unwrap_or(data)
    } else {
        data
    };
    app.join("shared-store").join(STORE_LAYOUT_VERSION)
}

fn digest_hex(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}
fn parse_sha256(value: &str) -> Option<String> {
    let s = value.trim().to_ascii_lowercase();
    (s.len() == 64 && s.bytes().all(|c| c.is_ascii_hexdigit())).then_some(s)
}
fn safe_relative(value: &str) -> bool {
    !value.is_empty()
        && !value.contains(['\\', ':'])
        && !value.chars().any(char::is_control)
        && value
            .split('/')
            .all(|p| !p.is_empty() && p != "." && p != "..")
        && Path::new(value)
            .components()
            .all(|c| matches!(c, Component::Normal(_)))
}
pub fn blob_rel_path(sha: &str) -> Option<PathBuf> {
    let sha = parse_sha256(sha)?;
    Some(PathBuf::from("blobs/sha256").join(&sha[..2]).join(sha))
}
pub fn is_loadable_store_path(path: &Path, root: &Path) -> bool {
    let Ok(rel) = path.strip_prefix(root) else {
        return false;
    };
    let Some(sha) = rel
        .file_name()
        .and_then(|s| s.to_str())
        .and_then(parse_sha256)
    else {
        return false;
    };
    blob_rel_path(&sha).as_deref() == Some(rel)
        && (!path.exists() || !path_escapes_root(path, root))
}
pub fn path_escapes_root(path: &Path, root: &Path) -> bool {
    let Ok(root) = fs::canonicalize(root) else {
        return true;
    };
    let Ok(candidate) = fs::canonicalize(path) else {
        return true;
    };
    !candidate.starts_with(root)
        || fs::symlink_metadata(path)
            .map(|m| m.file_type().is_symlink())
            .unwrap_or(true)
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ManifestFile {
    pub relative_path: String,
    pub sha256: String,
    pub size_bytes: u64,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ModelManifest {
    pub schema_version: String,
    pub artifact_id: String,
    pub revision: String,
    pub files: Vec<ManifestFile>,
    #[serde(default)]
    pub runtime_id: Option<String>,
}
impl ModelManifest {
    pub fn single_gguf(
        artifact: &str,
        revision: &str,
        path: &str,
        sha: &str,
        size: u64,
    ) -> Option<Self> {
        let m = Self {
            schema_version: MANIFEST_SCHEMA.into(),
            artifact_id: artifact.into(),
            revision: revision.into(),
            files: vec![ManifestFile {
                relative_path: path.into(),
                sha256: parse_sha256(sha)?,
                size_bytes: size,
            }],
            runtime_id: Some("llama.cpp".into()),
        };
        (path.to_ascii_lowercase().ends_with(".gguf") && m.closure_ok()).then_some(m)
    }
    pub fn digest(&self) -> String {
        digest_hex(&serde_json::to_vec(self).expect("manifest serializes"))
    }
    pub fn closure_ok(&self) -> bool {
        let mut paths = HashSet::new();
        if self.schema_version != MANIFEST_SCHEMA
            || self.artifact_id.trim().is_empty()
            || self.revision.trim().is_empty()
            || self.files.is_empty()
            || !self.files.iter().all(|f| {
                safe_relative(&f.relative_path)
                    && paths.insert(&f.relative_path)
                    && parse_sha256(&f.sha256).as_deref() == Some(f.sha256.as_str())
                    && f.size_bytes > 0
            })
        {
            return false;
        }
        // Every declared shard group must contain exactly 1..=total. Do not count
        // shards from unrelated prefixes or accept a duplicated/out-of-range index.
        for f in &self.files {
            if let Some((prefix, _, total, suffix)) = shard(&f.relative_path) {
                if total == 0 || total > 100_000 {
                    return false;
                }
                let mut indices = HashSet::new();
                for item in &self.files {
                    if let Some((p, i, t, s)) = shard(&item.relative_path) {
                        if p == prefix && s == suffix {
                            if t != total || i == 0 || i > total || !indices.insert(i) {
                                return false;
                            }
                        }
                    }
                }
                if indices.len() != total {
                    return false;
                }
            }
        }
        if matches!(self.runtime_id.as_deref(), Some("mlx" | "mlx-lm")) {
            let has = |p: &str| self.files.iter().any(|f| f.relative_path == p);
            if !has("config.json")
                || !(has("tokenizer.json") || has("tokenizer.model"))
                || !self
                    .files
                    .iter()
                    .any(|f| f.relative_path.ends_with(".safetensors"))
            {
                return false;
            }
        }
        true
    }
}
fn shard(path: &str) -> Option<(&str, usize, usize, &str)> {
    let (left, right) = path.rsplit_once("-of-")?;
    let (prefix, index) = left.rsplit_once('-')?;
    let (total, suffix) = right.split_once('.')?;
    if index.len() != 5 || total.len() != 5 {
        return None;
    }
    Some((prefix, index.parse().ok()?, total.parse().ok()?, suffix))
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ModelRef {
    pub schema_version: String,
    pub artifact_id: String,
    pub revision: String,
    pub manifest_digest: String,
    pub updated_at: String,
}
#[derive(Debug)]
pub enum BlobStoreError {
    Io(io::Error),
    InvalidDigest,
    HashMismatch { expected: String, actual: String },
    PathEscape,
    LockBusy(String),
    ManifestIncomplete,
}
impl From<io::Error> for BlobStoreError {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}
impl std::error::Error for BlobStoreError {}
impl std::fmt::Display for BlobStoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(e) => write!(f, "{e}"),
            Self::InvalidDigest => write!(f, "invalid sha-256"),
            Self::HashMismatch { expected, actual } => {
                write!(f, "sha-256 mismatch: expected {expected}, got {actual}")
            }
            Self::PathEscape => write!(f, "unsafe store path"),
            Self::LockBusy(s) => write!(f, "store lock busy: {s}"),
            Self::ManifestIncomplete => write!(f, "manifest file closure incomplete"),
        }
    }
}

pub struct BlobStore {
    root: PathBuf,
}
impl BlobStore {
    pub fn open(root: PathBuf) -> io::Result<Self> {
        fs::create_dir_all(&root)?;
        if fs::symlink_metadata(&root)?.file_type().is_symlink() {
            return Err(io::Error::other("store root is a symlink"));
        }
        Ok(Self {
            root: fs::canonicalize(root)?,
        })
    }
    pub fn root(&self) -> &Path {
        &self.root
    }
    pub fn partial_dir(&self, key: &str) -> PathBuf {
        self.root.join("partials").join(digest_hex(key.as_bytes()))
    }
    pub fn lock_path(&self, key: &str) -> PathBuf {
        self.root
            .join("locks")
            .join(format!("{}.lock", digest_hex(key.as_bytes())))
    }
    pub fn blob_path(&self, sha: &str) -> Result<PathBuf, BlobStoreError> {
        Ok(self
            .root
            .join(blob_rel_path(sha).ok_or(BlobStoreError::InvalidDigest)?))
    }
    /// Walk each component without following links, including not-yet-created dirs.
    fn checked_path(&self, path: &Path, create_parent: bool) -> Result<(), BlobStoreError> {
        let rel = path
            .strip_prefix(&self.root)
            .map_err(|_| BlobStoreError::PathEscape)?;
        let mut cursor = self.root.clone();
        let count = rel.components().count();
        for (i, component) in rel.components().enumerate() {
            if !matches!(component, Component::Normal(_)) {
                return Err(BlobStoreError::PathEscape);
            }
            cursor.push(component);
            match fs::symlink_metadata(&cursor) {
                Ok(m) if m.file_type().is_symlink() => return Err(BlobStoreError::PathEscape),
                Ok(m) if i + 1 < count && !m.is_dir() => return Err(BlobStoreError::PathEscape),
                Ok(_) => (),
                Err(e) if e.kind() == io::ErrorKind::NotFound && i + 1 < count && create_parent => {
                    match fs::create_dir(&cursor) {
                        Ok(()) => sync_parent(&cursor)?,
                        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => (),
                        Err(e) => return Err(e.into()),
                    }
                    if fs::symlink_metadata(&cursor)?.file_type().is_symlink() {
                        return Err(BlobStoreError::PathEscape);
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::NotFound => (),
                Err(e) => return Err(e.into()),
            }
        }
        Ok(())
    }
    fn verify_blob(&self, sha: &str, size: Option<u64>) -> Result<PathBuf, BlobStoreError> {
        let expected = parse_sha256(sha).ok_or(BlobStoreError::InvalidDigest)?;
        let path = self.blob_path(&expected)?;
        self.checked_path(&path, false)?;
        let (actual, bytes) = sha256_file(&path, |_, _| {})?;
        if actual != expected {
            return Err(BlobStoreError::HashMismatch { expected, actual });
        }
        if size.is_some_and(|s| s != bytes) {
            return Err(BlobStoreError::ManifestIncomplete);
        }
        Ok(path)
    }
    pub fn blob_present(&self, sha: &str) -> bool {
        self.verify_blob(sha, None).is_ok()
    }
    pub fn commit_blob_from_path(
        &self,
        sha: &str,
        source: &Path,
    ) -> Result<PathBuf, BlobStoreError> {
        let _tx = InstallLock::wait(self, "store-transaction")?;
        self.commit_blob(sha, source)
    }
    fn commit_blob(&self, sha: &str, source: &Path) -> Result<PathBuf, BlobStoreError> {
        let expected = parse_sha256(sha).ok_or(BlobStoreError::InvalidDigest)?;
        let dest = self.blob_path(&expected)?;
        self.checked_path(&dest, true)?;
        if dest.exists() {
            return self.verify_blob(&expected, None);
        }
        if fs::symlink_metadata(source)?.file_type().is_symlink() {
            return Err(BlobStoreError::PathEscape);
        }
        let partial = self.partial_dir(&expected).join("blob");
        self.checked_path(&partial, true)?;
        let staged = stage_copy(source, &partial, &expected)?;
        // Hardlink only a private, closed staging file. Never link mutable legacy
        // files or per-process model paths into the immutable store.
        let published = fs::hard_link(&staged.path, &dest);
        match published {
            Ok(()) => {
                sync_parent(&dest)?;
                self.verify_blob(&expected, None)
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => self.verify_blob(&expected, None),
            Err(e) => Err(e.into()),
        }
    }
    /// Legacy compatibility alias: import bytes without modifying the source.
    pub fn link_or_copy_into(&self, sha: &str, source: &Path) -> Result<PathBuf, BlobStoreError> {
        self.commit_blob_from_path(sha, source)
    }
    /// A private verified copy, so edits in either process cannot mutate a blob.
    pub fn materialize_blob(&self, sha: &str, dest: &Path) -> Result<PathBuf, BlobStoreError> {
        let _tx = InstallLock::wait(self, "store-transaction")?;
        let blob = self.verify_blob(sha, None)?;
        if dest == blob {
            return Ok(blob);
        }
        if fs::symlink_metadata(dest).is_ok_and(|m| m.file_type().is_symlink()) {
            return Err(BlobStoreError::PathEscape);
        }
        if dest.exists() {
            let (actual, _) = sha256_file(dest, |_, _| {})?;
            if !actual.eq_ignore_ascii_case(sha) {
                return Err(BlobStoreError::HashMismatch {
                    expected: sha.into(),
                    actual,
                });
            }
            return Ok(dest.to_path_buf());
        }
        let staged = stage_copy(&blob, dest, sha)?;
        fs::hard_link(&staged.path, dest)?;
        sync_parent(dest)?;
        Ok(dest.to_path_buf())
    }
    pub fn write_manifest(
        &self,
        manifest: &ModelManifest,
    ) -> Result<(String, PathBuf), BlobStoreError> {
        let _tx = InstallLock::wait(self, "store-transaction")?;
        self.publish_manifest(manifest)
    }
    fn publish_manifest(
        &self,
        manifest: &ModelManifest,
    ) -> Result<(String, PathBuf), BlobStoreError> {
        self.verify_manifest(manifest)?;
        let digest = manifest.digest();
        let path = self.root.join("manifests").join(format!("{digest}.json"));
        self.checked_path(&path, true)?;
        let bytes = serde_json::to_vec(manifest).map_err(io::Error::other)?;
        if !path.exists() {
            let staged = stage_bytes(&path, &bytes)?;
            fs::hard_link(&staged.path, &path)?;
            sync_parent(&path)?;
        }
        self.read_manifest(&digest)?;
        Ok((digest, path))
    }
    fn verify_manifest(&self, manifest: &ModelManifest) -> Result<(), BlobStoreError> {
        if !manifest.closure_ok() {
            return Err(BlobStoreError::ManifestIncomplete);
        }
        for f in &manifest.files {
            self.verify_blob(&f.sha256, Some(f.size_bytes))
                .map_err(|e| match e {
                    BlobStoreError::Io(ref io) if io.kind() == io::ErrorKind::NotFound => {
                        BlobStoreError::ManifestIncomplete
                    }
                    other => other,
                })?;
        }
        Ok(())
    }
    pub fn read_manifest(&self, digest: &str) -> Result<ModelManifest, BlobStoreError> {
        let digest = parse_sha256(digest).ok_or(BlobStoreError::InvalidDigest)?;
        let path = self.root.join("manifests").join(format!("{digest}.json"));
        self.checked_path(&path, false)?;
        let bytes = fs::read(path)?;
        if digest_hex(&bytes) != digest {
            return Err(BlobStoreError::ManifestIncomplete);
        }
        let manifest: ModelManifest = serde_json::from_slice(&bytes).map_err(io::Error::other)?;
        // Refs use the canonical struct digest. Reject alternate encodings before
        // replacing a ref, rather than publishing a pointer to a missing digest.
        if manifest.digest() != digest {
            return Err(BlobStoreError::ManifestIncomplete);
        }
        self.verify_manifest(&manifest)?;
        Ok(manifest)
    }
    fn ref_path(&self, artifact: &str, revision: &str) -> PathBuf {
        self.root
            .join("refs")
            .join(digest_hex(artifact.as_bytes()))
            .join(format!("{}.json", digest_hex(revision.as_bytes())))
    }
    pub fn write_ref(
        &self,
        artifact: &str,
        revision: &str,
        digest: &str,
    ) -> Result<PathBuf, BlobStoreError> {
        let _tx = InstallLock::wait(self, "store-transaction")?;
        self.publish_ref(artifact, revision, digest)
    }
    fn publish_ref(
        &self,
        artifact: &str,
        revision: &str,
        digest: &str,
    ) -> Result<PathBuf, BlobStoreError> {
        let manifest = self.read_manifest(digest)?;
        if manifest.artifact_id != artifact || manifest.revision != revision {
            return Err(BlobStoreError::ManifestIncomplete);
        }
        let path = self.ref_path(artifact, revision);
        self.checked_path(&path, true)?;
        let doc = ModelRef {
            schema_version: REF_SCHEMA.into(),
            artifact_id: artifact.into(),
            revision: revision.into(),
            manifest_digest: manifest.digest(),
            updated_at: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs()
                .to_string(),
        };
        let staged = stage_bytes(&path, &serde_json::to_vec(&doc).map_err(io::Error::other)?)?;
        fs::rename(&staged.path, &path)?;
        sync_parent(&path)?;
        self.resolve_ref(artifact, revision)?;
        Ok(path)
    }
    pub fn resolve_ref(
        &self,
        artifact: &str,
        revision: &str,
    ) -> Result<ModelManifest, BlobStoreError> {
        let path = self.ref_path(artifact, revision);
        self.checked_path(&path, false)?;
        let doc: ModelRef = serde_json::from_slice(&fs::read(path)?).map_err(io::Error::other)?;
        if doc.schema_version != REF_SCHEMA
            || doc.artifact_id != artifact
            || doc.revision != revision
        {
            return Err(BlobStoreError::ManifestIncomplete);
        }
        let manifest = self.read_manifest(&doc.manifest_digest)?;
        if manifest.artifact_id != artifact || manifest.revision != revision {
            return Err(BlobStoreError::ManifestIncomplete);
        }
        Ok(manifest)
    }
    pub fn import_legacy_manifest(
        &self,
        manifest: &ModelManifest,
        legacy_root: &Path,
    ) -> Result<PathBuf, BlobStoreError> {
        if !manifest.closure_ok() {
            return Err(BlobStoreError::ManifestIncomplete);
        }
        let _tx = InstallLock::wait(self, "store-transaction")?;
        let legacy_root = fs::canonicalize(legacy_root)?;
        // Validate the entire source closure before copying any file.
        for f in &manifest.files {
            let path = legacy_root.join(&f.relative_path);
            let mut cursor = legacy_root.clone();
            for component in Path::new(&f.relative_path).components() {
                cursor.push(component);
                if fs::symlink_metadata(&cursor)?.file_type().is_symlink() {
                    return Err(BlobStoreError::PathEscape);
                }
            }
            if path_escapes_root(&path, &legacy_root) {
                return Err(BlobStoreError::PathEscape);
            }
            let (actual, bytes) = sha256_file(&path, |_, _| {})?;
            if actual != f.sha256 {
                return Err(BlobStoreError::HashMismatch {
                    expected: f.sha256.clone(),
                    actual,
                });
            }
            if bytes != f.size_bytes {
                return Err(BlobStoreError::ManifestIncomplete);
            }
        }
        for f in &manifest.files {
            self.commit_blob(&f.sha256, &legacy_root.join(&f.relative_path))?;
        }
        let (digest, _) = self.publish_manifest(manifest)?;
        self.publish_ref(&manifest.artifact_id, &manifest.revision, &digest)
    }
    pub fn import_legacy_file(
        &self,
        artifact: &str,
        revision: &str,
        relative: &str,
        legacy: &Path,
        sha: &str,
    ) -> Result<ImportReport, BlobStoreError> {
        let size = fs::metadata(legacy)?.len();
        let manifest = ModelManifest::single_gguf(artifact, revision, relative, sha, size)
            .ok_or(BlobStoreError::ManifestIncomplete)?;
        if path_escapes_root(legacy, legacy.parent().ok_or(BlobStoreError::PathEscape)?) {
            return Err(BlobStoreError::PathEscape);
        }
        let _tx = InstallLock::wait(self, "store-transaction")?;
        let blob = self.commit_blob(sha, legacy)?;
        let (digest, _) = self.publish_manifest(&manifest)?;
        let ref_path = self.publish_ref(artifact, revision, &digest)?;
        Ok(ImportReport {
            blob_path: blob,
            manifest_digest: digest,
            ref_path,
            legacy_path: legacy.into(),
            legacy_kept: legacy.is_file(),
        })
    }
    /// Active handles hold a shared lock on a stable per-blob lease inode.
    pub fn lease(&self, sha: &str) -> Result<BlobLease, BlobStoreError> {
        let _tx = InstallLock::wait(self, "store-transaction")?;
        self.verify_blob(sha, None)?;
        let file = open_lock(
            self,
            &format!(
                "lease-{}",
                parse_sha256(sha).ok_or(BlobStoreError::InvalidDigest)?
            ),
        )?;
        fs2::FileExt::lock_shared(&file)?;
        Ok(BlobLease { _file: file })
    }
    pub fn collect_referenced_digests(&self) -> io::Result<HashSet<String>> {
        let mut protected = HashSet::new();
        // Keep complete manifests even when a crash precedes ref publication.
        // A broken ref/manifest aborts GC rather than deleting possibly live bytes.
        let manifests = self.root.join("manifests");
        self.checked_path(&manifests, false)
            .map_err(io::Error::other)?;
        if manifests.exists() {
            for entry in fs::read_dir(&manifests)? {
                let path = entry?.path();
                if path.extension().and_then(|s| s.to_str()) != Some("json") {
                    continue;
                }
                let sha = path
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .ok_or_else(|| io::Error::other("invalid manifest"))?;
                let m = self.read_manifest(sha).map_err(io::Error::other)?;
                protected.insert(sha.into());
                protected.extend(m.files.into_iter().map(|f| f.sha256));
            }
        }
        let refs = self.root.join("refs");
        self.checked_path(&refs, false).map_err(io::Error::other)?;
        if refs.exists() {
            for entry in fs::read_dir(&refs)? {
                let dir = entry?.path();
                self.checked_path(&dir, false).map_err(io::Error::other)?;
                for entry in fs::read_dir(dir)? {
                    let path = entry?.path();
                    if path.extension().and_then(|s| s.to_str()) != Some("json") {
                        continue;
                    }
                    self.checked_path(&path, false).map_err(io::Error::other)?;
                    let doc: ModelRef =
                        serde_json::from_slice(&fs::read(path)?).map_err(io::Error::other)?;
                    self.resolve_ref(&doc.artifact_id, &doc.revision)
                        .map_err(io::Error::other)?;
                }
            }
        }
        Ok(protected)
    }
    pub fn gc_unreferenced(&self, extra: &HashSet<String>) -> io::Result<Vec<PathBuf>> {
        let extra: HashSet<_> = extra.iter().filter_map(|s| parse_sha256(s)).collect();
        let _tx = InstallLock::wait(self, "store-transaction").map_err(io::Error::other)?;
        let protected = self.collect_referenced_digests()?;
        let mut removed = vec![];
        let blobs = self.root.join("blobs/sha256");
        self.checked_path(&blobs, false).map_err(io::Error::other)?;
        if !blobs.exists() {
            return Ok(removed);
        }
        for prefix in fs::read_dir(blobs)? {
            let dir = prefix?.path();
            self.checked_path(&dir, false).map_err(io::Error::other)?;
            for entry in fs::read_dir(dir)? {
                let path = entry?.path();
                let Some(sha) = path
                    .file_name()
                    .and_then(|s| s.to_str())
                    .and_then(parse_sha256)
                else {
                    continue;
                };
                if protected.contains(&sha) || extra.contains(&sha) {
                    continue;
                }
                self.checked_path(&path, false).map_err(io::Error::other)?;
                let lease = open_lock(self, &format!("lease-{sha}")).map_err(io::Error::other)?;
                match fs2::FileExt::try_lock_exclusive(&lease) {
                    Ok(()) => {
                        fs::remove_file(&path)?;
                        sync_parent(&path)?;
                        removed.push(path);
                    }
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => (),
                    Err(e) => return Err(e),
                }
            }
        }
        Ok(removed)
    }
}
#[derive(Debug, Clone, PartialEq)]
pub struct ImportReport {
    pub blob_path: PathBuf,
    pub manifest_digest: String,
    pub ref_path: PathBuf,
    pub legacy_path: PathBuf,
    pub legacy_kept: bool,
}

pub struct BlobLease {
    _file: File,
}
pub struct InstallLock {
    _file: File,
}
fn open_lock(store: &BlobStore, key: &str) -> Result<File, BlobStoreError> {
    let path = store.lock_path(key);
    store.checked_path(&path, true)?;
    Ok(OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(path)?)
}
impl InstallLock {
    pub fn for_blob(store: &BlobStore, sha: &str) -> Result<Self, BlobStoreError> {
        Self::wait(
            store,
            &parse_sha256(sha).ok_or(BlobStoreError::InvalidDigest)?,
        )
    }
    pub fn acquire(store: &BlobStore, key: &str) -> Result<Self, BlobStoreError> {
        let file = open_lock(store, key)?;
        fs2::FileExt::try_lock_exclusive(&file)
            .map_err(|e| BlobStoreError::LockBusy(e.to_string()))?;
        Ok(Self { _file: file })
    }
    pub fn wait(store: &BlobStore, key: &str) -> Result<Self, BlobStoreError> {
        let file = open_lock(store, key)?;
        fs2::FileExt::lock_exclusive(&file)?;
        Ok(Self { _file: file })
    }
}
// Never unlink locks or leases: the inode must remain stable across waiters/crashes.
struct Staged {
    path: PathBuf,
}
impl Drop for Staged {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}
fn new_stage(dest: &Path) -> io::Result<(Staged, File)> {
    fs::create_dir_all(dest.parent().ok_or_else(|| io::Error::other("no parent"))?)?;
    let name = dest
        .file_name()
        .ok_or_else(|| io::Error::other("no file name"))?
        .to_string_lossy();
    loop {
        let path = dest.with_file_name(format!(
            ".{name}.{}-{}.partial",
            std::process::id(),
            TEMP_ID.fetch_add(1, Ordering::Relaxed)
        ));
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(file) => return Ok((Staged { path }, file)),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
}
fn stage_bytes(dest: &Path, bytes: &[u8]) -> io::Result<Staged> {
    let (staged, mut out) = new_stage(dest)?;
    out.write_all(bytes)?;
    out.sync_all()?;
    Ok(staged)
}
fn copy_hash(
    mut src: impl Read,
    mut out: impl Write,
    expected: &str,
) -> Result<(), BlobStoreError> {
    let mut hash = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = src.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hash.update(&buf[..n]);
        out.write_all(&buf[..n])?;
    }
    let actual = hex::encode(hash.finalize());
    if !actual.eq_ignore_ascii_case(expected) {
        return Err(BlobStoreError::HashMismatch {
            expected: expected.into(),
            actual,
        });
    }
    Ok(())
}
fn stage_copy(src: &Path, dest: &Path, sha: &str) -> Result<Staged, BlobStoreError> {
    let (staged, mut out) = new_stage(dest)?;
    copy_hash(File::open(src)?, &mut out, sha)?;
    out.sync_all()?;
    Ok(staged)
}
fn sync_parent(path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    File::open(path.parent().ok_or_else(|| io::Error::other("no parent"))?)?.sync_all()?;
    Ok(())
}

/// Mirroring failure leaves the verified legacy file usable. Digest revisions
/// describe local byte identity, never an invented upstream revision.
pub fn maybe_mirror_verified_download(
    data: &Path,
    artifact: &str,
    file_name: &str,
    path: &Path,
    expected: Option<&str>,
) {
    if !shared_immutable_store_enabled() {
        return;
    }
    let Some(sha) = expected.and_then(parse_sha256) else {
        return;
    };
    if let Ok(store) = BlobStore::open(default_shared_root_for_data(data)) {
        let _ = store.import_legacy_file(artifact, &format!("sha256-{sha}"), file_name, path, &sha);
    }
}

/// Ownership spans authorization, transfer and publication. A second process
/// blocks in the OS, then reuses the first process's verified bytes.
pub fn maybe_download_store(
    data: &Path,
    expected: Option<&str>,
) -> Option<(BlobStore, InstallLock)> {
    if !shared_immutable_store_enabled() {
        return None;
    }
    let sha = expected.and_then(parse_sha256)?;
    let store = BlobStore::open(default_shared_root_for_data(data)).ok()?;
    let lock = InstallLock::wait(&store, &sha).ok()?;
    Some((store, lock))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture() -> (tempfile::TempDir, BlobStore, PathBuf, String) {
        let dir = tempfile::tempdir().unwrap();
        let store = BlobStore::open(dir.path().join("app/shared-store/v1")).unwrap();
        let source = dir.path().join("model.gguf");
        fs::write(&source, b"tiny verified model").unwrap();
        let sha = digest_hex(b"tiny verified model");
        (dir, store, source, sha)
    }
    fn manifest(sha: &str) -> ModelManifest {
        ModelManifest::single_gguf("Org/Model", "rev1", "model.gguf", sha, 19).unwrap()
    }
    #[test]
    fn shared_manifest_golden_matches_javascript_serialization() {
        let golden: serde_json::Value = serde_json::from_str(include_str!(
            "../tests/fixtures/shared-store-manifest.json"
        ))
        .unwrap();
        let m: ModelManifest = serde_json::from_value(golden["manifest"].clone()).unwrap();
        assert_eq!(m.digest(), golden["digest"].as_str().unwrap());
        assert_eq!(serde_json::to_value(&m).unwrap(), golden["manifest"]);
    }
    #[test]
    fn gui_and_cli_share_only_immutable_root() {
        let gui = Path::new("/fixture/app");
        assert_eq!(
            default_shared_root_for_data(gui),
            default_shared_root_for_data(&gui.join("headless"))
        );
        let d = tempfile::tempdir().unwrap();
        let gui = d.path().join("app");
        let cli = gui.join("headless");
        let _gui_owner = crate::paths::DataDirOwner::acquire(&gui).unwrap();
        let _cli_owner = crate::paths::DataDirOwner::acquire(&cli).unwrap();
        fs::write(gui.join("library.json"), b"gui").unwrap();
        fs::write(cli.join("library.json"), b"cli").unwrap();
        assert_eq!(fs::read(gui.join("library.json")).unwrap(), b"gui");
        assert_eq!(fs::read(cli.join("library.json")).unwrap(), b"cli");
        assert!(!shared_immutable_store_enabled());
        assert!(maybe_download_store(&gui, Some(&digest_hex(b"x"))).is_none());
    }
    #[test]
    fn exact_blob_paths_only_and_ids_cannot_escape() {
        let (_d, store, _source, sha) = fixture();
        assert!(is_loadable_store_path(
            &store.blob_path(&sha).unwrap(),
            store.root()
        ));
        for rel in [
            "blobs/nope",
            "partials/a/file",
            "blobs/sha256/aa/../bad",
            "../blobs/bad",
        ] {
            assert!(!is_loadable_store_path(&store.root.join(rel), store.root()));
        }
        assert!(store.lock_path("../../escape").starts_with(store.root()));
        assert!(store.partial_dir("/escape").starts_with(store.root()));
        assert_ne!(store.ref_path("a/b", "r"), store.ref_path("a_b", "r"));
    }
    #[test]
    fn immutable_copy_is_verified_idempotent_and_not_linked_to_mutable_files() {
        let (_d, store, source, sha) = fixture();
        let blob = store.commit_blob_from_path(&sha, &source).unwrap();
        assert_eq!(store.commit_blob_from_path(&sha, &source).unwrap(), blob);
        let local = source.with_file_name("cli.gguf");
        store.materialize_blob(&sha, &local).unwrap();
        fs::write(&source, b"edited source").unwrap();
        fs::write(&local, b"edited local").unwrap();
        assert!(store.blob_present(&sha));
        assert_eq!(fs::read(blob).unwrap(), b"tiny verified model");
        assert!(store.materialize_blob(&sha, &local).is_err());
    }
    #[test]
    fn changed_hash_and_corrupt_existing_blob_are_rejected() {
        let (_d, store, source, sha) = fixture();
        assert!(store
            .commit_blob_from_path(&digest_hex(b"wrong"), &source)
            .is_err());
        let blob = store.commit_blob_from_path(&sha, &source).unwrap();
        fs::write(&blob, b"corrupt").unwrap();
        assert!(!store.blob_present(&sha));
        assert!(store.commit_blob_from_path(&sha, &source).is_err());
        assert!(store.write_manifest(&manifest(&sha)).is_err());
    }
    #[test]
    fn migration_readback_keeps_legacy_and_publishes_identity_bound_ref() {
        let (_d, store, source, sha) = fixture();
        let report = store
            .import_legacy_file("Org/Model", "rev1", "model.gguf", &source, &sha)
            .unwrap();
        assert!(report.legacy_kept);
        assert_eq!(
            store.resolve_ref("Org/Model", "rev1").unwrap(),
            manifest(&sha)
        );
        assert!(store
            .write_ref("Other/Model", "rev1", &report.manifest_digest)
            .is_err());
        assert!(store
            .write_ref("Org/Model", "rev2", &report.manifest_digest)
            .is_err());
        assert!(store
            .write_ref("Org/Model", "rev1", &digest_hex(b"missing"))
            .is_err());
    }
    #[test]
    fn failed_migration_preserves_previous_ref_and_legacy_layout() {
        let (_d, store, source, sha) = fixture();
        let first = store
            .import_legacy_file("Org/Model", "rev1", "model.gguf", &source, &sha)
            .unwrap();
        let previous = fs::read(&first.ref_path).unwrap();
        let mut changed = manifest(&sha);
        changed.files[0].size_bytes += 1;
        assert!(store
            .import_legacy_manifest(&changed, source.parent().unwrap())
            .is_err());
        fs::write(&source, b"changed bytes").unwrap();
        assert!(store
            .import_legacy_manifest(&manifest(&sha), source.parent().unwrap())
            .is_err());
        assert_eq!(fs::read(&first.ref_path).unwrap(), previous);
        assert_eq!(fs::read(&source).unwrap(), b"changed bytes");
        assert_eq!(
            store.resolve_ref("Org/Model", "rev1").unwrap().files[0].sha256,
            sha
        );
    }
    #[test]
    fn noncanonical_manifest_cannot_replace_a_working_ref() {
        let (_d, store, source, sha) = fixture();
        let first = store
            .import_legacy_file("Org/Model", "rev1", "model.gguf", &source, &sha)
            .unwrap();
        let previous = fs::read(&first.ref_path).unwrap();
        let mut changed = manifest(&sha);
        changed.files[0].relative_path = "changed.gguf".into();
        let bytes = serde_json::to_vec_pretty(&changed).unwrap();
        let noncanonical_digest = digest_hex(&bytes);
        fs::write(
            store.root.join("manifests").join(format!("{noncanonical_digest}.json")),
            bytes,
        ).unwrap();
        assert!(store.write_ref("Org/Model", "rev1", &noncanonical_digest).is_err());
        assert_eq!(fs::read(&first.ref_path).unwrap(), previous);
        assert_eq!(store.resolve_ref("Org/Model", "rev1").unwrap(), manifest(&sha));
    }
    #[test]
    fn complete_mlx_bundle_and_each_missing_component() {
        let (d, store, _, _) = fixture();
        let legacy = d.path().join("mlx");
        fs::create_dir(&legacy).unwrap();
        let files = [
            "config.json",
            "tokenizer.json",
            "model-00001-of-00002.safetensors",
            "model-00002-of-00002.safetensors",
        ];
        let mut m = ModelManifest {
            schema_version: MANIFEST_SCHEMA.into(),
            artifact_id: "Org/MLX".into(),
            revision: "r".into(),
            runtime_id: Some("mlx".into()),
            files: vec![],
        };
        for name in files {
            fs::write(legacy.join(name), name.as_bytes()).unwrap();
            m.files.push(ManifestFile {
                relative_path: name.into(),
                sha256: digest_hex(name.as_bytes()),
                size_bytes: name.len() as u64,
            });
        }
        for index in 0..m.files.len() {
            let mut missing = m.clone();
            missing.files.remove(index);
            assert!(!missing.closure_ok());
        }
        fs::remove_file(legacy.join(files[3])).unwrap();
        assert!(store.import_legacy_manifest(&m, &legacy).is_err());
        assert!(store.resolve_ref("Org/MLX", "r").is_err());
        fs::write(legacy.join(files[3]), files[3]).unwrap();
        store.import_legacy_manifest(&m, &legacy).unwrap();
        assert_eq!(store.resolve_ref("Org/MLX", "r").unwrap(), m);
        assert!(files.iter().all(|f| legacy.join(f).is_file()));
    }
    #[test]
    fn traversal_duplicate_paths_and_wrong_shard_groups_rejected() {
        let sha = digest_hex(b"x");
        for path in [
            "../x.gguf",
            "/x.gguf",
            "a/../x.gguf",
            "a//x.gguf",
            "a\\x.gguf",
            "./x.gguf",
        ] {
            assert!(ModelManifest::single_gguf("a", "r", path, &sha, 1).is_none());
        }
        let mut m = manifest(&sha);
        m.files.push(m.files[0].clone());
        assert!(!m.closure_ok());
        m.files = vec![
            ManifestFile {
                relative_path: "a-00001-of-00002.gguf".into(),
                sha256: sha.clone(),
                size_bytes: 1,
            },
            ManifestFile {
                relative_path: "b-00002-of-00002.gguf".into(),
                sha256: sha,
                size_bytes: 1,
            },
        ];
        assert!(!m.closure_ok());
        m.files[1].relative_path = "a-00003-of-00002.gguf".into();
        assert!(!m.closure_ok());
    }
    #[test]
    #[cfg(unix)]
    fn symlinks_cannot_redirect_blob_manifest_ref_lock_or_migration() {
        use std::os::unix::fs::symlink;
        for subdir in ["blobs", "partials", "locks", "manifests", "refs"] {
            let (d, store, source, sha) = fixture();
            let outside = d.path().join("outside");
            fs::create_dir(&outside).unwrap();
            symlink(&outside, store.root.join(subdir)).unwrap();
            assert!(store
                .import_legacy_file("Org/Model", "rev1", "model.gguf", &source, &sha)
                .is_err());
            assert_eq!(fs::read_dir(&outside).unwrap().count(), 0);
        }
        let (d, store, source, sha) = fixture();
        let link = d.path().join("alias.gguf");
        symlink(&source, &link).unwrap();
        assert!(store
            .import_legacy_file("a", "r", "alias.gguf", &link, &sha)
            .is_err());
        assert!(!path_escapes_root(&source, d.path()));
    }
    #[test]
    fn disk_full_copy_does_not_publish_or_change_original() {
        struct Full;
        impl Write for Full {
            fn write(&mut self, _: &[u8]) -> io::Result<usize> {
                Err(io::Error::from_raw_os_error(28))
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        let error = copy_hash(&b"tiny"[..], Full, &digest_hex(b"tiny")).unwrap_err();
        assert!(matches!(error, BlobStoreError::Io(e) if e.raw_os_error() == Some(28)));
        let (_d, store, source, sha) = fixture();
        fs::write(
            store.root.join("partials"),
            b"unwritable destination fixture",
        )
        .unwrap();
        assert!(store.commit_blob_from_path(&sha, &source).is_err());
        assert!(!store.blob_present(&sha));
        assert_eq!(fs::read(source).unwrap(), b"tiny verified model");
    }
    #[test]
    fn gc_protects_refs_pending_manifests_and_live_leases() {
        let (d, store, source, sha) = fixture();
        store.commit_blob_from_path(&sha, &source).unwrap();
        let lease = store.lease(&sha).unwrap();
        assert!(store.gc_unreferenced(&HashSet::new()).unwrap().is_empty());
        drop(lease);
        assert_eq!(store.gc_unreferenced(&HashSet::new()).unwrap().len(), 1);
        store.commit_blob_from_path(&sha, &source).unwrap();
        store.write_manifest(&manifest(&sha)).unwrap();
        assert!(store.gc_unreferenced(&HashSet::new()).unwrap().is_empty());
        store
            .write_ref("Org/Model", "rev1", &manifest(&sha).digest())
            .unwrap();
        let orphan = d.path().join("orphan");
        fs::write(&orphan, b"orphan").unwrap();
        let orphan_sha = digest_hex(b"orphan");
        store.commit_blob_from_path(&orphan_sha, &orphan).unwrap();
        assert!(store
            .gc_unreferenced(&HashSet::from([orphan_sha.to_uppercase()]))
            .unwrap()
            .is_empty());
        assert_eq!(store.gc_unreferenced(&HashSet::new()).unwrap().len(), 1);
        assert!(store.blob_present(&sha));
        let ref_path = store.ref_path("Org/Model", "rev1");
        fs::write(ref_path, b"broken").unwrap();
        store.commit_blob_from_path(&orphan_sha, &orphan).unwrap();
        assert!(store.gc_unreferenced(&HashSet::new()).is_err());
        assert!(store.blob_present(&orphan_sha));
    }
    #[test]
    fn stable_lock_survives_waiters_and_drop() {
        let (_d, store, _, _) = fixture();
        let first = InstallLock::acquire(&store, "key").unwrap();
        assert!(InstallLock::acquire(&store, "key").is_err());
        let path = store.lock_path("key");
        drop(first);
        let second = InstallLock::acquire(&store, "key").unwrap();
        assert!(path.is_file());
        assert!(InstallLock::acquire(&store, "key").is_err());
        drop(second);
        assert!(InstallLock::acquire(&store, "key").is_ok());
    }
    fn child(dir: &Path, phase: &str) -> std::process::Child {
        std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "blob_store::tests::process_worker",
                "--nocapture",
            ])
            .env_clear()
            .env("HB_STORE_FIXTURE_DIR", dir)
            .env("HB_STORE_FIXTURE_PHASE", phase)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap()
    }
    #[test]
    fn process_worker() {
        let Some(dir) = std::env::var_os("HB_STORE_FIXTURE_DIR") else {
            return;
        };
        let dir = PathBuf::from(dir);
        let phase = std::env::var("HB_STORE_FIXTURE_PHASE").unwrap();
        let store = BlobStore::open(dir.join("app/shared-store/v1")).unwrap();
        let sha = digest_hex(b"tiny verified model");
        let _install = InstallLock::wait(&store, &sha).unwrap();
        let m = manifest(&sha);
        if phase == "before-blob" {
            let partial = store.partial_dir("crashed").join("model.part");
            fs::create_dir_all(partial.parent().unwrap()).unwrap();
            fs::write(partial, b"tiny").unwrap();
            std::process::exit(77);
        }
        store
            .commit_blob_from_path(&sha, &dir.join("model.gguf"))
            .unwrap();
        if phase == "after-blob" {
            std::process::exit(77)
        }
        store.write_manifest(&m).unwrap();
        if phase == "after-manifest" {
            std::process::exit(77)
        }
        let artifact = if phase == "cli" {
            "CLI/Model"
        } else {
            "Org/Model"
        };
        store
            .import_legacy_file(
                artifact,
                "rev1",
                "model.gguf",
                &dir.join("model.gguf"),
                &sha,
            )
            .unwrap();
        if phase == "after-ref" {
            std::process::exit(77)
        }
    }
    #[test]
    fn process_crashes_at_each_commit_boundary_recover_without_legacy_loss() {
        for phase in ["before-blob", "after-blob", "after-manifest", "after-ref"] {
            let (d, store, source, sha) = fixture();
            assert_eq!(child(d.path(), phase).wait().unwrap().code(), Some(77));
            assert_eq!(fs::read(&source).unwrap(), b"tiny verified model");
            assert_eq!(
                store.resolve_ref("Org/Model", "rev1").is_ok(),
                phase == "after-ref"
            );
            assert!(InstallLock::acquire(&store, &sha).is_ok());
            store
                .import_legacy_file("Org/Model", "rev1", "model.gguf", &source, &sha)
                .unwrap();
            assert_eq!(
                store.resolve_ref("Org/Model", "rev1").unwrap(),
                manifest(&sha)
            );
        }
    }
    #[test]
    fn simultaneous_gui_cli_processes_join_one_blob_and_keep_both_refs() {
        let (d, store, _source, sha) = fixture();
        let mut gui = child(d.path(), "gui");
        let mut cli = child(d.path(), "cli");
        assert!(gui.wait().unwrap().success());
        assert!(cli.wait().unwrap().success());
        assert!(store.resolve_ref("Org/Model", "rev1").is_ok());
        assert!(store.resolve_ref("CLI/Model", "rev1").is_ok());
        let prefix = store
            .blob_path(&sha)
            .unwrap()
            .parent()
            .unwrap()
            .to_path_buf();
        assert_eq!(fs::read_dir(prefix).unwrap().count(), 1);
        assert!(store.blob_present(&sha));
    }
}

#[cfg(test)]
mod lane_tests {
    use super::*;
    use std::sync::Barrier;
    use std::thread;

    fn sha_of(bytes: &[u8]) -> String {
        hex::encode(Sha256::digest(bytes))
    }

    #[test]
    fn layout_paths_and_loadable_rules() {
        let sha = sha_of(b"abc");
        let rel = blob_rel_path(&sha).unwrap();
        assert!(rel.to_string_lossy().contains("blobs/sha256/"));
        let root = tempfile::tempdir().unwrap();
        let store = BlobStore::open(root.path().join("v1")).unwrap();
        let partial = store.partial_dir("job-1");
        assert!(!is_loadable_store_path(
            &partial.join("data.part"),
            store.root()
        ));
        let blob = store.blob_path(&sha).unwrap();
        assert!(is_loadable_store_path(&blob, store.root()));
    }

    #[test]
    fn commit_and_second_installer_joins_existing_blob() {
        let root = tempfile::tempdir().unwrap();
        let store = BlobStore::open(root.path().join("v1")).unwrap();
        let payload = b"tiny gguf payload";
        let sha = sha_of(payload);
        let src = root.path().join("incoming.gguf");
        fs::write(&src, payload).unwrap();
        let lock = InstallLock::acquire(&store, &sha).unwrap();
        let committed = store.commit_blob_from_path(&sha, &src).unwrap();
        assert!(committed.is_file());
        drop(lock);
        let lock2 = InstallLock::acquire(&store, &sha).unwrap();
        let again = store.commit_blob_from_path(&sha, &src).unwrap();
        assert_eq!(committed, again);
        drop(lock2);
    }

    #[test]
    fn concurrent_installers_wait_for_same_blob() {
        let root = tempfile::tempdir().unwrap();
        let store_path = root.path().join("v1");
        let payload = b"shared-by-two";
        let sha = sha_of(payload);
        let src = root.path().join("one.gguf");
        fs::write(&src, payload).unwrap();
        let barrier = std::sync::Arc::new(Barrier::new(2));
        let handles: Vec<_> = (0..2)
            .map(|_i| {
                let store_path = store_path.clone();
                let src = src.clone();
                let sha = sha.clone();
                let barrier = barrier.clone();
                thread::spawn(move || {
                    let store = BlobStore::open(store_path).unwrap();
                    barrier.wait();
                    let _lock = InstallLock::wait(&store, &sha).unwrap();
                    let committed = store.commit_blob_from_path(&sha, &src).unwrap();
                    assert!(committed.is_file());
                    assert!(store.blob_present(&sha));
                })
            })
            .collect();
        for h in handles {
            h.join().expect("thread panicked");
        }
        assert!(BlobStore::open(store_path).unwrap().blob_present(&sha));
    }

    #[test]
    fn hash_mismatch_and_changed_identity_rejected() {
        let root = tempfile::tempdir().unwrap();
        let store = BlobStore::open(root.path().join("v1")).unwrap();
        let bad = root.path().join("bad.gguf");
        fs::write(&bad, b"other bytes").unwrap();
        let want = sha_of(b"expected");
        let err = store.commit_blob_from_path(&want, &bad).unwrap_err();
        assert!(matches!(err, BlobStoreError::HashMismatch { .. }));
    }

    #[test]
    fn symlink_escape_detected() {
        let root = tempfile::tempdir().unwrap();
        let store_root = root.path().join("store");
        fs::create_dir_all(&store_root).unwrap();
        let outside = root.path().join("outside.txt");
        fs::write(&outside, b"x").unwrap();
        #[cfg(unix)]
        {
            let link = store_root.join("escape");
            std::os::unix::fs::symlink(&outside, &link).unwrap();
            assert!(path_escapes_root(&link, &store_root));
        }
    }

    #[test]
    fn manifest_closure_and_missing_shard_rejected() {
        let root = tempfile::tempdir().unwrap();
        let store = BlobStore::open(root.path().join("v1")).unwrap();
        let a = sha_of(b"a");
        let b = sha_of(b"b");
        fs::write(root.path().join("a"), b"a").unwrap();
        store
            .commit_blob_from_path(&a, &root.path().join("a"))
            .unwrap();
        let manifest = ModelManifest {
            schema_version: MANIFEST_SCHEMA.into(),
            artifact_id: "owner/model".into(),
            revision: "rev1".into(),
            files: vec![
                ManifestFile {
                    relative_path: "w1.gguf".into(),
                    sha256: a.clone(),
                    size_bytes: 1,
                },
                ManifestFile {
                    relative_path: "w2.gguf".into(),
                    sha256: b.clone(),
                    size_bytes: 1,
                },
            ],
            runtime_id: None,
        };
        assert!(matches!(
            store.write_manifest(&manifest),
            Err(BlobStoreError::ManifestIncomplete)
        ));
    }

    #[test]
    fn gc_respects_refs_and_leases() {
        let root = tempfile::tempdir().unwrap();
        let store = BlobStore::open(root.path().join("v1")).unwrap();
        let keep = sha_of(b"keep");
        let drop = sha_of(b"drop");
        fs::write(root.path().join("k"), b"keep").unwrap();
        fs::write(root.path().join("d"), b"drop").unwrap();
        store
            .commit_blob_from_path(&keep, &root.path().join("k"))
            .unwrap();
        store
            .commit_blob_from_path(&drop, &root.path().join("d"))
            .unwrap();
        let manifest = ModelManifest::single_gguf("m", "r", "k.gguf", &keep, 4).unwrap();
        let (digest, _) = store.write_manifest(&manifest).unwrap();
        store.write_ref("m", "r", &digest).unwrap();
        let protected = HashSet::from([drop.clone()]);
        let removed = store.gc_unreferenced(&protected).unwrap();
        assert!(store.blob_present(&keep));
        assert!(store.blob_present(&drop));
        assert!(removed.is_empty());
        let removed2 = store.gc_unreferenced(&HashSet::new()).unwrap();
        assert!(removed2
            .iter()
            .any(|p| p.file_name().and_then(|n| n.to_str()) == Some(drop.as_str())));
        assert!(store.blob_present(&keep));
    }

    #[test]
    fn legacy_import_keeps_original_file() {
        let root = tempfile::tempdir().unwrap();
        let legacy_dir = root.path().join("models");
        fs::create_dir_all(&legacy_dir).unwrap();
        let legacy = legacy_dir.join("old.gguf");
        let bytes = b"legacy model bytes";
        fs::write(&legacy, bytes).unwrap();
        let sha = sha_of(bytes);
        let store = BlobStore::open(root.path().join("shared/v1")).unwrap();
        let report = store
            .import_legacy_file("owner/model", "etag-1", "old.gguf", &legacy, &sha)
            .unwrap();
        assert!(report.legacy_kept);
        assert_eq!(fs::read(&legacy).unwrap(), bytes);
        assert!(report.blob_path.is_file());
        assert!(report.ref_path.is_file());
    }

    #[test]
    fn partial_bytes_are_never_loadable() {
        let root = tempfile::tempdir().unwrap();
        let store = BlobStore::open(root.path().join("v1")).unwrap();
        let partial = store.partial_dir("gen-3").join("file.part");
        fs::create_dir_all(partial.parent().unwrap()).unwrap();
        fs::write(&partial, b"partial").unwrap();
        assert!(!is_loadable_store_path(&partial, store.root()));
    }

    #[test]
    fn feature_flag_defaults_off() {
        assert!(!shared_immutable_store_enabled());
    }
}

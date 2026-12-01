//! On-demand, hash-verified MLX chat runtime installation.
use crate::engine::mlx::{hash_file, MlxInstall};
use crate::net::Net;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

const PIN: &str = include_str!("../../../../packages/mlx-runtime/runtime-pin.json");
const ARCHIVE_URL: Option<&str> = option_env!("TUG_MLX_RUNTIME_URL");
const RELEASE_BUCKET: Option<&str> = option_env!("TUG_MLX_RUNTIME_GCS_BUCKET");
const DEV_ARCHIVE: &str = "356042858c0b18a3f5e9c540af97aef19af33fe1d399577aba1d92cfc1a984a2";
const LIMIT: u64 = 2_000_000_000;

fn pin() -> Result<Value, String> {
    serde_json::from_str(PIN).map_err(|_| "runtime_pin_invalid".into())
}

fn runtime_url_allowed(url: &str, redirect: bool, release_bucket: Option<&str>) -> bool {
    let Ok(parsed) = reqwest::Url::parse(url) else {
        return false;
    };
    if parsed.scheme() != "https"
        || !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.port().is_some()
        || parsed.query().is_some()
        || parsed.fragment().is_some()
    {
        return false;
    }

    let allowed_bucket = release_bucket.is_some_and(|bucket| {
        let path_bucket = parsed.path_segments().and_then(|mut segments| segments.next());
        !bucket.is_empty()
            && parsed.host_str() == Some("storage.googleapis.com")
            && path_bucket == Some(bucket)
    });
    allowed_bucket || (!redirect && parsed.host_str() == Some("huggingbay.xyz"))
}

fn archive_url() -> Result<&'static str, String> {
    let url = ARCHIVE_URL.ok_or("runtime_unpublished")?;
    runtime_url_allowed(url, false, RELEASE_BUCKET)
        .then_some(url)
        .ok_or_else(|| "runtime_url_not_allowed".into())
}

fn store_root(data: &Path) -> PathBuf {
    data.join("mlx/runtime")
}

/// True when the pinned runtime archive has a published, allowed download URL.
pub fn downloadable() -> bool {
    pin().is_ok() && archive_url().is_ok()
}

pub fn try_install(data: &Path) -> Result<MlxInstall, String> {
    let pin = pin()?;
    let archive = pin["archiveSha256"]
        .as_str()
        .filter(|s| s.len() == 64 && s.bytes().all(|c| c.is_ascii_hexdigit()))
        .ok_or("runtime_pin_invalid")?;
    let manifest = pin["manifestSha256"]
        .as_str()
        .filter(|s| s.len() == 64 && s.bytes().all(|c| c.is_ascii_hexdigit()))
        .ok_or("runtime_pin_invalid")?;
    let root = store_root(data).join(archive);
    if !root.is_dir() {
        if false && store_root(data).join(DEV_ARCHIVE).exists() {
            return Ok(MlxInstall {
                root: store_root(data).join(DEV_ARCHIVE),
                manifest_sha256: manifest.into(),
            });
        }
        return Err("runtime_missing".into());
    }
    let install = MlxInstall {
        root,
        manifest_sha256: manifest.into(),
    };
    install.verify(&AtomicBool::new(false))?;
    Ok(install)
}

fn validate_tar_name(name: &str) -> Result<(), String> {
    if name.is_empty() || name.len() > 240 || name == "runtime.json" {
        return Err("unsafe_archive".into());
    }
    if name.starts_with('/') || name.starts_with('\\') {
        return Err("unsafe_archive".into());
    }
    if name.split('/').any(|part| part.is_empty() || part == "." || part == "..") {
        return Err("unsafe_archive".into());
    }
    if !name
        .bytes()
        .all(|c| c.is_ascii_alphanumeric() || b"_.+()/ -".contains(&c))
    {
        return Err("unsafe_archive".into());
    }
    Ok(())
}

fn archive_sha256(file: &Path) -> Result<(String, u64), String> {
    let mut hasher = Sha256::new();
    let mut bytes = 0u64;
    let mut input = File::open(file).map_err(|_| "runtime_archive_missing")?;
    let mut buffer = [0u8; 1024 * 1024];
    loop {
        let count = input.read(&mut buffer).map_err(|_| "runtime_archive_corrupt")?;
        if count == 0 {
            break;
        }
        hasher.update(&buffer[..count]);
        bytes += count as u64;
    }
    Ok((hex::encode(hasher.finalize()), bytes))
}

fn inventory(root: &Path, cancel: &AtomicBool) -> Result<serde_json::Map<String, Value>, String> {
    let mut files = serde_json::Map::new();
    let mut entries = 0usize;
    let mut total = 0u64;
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in fs::read_dir(&dir).map_err(|_| "runtime_missing")? {
            let entry = entry.map_err(|_| "runtime_corrupt")?;
            let path = entry.path();
            let kind = entry.file_type().map_err(|_| "runtime_corrupt")?;
            if kind.is_symlink() {
                return Err("runtime_symlink".into());
            }
            if kind.is_dir() {
                stack.push(path);
                continue;
            }
            if !kind.is_file() || path.file_name().is_some_and(|n| n == "runtime.json") {
                continue;
            }
            let relative = path.strip_prefix(root).map_err(|_| "runtime_path")?;
            let name = relative.to_str().ok_or("runtime_path")?;
            validate_tar_name(name)?;
            let size = entry.metadata().map_err(|_| "runtime_corrupt")?.len();
            total = total.saturating_add(size);
            if total > LIMIT {
                return Err("runtime_size_limit".into());
            }
            entries += 1;
            if entries > 20_000 {
                return Err("runtime_entry_limit".into());
            }
            files.insert(name.to_string(), Value::String(hash_file(&path, cancel)?));
        }
    }
    if !files.contains_key("bin/python3") {
        return Err("runtime_incomplete".into());
    }
    Ok(files)
}

fn atomic_write(path: &Path, data: &[u8]) -> Result<(), String> {
    let parent = path.parent().ok_or("runtime_store_failed")?;
    fs::create_dir_all(parent).map_err(|_| "runtime_store_failed")?;
    let temp = parent.join(format!(".tmp-{}", path.file_name().ok_or("runtime_store_failed")?.to_string_lossy()));
    {
        let mut file = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .open(&temp)
            .map_err(|_| "runtime_store_failed")?;
        file.write_all(data).map_err(|_| "runtime_store_failed")?;
        file.sync_all().map_err(|_| "runtime_store_failed")?;
    }
    fs::rename(&temp, path).map_err(|_| "runtime_store_failed")?;
    Ok(())
}

fn install_archive(file: &Path, expected_sha: &str, expected_bytes: Option<u64>, data: &Path) -> Result<MlxInstall, String> {
    let (actual_sha, bytes) = archive_sha256(file)?;
    if !actual_sha.eq_ignore_ascii_case(expected_sha) {
        return Err("runtime_archive_corrupt".into());
    }
    if expected_bytes.is_some_and(|expected| expected != bytes) {
        return Err("runtime_archive_corrupt".into());
    }
    let listing = Command::new("tar")
        .args(["-tzf"])
        .arg(file)
        .output()
        .map_err(|_| "runtime_archive_corrupt")?;
    if !listing.status.success() {
        return Err("runtime_archive_corrupt".into());
    }
    for line in String::from_utf8_lossy(&listing.stdout).lines().filter(|line| !line.is_empty()) {
        validate_tar_name(line.trim_end_matches('/'))?;
    }
    let pin = pin()?;
    let manifest_sha = pin["manifestSha256"].as_str().ok_or("runtime_pin_invalid")?;
    let store = store_root(data);
    fs::create_dir_all(&store).map_err(|_| "runtime_store_failed")?;
    let lock = store.join(".install-lock");
    fs::create_dir(&lock).map_err(|_| "runtime_store_busy")?;
    let result = (|| {
        let target = store.join(expected_sha);
        if target.is_dir() {
            let install = MlxInstall {
                root: target,
                manifest_sha256: manifest_sha.to_string(),
            };
            install.verify(&AtomicBool::new(false))?;
            return Ok(install);
        }
        let staging = store.join(".runtime-staging");
        if staging.exists() {
            fs::remove_dir_all(&staging).map_err(|_| "runtime_store_failed")?;
        }
        fs::create_dir_all(&staging).map_err(|_| "runtime_store_failed")?;
        let status = Command::new("tar")
            .args(["-xzf"])
            .arg(file)
            .arg("-C")
            .arg(&staging)
            .status()
            .map_err(|_| "runtime_archive_corrupt")?;
        if !status.success() {
            let _ = fs::remove_dir_all(&staging);
            return Err("runtime_archive_corrupt".into());
        }
        let cancel = AtomicBool::new(false);
        let files = inventory(&staging, &cancel)?;
        let manifest_doc = json!({"schema":"hugging-bay.mlx-runtime.v1","files":files});
        let manifest_bytes = serde_json::to_vec(&manifest_doc).map_err(|_| "runtime_manifest_invalid")?;
        atomic_write(&staging.join("runtime.json"), &manifest_bytes)?;
        if hash_file(&staging.join("runtime.json"), &cancel)? != manifest_sha {
            let _ = fs::remove_dir_all(&staging);
            return Err("runtime_manifest_corrupt".into());
        }
        let install = MlxInstall {
            root: staging.clone(),
            manifest_sha256: manifest_sha.to_string(),
        };
        install.verify(&AtomicBool::new(false))?;
        fs::rename(&staging, &target).map_err(|_| "runtime_store_failed")?;
        let install = MlxInstall {
            root: target,
            manifest_sha256: manifest_sha.to_string(),
        };
        let receipt = json!({
            "sha256": expected_sha,
            "bytes": bytes,
            "manifestSha256": manifest_sha,
            "installedAt": crate::egress::now_rfc3339(),
        });
        atomic_write(
            &store.join("runtime.json"),
            &serde_json::to_vec(&receipt).map_err(|_| "runtime_store_failed")?,
        )?;
        Ok(install)
    })();
    let _ = fs::remove_dir(&lock);
    result
}

pub async fn ensure_installed(
    data: &Path,
    net: &Net,
    cancel: &AtomicBool,
    progress: impl Fn(Value),
) -> Result<MlxInstall, String> {
    if let Ok(install) = try_install(data) {
        return Ok(install);
    }
    let pin = pin()?;
    let url = archive_url()?;
    let sha = pin["archiveSha256"].as_str().ok_or("runtime_pin_invalid")?;
    let bytes = pin["archiveBytes"].as_u64();
    let store = store_root(data);
    fs::create_dir_all(&store).map_err(|_| "runtime_store_failed")?;
    let archive = store.join(".runtime-download.tar.gz");
    let expected = bytes.unwrap_or(0);
    progress(json!({"phase":"runtime","state":"getting","bytesDone":0,"bytesTotal":expected}));
    let mut response = net
        .get_download(url, "MLX runtime", 0, None)
        .await
        .map_err(|_| "runtime_download_failed")?;
    if !response.status().is_success() {
        return Err("runtime_download_failed".into());
    }
    let mut output = File::create(&archive).map_err(|_| "runtime_store_failed")?;
    let mut downloaded = 0u64;
    let mut last = Instant::now() - Duration::from_secs(1);
    while let Some(chunk) = response.chunk().await.map_err(|_| "runtime_download_failed")? {
        if cancel.load(Ordering::SeqCst) {
            let _ = fs::remove_file(&archive);
            return Err("cancelled".into());
        }
        downloaded += chunk.len() as u64;
        if bytes.is_some_and(|limit| downloaded > limit.saturating_mul(2)) {
            let _ = fs::remove_file(&archive);
            return Err("runtime_download_failed".into());
        }
        output.write_all(&chunk).map_err(|_| "runtime_store_failed")?;
        if last.elapsed() >= Duration::from_millis(100) {
            progress(json!({
                "phase":"runtime",
                "state":"getting",
                "bytesDone":downloaded,
                "bytesTotal":bytes.unwrap_or(downloaded)
            }));
            last = Instant::now();
        }
    }
    output.sync_all().map_err(|_| "runtime_store_failed")?;
    progress(json!({"phase":"runtime","state":"checking","bytesDone":downloaded,"bytesTotal":downloaded}));
    let install = install_archive(&archive, sha, bytes, data)?;
    let _ = fs::remove_file(&archive);
    progress(json!({"phase":"runtime","state":"ready","bytesDone":downloaded,"bytesTotal":downloaded}));
    Ok(install)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn url_allowlist_accepts_only_the_release_origin_or_configured_bucket() {
        let gcs = "https://storage.googleapis.com/runtime-fixture-bucket/mlx-runtime/x.tar.gz";
        let site = "https://huggingbay.xyz/desktop/mlx-runtime/x.tar.gz";
        assert!(runtime_url_allowed(gcs, false, Some("runtime-fixture-bucket")));
        assert!(runtime_url_allowed(gcs, true, Some("runtime-fixture-bucket")));
        assert!(!runtime_url_allowed(gcs, false, None));
        assert!(!runtime_url_allowed(gcs, true, Some("runtime-fixture")));
        assert!(runtime_url_allowed(site, false, None));
        assert!(!runtime_url_allowed(site, true, None));
        assert!(!runtime_url_allowed("https://example.com/x.tar.gz", false, None));
        assert!(!runtime_url_allowed("https://user:fixture@huggingbay.xyz/x.tar.gz", false, None));
    }

    #[test]
    fn runtime_download_requires_approved_build_configuration() {
        assert_eq!(
            downloadable(),
            ARCHIVE_URL.is_some_and(|url| runtime_url_allowed(url, false, RELEASE_BUCKET))
        );
    }

    #[test]
    fn hosted_archive_installs_against_the_pin_when_provided() {
        let Ok(path) = std::env::var("HB_TEST_RUNTIME_ARCHIVE") else { return };
        let pin = pin().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let install = install_archive(
            Path::new(&path),
            pin["archiveSha256"].as_str().unwrap(),
            pin["archiveBytes"].as_u64(),
            dir.path(),
        )
        .unwrap();
        install.verify(&AtomicBool::new(false)).unwrap();
    }

    #[test]
    fn validate_tar_name_rejects_traversal() {
        assert!(validate_tar_name("../bin/python3").is_err());
        assert!(validate_tar_name("bin/python3").is_ok());
    }
}

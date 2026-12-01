//! Complete, pinned MLX snapshots. No pip, conversion or remote Python code.
//! Only the compiled physical qualification can supply URLs and checksums.
use crate::{engine::{automatic, mlx::hash_file, selection::{self, Registration}}, net::Net, store::{Store, ModelRow}};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::fs::{self, OpenOptions};
use std::io::{Seek, SeekFrom, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

fn directory(path: &Path) -> Result<(), String> {
    fs::create_dir_all(path).map_err(|_| "snapshot_directory_failed")?;
    let md = fs::symlink_metadata(path).map_err(|_| "snapshot_directory_failed")?;
    if !md.is_dir() || md.file_type().is_symlink() { return Err("snapshot_symlink_refused".into()); }
    Ok(())
}
fn metadata(row: &automatic::Row) -> Result<Registration, String> {
    let sha = hex::encode(Sha256::digest(row.manifest_json.as_bytes()));
    let manifest: Value = serde_json::from_str(&row.manifest_json).map_err(|_| "qualification_invalid")?;
    if sha != row.manifest_sha256 || manifest["artifactId"] != row.artifact_id || manifest["revision"] != row.revision
        || manifest["runtimeId"] != "mlx-lm" || row.files.is_empty() || row.files.len() > 128
        || manifest["files"] != json!(row.files.iter().map(|f| json!({"relativePath":f.relative_path,"sha256":f.sha256,"sizeBytes":f.size_bytes})).collect::<Vec<_>>()) {
        return Err("qualification_invalid".into());
    }
    for file in &row.files {
        if file.relative_path.is_empty() || file.relative_path == "." || file.relative_path == ".."
            || !file.relative_path.bytes().all(|c| c.is_ascii_alphanumeric() || b"_.-".contains(&c))
            || file.size_bytes == 0 || file.sha256.len() != 64 || !file.sha256.bytes().all(|c| c.is_ascii_hexdigit())
            || file.url != format!("https://huggingface.co/{}/resolve/{}/{}", row.mlx_repo, row.revision, file.relative_path) {
            return Err("qualification_invalid".into());
        }
    }
    Ok(Registration { artifact_id:row.artifact_id.clone(), repo:row.mlx_repo.clone(), revision:row.revision.clone(),
        manifest_sha256:row.manifest_sha256.clone(), primary_weight:row.primary_weight.clone() })
}

fn resumed_range(header: Option<&str>, start: u64, total: u64) -> bool {
    let Some((range,size)) = header.and_then(|h| h.strip_prefix("bytes ")).and_then(|h| h.split_once('/')) else { return false };
    let Some((a,b)) = range.split_once('-') else { return false };
    matches!((a.parse::<u64>(),b.parse::<u64>(),size.parse::<u64>()), (Ok(a),Ok(b),Ok(size)) if a == start && b >= a && b < total && size == total)
}

pub async fn prepare(data: &Path, net: &Net, store: &Store, key: &str, cancel: &AtomicBool,
    progress: impl Fn(Value)) -> Result<String, String> {
    let row = automatic::rows().into_iter().find(|r| r.key == key && r.qualified && r.faster).ok_or("mlx_not_qualified")?;
    let registration = metadata(&row)?;
    let total: u64 = row.files.iter().map(|f| f.size_bytes).sum();
    if total > 4_000_000_000 { return Err("snapshot_limit".into()); }
    crate::mlx_runtime::ensure_installed(data, net, cancel, |value| progress(value)).await?;
    let models_root = selection::models_root(data);
    for dir in [data.join("mlx"), models_root.parent().ok_or("snapshot_directory_failed")?.to_path_buf(), models_root.clone(), models_root.join("partials")] { directory(&dir)?; }
    let final_root = registration.root(data);
    let partial = models_root.join("partials").join(&row.key);
    if !final_root.exists() {
        let free = crate::disk::space_for(data).map_err(|_| "disk_check_failed")?.free_bytes;
        if !crate::disk::preflight_ok(total.saturating_mul(2), free) { return Err("snapshot_disk_space".into()); }
        directory(&partial)?;
        directory(&partial.join("files"))?;
        let mut done = 0;
        for file in &row.files {
            if cancel.load(Ordering::SeqCst) { return Err("cancelled".into()); }
            let target = partial.join("files").join(&file.relative_path);
            if target.exists() && fs::symlink_metadata(&target).map(|m| m.file_type().is_file()).unwrap_or(false)
                && fs::metadata(&target).map(|m| m.len() == file.size_bytes).unwrap_or(false) && hash_file(&target, cancel)? == file.sha256 {
                done += file.size_bytes; continue;
            }
            // Resume only the immutable revision URL. Final full-file SHA-256
            // still decides whether bytes can leave partials and become ready.
            let part = target.with_extension(format!("{}.part", target.extension().and_then(|s| s.to_str()).unwrap_or("")));
            if fs::symlink_metadata(&part).map(|m| !m.file_type().is_file()).unwrap_or(false) { return Err("snapshot_symlink_refused".into()); }
            let mut start = fs::metadata(&part).map(|m| m.len()).unwrap_or(0);
            if start == file.size_bytes && hash_file(&part, cancel)? == file.sha256 {
                fs::rename(&part, &target).map_err(|_| "snapshot_commit_failed")?; done += start; continue;
            }
            if start >= file.size_bytes { start = 0; }
            let mut options = OpenOptions::new(); options.write(true).create(true);
            #[cfg(unix)] { use std::os::unix::fs::OpenOptionsExt; options.custom_flags(libc::O_NOFOLLOW).mode(0o600); }
            let mut output = options.open(&part).map_err(|_| "snapshot_write_failed")?;
            let mut response = tokio::time::timeout(std::time::Duration::from_secs(30), net.get_download(&file.url, "Qualified MLX model files", start, None))
                .await.map_err(|_| "snapshot_download_timeout")?.map_err(|_| "snapshot_download_failed")?;
            if !response.status().is_success() || response.content_length().is_some_and(|n| n > file.size_bytes) { return Err("snapshot_download_failed".into()); }
            if response.status().as_u16() == 206 {
                if !resumed_range(response.headers().get("content-range").and_then(|h| h.to_str().ok()),start,file.size_bytes) { return Err("snapshot_resume_invalid".into()); }
            } else { start = 0; output.set_len(0).map_err(|_| "snapshot_write_failed")?; }
            output.set_len(start).and_then(|_| output.seek(SeekFrom::Start(start))).map_err(|_| "snapshot_write_failed")?;
            let mut count = start;
            let mut last_progress = std::time::Instant::now() - std::time::Duration::from_secs(1);
            while let Some(chunk) = tokio::time::timeout(std::time::Duration::from_secs(30), response.chunk())
                .await.map_err(|_| "snapshot_download_timeout")?.map_err(|_| "snapshot_download_failed")? {
                if cancel.load(Ordering::SeqCst) { return Err("cancelled".into()); }
                count += chunk.len() as u64;
                if count > file.size_bytes { return Err("snapshot_download_size".into()); }
                output.write_all(&chunk).map_err(|_| "snapshot_write_failed")?;
                if last_progress.elapsed() >= std::time::Duration::from_millis(100) || count == file.size_bytes {
                    progress(json!({"key":key,"state":"getting","bytesDone":done + count,"bytesTotal":total}));
                    last_progress = std::time::Instant::now();
                }
            }
            output.sync_all().map_err(|_| "snapshot_write_failed")?;
            progress(json!({"key":key,"state":"checking","bytesDone":done + count,"bytesTotal":total}));
            if count != file.size_bytes || hash_file(&part, cancel)? != file.sha256 { return Err("snapshot_digest_mismatch".into()); }
            if fs::symlink_metadata(&target).map(|m| m.file_type().is_symlink()).unwrap_or(false) { return Err("snapshot_symlink_refused".into()); }
            fs::rename(&part, &target).map_err(|_| "snapshot_commit_failed")?;
            done += count;
        }
        if cancel.load(Ordering::SeqCst) { return Err("cancelled".into()); }
        let manifest_temp = partial.join(format!("manifest-{}.tmp", crate::store::new_id()));
        let mut output = OpenOptions::new().write(true).create_new(true).open(&manifest_temp).map_err(|_| "snapshot_commit_failed")?;
        output.write_all(row.manifest_json.as_bytes()).and_then(|_| output.sync_all()).map_err(|_| "snapshot_commit_failed")?;
        fs::rename(manifest_temp, partial.join("manifest.json")).map_err(|_| "snapshot_commit_failed")?;
        fs::rename(&partial, &final_root).map_err(|_| "snapshot_commit_failed")?;
    }
    // Validate both fresh and reused bytes before registering or checking a row.
    let (_, files) = registration.manifest(data, cancel)?;
    for (name, expected, _) in files {
        if hash_file(&final_root.join("files").join(name), cancel)? != expected { return Err("snapshot_digest_mismatch".into()); }
    }
    let registry = data.join("mlx/models.json");
    let mut rows: Vec<Registration> = if registry.exists() {
        serde_json::from_slice(&fs::read(&registry).map_err(|_| "registry_unreadable")?).map_err(|_| "registry_invalid")?
    } else { Vec::new() };
    rows.retain(|r| r.artifact_id != registration.artifact_id);
    rows.push(registration.clone());
    crate::prefs::write_atomic(&registry, &rows).map_err(|_| "registry_write_failed")?;
    register_library(store, &registration, data, &row.label)?;
    progress(json!({"key":key,"state":"ready","bytesDone":total,"bytesTotal":total,"libraryModelId":row.artifact_id}));
    Ok(row.artifact_id)
}

fn register_library(store: &Store, registration: &Registration, data: &Path, label: &str) -> Result<(), String> {
    let path = registration.library_path(data).to_string_lossy().to_string();
    let mut lib = store.load_library().map_err(|_| "library_unavailable")?;
    if lib.deleted.iter().any(|d| matches!(d,crate::store::DeletedItem::Model {item,..} if item.id == registration.artifact_id && item.path == path)) {
        lib = store.put_back(&registration.artifact_id).map_err(|_| "library_write_failed")?;
    }
    let mut row = lib.models.into_iter().find(|m| m.id == registration.artifact_id && m.path == path)
        .unwrap_or_else(|| ModelRow { id:registration.artifact_id.clone(), name:label.into(), path,
            added_at:crate::store::now_iso(), checked:false, app_managed:true, purpose:"Local chat".into(), license_label:None,
            scan_flagged:false, sha256:None, expected_sha256:None, import_check:None });
    row.checked = true;
    store.add_model(row).map_err(|_| "library_write_failed")?;
    Ok(())
}

pub fn measured_size(data: &Path, id: &str, path: &Path) -> Option<u64> {
    let row = selection::registration(data,id).ok()??;
    if path != row.library_path(data) { return None; }
    let (_, files) = row.manifest(data, &AtomicBool::new(false)).ok()?;
    Some(files.iter().map(|f| f.2).sum())
}
pub fn delete(data: &Path, id: &str, path: &Path) -> Result<bool, String> {
    // Ordinary safetensors files do not depend on unrelated MLX metadata.
    if !path.starts_with(selection::models_root(data)) && !path.starts_with(data.join("mlx/models")) {
        return Ok(false);
    }
    let Some(row) = selection::registration(data,id)? else { return Ok(false) };
    if path != row.library_path(data) { return Ok(false); }
    // A registered, fixed digest path cannot point at another user's folder.
    let root = row.root(data);
    for parent in [data.join("mlx"), root.parent().ok_or("snapshot_missing")?.to_path_buf(), root.clone()] {
        let md = fs::symlink_metadata(parent).map_err(|_| "snapshot_missing")?;
        if !md.is_dir() || md.file_type().is_symlink() { return Err("snapshot_symlink_refused".into()); }
    }
    fs::remove_dir_all(root).map_err(|_| "snapshot_delete_failed")?;
    let registry = data.join("mlx/models.json");
    let mut rows: Vec<Registration> = serde_json::from_slice(&fs::read(&registry).map_err(|_| "registry_unreadable")?).map_err(|_| "registry_invalid")?;
    rows.retain(|r| r.artifact_id != id);
    crate::prefs::write_atomic(&registry, &rows).map_err(|_| "registry_write_failed")?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture() -> (tempfile::TempDir, automatic::Row, Registration) {
        let data = tempfile::tempdir().unwrap();
        fs::create_dir_all(data.path().join("mlx")).unwrap();
        let revision = "a".repeat(40);
        let files: Vec<automatic::File> = [("config.json",b"configuration".as_slice()),("model.safetensors",b"weights".as_slice())]
            .into_iter().map(|(name,bytes)| automatic::File { relative_path:name.into(), sha256:hex::encode(Sha256::digest(bytes)),
                size_bytes:bytes.len() as u64, url:format!("https://huggingface.co/mlx-community/fixture/resolve/{revision}/{name}") }).collect();
        let manifest = json!({"schemaVersion":"hugging-bay.model-manifest.v1","runtimeId":"mlx-lm","artifactId":"fixture","revision":revision,
            "files":files.iter().map(|f| json!({"relativePath":f.relative_path,"sha256":f.sha256,"sizeBytes":f.size_bytes})).collect::<Vec<_>>()}).to_string();
        let row = automatic::Row { key:"fixture".into(), label:"Fixture".into(),artifact_id:"fixture".into(), gguf_repo:"gguf/fixture".into(),
            gguf_file:"fixture.gguf".into(),gguf_sha256:"b".repeat(64),gguf_size_bytes:1,
            mlx_repo:"mlx-community/fixture".into(), revision, manifest_sha256:hex::encode(Sha256::digest(manifest.as_bytes())),manifest_json:manifest,
            primary_weight:"model.safetensors".into(), files, qualified:true, comparison_complete:true, faster:true, mlx_tps:120.0,gguf_tps:100.0,mlx_ttft_seconds:0.1,gguf_ttft_seconds:0.1 };
        let registration = metadata(&row).unwrap();
        let root = registration.root(data.path()); fs::create_dir_all(root.join("files")).unwrap();
        fs::write(root.join("manifest.json"), &row.manifest_json).unwrap();
        fs::write(root.join("files/config.json"),b"configuration").unwrap();
        fs::write(root.join("files/model.safetensors"),b"weights").unwrap();
        crate::prefs::write_atomic(&data.path().join("mlx/models.json"), &vec![registration.clone()]).unwrap();
        (data,row,registration)
    }
    #[test]
    fn pinned_downloads_bind_manifest_identity_url_size_and_hash() {
        let (_,row,_) = fixture();
        for mutation in 0..4 {
            let mut changed = row.clone();
            match mutation {
                0 => changed.files[0].url = "https://untrusted.example/weights".into(),
                1 => changed.files[0].size_bytes += 1,
                2 => changed.manifest_json.push(' '),
                _ => changed.revision = "b".repeat(40),
            }
            assert!(metadata(&changed).is_err());
        }
    }
    #[test]
    fn partial_downloads_require_the_exact_requested_range_and_total() {
        assert!(resumed_range(Some("bytes 100-199/200"),100,200));
        for header in [None,Some("bytes 0-199/200"),Some("bytes 100-200/201"),Some("bytes 100-200/200"),Some("bytes 100-99/200"),Some("bad")] {
            assert!(!resumed_range(header,100,200));
        }
    }
    #[test]
    fn accounting_and_deletion_cover_the_whole_snapshot() {
        let (data,row,registration) = fixture();
        let size: u64 = row.files.iter().map(|f| f.size_bytes).sum();
        assert_eq!(measured_size(data.path(),"fixture",&registration.library_path(data.path())),Some(size));
        let store = Store::new(data.path());
        let model = ModelRow {id:"fixture".into(),name:"Fixture".into(),path:registration.library_path(data.path()).to_string_lossy().into(),
            added_at:crate::store::now_iso(),checked:true,app_managed:true,purpose:String::new(),license_label:None,scan_flagged:false,sha256:None,expected_sha256:None,import_check:None};
        store.add_model(model.clone()).unwrap();
        assert_eq!(store.measure_models(&[model]),vec![Some(size)]);
        fs::write(data.path().join("keep.txt"),b"keep").unwrap();
        store.delete_to_recently_deleted("fixture").unwrap(); store.delete_forever("fixture").unwrap();
        assert!(!registration.root(data.path()).exists());
        assert_eq!(fs::read(data.path().join("keep.txt")).unwrap(),b"keep");
        assert!(selection::registration(data.path(),"fixture").unwrap().is_none());
    }
    #[test]
    fn reusing_a_snapshot_keeps_its_name_and_restores_one_library_row() {
        let (data,_,registration) = fixture(); let store = Store::new(data.path());
        register_library(&store,&registration,data.path(),"Fixture").unwrap();
        store.rename_model("fixture","My chosen name").unwrap();
        store.delete_to_recently_deleted("fixture").unwrap();
        register_library(&store,&registration,data.path(),"Fixture").unwrap();
        let lib = store.load_library().unwrap();
        assert_eq!(lib.models.len(),1); assert!(lib.deleted.is_empty());
        assert_eq!(lib.models[0].name,"My chosen name"); assert!(lib.models[0].checked);
    }
    #[test]
    #[cfg(unix)]
    fn a_replaced_snapshot_cannot_redirect_deletion() {
        let (data,_,registration) = fixture();
        let outside = tempfile::tempdir().unwrap(); fs::write(outside.path().join("keep.txt"),b"keep").unwrap();
        fs::remove_dir_all(registration.root(data.path())).unwrap();
        std::os::unix::fs::symlink(outside.path(),registration.root(data.path())).unwrap();
        assert!(delete(data.path(),"fixture",&registration.library_path(data.path())).is_err());
        assert!(outside.path().join("keep.txt").exists());
    }
}

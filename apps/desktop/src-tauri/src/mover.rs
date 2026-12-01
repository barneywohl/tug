//! Atomic move of the downloads folder (W5 F10-2): COPY → VERIFY → DELETE.
//!
//! Binding (handoff §6.7, VETO 12): source files are deleted ONLY after every
//! copy has been byte-verified (SHA-256 of source == SHA-256 of copy) and every
//! copy has been renamed into place. Cancel or any failure before that point
//! removes the partial copies and leaves the originals untouched — "nothing was
//! moved, nothing was lost" is then literally true.

use crate::verify::sha256_file_cancellable;
use serde::Serialize;
use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct MoveProgress {
    /// Files checked so far (N-W5-19 `{n} of {m} files checked`).
    pub n: usize,
    pub m: usize,
    /// "preflight" | "copying" | "finishing" | "done" | "failed" | "cancelled"
    pub phase: String,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase", tag = "kind")]
pub enum MoveFailCause {
    /// `{need} — {free} free` two-number cause (N-W5-1).
    DestFull { need_bytes: u64, free_bytes: u64 },
    /// `Hugging Bay can't write to that folder.`
    DestUnwritable,
    /// `The move was interrupted.` (cancel or an I/O error mid-copy)
    Interrupted { detail: String },
    /// A copy did not match its source — nothing was deleted.
    VerifyMismatch { file: String },
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct MoveReport {
    pub files: usize,
    pub bytes: u64,
    pub destination: String,
}

const TMP_SUFFIX: &str = ".hbmove";

fn list_files(root: &Path) -> io::Result<Vec<(PathBuf, u64)>> {
    let mut out = Vec::new();
    if !root.exists() {
        return Ok(out);
    }
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in fs::read_dir(&dir)? {
            let entry = entry?;
            let p = entry.path();
            let md = fs::symlink_metadata(&p)?;
            if md.file_type().is_symlink() {
                return Err(io::Error::new(io::ErrorKind::InvalidInput, "Models folder contains a symbolic link; remove it before moving."));
            }
            if md.is_dir() {
                stack.push(p);
            } else if md.is_file() {
                let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
                if name.ends_with(TMP_SUFFIX) {
                    continue; // a leftover from an interrupted earlier move
                }
                out.push((p, md.len()));
            }
        }
    }
    out.sort();
    Ok(out)
}

/// Preflight the destination: writable + enough room. Also the F12 three-strike
/// "diagnose" step — it names which condition failed.
pub fn preflight_destination(dest: &Path, need_bytes: u64) -> Result<(), MoveFailCause> {
    if crate::paths::private_dir(dest).is_err() {
        return Err(MoveFailCause::DestUnwritable);
    }
    let mut probe = tempfile::NamedTempFile::new_in(dest).map_err(|_| MoveFailCause::DestUnwritable)?;
    probe.write_all(b"ok").map_err(|_| MoveFailCause::DestUnwritable)?;
    let free = fs2::available_space(dest).unwrap_or(0);
    if !crate::disk::preflight_ok(need_bytes, free) {
        return Err(MoveFailCause::DestFull { need_bytes, free_bytes: free });
    }
    Ok(())
}

fn copy_chunked(src: &Path, dst: &Path, cancel: &AtomicBool) -> io::Result<u64> {
    let mut r = crate::paths::open_owned(src, false, false)?;
    let mut w = fs::OpenOptions::new().write(true).create_new(true).open(dst)?;
    let result = (|| {
    let mut buf = vec![0u8; 1 << 20];
    let mut n: u64 = 0;
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled"));
        }
        let k = r.read(&mut buf)?;
        if k == 0 {
            break;
        }
        w.write_all(&buf[..k])?;
        n += k as u64;
    }
    w.sync_all()?;
    Ok(n)
    })();
    drop(w);
    if result.is_err() { let _ = fs::remove_file(dst); }
    result
}

/// `p` with symlinks resolved as far as it exists, the not-yet-created tail
/// appended as-is. On macOS the comparison key is lowercased too, because the
/// default APFS volume is case-insensitive ("Models" and "models" are one folder).
fn resolved_key(p: &Path) -> PathBuf {
    let mut tail: Vec<std::ffi::OsString> = Vec::new();
    let mut cur = p.to_path_buf();
    let base = loop {
        if let Ok(c) = fs::canonicalize(&cur) {
            break c;
        }
        match (cur.file_name().map(|n| n.to_owned()), cur.parent().map(|x| x.to_path_buf())) {
            (Some(name), Some(parent)) => {
                tail.push(name);
                cur = parent;
            }
            _ => break cur.clone(),
        }
    };
    let mut out = base;
    for name in tail.into_iter().rev() {
        out.push(name);
    }
    if cfg!(target_os = "macos") {
        PathBuf::from(out.to_string_lossy().to_lowercase())
    } else if cfg!(target_os = "windows") {
        PathBuf::from(crate::win_paths::compare_key_from_lossy(&out.to_string_lossy()))
    } else {
        out
    }
}

/// How `dest` relates to `src` once both are resolved.
#[derive(Debug, PartialEq)]
pub enum Overlap {
    None,
    /// The same folder: moving would copy every file onto itself and then
    /// delete it as the "original" — a total loss. Treated as a no-op.
    Same,
    /// `dest` is inside `src`: refused.
    DestInsideSource,
}

pub fn overlap(src: &Path, dest: &Path) -> Overlap {
    let (a, b) = (resolved_key(src), resolved_key(dest));
    if a == b {
        Overlap::Same
    } else if b.starts_with(&a) {
        Overlap::DestInsideSource
    } else {
        Overlap::None
    }
}

/// Move every file under `src` to `dest`. Blocking — call from a worker thread.
pub fn move_dir<F: FnMut(MoveProgress)>(
    src: &Path,
    dest: &Path,
    cancel: &AtomicBool,
    progress: F,
) -> Result<MoveReport, MoveFailCause> {
    move_dir_with_commit(src, dest, cancel, progress, || Ok(()))
}

/// Commit the read-back paths while all originals still exist. A failed commit
/// leaves source files intact. The destination must be empty; no user file is replaced.
pub fn move_dir_with_commit<F: FnMut(MoveProgress), C: FnOnce() -> Result<(), String>>(
    src: &Path, dest: &Path, cancel: &AtomicBool, mut progress: F, commit: C,
) -> Result<MoveReport, MoveFailCause> {
    match overlap(src, dest) {
        // Already there: nothing to copy and, above all, nothing to delete.
        Overlap::Same => {
            progress(MoveProgress { n: 0, m: 0, phase: "done".into() });
            return Ok(MoveReport { files: 0, bytes: 0, destination: dest.to_string_lossy().to_string() });
        }
        Overlap::DestInsideSource => {
            return Err(MoveFailCause::Interrupted { detail: "the new folder is inside the current one".into() });
        }
        Overlap::None => {}
    }
    if dest.exists() && fs::read_dir(dest).map_err(|_| MoveFailCause::DestUnwritable)?.next().is_some() {
        return Err(MoveFailCause::Interrupted { detail: "Choose an empty destination folder. Existing files are never overwritten.".into() });
    }
    let files = list_files(src).map_err(|e| MoveFailCause::Interrupted { detail: e.to_string() })?;
    let m = files.len();
    let need: u64 = files.iter().try_fold(0u64, |a, (_, s)| a.checked_add(*s)).ok_or(MoveFailCause::DestUnwritable)?;
    progress(MoveProgress { n: 0, m, phase: "preflight".into() });
    preflight_destination(dest, need)?;

    // Phase 1: copy + verify every file into a temp name at the destination.
    let mut staged: Vec<(PathBuf, PathBuf, PathBuf)> = Vec::new(); // (source, temp, final)
    let cleanup = |staged: &Vec<(PathBuf, PathBuf, PathBuf)>| {
        for (_, tmp, _) in staged {
            let _ = fs::remove_file(tmp);
        }
    };
    let mut bytes = 0u64;
    for (i, (path, _)) in files.iter().enumerate() {
        let rel = path.strip_prefix(src).unwrap_or(path);
        let final_path = dest.join(rel);
        let tmp_path = {
            let mut s = final_path.as_os_str().to_owned();
            s.push(TMP_SUFFIX);
            PathBuf::from(s)
        };
        if let Some(parent) = final_path.parent() {
            if crate::paths::private_dir(parent).is_err() {
                cleanup(&staged);
                return Err(MoveFailCause::DestUnwritable);
            }
        }
        progress(MoveProgress { n: i, m, phase: "copying".into() });
        match copy_chunked(path, &tmp_path, cancel) {
            Ok(n) => bytes += n,
            Err(e) => {
                cleanup(&staged);
                progress(MoveProgress { n: i, m, phase: if cancel.load(Ordering::Relaxed) { "cancelled" } else { "failed" }.into() });
                return Err(match e.raw_os_error() {
                    Some(28) => MoveFailCause::DestFull { need_bytes: need, free_bytes: fs2::available_space(dest).unwrap_or(0) },
                    _ if cancel.load(Ordering::Relaxed) => MoveFailCause::Interrupted { detail: "cancelled".into() },
                    _ => MoveFailCause::Interrupted { detail: e.to_string() },
                });
            }
        }
        // VERIFY: hash both; a mismatch means the copy cannot replace the original.
        let a = sha256_file_cancellable(path, |_, _| {}, || cancel.load(Ordering::SeqCst));
        let b = sha256_file_cancellable(&tmp_path, |_, _| {}, || cancel.load(Ordering::SeqCst));
        match (a, b) {
            (Ok((ha, _)), Ok((hb, _))) if ha == hb => {}
            _ => {
                let _ = fs::remove_file(&tmp_path);
                cleanup(&staged);
                progress(MoveProgress { n: i, m, phase: "failed".into() });
                return Err(MoveFailCause::VerifyMismatch { file: rel.to_string_lossy().to_string() });
            }
        }
        staged.push((path.clone(), tmp_path, final_path));
        progress(MoveProgress { n: i + 1, m, phase: "copying".into() });
    }

    // Phase 2: rename every verified copy into place (still no deletion).
    if cancel.load(Ordering::SeqCst) {
        cleanup(&staged);
        return Err(MoveFailCause::Interrupted { detail: "cancelled".into() });
    }
    progress(MoveProgress { n: m, m, phase: "finishing".into() });
    let mut published = Vec::new();
    for (_, tmp, fin) in &staged {
        // Persist without clobbering a file created during the move.
        if let Err(e) = fs::hard_link(tmp, fin) {
            cleanup(&staged);
            for owned in published { let _ = fs::remove_file(owned); }
            return Err(MoveFailCause::Interrupted { detail: e.to_string() });
        }
        published.push(fin.clone());
        let _ = fs::remove_file(tmp);
    }

    // Verify the published names as well, including sources changed while a
    // different file was being copied. Cancel is still reversible at this point.
    for (source, _, fin) in &staged {
        let a = sha256_file_cancellable(source, |_, _| {}, || cancel.load(Ordering::SeqCst));
        let b = sha256_file_cancellable(fin, |_, _| {}, || cancel.load(Ordering::SeqCst));
        if !matches!((a,b), (Ok((a,_)),Ok((b,_))) if a==b) {
            return Err(MoveFailCause::VerifyMismatch { file: source.to_string_lossy().into() });
        }
        #[cfg(unix)]
        if let Some(parent) = fin.parent() {
            fs::File::open(parent).and_then(|f| f.sync_all()).map_err(|e| MoveFailCause::Interrupted { detail: e.to_string() })?;
        }
    }
    if cancel.load(Ordering::SeqCst) { return Err(MoveFailCause::Interrupted { detail: "cancelled".into() }); }

    if let Err(detail) = commit() {
        // Retain verified copies too: a failed metadata rollback may already
        // reference them. Both locations are recoverable, never missing bytes.
        return Err(MoveFailCause::Interrupted { detail });
    }

    // Phase 3: ONLY NOW delete the originals. A failure here leaves a duplicate,
    // never a loss.
    for (source, _, _) in &staged {
        let _ = fs::remove_file(source);
    }
    // Remove now-empty source subdirectories (best effort; never the root's parent).
    let _ = remove_empty_dirs(src);

    progress(MoveProgress { n: m, m, phase: "done".into() });
    Ok(MoveReport { files: m, bytes, destination: dest.to_string_lossy().to_string() })
}

fn remove_empty_dirs(root: &Path) -> io::Result<()> {
    if !root.is_dir() {
        return Ok(());
    }
    for entry in fs::read_dir(root)? {
        let p = entry?.path();
        if p.is_dir() {
            remove_empty_dirs(&p)?;
            let _ = fs::remove_dir(&p);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn sec2_move_probe_and_partial_cannot_clobber_symlink_targets() {
        let dir = tempfile::tempdir().unwrap();
        let victim = dir.path().join("victim");
        fs::write(&victim, b"keep me").unwrap();
        std::os::unix::fs::symlink(&victim, dir.path().join(".hb-write-probe")).unwrap();
        preflight_destination(dir.path(), 1).unwrap();
        let src = dir.path().join("source");
        fs::write(&src, b"new").unwrap();
        let partial = dir.path().join("model.gguf.hbmove");
        std::os::unix::fs::symlink(&victim, &partial).unwrap();
        assert!(copy_chunked(&src, &partial, &AtomicBool::new(false)).is_err());
        assert_eq!(fs::read(&victim).unwrap(), b"keep me");
    }

    fn seed(dir: &Path) -> Vec<(PathBuf, Vec<u8>)> {
        fs::create_dir_all(dir.join("sub")).unwrap();
        let files = vec![
            (dir.join("a.gguf"), vec![1u8; 3000]),
            (dir.join("sub").join("b.gguf"), vec![7u8; 5000]),
        ];
        for (p, b) in &files {
            fs::write(p, b).unwrap();
        }
        files
    }

    #[test]
    fn moving_onto_the_same_folder_is_a_no_op_not_a_deletion() {
        let t = tempfile::tempdir().unwrap();
        let root = t.path();
        let src = root.join("X").join("Hugging Bay");
        let files = seed(&src);
        // the same folder, spelled with a different case and a trailing "."
        let again = root.join("X").join("Hugging Bay").join(".");
        let cancel = AtomicBool::new(false);
        let r = move_dir(&src, &again, &cancel, |_| {}).expect("no-op");
        assert_eq!(r.files, 0);
        #[cfg(target_os = "macos")]
        {
            let upper = root.join("x").join("HUGGING BAY");
            move_dir(&src, &upper, &cancel, |_| {}).expect("no-op");
        }
        for (p, bytes) in files {
            assert_eq!(fs::read(&p).unwrap(), bytes, "a model was lost: {p:?}");
        }
    }

    #[test]
    fn moving_into_a_subfolder_of_itself_is_refused_and_deletes_nothing() {
        let t = tempfile::tempdir().unwrap();
        let root = t.path();
        let src = root.join("Hugging Bay");
        let files = seed(&src);
        let cancel = AtomicBool::new(false);
        let err = move_dir(&src, &src.join("inner").join("Hugging Bay"), &cancel, |_| {}).unwrap_err();
        assert!(matches!(err, MoveFailCause::Interrupted { .. }));
        for (p, bytes) in files {
            assert_eq!(fs::read(&p).unwrap(), bytes);
        }
        assert!(!src.join("inner").exists());
    }

    #[test]
    fn copies_verifies_then_deletes_sources() {
        let t = tempfile::tempdir().unwrap();
        let src = t.path().join("src");
        let dest = t.path().join("dest");
        let files = seed(&src);
        let cancel = AtomicBool::new(false);
        let mut phases = Vec::new();
        let rep = move_dir(&src, &dest, &cancel, |p| phases.push(p.phase.clone())).unwrap();
        assert_eq!(rep.files, 2);
        assert_eq!(rep.bytes, 8000);
        assert!(!files[0].0.exists(), "source deleted only after verify");
        assert_eq!(fs::read(dest.join("a.gguf")).unwrap(), vec![1u8; 3000]);
        assert_eq!(fs::read(dest.join("sub").join("b.gguf")).unwrap(), vec![7u8; 5000]);
        assert!(!dest.join("a.gguf.hbmove").exists());
        assert_eq!(phases.last().map(|s| s.as_str()), Some("done"));
        assert!(phases.contains(&"finishing".to_string()));
    }

    #[test]
    fn cancel_keeps_originals_and_leaves_no_copies() {
        let t = tempfile::tempdir().unwrap();
        let src = t.path().join("src");
        let dest = t.path().join("dest");
        let files = seed(&src);
        let cancel = AtomicBool::new(true); // cancelled before the first chunk
        let err = move_dir(&src, &dest, &cancel, |_| {}).unwrap_err();
        assert!(matches!(err, MoveFailCause::Interrupted { .. }));
        for (p, b) in &files {
            assert_eq!(&fs::read(p).unwrap(), b, "originals intact");
        }
        assert!(list_files(&dest).unwrap().is_empty(), "no partial copies left behind");
    }

    #[test]
    fn unwritable_destination_names_the_cause_and_moves_nothing() {
        let t = tempfile::tempdir().unwrap();
        let src = t.path().join("src");
        seed(&src);
        // A destination whose parent is a regular file cannot be created.
        let blocker = t.path().join("blocker");
        fs::write(&blocker, b"x").unwrap();
        let cancel = AtomicBool::new(false);
        let err = move_dir(&src, &blocker.join("dest"), &cancel, |_| {}).unwrap_err();
        assert_eq!(err, MoveFailCause::DestUnwritable);
        assert_eq!(list_files(&src).unwrap().len(), 2);
    }

    #[test]
    fn dest_full_reports_two_numbers() {
        // Simulate: the destination's free space is below need × 1.1 by asking for
        // an absurd amount of bytes against the real temp volume.
        let t = tempfile::tempdir().unwrap();
        let dest = t.path().join("dest");
        let err = preflight_destination(&dest, u64::MAX / 4).unwrap_err();
        match err {
            MoveFailCause::DestFull { need_bytes, free_bytes } => {
                assert!(need_bytes > free_bytes);
                assert!(free_bytes > 0);
            }
            other => panic!("expected DestFull, got {other:?}"),
        }
    }

    #[test]
    fn failed_path_commit_preserves_every_original() {
        let t = tempfile::tempdir().unwrap(); let src=t.path().join("src"); let dest=t.path().join("dest");
        let files=seed(&src);
        assert!(move_dir_with_commit(&src, &dest, &AtomicBool::new(false), |_| {}, || Err("prefs write failed".into())).is_err());
        for (p,b) in files { assert_eq!(fs::read(p).unwrap(),b); }
    }

    #[test]
    fn destination_files_and_probe_names_are_never_overwritten() {
        let t=tempfile::tempdir().unwrap(); let src=t.path().join("src"); let dest=t.path().join("dest"); seed(&src);
        fs::create_dir(&dest).unwrap(); fs::write(dest.join(".hb-write-probe"), b"mine").unwrap();
        fs::write(dest.join("a.gguf"), b"existing").unwrap();
        assert!(move_dir(&src,&dest,&AtomicBool::new(false), |_| {}).is_err());
        assert_eq!(fs::read(dest.join("a.gguf")).unwrap(),b"existing");
        assert_eq!(fs::read(dest.join(".hb-write-probe")).unwrap(),b"mine");
    }

    #[test]
    fn cancellation_after_last_file_check_still_preserves_originals() {
        let t=tempfile::tempdir().unwrap(); let src=t.path().join("src"); let dest=t.path().join("dest"); let files=seed(&src);
        let cancel=AtomicBool::new(false);
        assert!(move_dir(&src,&dest,&cancel, |p| { if p.n==p.m && p.phase=="copying" { cancel.store(true,Ordering::SeqCst); } }).is_err());
        for (p,b) in files { assert_eq!(fs::read(p).unwrap(),b); }
    }

    #[test]
    fn source_changed_after_copy_is_not_deleted() {
        let t=tempfile::tempdir().unwrap(); let src=t.path().join("src"); let dest=t.path().join("dest"); seed(&src);
        let changed=src.join("a.gguf");
        let result=move_dir(&src,&dest,&AtomicBool::new(false), |p| { if p.phase=="finishing" { fs::write(&changed,b"new content").unwrap(); } });
        assert!(matches!(result,Err(MoveFailCause::VerifyMismatch { .. })));
        assert_eq!(fs::read(changed).unwrap(),b"new content");
    }

    #[cfg(unix)]
    #[test]
    fn symlinks_are_refused_before_copying() {
        let t=tempfile::tempdir().unwrap(); let src=t.path().join("src"); let dest=t.path().join("dest"); seed(&src);
        std::os::unix::fs::symlink(t.path(),src.join("loop")).unwrap();
        assert!(move_dir(&src,&dest,&AtomicBool::new(false), |_| {}).is_err());
        assert!(!dest.exists());
    }
}

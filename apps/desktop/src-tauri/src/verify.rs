//! The check. `✓ Checked` binds ONLY to `check.result {verdict: matched}`
//! (handoff §2.1, §5.2) — this module is the one place that produces it, from
//! a real SHA-256 over the real bytes on disk, compared to the fingerprint the
//! catalog published for that exact file.
//!
//! No fingerprint → `Failed` ("we couldn't run the check"), never treated as
//! checked. The hash streams so S15's determinate bar is wired to real progress.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs::File;
use std::io::{self, Read, Seek};
use std::path::Path;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum Verdict {
    Matched,
    Mismatched,
    /// The check itself could not run (no fingerprint, unreadable file).
    Failed,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct CheckResult {
    pub verdict: Verdict,
    /// Lower-case hex of the bytes on disk (None when the file couldn't be read).
    pub actual_sha256: Option<String>,
    /// The published fingerprint we compared against (None = no fingerprint).
    pub expected_sha256: Option<String>,
    pub bytes_hashed: u64,
    pub checked_at: String,
}

fn normalize(fp: &str) -> Option<String> {
    let d = fp.trim().to_lowercase();
    let d = d.strip_prefix("sha256:").unwrap_or(&d).to_string();
    if d.len() == 64 && d.chars().all(|c| c.is_ascii_hexdigit()) {
        Some(d)
    } else {
        None
    }
}

/// Stream-hash a file; `progress(bytes_done, total)` fires per chunk.
pub fn sha256_file<F: FnMut(u64, u64)>(path: &Path, progress: F) -> io::Result<(String, u64)> {
    sha256_file_cancellable(path, progress, || false)
}

pub fn sha256_file_cancellable<F: FnMut(u64, u64), C: FnMut() -> bool>(path: &Path, mut progress: F, mut cancelled: C) -> io::Result<(String, u64)> {
    let mut f = crate::paths::open_owned(path, false, false)?;
    sha256_handle(&mut f, &mut progress, &mut cancelled)
}

/// Hash the inode supplied by the caller; leave it rewound for the parser.
pub fn sha256_handle<F: FnMut(u64, u64), C: FnMut() -> bool>(f: &mut File, mut progress: F, mut cancelled: C) -> io::Result<(String, u64)> {
    f.rewind()?;
    let total = f.metadata()?.len();
    #[cfg(windows)]
    let mut hasher = WindowsSha256::new()?;
    #[cfg(not(windows))]
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    let mut done: u64 = 0;
    loop {
        if cancelled() { return Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled")); }
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        #[cfg(windows)]
        hasher.update(&buf[..n])?;
        #[cfg(not(windows))]
        hasher.update(&buf[..n]);
        done += n as u64;
        progress(done, total);
    }
    f.rewind()?;
    #[cfg(windows)]
    let hash = hasher.finish()?;
    #[cfg(not(windows))]
    let hash = hasher.finalize();
    Ok((hex::encode(hash), done))
}

#[cfg(windows)]
struct WindowsSha256(windows_sys::Win32::Security::Cryptography::BCRYPT_HASH_HANDLE);

#[cfg(windows)]
impl WindowsSha256 {
    fn new() -> io::Result<Self> {
        use std::ptr::null_mut;
        use windows_sys::Win32::Security::Cryptography::{BCryptCreateHash, BCRYPT_SHA256_ALG_HANDLE};
        let mut handle = null_mut();
        let status = unsafe {
            BCryptCreateHash(BCRYPT_SHA256_ALG_HANDLE, &mut handle, null_mut(), 0, null_mut(), 0, 0)
        };
        Self::check(status)?;
        Ok(Self(handle))
    }

    fn update(&mut self, bytes: &[u8]) -> io::Result<()> {
        use windows_sys::Win32::Security::Cryptography::BCryptHashData;
        let len = u32::try_from(bytes.len()).map_err(io::Error::other)?;
        Self::check(unsafe { BCryptHashData(self.0, bytes.as_ptr(), len, 0) })
    }

    fn finish(self) -> io::Result<[u8; 32]> {
        use windows_sys::Win32::Security::Cryptography::BCryptFinishHash;
        let mut digest = [0u8; 32];
        Self::check(unsafe { BCryptFinishHash(self.0, digest.as_mut_ptr(), digest.len() as u32, 0) })?;
        Ok(digest)
    }

    fn check(status: i32) -> io::Result<()> {
        if status >= 0 { Ok(()) } else { Err(io::Error::other(format!("Windows SHA-256 failed ({status:#x})"))) }
    }
}

#[cfg(windows)]
impl Drop for WindowsSha256 {
    fn drop(&mut self) {
        use windows_sys::Win32::Security::Cryptography::BCryptDestroyHash;
        unsafe { BCryptDestroyHash(self.0); }
    }
}

/// Run the check for `path` against `expected` (a published SHA-256).
pub fn check_file<F: FnMut(u64, u64)>(path: &Path, expected: Option<&str>, progress: F) -> CheckResult {
    let checked_at = crate::egress::now_rfc3339();
    let expected_norm = expected.and_then(normalize);
    let Some(exp) = expected_norm else {
        return CheckResult {
            verdict: Verdict::Failed,
            actual_sha256: None,
            expected_sha256: None,
            bytes_hashed: 0,
            checked_at,
        };
    };
    let hash = (|| {
        let mut file = crate::paths::open_owned(path, false, false)?;
        cached_sha256_handle(&mut file, crate::engine::backend_choice::cache_dir().map(|dir| dir.join("verified-files")).as_deref(), None, true, progress, || false)
    })();
    match hash {
        Ok((actual, n)) => CheckResult {
            verdict: if actual == exp { Verdict::Matched } else { Verdict::Mismatched },
            actual_sha256: Some(actual),
            expected_sha256: Some(exp),
            bytes_hashed: n,
            checked_at,
        },
        Err(_) => CheckResult {
            verdict: Verdict::Failed,
            actual_sha256: None,
            expected_sha256: Some(exp),
            bytes_hashed: 0,
            checked_at,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(feature = "llama-engine")]
    #[test]
    fn sec2_native_file_bridge_reads_the_verified_descriptor() {
        let (_dir, path) = tmp_with(b"abc");
        let mut file = crate::paths::open_owned(&path, false, false).unwrap();
        assert_eq!(sha256_handle(&mut file, |_, _| {}, || false).unwrap().0, ABC);
        let parser = ParserFile::new(file).unwrap();
        let mut bytes = [0u8; 3];
        assert_eq!(unsafe { libc::fread(bytes.as_mut_ptr().cast(), 1, 3, parser.as_ptr().cast()) }, 3);
        assert_eq!(&bytes, b"abc");
    }
    use std::io::Write;

    const ABC: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";

    fn tmp_with(bytes: &[u8]) -> (tempfile::TempDir, std::path::PathBuf) {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("f.gguf");
        File::create(&p).unwrap().write_all(bytes).unwrap();
        (d, p)
    }

    #[cfg(unix)]
    #[test]
    fn sec2_path_swap_does_not_change_the_verified_parser_handle() {
        let (dir, path) = tmp_with(b"abc");
        let mut file = crate::paths::open_owned(&path, false, false).unwrap();
        let (hash, _) = sha256_handle(&mut file, |_, _| {}, || false).unwrap();
        assert_eq!(hash, ABC);
        std::fs::rename(&path, dir.path().join("old")).unwrap();
        std::fs::write(&path, b"hostile replacement").unwrap();
        #[cfg(feature = "llama-engine")] {
            let parser = ParserFile::new(file).unwrap();
            let mut bytes = [0u8; 3];
            assert_eq!(unsafe { libc::fread(bytes.as_mut_ptr().cast(), 1, 3, parser.as_ptr().cast()) }, 3);
            assert_eq!(&bytes, b"abc");
        }
        #[cfg(not(feature = "llama-engine"))] {
            let mut bytes = Vec::new();
            file.read_to_end(&mut bytes).unwrap();
            assert_eq!(bytes, b"abc");
        }
    }

    #[cfg(unix)]
    #[test]
    fn sec2_external_parser_inherits_the_verified_inode() {
        let (dir, path) = tmp_with(b"abc");
        let mut file = crate::paths::open_owned(&path, false, false).unwrap();
        assert_eq!(sha256_handle(&mut file, |_, _| {}, || false).unwrap().0, ABC);
        std::fs::rename(&path, dir.path().join("old")).unwrap();
        std::fs::write(&path, b"hostile replacement").unwrap();
        let output = std::process::Command::new("cat").arg("/dev/stdin")
            .stdin(std::process::Stdio::from(file)).output().unwrap();
        assert!(output.status.success());
        assert_eq!(output.stdout, b"abc");
    }
    #[test]
    fn known_vector_matches() {
        let (_d, p) = tmp_with(b"abc");
        let mut ticks = 0;
        let r = check_file(&p, Some(ABC), |_, _| ticks += 1);
        assert_eq!(r.verdict, Verdict::Matched);
        assert_eq!(r.actual_sha256.as_deref(), Some(ABC));
        assert_eq!(r.bytes_hashed, 3);
        assert!(ticks >= 1, "progress must fire from the real hash loop");
    }

    #[test]
    fn streaming_digest_matches_across_chunks_and_preserves_progress_and_rewind() {
        let bytes = vec![0x5a; (2 << 20) + 13];
        let (_d, p) = tmp_with(&bytes);
        let mut file = File::open(&p).unwrap();
        let mut ticks = Vec::new();
        let (hash, read) = sha256_handle(&mut file, |done, _| ticks.push(done), || false).unwrap();
        assert_eq!(hash, hex::encode(Sha256::digest(&bytes)));
        assert_eq!(ticks, vec![1 << 20, 2 << 20, read]);
        assert_eq!(file.stream_position().unwrap(), 0);
    }

    #[test]
    fn prefixed_and_uppercase_fingerprints_normalize() {
        let (_d, p) = tmp_with(b"abc");
        assert_eq!(check_file(&p, Some(&format!("SHA256:{}", ABC.to_uppercase())), |_, _| {}).verdict, Verdict::Matched);
    }

    #[test]
    fn one_changed_byte_is_a_mismatch_never_matched() {
        let (_d, p) = tmp_with(b"abd");
        let r = check_file(&p, Some(ABC), |_, _| {});
        assert_eq!(r.verdict, Verdict::Mismatched);
    }

    #[test]
    fn no_fingerprint_is_failed_not_checked() {
        let (_d, p) = tmp_with(b"abc");
        assert_eq!(check_file(&p, None, |_, _| {}).verdict, Verdict::Failed);
        assert_eq!(check_file(&p, Some("not-a-hash"), |_, _| {}).verdict, Verdict::Failed);
    }

    #[test]
    fn unreadable_file_is_failed() {
        let r = check_file(Path::new("/definitely/not/here.gguf"), Some(ABC), |_, _| {});
        assert_eq!(r.verdict, Verdict::Failed);
        assert!(r.actual_sha256.is_none());
    }
}

/// Owned C FILE made from the same Rust handle hashed above. No pathname open.
#[cfg(feature = "llama-engine")]
pub struct ParserFile(*mut libc::FILE);
#[cfg(feature = "llama-engine")]
impl ParserFile {
    pub fn new(file: File) -> io::Result<Self> {
        #[cfg(unix)]
        let fd = { use std::os::fd::IntoRawFd; file.into_raw_fd() };
        #[cfg(windows)]
        let fd = {
            use std::os::windows::io::IntoRawHandle;
            extern "C" { fn _open_osfhandle(handle: isize, flags: i32) -> i32; }
            let handle = file.into_raw_handle();
            let fd = unsafe { _open_osfhandle(handle as isize, 0x8000) };
            if fd == -1 {
                let error = io::Error::last_os_error();
                unsafe { windows_sys::Win32::Foundation::CloseHandle(handle.cast()); }
                return Err(error);
            }
            fd
        };
        let ptr = unsafe { libc::fdopen(fd, b"rb\0".as_ptr().cast()) };
        if ptr.is_null() {
            unsafe { libc::close(fd); }
            return Err(io::Error::last_os_error());
        }
        Ok(Self(ptr))
    }
    pub fn as_ptr(&self) -> *mut std::ffi::c_void { self.0.cast() }
}
#[cfg(feature = "llama-engine")]
impl Drop for ParserFile { fn drop(&mut self) { unsafe { libc::fclose(self.0); } } }


/// Reuse only an unchanged descriptor's successfully verified bytes.
pub fn cached_sha256_handle<F: FnMut(u64, u64), C: FnMut() -> bool>(
    file: &mut File, cache: Option<&Path>, expected: Option<&str>, force: bool, progress: F, cancelled: C,
) -> io::Result<(String, u64)> {
    let mut cancelled = cancelled;
    if cancelled() { return Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled")); }
    let before = FileStamp::read(file)?;
    let receipt_path = cache.map(|dir| dir.join(format!("{}.json", hex::encode(Sha256::digest(serde_json::to_vec(&before).unwrap_or_default())))));
    if !force {
        if let Some(path) = &receipt_path {
            if let Ok(mut receipt) = crate::paths::open_owned(path, false, false) {
                let mut bytes = Vec::new();
                if receipt.by_ref().take(8192).read_to_end(&mut bytes).is_ok() {
                    if let Ok(verified) = serde_json::from_slice::<VerifiedFile>(&bytes) {
                        if verified.stamp == before && normalize(&verified.sha256).is_some()
                            && expected.map_or(true, |value| normalize(value).as_ref() == Some(&verified.sha256)) {
                            file.rewind()?;
                            return Ok((verified.sha256, 0));
                        }
                    }
                }
            }
        }
    }
    let (actual, bytes) = sha256_handle(file, progress, &mut cancelled)?;
    if FileStamp::read(file)? != before { return Err(io::Error::new(io::ErrorKind::InvalidData, "file changed during verification")); }
    if expected.is_some_and(|value| normalize(value).as_ref() != Some(&actual)) {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "model SHA-256 did not match; inference refused"));
    }
    if let Some(path) = &receipt_path {
        // Cache failure only costs a later full verification. Never weaken the load check.
        let _ = (|| -> io::Result<()> {
            let parent = path.parent().unwrap();
            crate::paths::private_dir(parent)?;
            let mut temp = tempfile::NamedTempFile::new_in(parent)?;
            use std::io::Write;
            temp.write_all(&serde_json::to_vec(&VerifiedFile { stamp: before, sha256: actual.clone() })?)?;
            temp.as_file().sync_all()?;
            temp.persist(path).map_err(|e| e.error)?;
            Ok(())
        })();
    }
    Ok((actual, bytes))
}

#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
struct FileStamp {
    size: u64,
    mtime_ns: String,
    identity: String,
}
impl FileStamp {
    fn read(file: &File) -> io::Result<Self> {
        let m = file.metadata()?;
        let mtime_ns = m.modified()?.duration_since(std::time::UNIX_EPOCH).map_err(io::Error::other)?.as_nanos().to_string();
        #[cfg(unix)]
        let identity = { use std::os::unix::fs::MetadataExt; format!("{}:{}:{}:{}", m.dev(), m.ino(), m.ctime(), m.ctime_nsec()) };
        #[cfg(windows)]
        let identity = {
            use std::os::windows::io::AsRawHandle;
            use windows_sys::Win32::Storage::FileSystem::{GetFileInformationByHandle, GetFileInformationByHandleEx, FileBasicInfo, FILE_BASIC_INFO, BY_HANDLE_FILE_INFORMATION};
            let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
            if unsafe { GetFileInformationByHandle(file.as_raw_handle().cast(), &mut info) } == 0 { return Err(io::Error::last_os_error()); }
            let mut basic: FILE_BASIC_INFO = unsafe { std::mem::zeroed() };
            if unsafe { GetFileInformationByHandleEx(file.as_raw_handle().cast(), FileBasicInfo, (&mut basic as *mut FILE_BASIC_INFO).cast(), std::mem::size_of::<FILE_BASIC_INFO>() as u32) } == 0 { return Err(io::Error::last_os_error()); }
            format!("{}:{}:{}:{}:{}:{}", info.dwVolumeSerialNumber, info.nFileIndexHigh, info.nFileIndexLow, info.ftCreationTime.dwHighDateTime, info.ftCreationTime.dwLowDateTime, basic.ChangeTime)
        };
        #[cfg(not(any(unix, windows)))]
        let identity = format!("{:?}", m.created()?);
        Ok(Self { size: m.len(), mtime_ns, identity })
    }
}
#[derive(Serialize, Deserialize)]
struct VerifiedFile { stamp: FileStamp, sha256: String }


#[cfg(test)]
mod load_cache_tests {
    use super::*;
    use std::io::Write;
    #[test]
    fn unchanged_second_load_skips_all_hash_reads_and_manual_verify_reads_again() {
        let d = tempfile::tempdir().unwrap(); let cache = d.path().join("cache"); let path = d.path().join("model");
        std::fs::write(&path, b"abc").unwrap();
        let mut f = File::open(&path).unwrap(); let mut chunks = 0;
        let first = cached_sha256_handle(&mut f, Some(&cache), None, false, |_, _| chunks += 1, || false).unwrap();
        assert!(chunks > 0);
        let mut chunks = 0;
        assert_eq!(cached_sha256_handle(&mut f, Some(&cache), Some(&first.0), false, |_, _| chunks += 1, || false).unwrap().0, first.0);
        assert_eq!(chunks, 0, "a verified unchanged file must not be rehashed");
        let mut chunks = 0;
        cached_sha256_handle(&mut f, Some(&cache), Some(&first.0), true, |_, _| chunks += 1, || false).unwrap();
        assert!(chunks > 0, "manual verification always reads bytes");
    }
    #[test]
    fn size_mtime_identity_and_expected_digest_invalidate_cache() {
        let d = tempfile::tempdir().unwrap(); let cache = d.path().join("cache"); let path = d.path().join("model");
        std::fs::write(&path, b"abc").unwrap();
        let hash = cached_sha256_handle(&mut File::open(&path).unwrap(), Some(&cache), None, false, |_, _| {}, || false).unwrap().0;
        std::fs::OpenOptions::new().append(true).open(&path).unwrap().write_all(b"d").unwrap();
        assert!(cached_sha256_handle(&mut File::open(&path).unwrap(), Some(&cache), Some(&hash), false, |_, _| {}, || false).is_err());
        std::fs::write(&path, b"abd").unwrap();
        assert!(cached_sha256_handle(&mut File::open(&path).unwrap(), Some(&cache), Some(&hash), false, |_, _| {}, || false).is_err());
        assert!(cached_sha256_handle(&mut File::open(&path).unwrap(), Some(&cache), Some(&"0".repeat(64)), false, |_, _| {}, || false).is_err());
    }
    #[test]
    fn same_size_edit_with_restored_mtime_and_replaced_inode_do_not_reuse_verification() {
        let d = tempfile::tempdir().unwrap(); let cache = d.path().join("cache"); let path = d.path().join("model");
        std::fs::write(&path, b"abc").unwrap();
        let original_time = std::fs::metadata(&path).unwrap().modified().unwrap();
        let hash = cached_sha256_handle(&mut File::open(&path).unwrap(), Some(&cache), None, false, |_, _| {}, || false).unwrap().0;
        std::fs::write(&path, b"abd").unwrap();
        File::options().write(true).open(&path).unwrap().set_times(std::fs::FileTimes::new().set_modified(original_time)).unwrap();
        assert!(cached_sha256_handle(&mut File::open(&path).unwrap(), Some(&cache), Some(&hash), false, |_, _| {}, || false).is_err());
        std::fs::remove_file(&path).unwrap();
        std::fs::write(&path, b"abe").unwrap();
        File::options().write(true).open(&path).unwrap().set_times(std::fs::FileTimes::new().set_modified(original_time)).unwrap();
        assert!(cached_sha256_handle(&mut File::open(&path).unwrap(), Some(&cache), Some(&hash), false, |_, _| {}, || false).is_err());
    }
    #[test]
    fn cache_hit_still_honors_stop() {
        let d = tempfile::tempdir().unwrap(); let path = d.path().join("model");
        std::fs::write(&path, b"abc").unwrap(); let mut f = File::open(&path).unwrap();
        cached_sha256_handle(&mut f, Some(d.path()), None, false, |_, _| {}, || false).unwrap();
        assert_eq!(cached_sha256_handle(&mut f, Some(d.path()), None, false, |_, _| {}, || true).unwrap_err().kind(), io::ErrorKind::Interrupted);
    }
}

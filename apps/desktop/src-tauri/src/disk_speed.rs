//! Random SSD read probe on the models volume (cached 30 days per folder).
//!
//! Planning never waits for this: callers read the cache, and a missing
//! value starts one background probe and counts as "not measured" (so the
//! Streams tier is not claimed until a real number exists).

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const CACHE_SCHEMA: u32 = 2;
const CACHE_TTL_SECS: u64 = 30 * 24 * 3600;
const PROBE_BYTES: usize = 256 * 1024 * 1024;
/// 1 MiB blocks at 1 MiB-aligned offsets into a 4 KiB-aligned buffer satisfy
/// O_DIRECT (Linux) and FILE_FLAG_NO_BUFFERING (Windows) alignment rules.
const BLOCK: usize = 1024 * 1024;
const ALIGN: usize = 4096;
const CAP: Duration = Duration::from_secs(3);

#[derive(Serialize, Deserialize, Clone)]
struct CacheEntry {
    measured_at: u64,
    random_read_mbps: f64,
}

#[derive(Serialize, Deserialize, Default)]
struct CacheFile {
    schema: u32,
    volumes: BTreeMap<String, CacheEntry>,
}

/// Cached MB/s for the folder holding `model_path`, or `None` (and one
/// background probe started) when it has not been measured recently.
pub fn cached_mbps_or_probe_in_background(model_path: &Path) -> Option<f64> {
    let dir = probe_dir(model_path)?;
    let key = volume_key(&dir);
    if let Some(mbps) = read_cache(&key) {
        return Some(mbps);
    }
    static IN_FLIGHT: OnceLock<Mutex<BTreeSet<String>>> = OnceLock::new();
    let in_flight = IN_FLIGHT.get_or_init(|| Mutex::new(BTreeSet::new()));
    if in_flight.lock().ok()?.insert(key.clone()) {
        std::thread::Builder::new()
            .name("hb-disk-speed".into())
            .spawn(move || {
                if let Ok(mbps) = measure_random_read(&dir) {
                    let _ = write_cache(&key, mbps);
                }
                if let Ok(mut set) = in_flight.lock() {
                    set.remove(&key);
                }
            })
            .ok()?;
    }
    None
}

/// The folder to probe: the model's folder (or the path itself when it is a
/// folder). Only absolute, existing folders; never the process working dir.
fn probe_dir(model_path: &Path) -> Option<PathBuf> {
    if !model_path.is_absolute() {
        return None;
    }
    let dir = if model_path.is_dir() { model_path } else { model_path.parent()? };
    dir.is_dir().then(|| dir.to_path_buf())
}

fn volume_key(path: &Path) -> String {
    path.canonicalize()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_else(|_| path.to_string_lossy().into_owned())
}

fn cache_path() -> Option<PathBuf> {
    crate::engine::backend_choice::cache_dir().map(|d| PathBuf::from(d).join("disk-speed.json"))
}

fn now_secs() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs()
}

fn load_cache() -> CacheFile {
    cache_path()
        .and_then(|p| fs::read(p).ok())
        .and_then(|b| serde_json::from_slice::<CacheFile>(&b).ok())
        .filter(|c| c.schema == CACHE_SCHEMA)
        .unwrap_or_default()
}

fn read_cache(volume: &str) -> Option<f64> {
    let entry = load_cache().volumes.get(volume).cloned()?;
    (now_secs().saturating_sub(entry.measured_at) <= CACHE_TTL_SECS
        && entry.random_read_mbps.is_finite()
        && entry.random_read_mbps > 0.0)
        .then_some(entry.random_read_mbps)
}

fn write_cache(volume: &str, mbps: f64) -> Result<(), String> {
    let path = cache_path().ok_or("No cache folder.")?;
    let mut cache = load_cache();
    cache.schema = CACHE_SCHEMA;
    cache.volumes.retain(|_, e| now_secs().saturating_sub(e.measured_at) <= CACHE_TTL_SECS);
    cache.volumes.insert(volume.to_string(), CacheEntry { measured_at: now_secs(), random_read_mbps: mbps });
    crate::prefs::write_atomic(&path, &cache).map_err(|e| e.to_string())
}

fn measure_random_read(dir: &Path) -> Result<f64, String> {
    let probe = dir.join(".hb-disk-speed-probe.bin");
    let result = write_probe_file(&probe).and_then(|_| random_read_mbps(&probe));
    let _ = fs::remove_file(&probe);
    result
}

/// A heap buffer whose usable slice starts on an ALIGN boundary.
struct Aligned {
    raw: Vec<u8>,
    start: usize,
}
impl Aligned {
    fn new(len: usize) -> Self {
        let raw = vec![0u8; len + ALIGN];
        let start = (ALIGN - (raw.as_ptr() as usize % ALIGN)) % ALIGN;
        Self { raw, start }
    }
    fn slice(&mut self, len: usize) -> &mut [u8] {
        &mut self.raw[self.start..self.start + len]
    }
}

#[cfg(target_os = "macos")]
fn no_cache(file: &File) {
    use std::os::unix::io::AsRawFd;
    // macOS has no O_DIRECT; F_NOCACHE keeps these pages out of the cache.
    unsafe { libc::fcntl(file.as_raw_fd(), libc::F_NOCACHE, 1) };
}
#[cfg(not(target_os = "macos"))]
fn no_cache(_: &File) {}

#[cfg(target_os = "linux")]
fn drop_cached_pages(file: &File) {
    use std::os::unix::io::AsRawFd;
    unsafe { libc::posix_fadvise(file.as_raw_fd(), 0, 0, libc::POSIX_FADV_DONTNEED) };
}
#[cfg(not(target_os = "linux"))]
fn drop_cached_pages(_: &File) {}

fn write_probe_file(path: &Path) -> Result<(), String> {
    let mut file = File::create(path).map_err(|e| e.to_string())?;
    no_cache(&file);
    let chunk = vec![0xCDu8; BLOCK];
    let mut written = 0usize;
    while written < PROBE_BYTES {
        file.write_all(&chunk).map_err(|e| e.to_string())?;
        written += chunk.len();
    }
    file.sync_all().map_err(|e| e.to_string())?;
    // Clean pages can now be dropped, so reads below hit the device.
    drop_cached_pages(&file);
    Ok(())
}

fn open_uncached(path: &Path) -> Result<File, String> {
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::OpenOptionsExt;
        if let Ok(file) = OpenOptions::new().read(true).custom_flags(libc::O_DIRECT).open(path) {
            return Ok(file);
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_FLAG_NO_BUFFERING: u32 = 0x2000_0000;
        if let Ok(file) = OpenOptions::new().read(true).custom_flags(FILE_FLAG_NO_BUFFERING).open(path) {
            return Ok(file);
        }
    }
    let file = OpenOptions::new().read(true).open(path).map_err(|e| e.to_string())?;
    no_cache(&file);
    drop_cached_pages(&file);
    Ok(file)
}

fn random_read_mbps(path: &Path) -> Result<f64, String> {
    let blocks = (fs::metadata(path).map_err(|e| e.to_string())?.len() as usize) / BLOCK;
    if blocks < 4 {
        return Err("Probe file too small.".into());
    }
    let mut file = open_uncached(path)?;
    let mut buf = Aligned::new(BLOCK);
    let start = Instant::now();
    let mut total = 0usize;
    // Visit blocks in a scattered order (stride coprime with the block count).
    let stride = (blocks / 2 + 1..blocks).find(|s| gcd(*s, blocks) == 1).unwrap_or(1);
    let mut block = 0usize;
    for _ in 0..blocks {
        if start.elapsed() >= CAP {
            break;
        }
        block = (block + stride) % blocks;
        file.seek(SeekFrom::Start((block * BLOCK) as u64)).map_err(|e| e.to_string())?;
        let n = file.read(buf.slice(BLOCK)).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        total += n;
    }
    let secs = start.elapsed().as_secs_f64().max(0.001);
    if total == 0 {
        return Err("Nothing was read.".into());
    }
    Ok(total as f64 / secs / (1024.0 * 1024.0))
}

fn gcd(a: usize, b: usize) -> usize {
    if b == 0 { a } else { gcd(b, a % b) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relative_or_missing_paths_are_never_probed() {
        assert!(probe_dir(Path::new("model.gguf")).is_none());
        assert!(probe_dir(Path::new("/definitely/not/here/model.gguf")).is_none());
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(probe_dir(&dir.path().join("x.gguf")).unwrap(), dir.path());
    }

    #[test]
    fn aligned_reads_measure_a_real_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("probe.bin");
        let mut f = File::create(&path).unwrap();
        f.write_all(&vec![1u8; 8 * BLOCK]).unwrap();
        f.sync_all().unwrap();
        let mbps = random_read_mbps(&path).unwrap();
        assert!(mbps.is_finite() && mbps > 0.0);
        assert_eq!(Aligned::new(BLOCK).slice(BLOCK).as_ptr() as usize % ALIGN, 0);
    }
}

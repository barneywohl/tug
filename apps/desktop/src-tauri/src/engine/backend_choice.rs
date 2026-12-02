//! Measured CPU-vs-GPU choice for llama.cpp on Windows and Linux.
//!
//! A usable Vulkan device is not proof that it is faster. On an Intel UHD 630
//! (Windows test) Vulkan took ~3.7 s to the first token
//! and decoded 3–8 tok/s, while the CPU took ~0.25 s and 11–14 tok/s. On an
//! Iris Xe laptop (0.2.6, 19 Oct 2026) the 0.6B starter also ran faster on the
//! CPU (cold: GPU 1.39 s prefill / 21 ms per token vs CPU 0.35 s / 22 ms; warm
//! shaders: GPU 0.25 s / 16.7 ms vs CPU 0.21 s / 10.1 ms), while earlier
//! 1.5B-class runs there favoured the GPU. The winner depends on the machine
//! and the model size, so there is no blanket rule: the
//! first GPU-eligible load on a machine runs a short benchmark on both (a
//! 64-token prompt plus 8 single-token steps each, no sampling, nothing shown)
//! and keeps the faster backend. The result is cached per machine and model
//! size class, so later loads pay nothing. macOS (Metal) is not benchmarked.
//!
//! `HB_BACKEND=cpu|gpu` forces a backend (support and diagnosis).

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;

pub const CACHE_FILE: &str = "backend-choice.json";
pub const SPEED_RECEIPTS_FILE: &str = "speed-receipts.json";
/// The CPU must beat the GPU by this factor to be chosen: ties stay on GPU.
pub const CPU_MARGIN: f64 = 1.15;
/// A typical short reply: prompt once, then this many generated tokens.
pub const REPLY_TOKENS: f64 = 32.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Choice {
    Cpu,
    Gpu,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Bench {
    /// Time to process the benchmark prompt (≈ time to first token).
    pub prefill_ms: f64,
    /// Mean time per generated token.
    pub decode_ms: f64,
}

impl Bench {
    /// Expected wall time of a short reply.
    pub fn score(&self) -> f64 {
        self.prefill_ms + REPLY_TOKENS * self.decode_ms
    }
}

pub fn choose(gpu: Bench, cpu: Bench) -> Choice {
    if !gpu.score().is_finite() || cpu.score() * CPU_MARGIN < gpu.score() { Choice::Cpu } else { Choice::Gpu }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    Use(Choice),
    Measure,
}

pub fn forced(value: Option<&str>) -> Option<Choice> {
    match value.map(|v| v.trim().to_ascii_lowercase()).as_deref() {
        Some("cpu") => Some(Choice::Cpu),
        Some("gpu") => Some(Choice::Gpu),
        _ => None,
    }
}

/// HP Windows qualification covers these exact first-run GGUFs on UHD 630.
pub fn prefer_cpu_for_uhd_630(adapter: Option<&str>, verified_sha256: &str) -> bool {
    adapter.is_some_and(|name| name.trim().eq_ignore_ascii_case("Intel(R) UHD Graphics 630"))
        && matches!(
            verified_sha256,
            "00fe7986ff5f6b463e62455821146049db6f9313603938a70800d1fb69ef11a4"
                | "e0801cbda7e2f3fd00bea4d73b53b422b14b13aa130e778f6414b6b641920b7e"
        )
}

/// Model size class: one decision covers models of similar size.
pub fn size_class(bytes: u64) -> &'static str {
    const GIB: u64 = 1024 * 1024 * 1024;
    match bytes {
        b if b < GIB => "lt1g",
        b if b < 2 * GIB => "1-2g",
        b if b < 4 * GIB => "2-4g",
        b if b < 8 * GIB => "4-8g",
        b if b < 16 * GIB => "8-16g",
        _ => "16g+",
    }
}

/// Machine identity for the cache: OS, CPU, memory and the Vulkan device
/// filter, so a hardware change measures again. No serial numbers.
pub fn cache_key(machine: &str, model_bytes: u64) -> String {
    format!("{machine}|{}", size_class(model_bytes))
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CacheEntry {
    pub choice: Option<Choice>,
    pub gpu: Option<Bench>,
    pub cpu: Option<Bench>,
}

pub fn read_cache(dir: &Path) -> BTreeMap<String, CacheEntry> {
    std::fs::read(dir.join(CACHE_FILE)).ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok()).unwrap_or_default()
}

pub fn decide(dir: Option<&Path>, key: &str, force: Option<Choice>) -> Decision {
    if let Some(choice) = force { return Decision::Use(choice); }
    let Some(dir) = dir else { return Decision::Use(Choice::Gpu) };
    match read_cache(dir).get(key).and_then(|e| e.choice) {
        Some(choice) => Decision::Use(choice),
        None => Decision::Measure,
    }
}

pub fn remember(dir: &Path, key: &str, choice: Choice, gpu: Option<Bench>, cpu: Option<Bench>) -> std::io::Result<()> {
    let mut cache = read_cache(dir);
    cache.insert(key.to_string(), CacheEntry { choice: Some(choice), gpu, cpu });
    crate::prefs::write_atomic(&dir.join(CACHE_FILE), &cache)
}

/// Records that this key's measurement was put off (first_load.rs). The entry holds no
/// choice, so `decide` still answers `Measure` for it; it only makes the cache file exist.
pub fn defer(dir: &Path, key: &str) -> std::io::Result<()> {
    let mut cache = read_cache(dir);
    cache.entry(key.to_string()).or_default();
    crate::prefs::write_atomic(&dir.join(CACHE_FILE), &cache)
}

static CACHE_DIR: OnceLock<PathBuf> = OnceLock::new();
static LAST_CPU_FASTER: AtomicBool = AtomicBool::new(false);

/// Set once at app start and by the headless `prompt` command (its data dir).
/// Without it (unit tests) nothing is benchmarked.
pub fn set_cache_dir(dir: PathBuf) { let _ = CACHE_DIR.set(dir); }
pub fn cache_dir() -> Option<&'static Path> { CACHE_DIR.get().map(PathBuf::as_path) }

pub fn set_last_cpu_faster(value: bool) { LAST_CPU_FASTER.store(value, Ordering::SeqCst); }

pub fn machine_fingerprint() -> String {
    use sysinfo::System;
    let mut sys = System::new();
    sys.refresh_memory();
    sys.refresh_cpu_all();
    let cpu = sys.cpus().first().map(|c| c.brand().trim().to_string()).unwrap_or_default();
    let filter = std::env::var("GGML_VK_VISIBLE_DEVICES").unwrap_or_default();
    format!("{}|{}|{}|{}", std::env::consts::OS, cpu, sys.total_memory() / (1024 * 1024 * 1024), filter)
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BackendNote {
    /// The loaded model runs on the CPU because it measured faster than the GPU here.
    pub cpu_faster_than_gpu: bool,
}

#[tauri::command]
pub fn engine_backend_note() -> BackendNote {
    BackendNote { cpu_faster_than_gpu: LAST_CPU_FASTER.load(Ordering::SeqCst) }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SpeedReceipt {
    pub sha256: String,
    pub plan_hash: String,
    pub prefill_ms: u64,
    pub decode_tok_s: f64,
    pub cold_start_s: Option<f64>,
    pub ssd_mbps: f64,
    pub recorded_at: String,
}

pub fn read_speed_receipts(dir: &Path) -> BTreeMap<String, SpeedReceipt> {
    std::fs::read(dir.join(SPEED_RECEIPTS_FILE)).ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

pub fn remember_speed_receipt(dir: &Path, key: &str, receipt: SpeedReceipt) -> std::io::Result<()> {
    let mut map = read_speed_receipts(dir);
    map.insert(key.to_string(), receipt);
    crate::prefs::write_atomic(&dir.join(SPEED_RECEIPTS_FILE), &map)
}

pub fn speed_receipt_key(sha256: &str, plan_hash: &str) -> String {
    format!("{}|{}", sha256.to_lowercase(), plan_hash)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn b(prefill_ms: f64, decode_ms: f64) -> Bench { Bench { prefill_ms, decode_ms } }

    #[test]
    fn prequalified_cpu_path_requires_the_adapter_and_exact_weights() {
        const FOUR_B: &str = "00fe7986ff5f6b463e62455821146049db6f9313603938a70800d1fb69ef11a4";
        const SMALL: &str = "e0801cbda7e2f3fd00bea4d73b53b422b14b13aa130e778f6414b6b641920b7e";
        let uhd = Some("Intel(R) UHD Graphics 630");
        assert!(prefer_cpu_for_uhd_630(uhd, FOUR_B));
        assert!(prefer_cpu_for_uhd_630(uhd, SMALL));
        assert!(!prefer_cpu_for_uhd_630(uhd, "unqualified"));
        assert!(!prefer_cpu_for_uhd_630(Some("Intel(R) Iris(R) Xe Graphics"), FOUR_B));
        assert!(!prefer_cpu_for_uhd_630(None, FOUR_B));
    }

    #[test]
    fn weak_igpu_numbers_choose_cpu() {
        // UHD 630, Windows 0.2.5: GPU 3.7 s first token, ~5 tok/s; CPU 0.25 s, ~12 tok/s.
        assert_eq!(choose(b(3700.0, 200.0), b(250.0, 80.0)), Choice::Cpu);
    }

    #[test]
    fn iris_xe_small_starter_measured_cpu_faster() {
        // Linux Iris Xe, Qwen3-0.6B Q4_K_M, 0.2.6 GUI first load (cold shader cache).
        assert_eq!(choose(b(1385.263677, 21.121849625), b(347.555897, 21.546900375)), Choice::Cpu);
        // Same machine and model with a warm shader cache: the CPU still decodes faster.
        assert_eq!(choose(b(246.151744, 16.747491375), b(205.513536, 10.12679825)), Choice::Cpu);
    }

    #[test]
    fn uhd630_small_starter_measured_cpu_faster() {
        // Windows UHD 630, Qwen3-0.6B Q4_K_M, 0.2.6 first load.
        assert_eq!(choose(b(2775.7735, 42.9626), b(167.1425, 25.326275)), Choice::Cpu);
    }

    #[test]
    fn larger_model_with_a_faster_gpu_keeps_gpu() {
        // Earlier 1.5B-class Iris Xe run: GPU 0.75 s first token, CPU 1.5 s at a similar decode.
        // The size class is part of the cache key, so each model size is measured separately.
        assert_eq!(choose(b(750.0, 35.0), b(1500.0, 36.0)), Choice::Gpu);
        assert_ne!(size_class(484_219_808), size_class(1_117_320_736));
    }

    #[test]
    fn near_ties_stay_on_gpu() {
        assert_eq!(choose(b(1000.0, 50.0), b(950.0, 48.0)), Choice::Gpu);
        assert_eq!(choose(b(f64::NAN, 50.0), b(950.0, 48.0)), Choice::Cpu);
    }

    #[test]
    fn force_cache_and_measure() {
        let t = tempfile::tempdir().unwrap();
        let key = cache_key("windows|Intel i7|16|", 1_117_320_736);
        assert!(key.ends_with("|1-2g"));
        assert_eq!(decide(Some(t.path()), &key, None), Decision::Measure);
        assert_eq!(decide(None, &key, None), Decision::Use(Choice::Gpu));
        assert_eq!(decide(Some(t.path()), &key, forced(Some("CPU"))), Decision::Use(Choice::Cpu));
        remember(t.path(), &key, Choice::Cpu, Some(b(3700.0, 200.0)), Some(b(250.0, 80.0))).unwrap();
        assert_eq!(decide(Some(t.path()), &key, None), Decision::Use(Choice::Cpu));
        // A different size class is measured on its own.
        assert_eq!(decide(Some(t.path()), &cache_key("windows|Intel i7|16|", 9 << 30), None), Decision::Measure);
        assert_eq!(forced(Some("vulkan")), None);
    }

    #[test]
    fn a_deferred_first_load_is_still_measured_next_time() {
        let t = tempfile::tempdir().unwrap();
        let key = cache_key("linux|Intel i7|16|", 484_219_808);
        assert!(!t.path().join(CACHE_FILE).exists());
        defer(t.path(), &key).unwrap();
        assert!(t.path().join(CACHE_FILE).exists());
        assert_eq!(decide(Some(t.path()), &key, None), Decision::Measure);
        // A deferral never overwrites a measured choice.
        remember(t.path(), &key, Choice::Cpu, None, None).unwrap();
        defer(t.path(), &key).unwrap();
        assert_eq!(decide(Some(t.path()), &key, None), Decision::Use(Choice::Cpu));
    }

    #[test]
    fn size_classes() {
        assert_eq!(size_class(500 << 20), "lt1g");
        assert_eq!(size_class(3 << 30), "2-4g");
        assert_eq!(size_class(40 << 30), "16g+");
    }
}

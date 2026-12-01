//! Automatic llama.cpp launch planner (§2.2).

use super::model_shape::ModelShape;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct TokBand {
    pub low: f64,
    pub high: f64,
    pub source: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct RunPlan {
    pub n_gpu_layers: u32,
    pub experts_on_cpu: bool,
    pub mmap: bool,
    pub mlock: bool,
    pub n_ctx: u32,
    pub threads: i32,
    pub prefill_ubatch: u32,
    pub streaming_experts: bool,
    pub expected: TokBand,
}

static PENDING: OnceLock<Mutex<HashMap<String, RunPlan>>> = OnceLock::new();

fn pending() -> &'static Mutex<HashMap<String, RunPlan>> {
    PENDING.get_or_init(|| Mutex::new(HashMap::new()))
}

pub fn remember_plan(model_id: &str, plan: RunPlan) {
    if let Ok(mut m) = pending().lock() {
        m.insert(model_id.to_string(), plan);
    }
}

pub fn take_plan(model_id: &str) -> Option<RunPlan> {
    pending().lock().ok()?.remove(model_id)
}

/// Hash of the launch parameters only. The expected band is an estimate and
/// must not change which speed receipt a plan maps to.
pub fn plan_hash(plan: &RunPlan) -> String {
    use sha2::{Digest, Sha256};
    let launch = RunPlan { expected: TokBand { low: 0.0, high: 0.0, source: String::new() }, ..plan.clone() };
    let json = serde_json::to_string(&launch).unwrap_or_default();
    hex::encode(Sha256::digest(json.as_bytes()))
}

pub struct MachinePlanInput {
    pub ram_bytes: u64,
    /// Dedicated VRAM on a discrete GPU. Zero on unified memory (Apple
    /// Silicon): that memory is already counted once in `ram_bytes`.
    pub vram_bytes: u64,
    pub unified_memory: bool,
    /// Measured random-read MB/s of the models volume; `None` = not measured.
    pub ssd_mbps: Option<f64>,
    pub gpu_usable: bool,
    pub threads: i32,
}

/// Machine facts for planning, measured now. Never blocks on a disk probe:
/// SSD speed comes from the cache (a missing value starts a background probe
/// and is treated as unmeasured, so Streams is not claimed yet). VRAM stays 0:
/// unified memory is counted once in RAM and discrete VRAM is not probed here.
pub fn machine_input(gpu_usable: bool, model_path: &std::path::Path, threads: i32) -> MachinePlanInput {
    MachinePlanInput {
        ram_bytes: crate::fit::machine_memory_bytes(),
        vram_bytes: 0,
        unified_memory: cfg!(all(target_os = "macos", target_arch = "aarch64")),
        ssd_mbps: crate::disk_speed::cached_mbps_or_probe_in_background(model_path),
        gpu_usable,
        threads,
    }
}

/// Context the engine uses today (`llama::N_CTX`). Only streaming plans shrink it.
pub const DEFAULT_N_CTX: u32 = 4096;
/// Prompt batch the engine uses today (`llama::N_BATCH`). The engine still
/// applies its own 16 GiB Apple-silicon bound on top (minimum of the two).
pub const DEFAULT_UBATCH: u32 = 512;

/// The plan the engine used before the planner existed: every layer on the
/// GPU when one is usable, nothing else changed. Dense models always get this.
pub fn legacy_plan(gpu_usable: bool) -> RunPlan {
    RunPlan {
        n_gpu_layers: if gpu_usable { 999 } else { 0 },
        experts_on_cpu: false,
        mmap: true,
        mlock: false,
        n_ctx: DEFAULT_N_CTX,
        threads: 4,
        prefill_ubatch: DEFAULT_UBATCH,
        streaming_experts: false,
        expected: TokBand { low: 0.0, high: 0.0, source: "estimate".into() },
    }
}

/// Release gate for expert streaming (`release-flags.json` `expertStreaming`).
/// Off: every model is planned and shown exactly as before the planner
/// (the dense rule), so no Streams tier, no experts-on-CPU, no SSD claims.
pub fn expert_streaming_enabled() -> bool {
    crate::updates::release_flags().expert_streaming
}

/// The shape the planner and the fit tier may use under the release gate.
pub fn gated_shape(shape: &ModelShape) -> ModelShape {
    gated_shape_with(shape, expert_streaming_enabled())
}

pub fn gated_shape_with(shape: &ModelShape, expert_streaming: bool) -> ModelShape {
    if expert_streaming || !shape.is_moe() {
        return shape.clone();
    }
    ModelShape {
        arch: shape.arch.clone(),
        layers: shape.layers,
        expert_count: 0,
        expert_used: 0,
        total_bytes: shape.total_bytes,
        expert_bytes: 0,
        shared_bytes: shape.total_bytes,
        active_expert_bytes_per_token: 0,
    }
}

pub fn plan_for_shape(shape: &ModelShape, machine: &MachinePlanInput) -> RunPlan {
    let file = shape.total_bytes;
    let mut plan = legacy_plan(machine.gpu_usable);
    plan.threads = machine.threads;
    // Dense (or unknown) models: byte-identical to the pre-planner engine.
    if !shape.is_moe() {
        return plan;
    }
    // 1. Whole file fits with today's headroom rule: unchanged engine path.
    let fits_ram = file as u128 * 5 <= machine.ram_bytes as u128 * 3;
    let fits_vram = !machine.unified_memory && machine.gpu_usable
        && file as u128 * 6 <= machine.vram_bytes as u128 * 5;
    if fits_vram || (fits_ram && (machine.unified_memory || !machine.gpu_usable)) {
        return plan;
    }
    // 2. Fits RAM (+ discrete VRAM) but not the GPU: experts on CPU buffers,
    //    attention/shared weights on the GPU. mmap stays on, mlock off.
    plan.experts_on_cpu = true;
    if file <= machine.ram_bytes.saturating_add(machine.vram_bytes) * 9 / 10 {
        plan.expected = estimate_moe(machine, shape, false);
        return plan;
    }
    // 3. Larger than memory: experts stream from SSD through the page cache.
    plan.streaming_experts = true;
    plan.n_gpu_layers = layers_for_shared(machine, shape);
    plan.prefill_ubatch = 64;
    // Keep the KV cache to about 15 % of RAM (f16 K+V ≈ 4 KiB per token per
    // layer for these architectures; a conservative upper bound).
    let kv_cap = machine.ram_bytes as u128 * 15 / 100;
    let per_token = shape.layers.max(1) as u128 * 4096;
    plan.n_ctx = (kv_cap / per_token).clamp(1024, DEFAULT_N_CTX as u128) as u32;
    plan.expected = estimate_moe(machine, shape, true);
    plan
}

fn layers_for_shared(machine: &MachinePlanInput, shape: &ModelShape) -> u32 {
    if !machine.gpu_usable || shape.layers == 0 {
        return 0;
    }
    if machine.unified_memory {
        // Apple Silicon: offloading every layer keeps attention on Metal while
        // the CPU-buffer override leaves routed experts in the mmapped file.
        return 999;
    }
    let per = shape.shared_bytes / shape.layers as u64;
    if per == 0 {
        return 0;
    }
    (machine.vram_bytes * 9 / 10 / per).min(shape.layers as u64 + 1) as u32
}

/// Labelled estimates only (`source: "estimate"`); receipts replace them.
fn estimate_moe(machine: &MachinePlanInput, shape: &ModelShape, stream: bool) -> TokBand {
    let active = shape.active_expert_bytes_per_token.max(1) as f64;
    if stream {
        // Cold: every routed expert read comes from SSD. Warm: the RAM hot set
        // serves most reads (slotstream-style reuse, about 3x). Plan bands.
        let ssd = machine.ssd_mbps.unwrap_or(0.0).max(0.0) * 1_000_000.0;
        let cold = ssd / active;
        return TokBand { low: (cold * 0.8).clamp(0.1, 30.0), high: (cold * 3.0).clamp(0.2, 30.0), source: "estimate".into() };
    }
    // In RAM: decode is bound by memory bandwidth over the active bytes.
    let bandwidth = if machine.unified_memory { 100e9 } else { 40e9 };
    let tok = bandwidth / (active + shape.shared_bytes as f64);
    TokBand { low: (tok * 0.5).clamp(0.5, 60.0), high: tok.clamp(1.0, 80.0), source: "estimate".into() }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fit::{fit_for_shape, FitClass, GIB};

    fn moe(file: u64, shared: u64, layers: u32) -> ModelShape {
        let expert = file - shared;
        ModelShape { arch: Some("qwen3moe".into()), layers, expert_count: 128, expert_used: 8,
            total_bytes: file, expert_bytes: expert, shared_bytes: shared,
            active_expert_bytes_per_token: expert / 128 * 8 }
    }
    fn dense(file: u64) -> ModelShape {
        ModelShape { arch: Some("llama".into()), layers: 32, expert_count: 0, expert_used: 0,
            total_bytes: file, expert_bytes: 0, shared_bytes: file, active_expert_bytes_per_token: 0 }
    }
    fn machine(ram: u64, vram: u64, unified: bool, gpu: bool, ssd: Option<f64>) -> MachinePlanInput {
        MachinePlanInput { ram_bytes: ram, vram_bytes: vram, unified_memory: unified, ssd_mbps: ssd, gpu_usable: gpu, threads: 4 }
    }

    #[test]
    fn release_gate_off_plans_moe_exactly_like_dense() {
        let m = machine(16 * GIB, 0, true, true, Some(2500.0));
        let shape = moe(18 * GIB, 2 * GIB, 48);
        let off = gated_shape_with(&shape, false);
        assert!(!off.is_moe());
        assert_eq!(plan_for_shape(&off, &m), plan_for_shape(&dense(18 * GIB), &m));
        assert!(!plan_for_shape(&off, &m).streaming_experts);
        assert_ne!(fit_for_shape(Some(&off), m.ram_bytes, m.ssd_mbps, None).class, FitClass::Streams);
        assert_eq!(gated_shape_with(&shape, true), shape);
        // Dense files are untouched either way.
        assert_eq!(gated_shape_with(&dense(4 * GIB), false), dense(4 * GIB));
    }

    #[test]
    fn shipped_release_flags_keep_expert_streaming_off() {
        assert!(!expert_streaming_enabled());
    }

    #[test]
    fn sixteen_gb_no_gpu_streams_thirty_b_a3b() {
        let shape = moe(18 * GIB, 2 * GIB, 48);
        assert_eq!(fit_for_shape(Some(&shape), 16 * GIB, Some(2500.0), None).class, FitClass::Streams);
        let plan = plan_for_shape(&shape, &machine(16 * GIB, 0, false, false, Some(2500.0)));
        assert!(plan.experts_on_cpu && plan.streaming_experts && plan.mmap && !plan.mlock);
        assert_eq!(plan.n_gpu_layers, 0);
        assert_eq!(plan.expected.source, "estimate");
    }

    #[test]
    fn streams_needs_a_measured_fast_ssd() {
        let shape = moe(18 * GIB, 2 * GIB, 48);
        assert_eq!(fit_for_shape(Some(&shape), 16 * GIB, None, None).class, FitClass::TooBig);
        assert_eq!(fit_for_shape(Some(&shape), 16 * GIB, Some(400.0), None).class, FitClass::TooBig);
    }

    #[test]
    fn dense_32b_on_16gb_is_too_big_and_keeps_legacy_plan() {
        let shape = dense(32 * GIB);
        assert_eq!(fit_for_shape(Some(&shape), 16 * GIB, Some(2500.0), None).class, FitClass::TooBig);
        assert_eq!(plan_for_shape(&shape, &machine(16 * GIB, 0, true, true, Some(2500.0))), RunPlan { threads: 4, ..legacy_plan(true) });
    }

    #[test]
    fn dense_fit_classes_match_fit_for_exactly() {
        for gb in [1u64, 5, 8, 9, 10, 12, 14, 16, 19, 20, 40] {
            let file = gb * GIB;
            assert_eq!(fit_for_shape(Some(&dense(file)), 16 * GIB, Some(3000.0), None), crate::fit::fit_for(Some(file), 16 * GIB), "{gb} GB");
        }
    }

    #[test]
    fn unified_memory_never_double_counts_for_fits() {
        // 18 GB dense on a 16 GB Mac must not be called Fits.
        assert_ne!(fit_for_shape(Some(&dense(18 * GIB)), 16 * GIB, Some(3000.0), None).class, FitClass::Fits);
        // A MoE that fits RAM by today's rule keeps the unchanged engine plan.
        let small = moe(8 * GIB, 1 * GIB, 48);
        assert_eq!(plan_for_shape(&small, &machine(16 * GIB, 0, true, true, Some(3000.0))).experts_on_cpu, false);
    }

    #[test]
    fn discrete_24gb_gpu_64gb_ram_puts_experts_on_cpu_and_layers_on_gpu() {
        let shape = moe(63 * GIB, 4 * GIB, 36);
        let plan = plan_for_shape(&shape, &machine(64 * GIB, 24 * GIB, false, true, Some(3000.0)));
        assert!(plan.experts_on_cpu && !plan.streaming_experts);
        assert_eq!(plan.n_gpu_layers, 999);
    }

    #[test]
    fn eight_gb_laptop_too_big_over_13g() {
        assert_eq!(fit_for_shape(Some(&dense(14 * GIB)), 8 * GIB, Some(2000.0), None).class, FitClass::TooBig);
        assert_eq!(fit_for_shape(Some(&moe(100 * GIB, 6 * GIB, 60)), 8 * GIB, Some(2000.0), None).class, FitClass::TooBig);
    }

    #[test]
    fn cluster_tier_only_when_pool_fits_and_local_does_not() {
        let shape = dense(40 * GIB);
        assert_eq!(fit_for_shape(Some(&shape), 16 * GIB, None, Some(80 * GIB)).class, FitClass::Cluster);
        assert_eq!(fit_for_shape(Some(&shape), 16 * GIB, None, Some(30 * GIB)).class, FitClass::TooBig);
    }
}

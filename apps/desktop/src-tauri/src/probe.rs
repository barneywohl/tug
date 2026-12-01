//! Real, callback-driven machine probe.
//!
//! Contract (APP_FLOWS_MAP / handoff §4.1 "Key mechanics"): each probe line on
//! the Checking screen renders ONLY as its real probe completes. This command
//! runs three genuine probes — memory, chip, fit — and emits `probe://step`
//! after each one actually finishes. Faked or timed progress is a VETO, so we
//! never sleep and never emit a step before its work is done.
//!
//! Returned data feeds the Result / one-question screens:
//!   { memoryGb, chip, gpuLibsPresent } plus derived os/arch/label/weak.

use serde::Serialize;
#[cfg(any(test, not(feature = "headless-core")))]
use sysinfo::System;
#[cfg(not(feature = "headless-core"))]
use tauri::{AppHandle, Emitter};

/// The measured machine profile. Field names are camelCase for the JS side.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MachineProbe {
    /// Installed memory rounded to the nearest GiB (binds W3-1 "This Mac has N GB of memory.").
    pub memory_gb: u32,
    /// Raw measured bytes — never displayed rounded upward as a marketing number.
    pub memory_bytes: u64,
    /// Current reclaimable RAM after the OS and other apps, using the engine's admission reading.
    pub available_memory_bytes: u64,
    /// Tensor loading plus Tug's Gemma 4 text-chat formatter are built in.
    pub gemma4_supported: bool,
    /// CPU/chip brand string, e.g. "Apple M2" (binds the chip probe line).
    pub chip: String,
    /// Whether the platform probe found GPU acceleration support.
    pub gpu_libs_present: bool,
    /// CPU architecture, e.g. "aarch64" / "x86_64".
    pub arch: String,
    /// "macos" | "windows" | "linux" | "other".
    pub os_family: String,
    /// The {machine} slot: Mac -> "this Mac", Windows -> "this PC".
    pub machine_label: String,
    /// Weak class: memory_gb <= 8 -> the weak Result + weak one-question path.
    pub weak: bool,
    /// Selected offload path: metal, cuda, vulkan, directml, cpu, or unknown.
    pub accelerator: String,
    /// Graphics adapter name for display (e.g. "Intel UHD Graphics"), when detected.
    pub gpu_name: Option<String>,
    /// The adapter uses system memory (Apple silicon, Intel without dedicated VRAM).
    pub gpu_shared_memory: bool,
}

/// One completed probe step, emitted as it finishes (never on a timer).
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProbeStep {
    /// "memory" | "chip" | "fit".
    pub step: String,
    pub done: bool,
}

/// Installed RAM rounded to the nearest GiB. Pure — unit-tested.
pub fn bytes_to_gb(bytes: u64) -> u32 {
    if bytes == 0 {
        return 0;
    }
    let gb = ((bytes as f64) / (1024.0 * 1024.0 * 1024.0)).round() as u32;
    // Sub-gigabyte totals round to 0; the UI must never claim "0 GB" when RAM exists.
    gb.max(1)
}

/// The {machine} slot rule (handoff §5.6). Mechanical substitution only.
pub fn machine_label_for(os_family: &str) -> String {
    match os_family {
        "macos" => "this Mac".to_string(),
        "windows" => "this PC".to_string(),
        _ => "this device".to_string(),
    }
}

/// Weak machines (<= 8 GB) get the weak Result + weak one-question.
pub fn is_weak(gb: u32) -> bool {
    gb <= 8
}

/// A missing CPU brand is unknown; architecture is reported separately.
fn cpu_brand_or_unknown(brand: Option<&str>) -> String {
    brand
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or("unknown")
        .to_string()
}

/// Compile-time OS family — used by both the probe and the launch context.
pub fn detect_os_family() -> &'static str {
    #[cfg(target_os = "macos")]
    {
        "macos"
    }
    #[cfg(target_os = "windows")]
    {
        "windows"
    }
    #[cfg(target_os = "linux")]
    {
        "linux"
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
    {
        "other"
    }
}

/// Per-OS check for a usable GPU backend the engine can offload to. A missing
/// accelerator drives the Result "missing libs" state (W3-8), never a faked OK.
/// Accelerator label for recommendation and UI (not a device name or speed claim).
fn accelerator_for_probe(
    os_family: &str,
    gpu_libs_present: bool,
    probe: &crate::engine::gpu_runtime::RuntimeProbe,
) -> String {
    match os_family {
        "macos" if gpu_libs_present => "metal".to_string(),
        "macos" => "cpu".to_string(),
        "windows" => crate::engine::gpu_runtime::backend_label(
            crate::engine::gpu_runtime::select_runtime_backend(probe),
        )
        .to_string(),
        "linux" if !gpu_libs_present => "cpu".to_string(),
        "linux" if probe.cuda_available => "cuda".to_string(),
        "linux" if probe.vulkan_available => "vulkan".to_string(),
        "linux" => "cpu".to_string(),
        _ => "unknown".to_string(),
    }
}

pub fn detect_accelerator(os_family: &str, gpu_libs_present: bool) -> String {
    let probe = match os_family {
        "windows" | "linux" => crate::engine::gpu_runtime::probe_accelerators(),
        _ => crate::engine::gpu_runtime::RuntimeProbe::default(),
    };
    accelerator_for_probe(os_family, gpu_libs_present, &probe)
}

fn windows_gpu_backend_usable(probe: &crate::engine::gpu_runtime::RuntimeProbe) -> bool {
    crate::engine::gpu_runtime::select_runtime_backend(probe)
        != crate::engine::gpu_runtime::GpuBackendKind::Cpu
}

pub fn detect_gpu_libs(os_family: &str) -> bool {
    match os_family {
        // Metal ships with every supported macOS; its framework presence is the
        // honest signal that GPU offload is available.
        "macos" => std::path::Path::new("/System/Library/Frameworks/Metal.framework").exists(),
        "windows" => {
            let probe = crate::engine::gpu_runtime::probe_accelerators();
            windows_gpu_backend_usable(&probe)
        }
        "linux" => {
            let probe = crate::engine::gpu_runtime::probe_accelerators();
            probe.vulkan_available || probe.cuda_available || probe.directml_available
        }
        _ => false,
    }
}

/// The real machine probe. Emits `probe://step` after each real probe completes,
/// then returns the measured profile.
#[cfg(not(feature = "headless-core"))]
#[tauri::command]
pub async fn probe_machine(app: AppHandle) -> Result<MachineProbe, String> {
    let os_family = detect_os_family().to_string();
    let arch = std::env::consts::ARCH.to_string();
    let machine_label = machine_label_for(&os_family);

    let mut sys = System::new();

    // --- probe 1: memory (real) ---
    sys.refresh_memory();
    let memory_bytes = sys.total_memory();
    let available_memory_bytes = crate::engine::runtime::available_memory_bytes(&sys).min(memory_bytes);
    let memory_gb = bytes_to_gb(memory_bytes);
    let _ = app.emit(
        "probe://step",
        ProbeStep {
            step: "memory".into(),
            done: true,
        },
    );

    // --- probe 2: chip (real) ---
    sys.refresh_cpu_all();
    let chip = cpu_brand_or_unknown(sys.cpus().first().map(|cpu| cpu.brand()));
    let _ = app.emit(
        "probe://step",
        ProbeStep {
            step: "chip".into(),
            done: true,
        },
    );

    // --- probe 3: fit (real: gpu libs + weak class) ---
    let gpu_libs_present = detect_gpu_libs(&os_family);
    let accelerator = detect_accelerator(&os_family, gpu_libs_present);
    let weak = is_weak(memory_gb);
    // Cached for the app run, so repeat probes never spawn nvidia-smi or system_profiler again.
    let (gpu_name, gpu_dedicated) =
        tauri::async_runtime::spawn_blocking(crate::default_model_hardware::cached_gpu)
            .await
            .unwrap_or((None, None));
    let gpu_shared_memory = crate::default_model_hardware::gpu_uses_shared_memory(
        gpu_name.as_deref(),
        gpu_dedicated,
        cfg!(all(target_os = "macos", target_arch = "aarch64")),
        crate::default_model_hardware::cached_gpu_integrated(),
    );
    let _ = app.emit(
        "probe://step",
        ProbeStep {
            step: "fit".into(),
            done: true,
        },
    );

    Ok(MachineProbe {
        memory_gb,
        memory_bytes,
        available_memory_bytes,
        gemma4_supported: cfg!(feature = "llama-engine"),
        chip,
        gpu_libs_present,
        arch,
        os_family,
        machine_label,
        weak,
        accelerator,
        gpu_name,
        gpu_shared_memory,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gb_rounds_to_nearest_gib() {
        assert_eq!(bytes_to_gb(17_179_869_184), 16); // 16 GiB
        assert_eq!(bytes_to_gb(8_589_934_592), 8); // 8 GiB
        assert_eq!(bytes_to_gb(4_294_967_296), 4); // 4 GiB
        assert_eq!(bytes_to_gb(0), 0);
        assert_eq!(bytes_to_gb(512 * 1024 * 1024), 1, "never 0 GB when memory exists");
    }

    #[test]
    fn machine_label_follows_slot_rule() {
        assert_eq!(machine_label_for("macos"), "this Mac");
        assert_eq!(machine_label_for("windows"), "this PC");
        assert_eq!(machine_label_for("linux"), "this device");
        assert_eq!(machine_label_for("other"), "this device");
    }

    #[test]
    fn weak_class_is_le_8gb() {
        assert!(is_weak(4));
        assert!(is_weak(8));
        assert!(!is_weak(16));
        assert!(!is_weak(9));
    }

    #[test]
    fn missing_cpu_brand_stays_unknown_instead_of_using_architecture() {
        assert_eq!(cpu_brand_or_unknown(None), "unknown");
        assert_eq!(cpu_brand_or_unknown(Some("  \t")), "unknown");
        assert_eq!(cpu_brand_or_unknown(Some("  Intel CPU  ")), "Intel CPU");
    }

    #[test]
    fn windows_accelerator_label_matches_the_selected_engine_backend() {
        use crate::engine::gpu_runtime::{directml_compiled, RuntimeProbe};

        let directml = RuntimeProbe {
            cuda_available: false,
            vulkan_available: false,
            directml_available: true,
        };
        let expected = if directml_compiled() {
            "directml"
        } else {
            "cpu"
        };
        assert_eq!(accelerator_for_probe("windows", true, &directml), expected);
        assert_eq!(
            windows_gpu_backend_usable(&directml),
            directml_compiled()
        );
        assert_eq!(
            accelerator_for_probe("windows", false, &RuntimeProbe::default()),
            "cpu"
        );
        assert!(!windows_gpu_backend_usable(&RuntimeProbe::default()));
        assert_eq!(
            accelerator_for_probe("other", false, &RuntimeProbe::default()),
            "unknown"
        );
    }

    #[test]
    fn probe_carries_gpu_name_for_the_ui() {
        let probe = MachineProbe {
            memory_gb: 16, memory_bytes: 16 << 30, available_memory_bytes: 8 << 30, gemma4_supported: true,
            chip: "Intel(R) Core(TM) i5-1135G7".into(), gpu_libs_present: false, arch: "x86_64".into(),
            os_family: "linux".into(), machine_label: "this device".into(), weak: false, accelerator: "cpu".into(),
            gpu_name: Some("Intel UHD Graphics".into()), gpu_shared_memory: true,
        };
        let json = serde_json::to_value(&probe).unwrap();
        assert_eq!(json["gpuName"], "Intel UHD Graphics");
        assert_eq!(json["gpuSharedMemory"], true);
        assert_eq!(json["accelerator"], "cpu");
    }

    // Honesty check: the probe reads a REAL machine, not a fixed number.
    // If this fails, the "callback-driven, no faked progress" contract is broken.
    #[test]
    fn real_memory_probe_is_nonzero() {
        let mut sys = System::new();
        sys.refresh_memory();
        assert!(sys.total_memory() > 0, "sysinfo must report real memory");
        assert!(bytes_to_gb(sys.total_memory()) >= 1);
    }

    #[test]
    fn gpu_lib_probe_matches_this_os() {
        // On the build host (macOS) Metal is present; the probe must agree with reality.
        let os = detect_os_family();
        let present = detect_gpu_libs(os);
        if os == "macos" {
            assert!(present, "Metal.framework should exist on macOS");
        }
    }

    #[test]
    fn vulkan_loader_without_device_is_not_gpu_ready() {
        if !matches!(detect_os_family(), "linux" | "windows") {
            return;
        }
        let probe = crate::engine::gpu_runtime::probe_accelerators();
        if crate::engine::gpu_runtime::vulkan_loader_present()
            && !crate::engine::gpu_runtime::vulkan_physical_device_present()
        {
            assert!(
                !detect_gpu_libs(detect_os_family()),
                "loader-only must not claim GPU readiness"
            );
            assert!(!probe.vulkan_available);
        }
    }
}

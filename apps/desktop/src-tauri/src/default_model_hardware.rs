//! Shared native capacity probe; also exercised by the portable proof harness.
use crate::disk;
use serde::Serialize;
use std::path::Path;
#[cfg(target_os = "linux")]
use std::time::Duration;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MachineCapacity {
    pub memory_bytes: u64,
    pub available_memory_bytes: u64,
    pub disk_free_bytes: u64,
    pub gpu_memory_bytes: Option<u64>,
    pub gpu_name: Option<String>,
    pub unified_memory: bool,
    pub chip: String,
    pub os: String,
    pub arch: String,
}

pub fn measure(models: &Path) -> Result<MachineCapacity, String> {
    let mut system = sysinfo::System::new();
    system.refresh_memory();
    system.refresh_cpu_all();
    let chip = system
        .cpus()
        .first()
        .map(|c| c.brand().trim().to_string())
        .unwrap_or_default();
    let unified_memory = cfg!(all(target_os = "macos", target_arch = "aarch64"));
    let (gpu_name, gpu_memory_bytes) = dedicated_gpu_memory();
    Ok(MachineCapacity {
        memory_bytes: system.total_memory(),
        available_memory_bytes: available_memory(&system),
        disk_free_bytes: disk::space_for(models)
            .map_err(|_| "Could not measure space in your models folder.")?
            .free_bytes,
        // Unified/shared RAM is never counted a second time as extra VRAM.
        gpu_memory_bytes: if unified_memory {
            None
        } else {
            gpu_memory_bytes
        },
        gpu_name,
        unified_memory,
        chip,
        os: std::env::consts::OS.into(),
        arch: std::env::consts::ARCH.into(),
    })
}

/// Adapter name, dedicated bytes and, where PCI facts exist (Linux), whether
/// the adapter is integrated graphics that draws on system RAM.
type GpuIdentity = (Option<String>, Option<u64>, Option<bool>);

static GPU_IDENTITY: std::sync::OnceLock<GpuIdentity> = std::sync::OnceLock::new();

fn gpu_identity() -> &'static GpuIdentity {
    GPU_IDENTITY.get_or_init(platform_gpu_identity)
}

#[cfg(target_os = "linux")]
fn platform_gpu_identity() -> GpuIdentity {
    linux_gpu_identity()
}

#[cfg(not(target_os = "linux"))]
fn platform_gpu_identity() -> GpuIdentity {
    let (name, bytes) = dedicated_gpu_memory();
    (name, bytes, None)
}

/// Adapter name and dedicated bytes, read once per app run. The machine probe
/// is asked often; nvidia-smi and system_profiler must not run on every probe.
pub fn cached_gpu() -> (Option<String>, Option<u64>) {
    let (name, bytes, _) = gpu_identity();
    (name.clone(), *bytes)
}

/// The PCI integrated-graphics fact for the cached adapter (Linux only; None
/// elsewhere). Call after `cached_gpu`, which does the one slow read.
pub fn cached_gpu_integrated() -> Option<bool> {
    gpu_identity().2
}

/// Integrated graphics that draws on system RAM: Apple silicon, or an
/// integrated adapter with no dedicated VRAM. With PCI facts (Linux) the
/// vendor decides, because pci.ids Intel names never say "Intel". Without
/// them (Windows DXGI names do say it) an Intel name with no VRAM counts.
/// Other vendors are not guessed.
pub fn gpu_uses_shared_memory(name: Option<&str>, dedicated: Option<u64>, unified: bool, pci_integrated: Option<bool>) -> bool {
    unified || (dedicated.is_none()
        && pci_integrated.unwrap_or_else(|| name.is_some_and(|n| n.to_ascii_lowercase().contains("intel"))))
}

/// Intel (PCI vendor 8086) graphics is integrated, except the discrete Arc
/// families (pci.ids "DG1", "DG2 [Arc A770]", "Battlemage G21 [Arc B580]").
/// A dedicated VRAM counter of 512 MiB or more still wins over this.
#[cfg(any(target_os = "linux", test))]
pub(crate) fn pci_integrated(vendor: &str, raw: &str) -> bool {
    let raw = raw.trim_start().to_ascii_lowercase();
    vendor.eq_ignore_ascii_case("8086") && !["dg1", "dg2", "battlemage", "alchemist"].iter().any(|p| raw.starts_with(p))
}

/// A short display name from a pci.ids device name. pci.ids names lead with a
/// codename and put the marketing name in brackets, and list alternatives with
/// " / ": "TigerLake-LP GT2 [Iris Xe Graphics]" becomes "Intel Iris Xe
/// Graphics", "Renoir [Radeon Vega Series / Radeon Vega Mobile Series]"
/// becomes "AMD Radeon Vega Series". The vendor is added when missing.
#[cfg(any(target_os = "linux", test))]
pub(crate) fn pci_display_name(vendor: &str, raw: &str) -> String {
    let raw = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    let bracketed = raw.strip_suffix(']').and_then(|r| r.split_once('[')).map(|(_, inner)| inner.trim());
    let name = match bracketed {
        Some(inner) if !inner.is_empty() => inner.split(" / ").next().unwrap_or(inner).trim().to_string(),
        _ => raw.clone(),
    };
    let prefix = match vendor.to_ascii_lowercase().as_str() {
        "8086" => "Intel",
        "1002" => "AMD",
        "10de" => "NVIDIA",
        _ => return name,
    };
    if name.to_ascii_lowercase().starts_with(&prefix.to_ascii_lowercase()) { name } else { format!("{prefix} {name}") }
}

/// A plain vendor name when the PCI database is not installed.
#[cfg(any(target_os = "linux", test))]
fn pci_vendor_fallback(vendor: &str, product: &str) -> String {
    match vendor.to_ascii_lowercase().as_str() {
        "8086" => "Intel graphics".to_string(),
        "1002" => "AMD graphics".to_string(),
        "10de" => "NVIDIA graphics".to_string(),
        _ => format!("GPU (PCI {vendor}:{product})"),
    }
}

#[cfg(not(target_os = "macos"))]
fn available_memory(system: &sysinfo::System) -> u64 {
    system.available_memory().min(system.total_memory())
}

#[cfg(target_os = "macos")]
fn available_memory(system: &sysinfo::System) -> u64 {
    // Match the engine's kernel accounting. sysinfo on macOS reports unused
    // pages alone, which would reject good defaults while caches are reclaimable.
    macos_available_memory()
        .unwrap_or_else(|| system.available_memory())
        .min(system.total_memory())
}

#[cfg(target_os = "macos")]
fn macos_available_memory() -> Option<u64> {
    use std::mem::{offset_of, size_of};
    extern "C" {
        fn mach_port_deallocate(
            task: libc::mach_port_t,
            name: libc::mach_port_t,
        ) -> libc::kern_return_t;
    }
    // Same HOST_VM_INFO64 snapshot as the engine pressure monitor. Release the
    // host send right after the query, including failure and older-kernel cases.
    let (stat, count, result, page_size) = unsafe {
        let mut stat = std::mem::zeroed::<libc::vm_statistics64>();
        let mut count = libc::HOST_VM_INFO64_COUNT;
        #[allow(deprecated)]
        let host = libc::mach_host_self();
        let result = libc::host_statistics64(
            host,
            libc::HOST_VM_INFO64,
            (&mut stat as *mut libc::vm_statistics64).cast(),
            &mut count,
        );
        #[allow(deprecated)]
        mach_port_deallocate(libc::mach_task_self(), host);
        (stat, count, result, libc::sysconf(libc::_SC_PAGESIZE))
    };
    let required_bytes = offset_of!(libc::vm_statistics64, speculative_count) + size_of::<u32>();
    if result != libc::KERN_SUCCESS
        || (count as usize) * size_of::<libc::integer_t>() < required_bytes
        || page_size <= 0
    {
        return None;
    }
    // free_count already includes speculative pages; do not add those twice.
    let pages = u64::from(stat.free_count)
        + u64::from(stat.inactive_count)
        + u64::from(stat.purgeable_count);
    Some(pages * page_size as u64)
}

#[cfg(target_os = "windows")]
pub(crate) fn dedicated_gpu_memory() -> (Option<String>, Option<u64>) {
    use windows::Win32::Graphics::Dxgi::{
        CreateDXGIFactory1, IDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE,
    };
    // DXGI reports dedicated bytes, rather than inferring VRAM from a GPU name.
    unsafe {
        let Ok(factory) = CreateDXGIFactory1::<IDXGIFactory1>() else {
            return (None, None);
        };
        let mut best = (None, None);
        for i in 0..16 {
            let Ok(adapter) = factory.EnumAdapters1(i) else {
                break;
            };
            let Ok(desc) = adapter.GetDesc1() else {
                continue;
            };
            if desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0 {
                continue;
            }
            let bytes = desc.DedicatedVideoMemory as u64;
            let len = desc
                .Description
                .iter()
                .position(|c| *c == 0)
                .unwrap_or(desc.Description.len());
            let name = String::from_utf16_lossy(&desc.Description[..len]);
            // Keep the adapter name even if its integrated memory cannot be
            // measured as dedicated VRAM. A carveout is not a memory budget.
            if best.0.is_none() && !name.trim().is_empty() { best.0 = Some(name.clone()); }
            if bytes >= 512 * 1024 * 1024 && bytes > best.1.unwrap_or(0) {
                best = (Some(name), Some(bytes));
            }
        }
        best
    }
}

#[cfg(target_os = "linux")]
pub(crate) fn dedicated_gpu_memory() -> (Option<String>, Option<u64>) {
    let (name, bytes, _) = linux_gpu_identity();
    (name, bytes)
}

#[cfg(target_os = "linux")]
fn linux_gpu_identity() -> GpuIdentity {
    // DRM exposes PCI identity even when integrated GPUs have no dedicated
    // VRAM counter. The PCI database is descriptive, never a capacity source.
    let ids = ["/usr/share/hwdata/pci.ids", "/usr/share/misc/pci.ids", "/usr/share/pci.ids"]
        .iter().find_map(|path| std::fs::read_to_string(path).ok());
    let mut fallback: Option<(String, bool)> = None;
    let mut dedicated = (None, 0u64);
    if let Ok(cards) = std::fs::read_dir("/sys/class/drm") {
        for card in cards.flatten() {
            let name = card.file_name().to_string_lossy().to_string();
            if !name.strip_prefix("card").is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())) { continue; }
            let device = card.path().join("device");
            let vendor = std::fs::read_to_string(device.join("vendor")).ok();
            let product = std::fs::read_to_string(device.join("device")).ok();
            let identity = vendor.as_deref().zip(product.as_deref()).map(|(v, p)| {
                let vendor = v.trim().trim_start_matches("0x");
                let product = p.trim().trim_start_matches("0x");
                match ids.as_deref().and_then(|ids| pci_device_name(ids, vendor, product)) {
                    Some(raw) => (pci_display_name(vendor, &raw), pci_integrated(vendor, &raw)),
                    None => (pci_vendor_fallback(vendor, product), pci_integrated(vendor, "")),
                }
            });
            if fallback.is_none() { fallback = identity.clone(); }
            let bytes = std::fs::read_to_string(device.join("mem_info_vram_total")).ok()
                .and_then(|value| value.trim().parse::<u64>().ok()).unwrap_or(0);
            if bytes >= 512 * 1024 * 1024 && bytes > dedicated.1 { dedicated = (identity.map(|i| i.0), bytes); }
        }
    }
    if dedicated.1 > 0 { return (dedicated.0.or(fallback.map(|f| f.0)), Some(dedicated.1), Some(false)); }
    // Nvidia's driver may not export DRM memory nodes. This local, read-only
    // driver query is bounded and never uses model-name capacity tables.
    if let Some(output) = nvidia_memory_query() {
        if output.status.success() {
            for row in String::from_utf8_lossy(&output.stdout).lines() {
                if let Some((bytes, name)) = row.split_once(',') {
                    if let Ok(mib) = bytes.trim().parse::<u64>() {
                        return (Some(name.trim().to_string()), mib.checked_mul(1024 * 1024), Some(false));
                    }
                }
            }
        }
    }
    match fallback {
        Some((name, integrated)) => (Some(name), None, Some(integrated)),
        None => (None, None, None),
    }
}

#[cfg(any(target_os = "linux", test))]
fn pci_device_name(ids: &str, vendor: &str, product: &str) -> Option<String> {
    let mut found_vendor = false;
    for line in ids.lines() {
        if line.is_empty() || line.starts_with('#') { continue; }
        if !line.starts_with(char::is_whitespace) {
            let mut fields = line.split_whitespace();
            found_vendor = fields.next().is_some_and(|id| id.eq_ignore_ascii_case(vendor));
        } else if found_vendor && line.starts_with('\t') && !line.starts_with("\t\t") {
            let mut fields = line.trim().splitn(2, char::is_whitespace);
            if fields.next().is_some_and(|id| id.eq_ignore_ascii_case(product)) {
                let name = fields.next()?.trim();
                if !name.is_empty() { return Some(name.to_string()); }
            }
        }
    }
    None
}

#[cfg(target_os = "linux")]
fn nvidia_memory_query() -> Option<std::process::Output> {
    use std::process::{Command, Stdio};
    let mut child = Command::new("nvidia-smi")
        .args([
            "--query-gpu=memory.total,name",
            "--format=csv,noheader,nounits",
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let started = std::time::Instant::now();
    loop {
        if child.try_wait().ok()?.is_some() {
            return child.wait_with_output().ok();
        }
        if started.elapsed() > Duration::from_secs(2) {
            let _ = child.kill();
            let _ = child.wait();
            return None;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
}

#[cfg(target_os = "macos")]
pub(crate) fn dedicated_gpu_memory() -> (Option<String>, Option<u64>) {
    use std::process::{Command, Stdio};
    let Ok(mut child) = Command::new("/usr/sbin/system_profiler")
        .args(["SPDisplaysDataType", "-json"])
        .stdout(Stdio::piped()).stderr(Stdio::null()).spawn() else { return (None, None) };
    let started = std::time::Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if started.elapsed() < std::time::Duration::from_secs(2) =>
                std::thread::sleep(std::time::Duration::from_millis(25)),
            _ => { let _ = child.kill(); let _ = child.wait(); return (None, None); }
        }
    }
    let Ok(output) = child.wait_with_output() else { return (None, None) };
    if !output.status.success() { return (None, None); }
    let Ok(value) = serde_json::from_slice::<serde_json::Value>(&output.stdout) else { return (None, None) };
    let Some(first) = value.get("SPDisplaysDataType").and_then(|v| v.as_array()).and_then(|v| v.first()) else { return (None, None) };
    let name = first.get("sppci_model").or_else(|| first.get("_name"))
        .and_then(|v| v.as_str()).map(str::trim).filter(|v| !v.is_empty()).map(str::to_owned);
    // Apple Silicon shares system RAM; other Mac GPUs may report dedicated VRAM.
    let bytes = if cfg!(target_arch = "aarch64") { None } else {
        first.get("spdisplays_vram").and_then(|v| v.as_str()).and_then(parse_reported_vram)
    };
    (name, bytes)
}

#[cfg(target_os = "macos")]
fn parse_reported_vram(value: &str) -> Option<u64> {
    let mut parts = value.split_whitespace();
    let amount = parts.next()?.replace(',', "").parse::<u64>().ok()?;
    let unit = parts.next()?;
    if parts.next().is_some() { return None; }
    amount.checked_mul(match unit { "MB" => 1024 * 1024, "GB" => 1024 * 1024 * 1024, _ => return None })
}

#[cfg(not(any(target_os = "windows", target_os = "linux", target_os = "macos")))]
pub(crate) fn dedicated_gpu_memory() -> (Option<String>, Option<u64>) {
    (None, None)
}

#[cfg(all(test, target_os = "macos"))]
mod mac_gpu_tests {
    use super::parse_reported_vram;
    #[test]
    fn parses_reported_vram_without_guessing() {
        assert_eq!(parse_reported_vram("8 GB"), Some(8 * 1024 * 1024 * 1024));
        assert_eq!(parse_reported_vram("1,024 MB"), Some(1024 * 1024 * 1024));
        assert_eq!(parse_reported_vram("dynamic"), None);
        assert_eq!(parse_reported_vram("8 bananas"), None);
    }
}

#[cfg(test)]
mod pci_tests {
    use super::pci_device_name;
    #[test]
    fn reads_only_the_matching_pci_device_and_never_invents_a_name() {
        let ids = "8086  Intel Corporation\n\ta7a1  Integrated Graphics\n\t\t1234  subsystem\n1002  AMD\n\ta7a1  Other GPU\n";
        assert_eq!(pci_device_name(ids, "8086", "a7a1").as_deref(), Some("Integrated Graphics"));
        assert_eq!(pci_device_name(ids, "1002", "a7a1").as_deref(), Some("Other GPU"));
        assert_eq!(pci_device_name(ids, "8086", "ffff"), None);
    }

    // D-reco-gpu-updates: without pci.ids the tester would see "GPU (PCI 8086:9a49)".
    #[test]
    fn missing_pci_database_names_the_vendor_only() {
        use super::pci_vendor_fallback;
        assert_eq!(pci_vendor_fallback("8086", "9a49"), "Intel graphics");
        assert_eq!(pci_vendor_fallback("1002", "1638"), "AMD graphics");
        assert_eq!(pci_vendor_fallback("10DE", "2860"), "NVIDIA graphics");
        assert_eq!(pci_vendor_fallback("1af4", "1050"), "GPU (PCI 1af4:1050)");
    }

    #[test]
    fn shared_memory_only_for_unified_or_intel_without_dedicated_vram() {
        use super::gpu_uses_shared_memory;
        assert!(gpu_uses_shared_memory(Some("Intel UHD Graphics"), None, false, None));
        assert!(gpu_uses_shared_memory(Some("Intel graphics"), None, false, None));
        assert!(gpu_uses_shared_memory(Some("Apple M4"), None, true, None));
        assert!(!gpu_uses_shared_memory(Some("Intel Arc A770"), Some(16 << 30), false, None));
        assert!(!gpu_uses_shared_memory(Some("NVIDIA graphics"), None, false, None));
        assert!(!gpu_uses_shared_memory(None, None, false, None));
    }

    // G-review-r1 P2-1: real pci.ids device names (hwdata on Ubuntu and Fedora).
    #[test]
    fn linux_pci_names_read_as_marketing_names() {
        use super::pci_display_name;
        assert_eq!(pci_display_name("8086", "TigerLake-LP GT2 [Iris Xe Graphics]"), "Intel Iris Xe Graphics");
        assert_eq!(pci_display_name("8086", "Alder Lake-P GT2 [Iris Xe Graphics]"), "Intel Iris Xe Graphics");
        assert_eq!(pci_display_name("8086", "AlderLake-S GT1 [UHD Graphics 770]"), "Intel UHD Graphics 770");
        assert_eq!(pci_display_name("8086", "CometLake-U GT2 [UHD Graphics]"), "Intel UHD Graphics");
        assert_eq!(pci_display_name("8086", "Meteor Lake-P [Intel Arc Graphics]"), "Intel Arc Graphics");
        assert_eq!(pci_display_name("8086", "AlderLake-S GT1"), "Intel AlderLake-S GT1");
        assert_eq!(pci_display_name("1002", "Renoir [Radeon Vega Series / Radeon Vega Mobile Series]"), "AMD Radeon Vega Series");
        assert_eq!(pci_display_name("1002", "Navi 31 [Radeon RX 7900 XT/7900 XTX]"), "AMD Radeon RX 7900 XT/7900 XTX");
        assert_eq!(pci_display_name("10de", "AD107M [GeForce RTX 4060 Max-Q / Mobile]"), "NVIDIA GeForce RTX 4060 Max-Q");
        assert_eq!(pci_display_name("1af4", "Virtio 1.0 GPU"), "Virtio 1.0 GPU");
        assert_eq!(pci_display_name("8086", "[]"), "Intel []");
    }

    #[test]
    fn shared_memory_follows_the_pci_vendor_not_the_name() {
        use super::{gpu_uses_shared_memory, pci_integrated};
        // pci.ids Intel names never contain the word "Intel".
        assert!(pci_integrated("8086", "TigerLake-LP GT2 [Iris Xe Graphics]"));
        assert!(pci_integrated("8086", "Meteor Lake-P [Intel Arc Graphics]"));
        assert!(!pci_integrated("8086", "DG2 [Arc A770]"));
        assert!(!pci_integrated("8086", "Battlemage G21 [Arc B580]"));
        assert!(!pci_integrated("1002", "Renoir [Radeon Vega Series / Radeon Vega Mobile Series]"));
        assert!(!pci_integrated("10de", "AD107M [GeForce RTX 4060 Max-Q / Mobile]"));
        assert!(gpu_uses_shared_memory(Some("Intel Iris Xe Graphics"), None, false, Some(true)));
        assert!(gpu_uses_shared_memory(Some("Iris Xe Graphics"), None, false, Some(true)));
        assert!(!gpu_uses_shared_memory(Some("Intel Iris Xe Graphics"), Some(1 << 30), false, Some(true)));
        assert!(!gpu_uses_shared_memory(Some("Intel Arc A770"), None, false, Some(false)));
        // No PCI facts (Windows DXGI): the name rule stays.
        assert!(gpu_uses_shared_memory(Some("Intel UHD Graphics"), None, false, None));
    }

    #[test]
    fn gpu_identity_is_read_once_per_run() {
        let first = super::cached_gpu();
        assert_eq!(super::cached_gpu(), first);
    }
}

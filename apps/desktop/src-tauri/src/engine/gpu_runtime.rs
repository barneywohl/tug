//! GPU/CPU backend selection for llama.cpp on Windows and Linux.
//!
//! Release builds for these platforms enable `llama-vulkan`; this module picks
//! the first backend that is both compiled in and backed by a real accelerator.

use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum GpuBackendKind {
    Cuda,
    Vulkan,
    /// Windows DirectML when the build enables it and the runtime DLL is present.
    DirectMl,
    Cpu,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct RuntimeProbe {
    pub cuda_available: bool,
    pub vulkan_available: bool,
    pub directml_available: bool,
}

pub fn backend_priority() -> &'static [GpuBackendKind] {
    &[GpuBackendKind::Cuda, GpuBackendKind::Vulkan, GpuBackendKind::DirectMl, GpuBackendKind::Cpu]
}

pub fn cuda_compiled() -> bool {
    cfg!(feature = "llama-cuda")
}

pub fn vulkan_compiled() -> bool {
    cfg!(feature = "llama-vulkan")
}

pub fn directml_compiled() -> bool {
    cfg!(feature = "llama-directml")
}

/// First backend that is compiled and passes the probe. Always ends at CPU.
pub fn select_runtime_backend(probe: &RuntimeProbe) -> GpuBackendKind {
    for kind in backend_priority() {
        match kind {
            GpuBackendKind::Cuda if cuda_compiled() && probe.cuda_available => return GpuBackendKind::Cuda,
            GpuBackendKind::Vulkan if vulkan_compiled() && probe.vulkan_available => {
                return GpuBackendKind::Vulkan;
            }
            GpuBackendKind::DirectMl if directml_compiled() && probe.directml_available => {
                return GpuBackendKind::DirectMl;
            }
            GpuBackendKind::Cpu => return GpuBackendKind::Cpu,
            _ => {}
        }
    }
    GpuBackendKind::Cpu
}

pub fn backend_label(kind: GpuBackendKind) -> &'static str {
    match kind {
        GpuBackendKind::Cuda => "cuda",
        GpuBackendKind::Vulkan => "vulkan",
        GpuBackendKind::DirectMl => "directml",
        GpuBackendKind::Cpu => "cpu",
    }
}

/// Whether DirectML.dll is installed (independent of llama.cpp build flags).
pub fn directml_runtime_present() -> bool {
    #[cfg(target_os = "windows")]
    {
        let root = std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".to_string());
        return std::path::Path::new(&root)
            .join("System32")
            .join("DirectML.dll")
            .exists();
    }
    #[cfg(not(target_os = "windows"))]
    {
        false
    }
}

/// Whether the OS Vulkan loader library is installed (not sufficient for inference).
pub fn vulkan_loader_present() -> bool {
    #[cfg(target_os = "windows")]
    {
        let root = std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".to_string());
        return std::path::Path::new(&root)
            .join("System32")
            .join("vulkan-1.dll")
            .exists();
    }
    #[cfg(target_os = "linux")]
    {
        return [
            "/usr/lib/x86_64-linux-gnu/libvulkan.so.1",
            "/usr/lib/libvulkan.so.1",
            "/usr/lib64/libvulkan.so.1",
        ]
        .iter()
        .any(|p| std::path::Path::new(p).exists());
    }
    #[cfg(not(any(target_os = "windows", target_os = "linux")))]
    {
        false
    }
}

/// True when Vulkan can enumerate at least one non-CPU physical device.
pub fn vulkan_physical_device_present() -> bool {
    #[cfg(feature = "llama-vulkan")]
    {
        vulkan_physical_device_present_impl()
    }
    #[cfg(not(feature = "llama-vulkan"))]
    {
        false
    }
}

#[cfg(feature = "llama-vulkan")]
fn vulkan_physical_device_present_impl() -> bool {
    use ash::{vk, Entry};
    unsafe {
        let entry = match Entry::load() {
            Ok(entry) => entry,
            Err(_) => return false,
        };
        let app = vk::ApplicationInfo::default().api_version(vk::API_VERSION_1_0);
        let create = vk::InstanceCreateInfo::default().application_info(&app);
        let instance = match entry.create_instance(&create, None) {
            Ok(instance) => instance,
            Err(_) => return false,
        };
        let devices = instance.enumerate_physical_devices().unwrap_or_default();
        let usable = devices
            .iter()
            .any(|device| vulkan_device_usable_for_offload(&instance, *device));
        instance.destroy_instance(None);
        usable
    }
}

#[cfg(feature = "llama-vulkan")]
unsafe fn vulkan_device_usable_for_offload(
    instance: &ash::Instance,
    device: ash::vk::PhysicalDevice,
) -> bool {
    let properties = instance.get_physical_device_properties(device);
    vulkan_device_type_usable(classify_vulkan_device_type(properties.device_type))
}

/// Exported for unit tests — llama.cpp never offloads to the CPU Vulkan device type.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VulkanDeviceClass {
    Other,
    IntegratedGpu,
    DiscreteGpu,
    VirtualGpu,
    Cpu,
}

pub fn vulkan_device_type_usable(class: VulkanDeviceClass) -> bool {
    !matches!(class, VulkanDeviceClass::Cpu | VulkanDeviceClass::Other)
}

#[cfg(feature = "llama-vulkan")]
fn classify_vulkan_device_type(device_type: ash::vk::PhysicalDeviceType) -> VulkanDeviceClass {
    use ash::vk::PhysicalDeviceType;
    match device_type {
        PhysicalDeviceType::INTEGRATED_GPU => VulkanDeviceClass::IntegratedGpu,
        PhysicalDeviceType::DISCRETE_GPU => VulkanDeviceClass::DiscreteGpu,
        PhysicalDeviceType::VIRTUAL_GPU => VulkanDeviceClass::VirtualGpu,
        PhysicalDeviceType::CPU => VulkanDeviceClass::Cpu,
        _ => VulkanDeviceClass::Other,
    }
}

#[cfg(target_os = "windows")]
pub fn probe_accelerators() -> RuntimeProbe {
    let root = std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".to_string());
    let sys32 = std::path::Path::new(&root).join("System32");
    let cuda = sys32.join("nvcuda.dll").exists();
    let vulkan = vulkan_physical_device_present();
    let directml = directml_runtime_present();
    RuntimeProbe {
        cuda_available: cuda,
        vulkan_available: vulkan,
        directml_available: directml,
    }
}

#[cfg(target_os = "linux")]
pub fn probe_accelerators() -> RuntimeProbe {
    let cuda = std::path::Path::new("/proc/driver/nvidia/version").exists()
        || std::path::Path::new("/dev/nvidia0").exists();
    let vulkan = vulkan_physical_device_present();
    RuntimeProbe {
        cuda_available: cuda,
        vulkan_available: vulkan,
        directml_available: false,
    }
}

#[cfg(target_os = "macos")]
pub fn probe_accelerators() -> RuntimeProbe {
    RuntimeProbe {
        cuda_available: false,
        vulkan_available: false,
        directml_available: false,
    }
}

#[cfg(not(any(target_os = "windows", target_os = "linux", target_os = "macos")))]
pub fn probe_accelerators() -> RuntimeProbe {
    RuntimeProbe::default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cpu_is_the_fallback_when_nothing_is_compiled() {
        let probe = RuntimeProbe {
            cuda_available: true,
            vulkan_available: true,
            directml_available: true,
        };
        assert_eq!(select_runtime_backend(&probe), GpuBackendKind::Cpu);
    }

    #[test]
    fn vulkan_is_selected_on_intel_class_machines_when_compiled() {
        let probe = RuntimeProbe {
            cuda_available: false,
            vulkan_available: true,
            directml_available: false,
        };
        if vulkan_compiled() {
            assert_eq!(select_runtime_backend(&probe), GpuBackendKind::Vulkan);
        }
    }

    #[test]
    fn priority_respects_compiled_features() {
        let probe = RuntimeProbe {
            cuda_available: true,
            vulkan_available: true,
            directml_available: true,
        };
        if cuda_compiled() {
            assert_eq!(select_runtime_backend(&probe), GpuBackendKind::Cuda);
        } else if vulkan_compiled() {
            assert_eq!(select_runtime_backend(&probe), GpuBackendKind::Vulkan);
        } else {
            assert_eq!(select_runtime_backend(&probe), GpuBackendKind::Cpu);
        }
    }

    #[test]
    fn loader_alone_does_not_count_as_vulkan_available() {
        let probe = probe_accelerators();
        if vulkan_loader_present() && !vulkan_physical_device_present() {
            assert!(!probe.vulkan_available);
        }
    }

    #[test]
    fn cpu_vulkan_device_type_is_not_usable() {
        assert!(!vulkan_device_type_usable(VulkanDeviceClass::Cpu));
        assert!(vulkan_device_type_usable(VulkanDeviceClass::IntegratedGpu));
        assert!(vulkan_device_type_usable(VulkanDeviceClass::DiscreteGpu));
    }

    #[test]
    fn directml_is_after_vulkan_and_before_cpu_when_compiled() {
        let probe = RuntimeProbe {
            cuda_available: false,
            vulkan_available: false,
            directml_available: true,
        };
        if directml_compiled() {
            assert_eq!(select_runtime_backend(&probe), GpuBackendKind::DirectMl);
        } else {
            assert_eq!(select_runtime_backend(&probe), GpuBackendKind::Cpu);
        }
    }

    #[test]
    fn cuda_still_wins_when_everything_is_available() {
        let probe = RuntimeProbe {
            cuda_available: true,
            vulkan_available: true,
            directml_available: true,
        };
        if cuda_compiled() {
            assert_eq!(select_runtime_backend(&probe), GpuBackendKind::Cuda);
        }
    }
}

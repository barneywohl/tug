//! Journaled /api/agents/find-model chat recommendation for this machine.

use crate::catalog;
use crate::egress::EgressKind;
use crate::net::Net;
use crate::probe::{bytes_to_gb, detect_accelerator, detect_gpu_libs, detect_os_family, machine_label_for};
use serde::Serialize;
use std::time::Duration;
use sysinfo::System;
use tauri::State;

use crate::commands::AppState;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MachineFacts {
    pub memory_gb: u32,
    pub memory_bytes: u64,
    pub chip: String,
    pub gpu_libs_present: bool,
    pub arch: String,
    pub os_family: String,
    pub machine_label: String,
    pub accelerator: String,
    /// Graphics adapter name from the shared hardware probe; the CPU brand never names the GPU.
    pub gpu_name: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HardwareRecommendationResponse {
    pub facts: MachineFacts,
    pub hardware_query: String,
    pub url: String,
    pub document: serde_json::Value,
}

pub fn measure_machine_facts() -> MachineFacts {
    let os_family = detect_os_family().to_string();
    let arch = std::env::consts::ARCH.to_string();
    let machine_label = machine_label_for(&os_family);
    let mut sys = System::new();
    sys.refresh_memory();
    let memory_bytes = sys.total_memory();
    let memory_gb = bytes_to_gb(memory_bytes);
    sys.refresh_cpu_all();
    let chip = sys
        .cpus()
        .first()
        .map(|c| c.brand().trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| arch.clone());
    let gpu_libs_present = detect_gpu_libs(&os_family);
    let accelerator = detect_accelerator(&os_family, gpu_libs_present);
    MachineFacts {
        memory_gb,
        memory_bytes,
        chip,
        gpu_libs_present,
        arch,
        os_family,
        machine_label,
        accelerator,
        gpu_name: crate::default_model_hardware::cached_gpu().0,
    }
}

pub fn hardware_query(facts: &MachineFacts) -> Option<String> {
    let os_family = facts.os_family.as_str();
    let memory_gb = facts.memory_gb;
    let chip = facts.chip.to_lowercase();
    let accelerator = facts.accelerator.as_str();
    let gpu = facts.gpu_libs_present;
    let gpu_name = facts.gpu_name.as_deref().unwrap_or("").to_lowercase();
    if let Some(idx) = gpu_name.find("rtx") {
        let tail = gpu_name[idx..].chars().filter(|c| c.is_ascii_digit()).collect::<String>();
        if tail.len() >= 4 {
            let model = tail[..4].parse::<u32>().ok();
            let vram = model.and_then(|m| match m {
                4090 => Some(24),
                4080 => Some(16),
                4070 => Some(12),
                4060 => Some(8),
                3090 => Some(24),
                3080 => Some(10),
                3070 => Some(8),
                3060 => Some(12),
                _ => None,
            });
            if let (Some(model), Some(vram)) = (model, vram) {
                return Some(format!("rtx{model}-{vram}"));
            }
        }
    }
    if os_family == "macos" && chip.contains("apple m") && gpu {
        return Some(format!("apple {}gb", memory_gb));
    }
    if os_family == "macos" {
        if memory_gb <= 8 {
            return Some("8gb-laptop".into());
        }
        if memory_gb <= 16 {
            return Some("16gb-laptop".into());
        }
        return Some(format!("{}gb ram", memory_gb));
    }
    if (accelerator == "cuda" || accelerator == "vulkan" || accelerator == "metal") && gpu {
        if memory_gb <= 8 {
            return Some("8gb-laptop".into());
        }
        if memory_gb <= 16 {
            return Some("16gb-laptop".into());
        }
        return Some(format!("{}gb ram", memory_gb));
    }
    if memory_gb <= 8 {
        return Some("8gb-laptop".into());
    }
    if memory_gb <= 16 {
        return Some("16gb-laptop".into());
    }
    Some(format!("{}gb ram", memory_gb))
}

fn find_model_url(base: &str, hardware: &str, os_family: &str) -> Result<String, String> {
    let base = base.trim_end_matches('/');
    let mut url = reqwest::Url::parse(&format!("{base}/api/agents/find-model"))
        .map_err(|e| format!("invalid API base URL: {e}"))?;
    {
        let mut pairs = url.query_pairs_mut();
        pairs.append_pair("task", "chat");
        pairs.append_pair("hardware", hardware);
        pairs.append_pair("limit", "3");
        if matches!(os_family, "macos" | "windows" | "linux") {
            pairs.append_pair("os", os_family);
        }
    }
    Ok(url.into())
}

async fn fetch_find_model(net: &Net, url: &str, hardware: &str) -> Result<serde_json::Value, String> {
    let text = net
        .get_json_text(url, EgressKind::Catalog, hardware, Duration::from_secs(25))
        .await
        .map_err(|e| e.to_string())?;
    serde_json::from_str(&text).map_err(|e| format!("find-model response was not JSON: {e}"))
}

#[tauri::command]
pub async fn hardware_chat_recommendation(
    state: State<'_, AppState>,
) -> Result<HardwareRecommendationResponse, String> {
    crate::desktop024::require(state.prefs.read().desktop_hardware_recommendation)?;
    let facts = measure_machine_facts();
    let hardware_query = hardware_query(&facts).ok_or("Could not map this machine to a hardware profile.")?;
    let base = catalog::base_url();
    let url = find_model_url(&base, &hardware_query, &facts.os_family)?;
    let document = fetch_find_model(&state.net, &url, &hardware_query).await?;
    Ok(HardwareRecommendationResponse {
        facts,
        hardware_query,
        url,
        document,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn apple_silicon_maps_to_apple_memory_query() {
        let q = hardware_query(&MachineFacts {
            memory_gb: 16,
            memory_bytes: 16 * 1024u64.pow(3),
            chip: "Apple M4".into(),
            gpu_libs_present: true,
            arch: "aarch64".into(),
            os_family: "macos".into(),
            machine_label: "this Mac".into(),
            accelerator: "metal".into(),
            gpu_name: Some("Apple M4".into()),
        });
        assert_eq!(q.as_deref(), Some("apple 16gb"));
    }

    fn pc(chip: &str, gpu_name: Option<&str>) -> MachineFacts {
        MachineFacts {
            memory_gb: 16,
            memory_bytes: 16 * 1024u64.pow(3),
            chip: chip.into(),
            gpu_libs_present: true,
            arch: "x86_64".into(),
            os_family: "windows".into(),
            machine_label: "this PC".into(),
            accelerator: "cuda".into(),
            gpu_name: gpu_name.map(str::to_string),
        }
    }

    // D-reco-gpu-updates: the RTX profile was looked up in the CPU brand, which never names the GPU.
    #[test]
    fn rtx_profile_comes_from_the_gpu_name_not_the_cpu() {
        let q = hardware_query(&pc("Intel(R) Core(TM) i7-13700H", Some("NVIDIA GeForce RTX 4070 Laptop GPU")));
        assert_eq!(q.as_deref(), Some("rtx4070-12"));
        let integrated = hardware_query(&pc("Intel(R) Core(TM) i5-1135G7", Some("Intel UHD Graphics")));
        assert_eq!(integrated.as_deref(), Some("16gb-laptop"));
        assert_eq!(hardware_query(&pc("Intel(R) Core(TM) i5-1135G7", None)).as_deref(), Some("16gb-laptop"));
    }
}

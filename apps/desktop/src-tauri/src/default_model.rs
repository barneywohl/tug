//! Read-only Start Here intake. Capacity comes from the OS and the selected
//! model volume. Only the server chooses a model; this command downloads none.
use crate::{commands::AppState, egress::EgressKind, net::Net};
use std::{path::Path, time::Duration};

pub use crate::default_model_hardware::{measure, MachineCapacity};

pub fn recommendation_url(base: &str, machine: &MachineCapacity) -> Result<String, String> {
    let mut url = reqwest::Url::parse(&format!(
        "{}/api/agents/find-runnable",
        base.trim_end_matches('/')
    ))
    .map_err(|_| "Could not form the recommendation request.")?;
    {
        let mut q = url.query_pairs_mut();
        q.append_pair("task", "chat");
        q.append_pair("ramGb", &(machine.memory_bytes as f64 / 1e9).to_string());
        q.append_pair("memoryBytes", &machine.memory_bytes.to_string());
        q.append_pair(
            "availableMemoryBytes",
            &machine.available_memory_bytes.to_string(),
        );
        q.append_pair("diskFreeBytes", &machine.disk_free_bytes.to_string());
        if let Some(bytes) = machine.gpu_memory_bytes {
            q.append_pair("gpuMemoryBytes", &bytes.to_string());
        }
        q.append_pair(
            "unifiedMemory",
            if machine.unified_memory {
                "true"
            } else {
                "false"
            },
        );
        q.append_pair("chip", &machine.chip);
        q.append_pair("os", &machine.os);
        q.append_pair("ctx", "4096");
    }
    Ok(url.into())
}

pub async fn fetch(net: &Net, models: &Path) -> Result<serde_json::Value, String> {
    let machine = measure(models)?;
    let url = recommendation_url(&crate::catalog::base_url(), &machine)?;
    let text = net
        .get_json_text(
            &url,
            EgressKind::Catalog,
            "Start Here recommendation",
            Duration::from_secs(30),
        )
        .await
        .map_err(|_| {
            "Could not check the model recommendation. Check your connection and try again."
        })?;
    let document: serde_json::Value = serde_json::from_str(&text)
        .map_err(|_| "The model check returned an unreadable answer.")?;
    Ok(serde_json::json!({"machine": machine, "document": document}))
}

#[tauri::command]
pub async fn best_default_model(
    state: tauri::State<'_, AppState>,
) -> Result<serde_json::Value, String> {
    fetch(&state.net, &state.models_dir()).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::disk;
    #[test]
    fn native_intake_measures_ram_and_the_actual_volume() {
        let dir = tempfile::tempdir().unwrap();
        let facts = measure(&dir.path().join("models")).unwrap();
        assert!(facts.memory_bytes > 0);
        assert!(facts.available_memory_bytes <= facts.memory_bytes);
        assert!(facts.disk_free_bytes > 0);
        assert!(facts.disk_free_bytes <= disk::space_for(dir.path()).unwrap().total_bytes);
        if facts.unified_memory {
            assert!(facts.gpu_memory_bytes.is_none());
        }
    }
    #[cfg(target_os = "macos")]
    #[test]
    fn mac_intake_uses_the_same_reclaimable_ram_budget_as_the_engine() {
        let dir = tempfile::tempdir().unwrap();
        let facts = measure(dir.path()).unwrap();
        let engine = crate::engine::runtime::macos_available_memory().unwrap();
        // Two live snapshots can change under other apps. A large discrepancy
        // catches unused-pages-only accounting without making VM timing brittle.
        assert!(facts.available_memory_bytes.abs_diff(engine) < facts.memory_bytes / 10);
    }
    #[test]
    fn request_contains_raw_capacity_without_guessing_vram() {
        let facts = MachineCapacity {
            memory_bytes: 16 * 1024u64.pow(3),
            available_memory_bytes: 8 * 1024u64.pow(3),
            disk_free_bytes: 20_000_000_000,
            gpu_memory_bytes: None,
            gpu_name: None,
            unified_memory: true,
            chip: "Apple M4".into(),
            os: "macos".into(),
            arch: "aarch64".into(),
        };
        let url = reqwest::Url::parse(&recommendation_url("https://example.test", &facts).unwrap())
            .unwrap();
        let query: std::collections::HashMap<_, _> = url.query_pairs().collect();
        assert_eq!(query["memoryBytes"], "17179869184");
        assert_eq!(query["diskFreeBytes"], "20000000000");
        assert_eq!(query["unifiedMemory"], "true");
        assert!(!query.contains_key("gpuMemoryBytes"));
        assert_eq!(url.path(), "/api/agents/find-runnable");
    }
}

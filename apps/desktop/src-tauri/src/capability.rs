//! Installed runtime capabilities and hash-bound fit rows for the desktop chat
//! confirmation planner (`planDesktopChatRun` in apps/web/lib/desktop-run-plan.mjs).
//!
//! ONE fit rule: `fit.rs`. This module only measures and serializes; it never
//! infers chat from filenames or model names.

use crate::fit::{fit_for, Fit, FitClass};
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const ENGINE_CONTEXT_TOKENS: u32 = 4096;
const MANIFEST_JSON: &str = include_str!("llama-cpp-chat-architectures.json");

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct InstalledRuntime {
    pub id: String,
    pub version: String,
    pub available: bool,
    pub chat_architectures: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PlannerFit {
    pub class: String,
    pub needs_bytes: u64,
    pub machine_bytes: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PlannerFitRow {
    pub path: String,
    pub sha256: String,
    pub size_bytes: u64,
    pub context_tokens: u32,
    pub fit: PlannerFit,
}

fn manifest() -> Value {
    serde_json::from_str(MANIFEST_JSON).expect("llama-cpp-chat-architectures.json is valid")
}

fn fit_class_name(class: FitClass) -> &'static str {
    match class {
        FitClass::Fits => "fits",
        FitClass::Tight => "tight",
        FitClass::Streams => "streams",
        FitClass::Cluster => "cluster",
        FitClass::TooBig => "tooBig",
        FitClass::Unknown => "unknown",
    }
}

fn planner_fit(fit: Fit) -> PlannerFit {
    PlannerFit {
        class: fit_class_name(fit.class).to_string(),
        needs_bytes: fit.needs_bytes.unwrap_or(0),
        machine_bytes: fit.machine_bytes,
    }
}

/// The llama.cpp runtime this binary embeds (or an honest unavailable stub).
pub fn installed_runtime() -> InstalledRuntime {
    let m = manifest();
    let id = m.get("runtimeId").and_then(Value::as_str).unwrap_or("llama.cpp").to_string();
    let version = m
        .get("bindingVersion")
        .and_then(Value::as_str)
        .unwrap_or("llama-cpp-2-unknown")
        .to_string();
    let chat_architectures = m
        .get("chatArchitectures")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(|x| x.as_str().map(|s| s.to_string())).collect())
        .unwrap_or_default();
    #[cfg(feature = "llama-engine")]
    let available = true;
    #[cfg(not(feature = "llama-engine"))]
    let available = false;
    InstalledRuntime {
        id,
        version,
        available,
        chat_architectures,
    }
}

fn digest_sha256(value: Option<&str>) -> Option<String> {
    let hex = value.unwrap_or("").to_lowercase();
    if hex.len() == 64 && hex.chars().all(|c| c.is_ascii_hexdigit()) {
        Some(hex)
    } else {
        None
    }
}

/// Fresh fit rows for every GGUF file in a download-plan document.
pub fn fit_rows_for_plan(plan: &Value, context_tokens: u32) -> Vec<PlannerFitRow> {
    let machine = crate::fit::machine_memory_bytes();
    let files = plan.get("files").and_then(Value::as_array);
    let Some(files) = files else {
        return Vec::new();
    };
    let mut rows = Vec::new();
    for file in files {
        let path = file.get("path").and_then(Value::as_str).unwrap_or("");
        let format = file.get("format").and_then(Value::as_str).unwrap_or("");
        if path.is_empty() || !format.eq_ignore_ascii_case("gguf") {
            continue;
        }
        let sha = digest_sha256(file.get("sha256").and_then(Value::as_str));
        let size_bytes = file.get("sizeBytes").and_then(Value::as_u64).unwrap_or(0);
        let Some(sha256) = sha else { continue };
        if size_bytes == 0 {
            continue;
        }
        let fit = fit_for(Some(size_bytes), machine);
        rows.push(PlannerFitRow {
            path: path.to_string(),
            sha256,
            size_bytes,
            context_tokens,
            fit: planner_fit(fit),
        });
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runtime_manifest_includes_qwen2() {
        let rt = installed_runtime();
        assert_eq!(rt.id, "llama.cpp");
        assert!(!rt.version.is_empty());
        assert!(rt.chat_architectures.iter().any(|a| a == "qwen2"));
    }

    #[test]
    fn runtime_manifest_matches_the_locked_binding() {
        let lock = include_str!("../Cargo.lock").replace("\r\n", "\n");
        assert!(lock.contains("name = \"llama-cpp-2\"\nversion = \"0.1.157\""));
        assert_eq!(installed_runtime().version, "llama-cpp-2-0.1.157");
    }

    #[test]
    fn fit_rows_bind_path_sha_and_context() {
        let plan = serde_json::json!({
            "files": [{
                "path": "model-Q4_K_M.gguf",
                "format": "gguf",
                "sizeBytes": 1_000_000_000u64,
                "sha256": "a".repeat(64),
            }]
        });
        let rows = fit_rows_for_plan(&plan, ENGINE_CONTEXT_TOKENS);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].context_tokens, ENGINE_CONTEXT_TOKENS);
        assert_eq!(rows[0].path, "model-Q4_K_M.gguf");
        assert!(rows[0].fit.needs_bytes > 0);
    }
}

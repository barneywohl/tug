//! Automatic selection is evidence-bound. An architecture name, suffix or
//! community conversion alone is never a qualification.
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::path::Path;

const EVIDENCE: &str = include_str!("../../../../../packages/mlx-runtime/qualified-models.json");
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct File {
    pub relative_path: String,
    pub sha256: String,
    pub size_bytes: u64,
    pub url: String,
}
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Row {
    pub key: String,
    pub label: String,
    pub artifact_id: String,
    pub gguf_repo: String,
    pub gguf_file: String,
    pub gguf_sha256: String,
    pub gguf_size_bytes: u64,
    pub mlx_repo: String,
    pub revision: String,
    pub manifest_sha256: String,
    pub manifest_json: String,
    pub primary_weight: String,
    pub files: Vec<File>,
    pub qualified: bool,
    pub comparison_complete: bool,
    pub faster: bool,
    pub mlx_tps: f64,
    pub gguf_tps: f64,
    pub mlx_ttft_seconds: f64,
    pub gguf_ttft_seconds: f64,
}
fn runtime_binding() -> Value {
    let pin: Value = serde_json::from_str(include_str!("../../../../../packages/mlx-runtime/runtime-pin.json")).unwrap_or(Value::Null);
    json!({
        "schema": "hugging-bay.mlx-qualification.v1",
        "sidecarSha256": hex::encode(Sha256::digest(include_bytes!("../../../../../packages/mlx-runtime/sidecar.py"))),
        "mlxAdapterSha256": hex::encode(Sha256::digest(include_bytes!("mlx.rs"))),
        "ggufAdapterSha256": hex::encode(Sha256::digest(include_bytes!("llama.rs"))),
        "requirementsSha256": hex::encode(Sha256::digest(include_bytes!("../../../../../packages/mlx-runtime/requirements.lock"))),
        "pythonVersion": pin["python"], "runtimePackages": pin["packages"]
    })
}
fn bound_rows(value: &Value) -> Vec<Row> {
    if !runtime_binding().as_object().unwrap().iter().all(|(key, expected)| value.get(key) == Some(expected)) {
        return Vec::new();
    }
    serde_json::from_value(value["rows"].clone()).unwrap_or_default()
}
pub fn rows() -> Vec<Row> {
    let value: Value = serde_json::from_str(EVIDENCE).unwrap_or(Value::Null);
    bound_rows(&value)
}
pub fn row_for(repo: &str) -> Option<Row> { rows().into_iter().find(|r| r.mlx_repo == repo || r.gguf_repo == repo) }

pub fn hardware_qualified(apple_silicon: bool, chip: &str, memory: u64) -> bool {
    // The measurements establish this machine class. Do not extrapolate speed
    // to an unmeasured M1/Intel/8 GB device and label it a qualification.
    apple_silicon && chip.trim() == "Apple M4" && memory == 16 * 1024u64.pow(3)
}
pub fn host_qualified() -> bool {
    let chip = std::process::Command::new("/usr/sbin/sysctl").args(["-n", "machdep.cpu.brand_string"])
        .output().ok().map(|r| String::from_utf8_lossy(&r.stdout).trim().to_string()).unwrap_or_default();
    hardware_qualified(cfg!(all(target_os="macos", target_arch="aarch64")), &chip, crate::fit::machine_memory_bytes())
}
fn download_plan(row: &Row, memory: u64) -> Value {
    let size = row.files.iter().map(|f| f.size_bytes).sum::<u64>();
    json!({"schemaVersion":"hugging-bay.desktop-run-plan.v1","status":"ready_to_download","reason":"qualified-native-mlx-snapshot",
        "selection":{"artifactId":row.artifact_id,"repo":row.mlx_repo,"runtime":{"id":"mlx-lm","version":"0.32.0"},
            "path":row.primary_weight,"sha256":row.manifest_sha256,"revision":row.revision,"sizeBytes":size,"contextTokens":4096,
            "fit":crate::fit::fit_for(Some(size),memory)}})
}
pub fn choose(data: &Path, enabled: bool, repo: &str) -> Value {
    let mut value = choose_on_this_os(data, enabled, repo);
    // MLX is Mac-only. Windows/Linux always run GGUF, so an MLX-vs-GGUF note is noise there.
    if !cfg!(target_os = "macos") { value["explanation"] = json!(""); }
    value
}
fn choose_on_this_os(data: &Path, enabled: bool, repo: &str) -> Value {
    let fallback = |reason: &str| json!({"runtime":"gguf","explanation":reason});
    let Some(row) = row_for(repo) else { return fallback("GGUF: this model has no qualified MLX comparison."); };
    let proof = if row.comparison_complete { json!({"repo":row.gguf_repo,"file":row.gguf_file,"sha256":row.gguf_sha256,"sizeBytes":row.gguf_size_bytes}) } else { Value::Null };
    let fallback = |reason: &str| json!({"runtime":"gguf","explanation":reason,"textChatProof":proof});
    if !enabled { return fallback("GGUF: automatic MLX selection is off."); }
    if !row.qualified { return fallback("GGUF: this MLX build did not pass the three-turn check."); }
    if !row.comparison_complete { return fallback("GGUF: no completed safe speed comparison qualifies MLX."); }
    if !row.faster { return fallback("GGUF: the measured MLX speed gain did not meet the selection margin."); }
    let size = row.files.iter().map(|f| f.size_bytes).sum::<u64>();
    if crate::fit::fit_for(Some(size), crate::fit::machine_memory_bytes()).class != crate::fit::FitClass::Fits {
        return fallback("GGUF: the qualified MLX snapshot does not fit the memory budget.");
    }
    if !host_qualified() { return fallback("GGUF: MLX speed is not qualified for this computer yet."); }
    // A missing runtime is downloaded on demand (hash-verified) when the MLX model is prepared.
    if super::selection::availability(data)["available"] != true && !crate::mlx_runtime::downloadable() { return fallback("GGUF: the verified MLX runtime is unavailable."); }
    json!({"runtime":"mlx","key":row.key,"modelId":row.artifact_id,"repo":row.mlx_repo,
        "sizeBytes":size,"sha256":row.manifest_sha256,"fit":crate::fit::fit_for(Some(size), crate::fit::machine_memory_bytes()),"textChatProof":proof,
        "authority":{"kind":"compiled-physical-qualification","public":true,"pairedRepo":row.gguf_repo},
        "plan":download_plan(&row,crate::fit::machine_memory_bytes()),
        "explanation":format!("MLX: qualified on a 16 GB M4; {:.0}% higher measured throughput than its tested GGUF build.", (row.mlx_tps / row.gguf_tps - 1.0) * 100.0)})
}
pub fn automatic_registration(row: &super::selection::Registration) -> bool {
    row_for(&row.repo).is_some_and(|r| r.faster) && qualified_registration(row)
}
pub fn qualified_registration(row: &super::selection::Registration) -> bool {
    row_for(&row.repo).is_some_and(|r| r.qualified && r.artifact_id == row.artifact_id
        && r.revision == row.revision && r.manifest_sha256 == row.manifest_sha256) && host_qualified()
}

#[cfg(test)]
mod tests {
    use super::*;
    // Synthetic binding only: these rows exercise validation and plan shape.
    // Never write this value back to the physical qualification artifact.
    fn evidence_fixture() -> Value {
        let mut value: Value = serde_json::from_str(EVIDENCE).unwrap();
        for (key, expected) in runtime_binding().as_object().unwrap() { value[key] = expected.clone(); }
        value
    }
    #[test]
    fn recorded_evidence_keeps_all_eight_pairs_and_requires_matching_runtime_sources() {
        let evidence: Value = serde_json::from_str(EVIDENCE).unwrap();
        let recorded: Vec<Row> = serde_json::from_value(evidence["rows"].clone()).unwrap();
        assert_eq!(recorded.len(), 8);
        assert!(recorded.iter().any(|r| r.qualified && r.comparison_complete && r.faster));
        for row in recorded {
            assert_eq!(hex::encode(Sha256::digest(row.manifest_json.as_bytes())), row.manifest_sha256);
            assert_eq!(row.gguf_sha256.len(), 64);
            assert!(row.gguf_size_bytes > 0);
            assert!(row.gguf_file.ends_with(".gguf"));
            assert!(row.files.iter().any(|f| f.relative_path == row.primary_weight));
        }
        let matches = runtime_binding().as_object().unwrap().iter().all(|(key, expected)| evidence.get(key) == Some(expected));
        assert_eq!(rows().len(), if matches { 8 } else { 0 }, "changed engines must reject old physical qualification");
    }
    #[test]
    fn every_runtime_binding_is_required_before_any_row_can_qualify() {
        let evidence = evidence_fixture();
        assert_eq!(bound_rows(&evidence).len(), 8);
        for key in runtime_binding().as_object().unwrap().keys() {
            let mut changed = evidence.clone();
            changed[key] = Value::Null;
            assert!(bound_rows(&changed).is_empty(), "missing {key} must fail closed");
            changed[key] = json!("unqualified-runtime");
            assert!(bound_rows(&changed).is_empty(), "changed {key} must fail closed");
        }
    }
    #[test]
    fn native_download_authority_identifies_the_complete_mlx_snapshot() {
        let row = bound_rows(&evidence_fixture()).into_iter().find(|row| row.gguf_repo == "bartowski/google_gemma-3-4b-it-GGUF").unwrap();
        let plan = download_plan(&row,16 * 1024u64.pow(3));
        assert_eq!(plan["status"],"ready_to_download");
        assert_eq!(plan["selection"]["runtime"]["id"],"mlx-lm");
        assert_eq!(plan["selection"]["repo"],row.mlx_repo);
        assert_eq!(plan["selection"]["sha256"],row.manifest_sha256);
        assert_eq!(plan["selection"]["sizeBytes"],row.files.iter().map(|f| f.size_bytes).sum::<u64>());
        assert_eq!(plan["selection"]["fit"]["class"],"fits");
    }
    #[test]
    fn qualification_is_scoped_to_the_measured_hardware() {
        assert!(hardware_qualified(true,"Apple M4",16 * 1024u64.pow(3)));
        for (apple, chip, gb) in [(false,"Apple M4",16),(true,"Apple M1",16),(true,"Apple M4",8),(true,"Apple M4 Pro",24)] {
            assert!(!hardware_qualified(apple,chip,gb * 1024u64.pow(3)));
        }
    }
    #[test]
    fn no_runtime_or_no_evidence_means_gguf() {
        let data = tempfile::tempdir().unwrap();
        assert_eq!(choose(data.path(),true,"unknown/model")["runtime"],"gguf");
        assert_eq!(choose(data.path(),false,"mlx-community/Qwen3-0.6B-4bit")["runtime"],"gguf");
    }
}

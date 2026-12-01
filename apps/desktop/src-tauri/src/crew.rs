//! First-run discovery. Only known application and model locations are read.
//! Does not inspect profiles, credentials, cookies, or sign-in state.
use crate::{
    commands::AppState,
    model_storage::{scan_external, ExternalCandidate, ExternalRoot},
};
use serde::Serialize;
use std::{
    io::Read,
    path::{Path, PathBuf},
};
use tauri::{Manager, State};
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CrewDiscovery {
    apps: Vec<String>,
    models: Vec<ExternalCandidate>,
}
use crate::crew_locations::app_locations;
fn discover(home: &Path, os: &str, roots: Vec<ExternalRoot>, local_app_data: Option<&Path>) -> CrewDiscovery {
    let mut apps: Vec<String> = Vec::new();
    for (id, p) in app_locations(home, os, local_app_data) {
        if p.exists() && !apps.iter().any(|s| s == id) {
            apps.push(id.into());
        }
    }
    // Ollama blobs include adapters and metadata too. Only offer actual GGUF files.
    let models = scan_external(&roots, &[])
        .into_iter()
        .filter(|f| {
            let mut magic = [0; 4];
            std::fs::File::open(&f.path)
                .and_then(|mut f| f.read_exact(&mut magic))
                .is_ok()
                && &magic == b"GGUF"
        })
        .collect();
    CrewDiscovery { apps, models }
}
#[tauri::command]
pub async fn crew_discover(
    app: tauri::AppHandle,
    _state: State<'_, AppState>,
) -> Result<CrewDiscovery, String> {
    let home = app.path().home_dir().map_err(|e| e.to_string())?;
    let local_app_data = std::env::var_os("LOCALAPPDATA").filter(|p| !p.is_empty()).map(PathBuf::from);
    tokio::task::spawn_blocking(move || {
        discover(
            &home,
            std::env::consts::OS,
            crate::model_storage::external_roots(),
            local_app_data.as_deref(),
        )
    })
    .await
    .map_err(|e| e.to_string())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn detects_apps_and_only_gguf_models_without_reading_profiles() {
        let h = tempfile::tempdir().unwrap();
        let app = h.path().join("Applications/Claude.app");
        std::fs::create_dir_all(app).unwrap();
        let root = h.path().join(".ollama/models/blobs");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("actual.gguf"), b"GGUFtest").unwrap();
        std::fs::write(root.join("not-model.gguf"), b"password cookie").unwrap();
        let d = discover(
            h.path(),
            "macos",
            vec![ExternalRoot {
                label: "Ollama".into(),
                path: root.to_string_lossy().into(),
                exists: true,
            }],
            None,
        );
        assert!(d.apps.contains(&"claude".into()));
        assert_eq!(d.models.len(), 1);
        assert!(d.models[0].path.ends_with("actual.gguf"));
    }
    #[test]
    fn missing_locations_are_empty() {
        let h = tempfile::tempdir().unwrap();
        let d = discover(h.path(), "windows", vec![], None);
        assert!(d.apps.is_empty());
        assert!(d.models.is_empty());
    }
    #[test]
    fn windows_uses_local_app_data_and_linux_does_not_call_the_cli_desktop() {
        let home = tempfile::tempdir().unwrap();
        let local = tempfile::tempdir().unwrap();
        std::fs::create_dir(local.path().join("AnthropicClaude")).unwrap();
        assert!(discover(home.path(), "windows", vec![], Some(local.path())).apps.contains(&"claude".into()));
        let paths = app_locations(home.path(), "linux", None);
        assert!(!paths.iter().any(|(id, p)| *id == "claude" && p.file_name().is_some_and(|p| p == "claude")));
        assert!(paths.iter().any(|(id, p)| *id == "claude" && p.extension().is_some_and(|p| p == "desktop")));
    }
}

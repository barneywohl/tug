//! OS URL delivery. Only catalog identities are accepted, never remote URLs.
use crate::open_file;
use serde::Serialize;
use std::collections::{BTreeMap, HashSet};
use std::sync::Mutex;
use tauri::{AppHandle, Emitter, Manager, State, Url};

const MAX_ARTIFACT_ID: usize = 200;
const MAX_REPO_PART: usize = 96;
const MAX_REPO_NAME: usize = 200;
const MAX_PATH: usize = 512;
const MAX_FILES: usize = 32;
const MAX_FILES_PARAM: usize = 8192;
const MAX_VARIANT: usize = 96;
const MAX_QUERY_KEYS: usize = 9;
const MAX_URL: usize = 16384;

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelLinkFile {
    pub path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size_bytes: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelLink {
    #[serde(skip_serializing_if = "is_false")]
    pub auto_start: bool,
    pub model: String,
    pub repo: String,
    pub file: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size_bytes: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub variant: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub runtime: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<ModelLinkFile>,
}

fn is_false(value: &bool) -> bool { !value }

fn identifier(s: &str, max: usize) -> bool {
    !s.is_empty()
        && s.len() <= max
        && s.as_bytes()[0].is_ascii_alphanumeric()
        && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

fn digest(s: &str) -> Option<String> {
    if s.len() != 64 || !s.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    Some(s.to_ascii_lowercase())
}

fn path_chars_ok(path: &str) -> bool {
    path.len() <= MAX_PATH
        && path.bytes().all(|b| b.is_ascii_alphanumeric() || b"_./ -".contains(&b))
        && path.split('/').all(|s| !s.is_empty() && s != "." && s != "..")
}

fn is_gguf(path: &str) -> bool {
    path.to_ascii_lowercase().ends_with(".gguf")
}

fn is_mlx_sidecar(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    lower.ends_with(".npz")
        || lower.ends_with(".safetensors")
        || lower.ends_with(".json")
        || lower.ends_with(".model")
        || lower.ends_with(".txt")
        || lower.ends_with(".spm")
}

fn path_allowed(path: &str, runtime: Option<&str>) -> bool {
    if !path_chars_ok(path) {
        return false;
    }
    if path.contains("://") {
        return false;
    }
    match runtime {
        Some("gguf") => is_gguf(path),
        Some("mlx") => is_gguf(path) || is_mlx_sidecar(path),
        _ => is_gguf(path),
    }
}

fn parse_size(value: &str) -> Option<u64> {
    if value.is_empty() || value.len() > 20 || !value.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let n = value.parse::<u64>().ok()?;
    if n == 0 || n > crate::download::MAX_DOWNLOAD_BYTES {
        return None;
    }
    Some(n)
}

fn collect_query(url: &Url) -> Option<BTreeMap<String, Vec<String>>> {
    let mut map: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (key, value) in url.query_pairs() {
        if key.is_empty() || key.len() > 32 {
            return None;
        }
        if !key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
            return None;
        }
        map.entry(key.into_owned()).or_default().push(value.into_owned());
    }
    if map.len() > MAX_QUERY_KEYS {
        return None;
    }
    Some(map)
}

fn split_csv_paths(raw: &str) -> Option<Vec<String>> {
    if raw.is_empty() || raw.len() > MAX_FILES_PARAM {
        return None;
    }
    let parts: Vec<String> = raw.split(',').map(str::to_string).collect();
    if parts.is_empty() || parts.len() > MAX_FILES {
        return None;
    }
    Some(parts)
}

fn split_csv_digests(raw: &str, count: usize) -> Option<Vec<String>> {
    if raw.is_empty() || raw.len() > MAX_FILES_PARAM {
        return None;
    }
    let parts: Vec<String> = raw
        .split(',')
        .map(str::to_string)
        .collect();
    if parts.len() != count {
        return None;
    }
    let mut out = Vec::with_capacity(count);
    for part in parts {
        out.push(digest(&part)?);
    }
    Some(out)
}

pub fn parse(url: &Url) -> Option<ModelLink> {
    if url.as_str().len() > MAX_URL
        || !matches!(url.scheme(), "hbay" | "huggingbay")
        || url.host_str() != Some("chat")
        || !url.username().is_empty()
        || url.password().is_some()
        || url.port().is_some()
        || url.fragment().is_some()
    {
        return None;
    }
    let model = url.path().strip_prefix('/')?;
    if model.contains('/') || !identifier(model, MAX_ARTIFACT_ID) {
        return None;
    }
    let query = collect_query(url)?;
    if !query.contains_key("repo") {
        return None;
    }
    const ALLOWED: &[&str] = &["repo", "file", "files", "sha256", "sha256s", "variant", "quant", "runtime", "size"];
    for key in query.keys() {
        if !ALLOWED.contains(&key.as_str()) {
            return None;
        }
    }
    if query.get("repo")?.len() != 1 {
        return None;
    }
    let repo = query["repo"][0].clone();
    let parts: Vec<_> = repo.split('/').collect();
    if parts.len() != 2 || !identifier(parts[0], MAX_REPO_PART) || !identifier(parts[1], MAX_REPO_NAME) {
        return None;
    }
    for key in ["file", "files", "sha256", "sha256s", "variant", "quant", "runtime", "size"] {
        if let Some(values) = query.get(key) {
            if values.len() != 1 {
                return None;
            }
        }
    }

    let runtime_raw = query.get("runtime").map(|v| v[0].as_str());
    let runtime = match runtime_raw {
        None => None,
        Some("gguf") => Some("gguf".to_string()),
        Some("mlx") => Some("mlx".to_string()),
        Some(_) => return None,
    };
    let variant = match (query.get("variant"), query.get("quant")) {
        (None, None) => None,
        (Some(v), None) => {
            let value = &v[0];
            if !identifier(value, MAX_VARIANT) {
                return None;
            }
            Some(value.clone())
        }
        (None, Some(q)) => {
            let value = &q[0];
            if !identifier(value, MAX_VARIANT) {
                return None;
            }
            Some(value.clone())
        }
        (Some(v), Some(q)) => {
            if !v[0].eq_ignore_ascii_case(&q[0]) || !identifier(&v[0], MAX_VARIANT) {
                return None;
            }
            Some(v[0].clone())
        }
    };

    let primary_sha = match query.get("sha256") {
        Some(v) => Some(digest(&v[0])?),
        None => None,
    };
    let primary_size = match query.get("size") {
        Some(v) => Some(parse_size(&v[0])?),
        None => None,
    };
    if query.contains_key("sha256s") && !query.contains_key("files") {
        return None;
    }
    let mut paths: Vec<String> = Vec::new();
    if let Some(files_raw) = query.get("files") {
        paths = split_csv_paths(&files_raw[0])?;
    }
    let primary = query.get("file").map(|v| v[0].clone());
    if paths.is_empty() {
        let file = primary?;
        if !path_allowed(&file, runtime.as_deref()) {
            return None;
        }
        let sha256 = primary_sha.clone();
        return Some(ModelLink {
            auto_start: url.scheme() == "huggingbay" && primary_sha.is_some() && primary_size.is_some(),
            model: model.into(),
            repo,
            file,
            size_bytes: primary_size,
            sha256,
            variant,
            runtime,
            files: vec![],
        });
    }
    for path in &paths {
        if !path_allowed(path, runtime.as_deref()) {
            return None;
        }
    }
    let mut seen = HashSet::new();
    for path in &paths {
        if !seen.insert(path.clone()) {
            return None;
        }
    }
    let file = match primary {
        Some(value) => {
            if !path_allowed(&value, runtime.as_deref()) {
                return None;
            }
            if paths.first() != Some(&value) && !paths.contains(&value) {
                return None;
            }
            value
        }
        None => paths[0].clone(),
    };
    if !paths.contains(&file) {
        return None;
    }
    if primary_sha.is_some() && !query.contains_key("file") { return None; }
    let digests = if let Some(raw) = query.get("sha256s") {
        Some(split_csv_digests(&raw[0], paths.len())?)
    } else {
        None
    };
    if primary_sha.is_some() && paths.len() > 1 && !query.contains_key("sha256s") {
        return None;
    }
    if let (Some(pin), Some(rows)) = (&primary_sha, &digests) {
        let index = paths.iter().position(|path| path == &file)?;
        if rows[index] != *pin { return None; }
    }
    let files: Vec<ModelLinkFile> = paths
        .iter()
        .enumerate()
        .map(|(index, path)| {
            let sha256 = digests.as_ref().and_then(|rows| rows.get(index).cloned()).or_else(|| {
                if path == &file {
                    primary_sha.clone()
                } else {
                    None
                }
            });
            let size_bytes = if path == &file { primary_size } else { None };
            ModelLinkFile {
                path: path.clone(),
                sha256,
                size_bytes,
            }
        })
        .collect();
    let sha256 = files.iter().find(|row| row.path == file).and_then(|row| row.sha256.clone());
    Some(ModelLink {
        auto_start: url.scheme() == "huggingbay" && sha256.is_some() && primary_size.is_some(),
        model: model.into(),
        repo,
        file,
        size_bytes: primary_size,
        sha256,
        variant,
        runtime,
        files,
    })
}

const MAX_ASK_CHARS: usize = 500;

/// Website handoff links that only move the user somewhere. Neither variant
/// ever sends, runs, downloads or installs anything.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum AppLink {
    /// `hbay://ask?q=...`: pre-fill the Ask box with a draft. Never sent for the user.
    /// `&ref=tug-ask` marks a Pass it on link; any other link is a plain draft.
    Ask { q: String, #[serde(rename = "passedOn")] passed_on: bool },
    /// `hbay://model/<id>`: open that model's page in Discover.
    Model { id: String },
    /// A share link opens a recipe draft for review.
    Remix { fragment: String },
}

fn clean_draft(raw: &str) -> Option<String> {
    let cleaned: String = raw
        .chars()
        .map(|c| if c == '\n' || c == '\t' { ' ' } else { c })
        .filter(|c| !c.is_control())
        .collect();
    let trimmed = cleaned.trim();
    if trimmed.is_empty() || trimmed.chars().count() > MAX_ASK_CHARS {
        return None;
    }
    Some(trimmed.to_string())
}

pub fn parse_app_link(url: &Url) -> Option<AppLink> {
    if url.as_str().len() > MAX_URL
        || url.scheme() != "hbay"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.port().is_some()
        || url.fragment().is_some()
    {
        return None;
    }
    match url.host_str()? {
        "ask" => {
            if !matches!(url.path(), "" | "/") {
                return None;
            }
            let query = collect_query(url)?;
            let passed_on = match query.get("ref").map(Vec::as_slice) {
                None => false,
                Some([value]) if value == "tug-ask" => true,
                _ => return None,
            };
            if query.len() != 1 + usize::from(passed_on) {
                return None;
            }
            let values = query.get("q")?;
            if values.len() != 1 {
                return None;
            }
            Some(AppLink::Ask { q: crate::diagnostics::redact_tug_text(&clean_draft(&values[0])?), passed_on })
        }
        "remix" => {
            if url.query().is_some() {
                return None;
            }
            let fragment = url.path().strip_prefix('/')?;
            let body = fragment.strip_prefix("v1.")?;
            if fragment.len() > 6000 || body.is_empty()
                || !body.bytes().all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
            {
                return None;
            }
            Some(AppLink::Remix { fragment: fragment.to_string() })
        }
        "model" => {
            if url.query().is_some() {
                return None;
            }
            let id = url.path().strip_prefix('/')?;
            if id.contains('/') || !identifier(id, MAX_ARTIFACT_ID) {
                return None;
            }
            Some(AppLink::Model { id: id.to_string() })
        }
        _ => None,
    }
}

#[derive(Default)]
pub struct AppLinks(Mutex<Option<AppLink>>);

#[tauri::command]
pub fn app_link_drain(state: State<'_, AppLinks>) -> Option<AppLink> {
    state.inner().0.lock().unwrap().take()
}

#[derive(Default)]
pub struct ModelLinks(Mutex<Option<ModelLink>>);

/// Linux and Windows deliver URL opens as command-line arguments, including
/// forwarded arguments from the single-instance plugin on a warm launch.
fn urls_from_args(args: impl IntoIterator<Item = String>) -> Vec<Url> {
    use std::path::Path;
    let mut urls = Vec::new();
    for arg in args {
        if arg.len() > MAX_URL {
            continue;
        }
        if let Ok(url) = Url::parse(&arg) {
            urls.push(url);
        } else if arg.starts_with('/') && is_gguf(&arg) {
            if let Ok(url) = Url::from_file_path(Path::new(&arg)) {
                urls.push(url);
            }
        }
    }
    urls
}

pub fn receive_args(app: &AppHandle, args: impl IntoIterator<Item = String>) {
    let urls = urls_from_args(args);
    open_file::receive_urls(app, &urls);
    receive_urls(app, &urls);
}

pub fn receive_urls(app: &AppHandle, urls: &[Url]) {
    for url in urls {
        if let Some(link) = parse_app_link(url) {
            *app.state::<AppLinks>().inner().0.lock().unwrap() = Some(link);
            let _ = app.emit("app-link://open", ());
            crate::work_guard::show_main(app);
            continue;
        }
        if let Some(link) = parse(url) {
            // The latest deliberate open wins; bounded even before the renderer starts.
            *app.state::<ModelLinks>().inner().0.lock().unwrap() = Some(link);
            let _ = app.emit("model-link://open", ());
            crate::work_guard::show_main(app);
        }
    }
}

#[tauri::command]
pub fn model_link_drain(state: State<'_, ModelLinks>) -> Option<ModelLink> {
    state.inner().0.lock().unwrap().take()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn url(value: &str) -> Url {
        Url::parse(value).unwrap()
    }

    #[test]
    fn hardening_limits_url_inventory_paths_and_declared_sizes() {
        let base = "hbay://chat/model?repo=A%2FB&";
        for query in [
            format!("file=m.gguf&size={}", crate::download::MAX_DOWNLOAD_BYTES + 1),
            format!("files={}", (0..33).map(|n| format!("{n}.gguf")).collect::<Vec<_>>().join(",")),
            format!("file={}.gguf", "x".repeat(513)),
            format!("file=m.gguf&repo={}", "x".repeat(MAX_URL)),
            "file=C%3A%5Coutside.gguf".into(), "file=dir%2F..%2Fm.gguf".into(),
            "file=m.gguf%00".into(), "file=m.gguf&size=1&size=2".into(),
        ] {
            assert!(parse(&url(&format!("{base}{query}"))).is_none());
        }
    }

    #[test]
    fn app_links_prefill_and_open_only_with_validated_input() {
        assert_eq!(parse_app_link(&url("hbay://ask?q=Which%20model%20fits%20my%20Mac%3F")), Some(AppLink::Ask { q: "Which model fits my Mac?".into(), passed_on: false }));
        assert_eq!(parse_app_link(&url("hbay://ask?q=Password%3A%20synthetic-sentinel")), Some(AppLink::Ask { q: "[redacted]".into(), passed_on: false }));
        assert_eq!(parse_app_link(&url("hbay://ask?q=Which%20model&ref=tug-ask")), Some(AppLink::Ask { q: "Which model".into(), passed_on: true }));
        assert_eq!(parse_app_link(&url("hbay://ask/?q=%20hi%0A%00there%20")), Some(AppLink::Ask { q: "hi there".into(), passed_on: false }));
        assert_eq!(parse_app_link(&url("hbay://model/hf-model-qwen-qwen2-5-0-5b-instruct-gguf")), Some(AppLink::Model { id: "hf-model-qwen-qwen2-5-0-5b-instruct-gguf".into() }));
        assert_eq!(parse_app_link(&url("hbay://remix/v1.e30")), Some(AppLink::Remix { fragment: "v1.e30".into() }));
        for bad in ["hbay://remix/v1.", "hbay://remix/v1.e30/extra", "hbay://remix/v1.e30?run=1", "hbay://remix/v1.e30#other"] {
            assert!(parse_app_link(&url(bad)).is_none(), "{bad}");
        }
        let long = "x".repeat(MAX_ASK_CHARS + 1);
        for bad in [
            "hbay://ask".to_string(), "hbay://ask?q=".into(), "hbay://ask?q=%20%20".into(), format!("hbay://ask?q={long}"),
            "hbay://ask?q=a&q=b".into(), "hbay://ask?q=a&run=1".into(), "hbay://ask?q=a&ref=web".into(), "hbay://ask?q=a&ref=tug-ask&ref=tug-ask".into(), "hbay://ask?ref=tug-ask".into(), "hbay://ask?q=a#x".into(), "hbay://ask/extra?q=a".into(),
            "huggingbay://ask?q=a".into(), "hbay://model".into(), "hbay://model/".into(), "hbay://model/a/b".into(),
            "hbay://model/..%2Fx".into(), "hbay://model/a?autostart=1".into(), "hbay://model/a%20b".into(),
            format!("hbay://model/{}", "a".repeat(201)), "hbay://other/x".into(), "hbay://user:pw@ask?q=a".into(),
        ] {
            assert!(parse_app_link(&url(&bad)).is_none(), "{bad}");
        }
        // Chat links keep their own contract and are not app links.
        assert!(parse_app_link(&url("hbay://chat/m?repo=A%2FB&file=m.gguf")).is_none());
    }

    #[test]
    fn accepts_exact_chat_file() {
        let link = parse(&url(
            "hbay://chat/hf-model-qwen-qwen2-5-0-5b-instruct-gguf?repo=Qwen%2FQwen2.5-0.5B-Instruct-GGUF&file=qwen2.5-0.5b-instruct-q4_k_m.gguf",
        ))
        .unwrap();
        assert_eq!(link.file, "qwen2.5-0.5b-instruct-q4_k_m.gguf");
        assert_eq!(link.repo, "Qwen/Qwen2.5-0.5B-Instruct-GGUF");
        assert!(link.files.is_empty());
    }

    /// The live website href (embed widget / model page, legacy contract)
    /// reaches the handoff screen as exactly these fields.
    #[test]
    fn live_website_link_serializes_to_the_handoff_contract() {
        let link = parse(&url(LIVE_WEBSITE_HREF)).unwrap();
        assert_eq!(serde_json::to_value(&link).unwrap(), serde_json::json!({
            "model": "hf-model-qwen-qwen2-5-0-5b-instruct-gguf",
            "repo": "Qwen/Qwen2.5-0.5B-Instruct-GGUF",
            "file": "qwen2.5-0.5b-instruct-q4_k_m.gguf",
        }));
    }

    const LIVE_WEBSITE_HREF: &str = "hbay://chat/hf-model-qwen-qwen2-5-0-5b-instruct-gguf?repo=Qwen%2FQwen2.5-0.5B-Instruct-GGUF&file=qwen2.5-0.5b-instruct-q4_k_m.gguf";

    /// Open-in-app headless harness (no GUI, no app profile). Given a saved
    /// live download-plan document (HB_OPEN_IN_APP_PLAN), writes the exact
    /// native IPC answers the handoff screen receives for the live website
    /// link to HB_OPEN_IN_APP_OUT; src/w1/open-in-app-e2e.test.tsx replays
    /// them. Without both variables it does nothing.
    #[test]
    fn open_in_app_ipc_answers_for_saved_plan() {
        let (Ok(input), Ok(output)) = (std::env::var("HB_OPEN_IN_APP_PLAN"), std::env::var("HB_OPEN_IN_APP_OUT")) else { return };
        let mut check = crate::catalog::parse_download_plan(&std::fs::read_to_string(input).unwrap()).unwrap();
        let plan = check.source_plan.clone().unwrap();
        // As commands::serve_check: every file carries its fit from fit.rs.
        let machine = crate::fit::machine_memory_bytes();
        for f in check.files.iter_mut().chain(check.default_file.iter_mut()) {
            f.fit = Some(crate::fit::fit_for(Some(f.size_bytes), machine));
        }
        let answers = serde_json::json!({
            "href": LIVE_WEBSITE_HREF,
            "model_link_drain": parse(&url(LIVE_WEBSITE_HREF)).unwrap(),
            "serve_check": check,
            "desktop_installed_runtime": crate::capability::installed_runtime(),
            "desktop_fit_rows_for_plan": crate::capability::fit_rows_for_plan(&plan, crate::capability::ENGINE_CONTEXT_TOKENS),
            "machine_bytes": machine,
        });
        std::fs::write(output, serde_json::to_string_pretty(&answers).unwrap()).unwrap();
    }

    #[test]
    fn accepts_extended_single_file_pins() {
        let sha = "a".repeat(64);
        let link = parse(&url(
            &format!(
                "hbay://chat/hf-model-owner-model?repo=Owner%2FModel-v1&file=Q4%20K%20M%2FModel-Q4_K_M.gguf&sha256={sha}&variant=Q4_K_M&runtime=gguf&size=639446688"
            ),
        ))
        .unwrap();
        assert_eq!(link.file, "Q4 K M/Model-Q4_K_M.gguf");
        assert_eq!(link.sha256.as_deref(), Some(sha.as_str()));
        assert_eq!(link.variant.as_deref(), Some("Q4_K_M"));
        assert_eq!(link.runtime.as_deref(), Some("gguf"));
    }

    #[test]
    fn accepts_split_gguf_inventory() {
        let sha1 = "a".repeat(64);
        let sha2 = "b".repeat(64);
        let link = parse(&url(
            &format!(
                "hbay://chat/hf-model-sharded?repo=Owner%2FModel&files=model-00001-of-00002.gguf,model-00002-of-00002.gguf&sha256s={sha1},{sha2}&runtime=gguf"
            ),
        ))
        .unwrap();
        assert_eq!(link.files.len(), 2);
        assert_eq!(link.file, "model-00001-of-00002.gguf");
        assert_eq!(link.files[0].sha256.as_deref(), Some(sha1.as_str()));
    }

    #[test]
    fn accepts_mlx_bundle_paths() {
        let link = parse(&url(
            "hbay://chat/hf-model-acme-tiny?repo=acme%2Ftiny-mlx&files=weights.npz,config.json,tokenizer.json&runtime=mlx",
        ))
        .unwrap();
        assert_eq!(link.runtime.as_deref(), Some("mlx"));
        assert_eq!(link.files.len(), 3);
    }

    #[test]
    fn rejects_unsafe_or_ambiguous_links() {
        for value in [
            "https://chat/model?repo=A%2FB&file=m.gguf",
            "hbay://other/model?repo=A%2FB&file=m.gguf",
            "hbay://chat/nested/model?repo=A%2FB&file=m.gguf",
            "hbay://chat/m%2Fother?repo=A%2FB&file=m.gguf",
            "hbay://chat/model?repo=A%2FB&file=../m.gguf",
            "hbay://chat/model?repo=A%2FB&file=%2Fm.gguf",
            "hbay://chat/model?repo=A%2FB&file=https://evil/m.gguf",
            "hbay://chat/model?repo=A%2FB&file=m.safetensors",
            "hbay://chat/model?repo=A%2FB&file=m.gguf&file=x.gguf",
            "hbay://chat/model?repo=A%2FB&file=m.gguf#x",
            "hbay://user@chat/model?repo=A%2FB&file=m.gguf",
            "hbay://chat/model?repo=A%2FB&file=m.gguf&url=evil",
            "hbay://chat/model?repo=A%2FB&file=m.gguf&sha256=short",
            "hbay://chat/model?repo=A%2FB&file=m.gguf&runtime=onnx",
            "hbay://chat/model?repo=A%2FB&files=a.gguf&sha256=cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc",
            "hbay://chat/model?repo=A%2FB&files=a.gguf,b.gguf&sha256=dddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddd",
            "hbay://chat/model?repo=A%2FB&file=m.gguf&variant=bad%20space",
            "hbay://chat/model?repo=A%2FB&file=m.gguf&quant=Q4&variant=Q8",
        ] {
            assert!(parse(&url(value)).is_none(), "accepted {value}");
        }
    }

    #[test]
    fn new_scheme_only_autostarts_pinned_single_file() {
        let sha = "a".repeat(64);
        let pinned = format!("huggingbay://chat/model?repo=Owner%2FModel&file=model.gguf&sha256={sha}&size=1234");
        assert!(parse(&url(&pinned)).unwrap().auto_start);
        assert!(!parse(&url(&pinned.replacen("huggingbay:", "hbay:", 1))).unwrap().auto_start);
        assert!(!parse(&url("huggingbay://chat/model?repo=Owner%2FModel&file=model.gguf")).unwrap().auto_start);
    }

    #[test]
    fn windows_argv_accepts_both_schemes_and_rejects_unsafe_tokens() {
        let benign = "hbay://chat/model?repo=Owner%2FModel&file=Model%20Q4.gguf";
        let urls = urls_from_args([
            benign.to_string(),
            "\"hbay://chat/model?repo=Owner%2FModel&file=Model%20Q4.gguf\"".to_string(),
            "hbay://chat/model?repo=Owner%2FModel&file=Model%26calc.exe".to_string(),
            "hbay://chat/model?repo=Owner%2FModel&file=model.gguf&launch=calc.exe".to_string(),
            "huggingbay://chat/model?repo=Owner%2FModel&file=model.gguf".to_string(),
            "https://example.invalid/model?repo=Owner%2FModel&file=model.gguf".to_string(),
            "&& calc.exe".to_string(),
        ]);
        let links: Vec<ModelLink> = urls.iter().filter_map(parse).collect();
        assert_eq!(links.len(), 2);
        assert_eq!(links[0].file, "Model Q4.gguf");
        assert_eq!(links[1].file, "model.gguf");
    }

    #[test]
    fn rejects_malformed_pins_and_inventory() {
        for query in [
            "file=m.gguf&size=nope", "file=m.gguf&size=0", "file=m.gguf&size=%2B12",
            "file=m.gguf&size=9007199254740992", "file=m.gguf&sha256=",
            "file=m.gguf&sha256s=bad", "files=a.gguf,,b.gguf",
            "files=a.gguf,a.gguf", "files=a.gguf,b.gguf&sha256s=bad,bad",
        ] {
            assert!(parse(&url(&format!("hbay://chat/model?repo=A%2FB&{query}"))).is_none(), "accepted {query}");
        }
        let a = "a".repeat(64);
        let b = "b".repeat(64);
        assert!(parse(&url(&format!("hbay://chat/model?repo=A%2FB&file=a.gguf&files=a.gguf&sha256={a}&sha256s={b}"))).is_none());
    }

    #[test]
    fn primary_size_and_file_sizes_use_renderer_camel_case() {
        let link = parse(&url("hbay://chat/model?repo=A%2FB&file=a.gguf&files=a.gguf&size=123")).unwrap();
        assert_eq!(link.size_bytes, Some(123));
        let json = serde_json::to_value(link).unwrap();
        assert_eq!(json["sizeBytes"], 123);
        assert_eq!(json["files"][0]["sizeBytes"], 123);
        assert!(json.get("size_bytes").is_none());
        let single = parse(&url("hbay://chat/model?repo=A%2FB&file=a.gguf&size=456")).unwrap();
        assert_eq!(single.size_bytes, Some(456));
    }


    #[test]
    fn linux_argv_delivers_absolute_gguf_paths_as_file_opens() {
        let path = std::env::temp_dir().join("hbay-receive-args-test.gguf");
        std::fs::write(&path, b"GGUF").unwrap();
        let url = Url::from_file_path(&path).unwrap();
        assert_eq!(open_file::path_from_url(&url).unwrap(), path.canonicalize().unwrap());
        std::fs::remove_file(path).ok();
    }

}

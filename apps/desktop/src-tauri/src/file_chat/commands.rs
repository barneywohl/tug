use super::*;
use crate::{
    commands::{AppState, SendInput},
    prefs::Prefs,
};
use tauri::{AppHandle, Emitter, State};

fn emit(app: &AppHandle) -> Emit {
    let app = app.clone();
    Arc::new(move |p| {
        let _ = app.emit(EVENT, p);
    })
}
fn local() -> Result<(), String> {

    Ok(())
}
#[tauri::command]
pub fn prefs_set_chat_with_files(
    state: State<'_, AppState>,
    enabled: bool,
) -> Result<Prefs, String> {
    if state.file_jobs.busy() {
        return Err("Cancel the current file operation before changing this setting.".into());
    }
    state
        .prefs
        .update(
            ("Chat with your files", if enabled { "On" } else { "Off" }),
            |p| p.chat_with_files = enabled,
        )
        .map_err(|e| e.to_string())
}
#[tauri::command]
pub async fn file_chat_status(state: State<'_, AppState>) -> Result<serde_json::Value, String> {
    let data = state.dirs.data.clone();
    tauri::async_runtime::spawn_blocking(move || serde_json::json!({"enabled":true, "installed":true, "available":true, "embeddingsInstalled":embedding::verify(&embedding::model_path(&data), &AtomicBool::new(false)).is_ok(), "modelBytes":MODEL_SIZE})).await.map_err(|e| e.to_string())
}
#[tauri::command]
pub async fn file_chat_install(
    app: AppHandle,
    state: State<'_, AppState>,
    job_id: String,
) -> Result<(), String> {
    if !cfg!(feature = "llama-engine") {
        return Err("This build does not include the local embedding engine.".into());
    }
    let job = state.file_jobs.begin(&job_id)?;
    install_model(&state.dirs.data, &state.net, &job, &emit(&app)).await
}
#[tauri::command]
pub async fn file_chat_import(
    app: AppHandle,
    state: State<'_, AppState>,
    chat_id: String,
    paths: Vec<String>,
    job_id: String,
) -> Result<View, String> {
    local()?;
    if state
        .store
        .get_chat(&chat_id)
        .map_err(|e| e.to_string())?
        .is_none()
    {
        return Err("Start a chat before adding files.".into());
    }
    let job = state.file_jobs.begin(&job_id)?;
    let data = state.dirs.data.clone();
    let emit = emit(&app);
    tauri::async_runtime::spawn_blocking(move || import(&data, &chat_id, &paths, &job, &emit))
        .await
        .map_err(|e| e.to_string())?
}
#[tauri::command]
pub fn file_chat_cancel(state: State<'_, AppState>, job_id: String) {
    state.file_jobs.cancel(&job_id);
}
#[tauri::command]
pub async fn file_chat_view(state: State<'_, AppState>, chat_id: String) -> Result<View, String> {
    let data = state.dirs.data.clone();
    tauri::async_runtime::spawn_blocking(move || Ok(view(&read(&data, &chat_id)?, vec![])))
        .await
        .map_err(|e| e.to_string())?
}
#[tauri::command]
pub async fn file_chat_remove(
    state: State<'_, AppState>,
    chat_id: String,
    document_id: String,
) -> Result<View, String> {
    let _job = state
        .file_jobs
        .begin(&format!("remove-{}", crate::store::new_id()))?;
    let data = state.dirs.data.clone();
    tauri::async_runtime::spawn_blocking(move || remove(&data, &chat_id, &document_id))
        .await
        .map_err(|e| e.to_string())?
}
#[tauri::command]
pub async fn file_chat_source(
    state: State<'_, AppState>,
    chat_id: String,
    citation: Citation,
) -> Result<SourcePage, String> {
    // Reopen only a citation actually persisted for this chat; UI-provided
    // paths, page numbers or quotes cannot authorize a different source.
    let chat = state
        .store
        .get_chat(&chat_id)
        .map_err(|e| e.to_string())?
        .ok_or("Chat not found.")?;
    if !chat
        .messages
        .iter()
        .any(|m| m.citations.contains(&citation))
    {
        return Err("Citation not found in this chat.".into());
    }
    let data = state.dirs.data.clone();
    tauri::async_runtime::spawn_blocking(move || source(&data, &chat_id, &citation))
        .await
        .map_err(|e| e.to_string())?
}
#[tauri::command]
pub async fn file_chat_pick(
    app: AppHandle,
    _state: State<'_, AppState>,
    folder: bool,
) -> Result<Vec<String>, String> {
    use tauri_plugin_dialog::DialogExt;
    let (tx, rx) = tokio::sync::oneshot::channel();
    let picker = app.dialog().file();
    if folder {
        picker.pick_folder(move |path| {
            let _ = tx.send(path.into_iter().collect::<Vec<_>>());
        });
    } else {
        picker
            .add_filter(
                "Documents, code and images",
                &[
                    "pdf", "docx", "txt", "md", "markdown", "csv", "tsv", "json", "yaml", "yml",
                    "toml", "xml", "html", "css", "js", "jsx", "ts", "tsx", "py", "rs", "go",
                    "java", "swift", "c", "h", "cpp", "cs", "rb", "php", "sh", "sql", "png", "jpg",
                    "jpeg", "webp",
                ],
            )
            .add_filter("All files", &["*"])
            .pick_files(move |paths| {
                let _ = tx.send(paths.unwrap_or_default());
            });
    }
    Ok(rx
        .await
        .map_err(|e| e.to_string())?
        .into_iter()
        .filter_map(|p| p.into_path().ok().map(|p| p.to_string_lossy().into_owned()))
        .collect())
}

pub async fn retrieve_for_send(
    app: &AppHandle,
    state: &AppState,
    input: &SendInput,
    include_images: bool,
) -> Result<Vec<Citation>, String> {
    let Some(chat_id) = &input.chat_id else {
        return Ok(vec![]);
    };
    let saved = state.store.get_chat(chat_id).map_err(|e| e.to_string())?;
    let file_history = saved
        .as_ref()
        .is_some_and(|c| c.local_only || c.messages.iter().any(|m| !m.citations.is_empty()));
    if file_history {
        local()?;
    }
    let capacity = {
        let runtime = state
            .runtime
            .lock()
            .map_err(|_| "The model runtime is unavailable.")?;
        let runtime = runtime.as_ref().ok_or("no_model_running")?;
        let status = runtime.status();
        if !runtime.is_loaded() || status.model_id.as_deref() != Some(input.model_id.as_str()) {
            return Err("no_model_running".into());
        }
        context_capacity(Some(&status), None)
    };
    let data = state.dirs.data.clone();
    let chat_id = chat_id.clone();
    let file_job_id = input
        .file_job_id
        .clone()
        .unwrap_or_else(crate::store::new_id);
    let job = state.file_jobs.begin(&file_job_id)?;
    let (query, history) = query_and_history(saved.as_ref(), input)?;
    let notify = emit(app);
    // Disk reads, extraction and retrieval stay off the event loop.
    let result = tauri::async_runtime::spawn_blocking(move || {
        let has_files = !read(&data, &chat_id)?.documents.is_empty();
        if !has_files {
            return Ok(vec![]);
        }
        local()?;
        notify(Progress {
            job_id: job.id.clone(),
            phase: "search".into(),
            name: "Finding relevant passages".into(),
            done: 0,
            total: 0,
        });
        let mut selected = read(&data, &chat_id)?;
        if !include_images { selected.documents.retain(|document| document.image_base64.is_none()); }
        let allowance = budget(
            &selected,
            &query,
            &history,
            capacity,
        );
        if allowance.available_tokens == 0 {
            return Err("This conversation has filled the model context, including attached images. Start a new chat, remove attachments, or shorten your message.".into());
        }
        retrieve_with_budget(
            &data,
            &chat_id,
            &query,
            allowance.available_tokens,
            &job.cancel,
        )
    })
    .await
    .map_err(|e| e.to_string())??;
    if !result.is_empty() {
        local()?;
    }
    Ok(result)
}

/// Prefer the loaded runtime's window to catalog/UI estimates. In particular,
/// GGUF contexts may be smaller than the app's 4,096-token upper limit.
pub(super) fn context_capacity(
    status: Option<&crate::engine::EngineStatus>,
    estimate: Option<usize>,
) -> usize {
    status
        .filter(|s| {
            matches!(
                s.state,
                crate::engine::EngineStateKind::Ready | crate::engine::EngineStateKind::Generating
            )
        })
        .and_then(|s| s.context_tokens)
        .filter(|n| *n > 0)
        .map(|n| n as usize)
        .unwrap_or_else(|| estimate.unwrap_or(DEFAULT_CONTEXT_TOKENS))
}

/// Use precisely the turns the engine will receive. The current question is
/// counted once, and edits discard the old question and its following turns.
pub fn query_and_history(
    saved: Option<&crate::store::Chat>,
    input: &SendInput,
) -> Result<(String, String), String> {
    if input.regenerate_message_id.is_some() && input.edit_message_id.is_some() {
        return Err("Choose edit or regenerate, not both.".into());
    }
    let Some(chat) = saved else {
        return Ok((scoped(input.text.clone(), input), String::new()));
    };
    let (query, limit) = if let Some(rid) = &input.regenerate_message_id {
        let reply = chat
            .messages
            .iter()
            .position(|m| &m.id == rid && m.role == "assistant")
            .ok_or("Reply not found.")?;
        let user = chat.messages[..reply]
            .iter()
            .rposition(|m| m.role == "user")
            .ok_or("Question not found.")?;
        (chat.messages[user].text.clone(), user)
    } else if let Some(edit) = &input.edit_message_id {
        let user = chat
            .messages
            .iter()
            .position(|m| &m.id == edit && m.role == "user")
            .ok_or("The message to edit no longer exists.")?;
        (input.text.clone(), user)
    } else {
        (input.text.clone(), chat.messages.len())
    };
    let history = chat.messages[..limit]
        .iter()
        .filter(|m| m.complete || m.role == "user")
        .map(|m| m.text.as_str())
        .chain(chat.system_prompt.as_deref())
        .collect::<Vec<_>>()
        .join("\n");
    Ok((scoped(query, input), history))
}

/// 0.2.117: the retrieval query carries the message's file scope (@mentions) without changing the saved text.
/// A regenerated or edited turn passes the scope that turn was sent with, so it searches the same files.
fn scoped(query: String, input: &SendInput) -> String {
    match input.file_scope.as_deref().map(str::trim) {
        Some(scope) if !scope.is_empty() => format!("{query}\n\n{scope}"),
        _ => query,
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IncomingFile {
    pub name: String,
    pub bytes: Vec<u8>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct FileBatch { chat_id: String, job_id: String, files: Vec<FilePart> }
#[derive(Deserialize)]
struct FilePart { name: String, size: usize }

fn decode_file_batch(metadata: &str, body: &[u8]) -> Result<(String, String, Vec<IncomingFile>), String> {
    if metadata.len() > 16384 || body.len() > 50 * 1024 * 1024 { return Err("Paste at most 50 MB at once.".into()); }
    let batch: FileBatch = serde_json::from_str(metadata).map_err(|_| "Invalid attachment data.")?;
    if batch.files.is_empty() || batch.files.len() > MAX_FILES { return Err("Choose between 1 and 20 files.".into()); }
    let mut offset: usize = 0;
    let mut files = Vec::new();
    for part in batch.files {
        if part.size as u64 > MAX_BYTES { return Err("Use a file of 25 MB or less.".into()); }
        let end = offset.checked_add(part.size).ok_or("Invalid attachment size.")?;
        let bytes = body.get(offset..end).ok_or("Incomplete attachment data.")?;
        files.push(IncomingFile { name: part.name, bytes: bytes.to_vec() });
        offset = end;
    }
    if offset != body.len() { return Err("Unexpected attachment data.".into()); }
    Ok((batch.chat_id, batch.job_id, files))
}

/// Binary IPC avoids expanding a pasted image to millions of JSON numbers.
#[tauri::command]
pub async fn file_chat_import_bytes(app: AppHandle, state: State<'_, AppState>, request: tauri::ipc::Request<'_>) -> Result<View, String> {
    let metadata = request.headers().get("x-hb-files").and_then(|value| value.to_str().ok()).ok_or("Missing attachment details.")?;
    let tauri::ipc::InvokeBody::Raw(body) = request.body() else { return Err("Expected binary attachment data.".into()); };
    let (chat_id, job_id, files) = decode_file_batch(metadata, body)?;
    import_bytes(app, state, chat_id, files, job_id).await
}

/// Browser/clipboard bytes are extracted in a private temporary directory and
/// only the immutable local attachment snapshot survives the operation.
async fn import_bytes(
    app: AppHandle,
    state: State<'_, AppState>,
    chat_id: String,
    files: Vec<IncomingFile>,
    job_id: String,
) -> Result<View, String> {
    local()?;
    if files.is_empty() || files.len() > MAX_FILES {
        return Err("Choose between 1 and 20 files.".into());
    }
    if state
        .store
        .get_chat(&chat_id)
        .map_err(|e| e.to_string())?
        .is_none()
    {
        return Err("Start a chat before adding files.".into());
    }
    if files.iter().any(|f| f.bytes.len() as u64 > MAX_BYTES)
        || files.iter().map(|f| f.bytes.len()).sum::<usize>() > 50 * 1024 * 1024
    {
        return Err("Paste at most 50 MB at once, with each file no larger than 25 MB.".into());
    }
    let data = state.dirs.data.clone();
    let job = state.file_jobs.begin(&job_id)?;
    let notify = emit(&app);
    tauri::async_runtime::spawn_blocking(move || {
        let temporary = tempfile::tempdir().map_err(|e| e.to_string())?;
        let mut paths = Vec::new();
        for (i, file) in files.into_iter().enumerate() {
            check_cancel(&job.cancel)?;
            let name = Path::new(&file.name)
                .file_name()
                .and_then(|n| n.to_str())
                .filter(|n| {
                    !n.is_empty() && *n != "." && *n != ".." && !n.contains(['/', '\\', '\0'])
                })
                .ok_or("Choose a valid attachment filename.")?;
            let directory = temporary.path().join(i.to_string());
            fs::create_dir(&directory).map_err(|e| e.to_string())?;
            if crate::diagnostics::redact_tug_text(name) != name {
                return Err("Remove passwords or other secrets from the attachment name.".into());
            }
            let path = directory.join(name);
            let bytes = match std::str::from_utf8(&file.bytes) {
                Ok(text) => crate::diagnostics::redact_serialized_text(text).into_bytes(),
                Err(_) => file.bytes,
            };
            fs::write(&path, bytes).map_err(|e| e.to_string())?;
            paths.push(path.to_string_lossy().into_owned());
        }
        import(&data, &chat_id, &paths, &job, &notify)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn file_chat_budget(
    state: State<'_, AppState>,
    chat_id: String,
    draft: String,
    context_tokens: Option<usize>,
    edit_message_id: Option<String>,
) -> Result<ContextBudget, String> {
    let data = state.dirs.data.clone();
    let chat = state
        .store
        .get_chat(&chat_id)
        .map_err(|e| e.to_string())?
        .ok_or("Chat not found.")?;
    let input = SendInput {
        starter_task: false,
        chat_id: Some(chat_id.clone()),
        model_id: chat.model_id.clone(),
        model_name: chat.model_name.clone(),
        text: draft,
        regenerate_message_id: None,
        file_job_id: None,
        edit_message_id,
        file_scope: None,
    };
    let (draft, history) = query_and_history(Some(&chat), &input)?;
    let capacity = {
        let runtime = state
            .runtime
            .lock()
            .map_err(|_| "The model runtime is unavailable.")?;
        let status = runtime.as_ref().map(|r| r.status());
        context_capacity(status.as_ref(), context_tokens)
    };
    tauri::async_runtime::spawn_blocking(move || {
        Ok(budget(&read(&data, &chat_id)?, &draft, &history, capacity))
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(test)]
mod binary_tests {
    use super::*;
    #[test]
    fn b3_28_binary_batch_preserves_file_boundaries_and_rejects_bad_lengths() {
        let meta = r#"{"chatId":"chat","jobId":"job","files":[{"name":"日本語.png","size":3},{"name":"notes.txt","size":2}]}"#;
        let (chat, job, files) = decode_file_batch(meta, &[1, 2, 3, 4, 5]).unwrap();
        assert_eq!((chat.as_str(), job.as_str()), ("chat", "job"));
        assert_eq!(files[0].name, "日本語.png"); assert_eq!(files[0].bytes, [1, 2, 3]); assert_eq!(files[1].bytes, [4, 5]);
        assert!(decode_file_batch(meta, &[1, 2]).is_err());
        assert!(decode_file_batch(meta, &[1, 2, 3, 4, 5, 6]).is_err());
    }
}

//! OpenAI wire format: request parsing (strict about what we cannot honour)
//! and response shaping. Pure functions, unit-tested without a model.

use super::reasoning::{split_full, Parts};
use super::scheduler::{Finish, Prompt, Sampling};
use crate::engine::GenMessage;
use serde::Deserialize;
use serde_json::{json, Value};

pub const MAX_TOKENS_CAP: u32 = 32_768;

#[derive(Debug)]
pub struct ApiError {
    pub status: u16,
    pub code: &'static str,
    pub message: String,
}

impl ApiError {
    pub fn bad(message: impl Into<String>) -> Self { ApiError { status: 400, code: "invalid_request_error", message: message.into() } }
    pub fn body(&self) -> Value {
        json!({"error": {"message": self.message, "type": if self.status >= 500 { "server_error" } else { "invalid_request_error" }, "code": self.code}})
    }
}

#[derive(Debug, PartialEq)]
pub struct Parsed {
    pub model: Option<String>,
    pub prompt: Prompt,
    pub sampling: Sampling,
    pub max_tokens: Option<u32>,
    pub stop: Vec<String>,
    pub stream: bool,
    pub include_usage: bool,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum StopField { One(String), Many(Vec<String>) }

#[derive(Deserialize)]
#[serde(untagged)]
enum Content { Text(String), Parts(Vec<Value>) }

#[derive(Deserialize)]
struct MessageIn { role: String, #[serde(default)] content: Option<Content> }

#[derive(Deserialize)]
struct StreamOptions { #[serde(default)] include_usage: bool }

#[derive(Deserialize)]
struct Common {
    model: Option<String>,
    #[serde(default)]
    stream: bool,
    stream_options: Option<StreamOptions>,
    max_tokens: Option<u32>,
    max_completion_tokens: Option<u32>,
    temperature: Option<f32>,
    top_p: Option<f32>,
    top_k: Option<i32>,
    seed: Option<u64>,
    stop: Option<StopField>,
    n: Option<u32>,
    tools: Option<Value>,
    functions: Option<Value>,
    response_format: Option<Value>,
    logprobs: Option<bool>,
}

fn common(c: &Common) -> Result<(Sampling, Option<u32>, Vec<String>), ApiError> {
    if c.n.unwrap_or(1) != 1 { return Err(ApiError::bad("Only n=1 is supported.")); }
    if c.tools.as_ref().is_some_and(|t| !t.is_null() && t.as_array().map_or(true, |a| !a.is_empty())) || c.functions.is_some() {
        return Err(ApiError { status: 400, code: "tools_unsupported", message: "Tool calling is not supported by this local server yet. Send the request without tools.".into() });
    }
    if let Some(rf) = &c.response_format {
        if rf.get("type").and_then(Value::as_str).is_some_and(|t| t != "text") {
            return Err(ApiError { status: 400, code: "response_format_unsupported", message: "Only plain text replies are supported (response_format type text).".into() });
        }
    }
    if c.logprobs == Some(true) { return Err(ApiError::bad("logprobs are not supported.")); }
    let max = c.max_completion_tokens.or(c.max_tokens);
    if max == Some(0) { return Err(ApiError::bad("max_tokens must be at least 1.")); }
    let temperature = c.temperature.unwrap_or(0.7);
    if !(0.0..=2.0).contains(&temperature) { return Err(ApiError::bad("temperature must be between 0 and 2.")); }
    let top_p = c.top_p.unwrap_or(0.9);
    if !(0.0..=1.0).contains(&top_p) { return Err(ApiError::bad("top_p must be between 0 and 1.")); }
    let stop = match &c.stop { None => vec![], Some(StopField::One(s)) => vec![s.clone()], Some(StopField::Many(v)) => v.clone() };
    if stop.len() > 4 { return Err(ApiError::bad("At most 4 stop sequences.")); }
    Ok((
        Sampling { temperature, top_p, top_k: c.top_k.unwrap_or(40), seed: c.seed.map(|s| (s as u32).max(1)).unwrap_or(0) },
        max.map(|m| m.min(MAX_TOKENS_CAP)),
        stop,
    ))
}

pub fn parse_chat(body: &[u8]) -> Result<Parsed, ApiError> {
    #[derive(Deserialize)]
    struct Chat {
        messages: Vec<MessageIn>,
        chat_template_kwargs: Option<Value>,
        think: Option<bool>,
        reasoning_effort: Option<String>,
        #[serde(flatten)] common: Common,
    }
    let r: Chat = serde_json::from_slice(body).map_err(|e| ApiError::bad(format!("Invalid JSON body: {e}")))?;
    let (sampling, max_tokens, stop) = common(&r.common)?;
    if r.messages.is_empty() { return Err(ApiError::bad("messages must not be empty.")); }
    let mut messages = Vec::with_capacity(r.messages.len());
    for m in r.messages {
        let role = match m.role.as_str() {
            "system" | "user" | "assistant" => m.role,
            "developer" => "system".into(),
            "tool" | "function" => return Err(ApiError { status: 400, code: "tools_unsupported", message: "Tool messages are not supported by this local server yet.".into() }),
            other => return Err(ApiError::bad(format!("Unknown message role: {other}"))),
        };
        let content = match m.content {
            None => String::new(),
            Some(Content::Text(t)) => t,
            Some(Content::Parts(parts)) => {
                let mut out = String::new();
                for p in parts {
                    match p.get("type").and_then(Value::as_str) {
                        Some("text") => out.push_str(p.get("text").and_then(Value::as_str).unwrap_or("")),
                        Some(other) => return Err(ApiError::bad(format!("Message parts of type {other} are not supported; send text."))),
                        None => return Err(ApiError::bad("A message part has no type.")),
                    }
                }
                out
            }
        };
        messages.push(GenMessage { role, content });
    }
    // Carried, not written: only the backend knows the architecture, and only
    // Qwen-family models read /think and /no_think (engine::thinking::api_messages).
    let thinking = thinking_request(r.chat_template_kwargs.as_ref(), r.think, r.reasoning_effort.as_deref());
    Ok(Parsed {
        model: r.common.model.clone(),
        prompt: Prompt::Chat(messages, thinking),
        sampling,
        max_tokens,
        stop,
        stream: r.common.stream,
        include_usage: r.common.stream_options.as_ref().is_some_and(|o| o.include_usage),
    })
}

/// Did the client explicitly ask for thinking on or off? In order:
/// `chat_template_kwargs.enable_thinking` (vLLM/SGLang), `think` (Ollama),
/// `reasoning_effort` (OpenAI: "none" or "minimal" is off, anything else on).
/// None = the server default (small Qwen models answer without thinking,
/// like in-app chat).
fn thinking_request(kwargs: Option<&Value>, think: Option<bool>, effort: Option<&str>) -> Option<bool> {
    kwargs.and_then(|k| k.get("enable_thinking")).and_then(Value::as_bool)
        .or(think)
        .or_else(|| effort.map(|e| !matches!(e.trim().to_ascii_lowercase().as_str(), "none" | "minimal")))
}

pub fn parse_completion(body: &[u8]) -> Result<Parsed, ApiError> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum PromptField { One(String), Many(Vec<String>) }
    #[derive(Deserialize)]
    struct Completion { prompt: PromptField, echo: Option<bool>, suffix: Option<String>, #[serde(flatten)] common: Common }
    let r: Completion = serde_json::from_slice(body).map_err(|e| ApiError::bad(format!("Invalid JSON body: {e}")))?;
    let (sampling, max_tokens, stop) = common(&r.common)?;
    if r.echo == Some(true) || r.suffix.is_some() { return Err(ApiError::bad("echo and suffix are not supported.")); }
    let prompt = match r.prompt {
        PromptField::One(p) => p,
        PromptField::Many(mut v) if v.len() == 1 => v.remove(0),
        PromptField::Many(_) => return Err(ApiError::bad("Send one prompt per request.")),
    };
    Ok(Parsed {
        model: r.common.model.clone(),
        prompt: Prompt::Text(prompt),
        sampling,
        // The legacy endpoint defaults to 16 tokens.
        max_tokens: Some(max_tokens.unwrap_or(16)),
        stop,
        stream: r.common.stream,
        include_usage: r.common.stream_options.as_ref().is_some_and(|o| o.include_usage),
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EmbedFormat { Float, Base64 }

#[derive(Debug, PartialEq)]
pub struct EmbedRequest {
    pub model: Option<String>,
    pub input: Vec<String>,
    pub format: EmbedFormat,
}

/// One embedded input: the vector, the tokens it used, and whether it was cut
/// to the model's token limit.
#[derive(Debug, Clone, PartialEq)]
pub struct EmbedOut {
    pub vector: Vec<f32>,
    pub tokens: u32,
    pub truncated: bool,
}

pub fn parse_embeddings(body: &[u8]) -> Result<EmbedRequest, ApiError> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    #[allow(dead_code)] // token ids are recognised only to refuse them clearly
    enum Input { One(String), Many(Vec<String>), Tokens(Vec<i64>), TokenLists(Vec<Vec<i64>>) }
    #[derive(Deserialize)]
    struct Emb { model: Option<String>, input: Input, encoding_format: Option<String> }
    let r: Emb = serde_json::from_slice(body).map_err(|e| ApiError::bad(format!("Invalid JSON body (input must be a string or a list of strings): {e}")))?;
    let format = match r.encoding_format.as_deref() {
        None | Some("float") => EmbedFormat::Float,
        Some("base64") => EmbedFormat::Base64,
        Some(other) => return Err(ApiError::bad(format!("encoding_format {other} is not supported. Use float or base64."))),
    };
    let input = match r.input {
        Input::One(s) => vec![s],
        Input::Many(v) => v,
        // Clients count tokens with their own tokenizer (tiktoken ids), which
        // do not match this model's vocabulary, so decoding them would embed
        // the wrong text.
        Input::Tokens(_) | Input::TokenLists(_) => return Err(ApiError::bad(
            "Token id input is not supported, because token ids from other tokenizers do not match this model. Send the text as a string or a list of strings. In LangChain, set check_embedding_ctx_length=False.")),
    };
    if input.is_empty() || input.len() > 256 { return Err(ApiError::bad("Send 1 to 256 inputs.")); }
    Ok(EmbedRequest { model: r.model, input, format })
}

/// float: a JSON list. base64: the little-endian f32 bytes in standard
/// base64, which the OpenAI Python and Node SDKs request by default.
pub fn embedding_value(vector: &[f32], format: EmbedFormat) -> Value {
    match format {
        EmbedFormat::Float => json!(vector),
        EmbedFormat::Base64 => {
            use base64::Engine as _;
            let bytes: Vec<u8> = vector.iter().flat_map(|f| f.to_le_bytes()).collect();
            json!(base64::engine::general_purpose::STANDARD.encode(bytes))
        }
    }
}

pub fn embeddings_response(model: &str, outs: Vec<EmbedOut>, format: EmbedFormat) -> Value {
    let tokens: u32 = outs.iter().map(|o| o.tokens).sum();
    let truncated: Vec<usize> = outs.iter().enumerate().filter(|(_, o)| o.truncated).map(|(i, _)| i).collect();
    let data: Vec<Value> = outs.iter().enumerate()
        .map(|(i, o)| json!({"object": "embedding", "index": i, "embedding": embedding_value(&o.vector, format)})).collect();
    let mut usage = json!({"prompt_tokens": tokens, "total_tokens": tokens});
    if !truncated.is_empty() { usage["truncated_inputs"] = json!(truncated); }
    json!({"object": "list", "data": data, "model": model, "usage": usage})
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Kind { Chat, Text }

pub fn usage(prompt: u32, completion: u32) -> Value {
    json!({"prompt_tokens": prompt, "completion_tokens": completion, "total_tokens": prompt + completion})
}

/// `raw` is the model's whole reply. Chat: thinking goes to
/// `message.reasoning_content` (only when there is some), the answer to
/// `content`. Completions: thinking is dropped from `text`.
pub fn full_response(kind: Kind, id: &str, model: &str, created: i64, raw: &str, finish: Finish, prompt: u32, completion: u32) -> Value {
    let parts = split_full(raw);
    match kind {
        Kind::Chat => {
            let mut message = json!({"role": "assistant", "content": parts.content});
            if !parts.reasoning.is_empty() { message["reasoning_content"] = json!(parts.reasoning); }
            json!({
                "id": id, "object": "chat.completion", "created": created, "model": model,
                "choices": [{"index": 0, "message": message, "finish_reason": finish.as_str()}],
                "usage": usage(prompt, completion),
            })
        }
        Kind::Text => json!({
            "id": id, "object": "text_completion", "created": created, "model": model,
            "choices": [{"index": 0, "text": parts.content, "logprobs": null, "finish_reason": finish.as_str()}],
            "usage": usage(prompt, completion),
        }),
    }
}

/// One SSE `data:` line. `first` adds the assistant role (chat only).
pub fn chunk(kind: Kind, id: &str, model: &str, created: i64, text: Option<&str>, first: bool, finish: Option<Finish>) -> String {
    delta_chunk(kind, id, model, created, None, text, first, finish)
}

/// Chat deltas carry thinking as `delta.reasoning_content`; completions never
/// carry it.
pub fn delta_chunk(kind: Kind, id: &str, model: &str, created: i64, reasoning: Option<&str>, text: Option<&str>, first: bool, finish: Option<Finish>) -> String {
    let v = match kind {
        Kind::Chat => {
            let mut delta = serde_json::Map::new();
            if first { delta.insert("role".into(), json!("assistant")); }
            if let Some(r) = reasoning { delta.insert("reasoning_content".into(), json!(r)); }
            if let Some(t) = text { delta.insert("content".into(), json!(t)); }
            json!({"id": id, "object": "chat.completion.chunk", "created": created, "model": model,
                   "choices": [{"index": 0, "delta": delta, "finish_reason": finish.map(Finish::as_str)}]})
        }
        Kind::Text => json!({"id": id, "object": "text_completion", "created": created, "model": model,
                   "choices": [{"index": 0, "text": text.unwrap_or(""), "logprobs": null, "finish_reason": finish.map(Finish::as_str)}]}),
    };
    format!("data: {v}\n\n")
}

/// SSE lines for one split piece of streamed text: thinking first, then the
/// answer. Empty when the splitter is still holding a possible tag.
pub fn part_chunks(kind: Kind, id: &str, model: &str, created: i64, parts: &Parts, sent_role: &mut bool) -> String {
    let mut out = String::new();
    if kind == Kind::Chat && !parts.reasoning.is_empty() {
        let first = !std::mem::replace(sent_role, true);
        out.push_str(&delta_chunk(kind, id, model, created, Some(&parts.reasoning), None, first, None));
    }
    if !parts.content.is_empty() {
        let first = !std::mem::replace(sent_role, true);
        out.push_str(&delta_chunk(kind, id, model, created, None, Some(&parts.content), first && kind == Kind::Chat, None));
    }
    out
}

pub fn usage_chunk(kind: Kind, id: &str, model: &str, created: i64, prompt: u32, completion: u32) -> String {
    let object = if kind == Kind::Chat { "chat.completion.chunk" } else { "text_completion" };
    format!("data: {}\n\n", json!({"id": id, "object": object, "created": created, "model": model, "choices": [], "usage": usage(prompt, completion)}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chat_accepts_sdk_shapes() {
        let p = parse_chat(br#"{"model":"m","messages":[{"role":"developer","content":"be brief"},{"role":"user","content":[{"type":"text","text":"hi "},{"type":"text","text":"there"}]}],"stream":true,"stream_options":{"include_usage":true},"max_completion_tokens":9,"temperature":0,"stop":"END","tools":[]}"#).unwrap();
        assert!(p.stream && p.include_usage);
        assert_eq!(p.max_tokens, Some(9));
        assert_eq!(p.sampling.temperature, 0.0);
        assert_eq!(p.stop, vec!["END".to_string()]);
        let Prompt::Chat(m, _) = p.prompt else { panic!() };
        assert_eq!(m[0].role, "system");
        assert_eq!(m[1].content, "hi there");
    }

    #[test]
    fn chat_refuses_what_it_cannot_honour() {
        for body in [
            r#"{"messages":[{"role":"user","content":"x"}],"tools":[{"type":"function"}]}"#,
            r#"{"messages":[{"role":"tool","content":"x"}]}"#,
            r#"{"messages":[{"role":"user","content":[{"type":"image_url","image_url":{"url":"x"}}]}]}"#,
            r#"{"messages":[{"role":"user","content":"x"}],"n":2}"#,
            r#"{"messages":[{"role":"user","content":"x"}],"response_format":{"type":"json_object"}}"#,
            r#"{"messages":[]}"#,
            r#"{"messages":[{"role":"user","content":"x"}],"temperature":3}"#,
            r#"not json"#,
        ] {
            assert_eq!(parse_chat(body.as_bytes()).unwrap_err().status, 400, "{body}");
        }
    }

    #[test]
    fn completion_and_embedding_inputs() {
        let p = parse_completion(br#"{"prompt":["Once"],"max_tokens":5}"#).unwrap();
        assert_eq!(p.prompt, Prompt::Text("Once".into()));
        assert_eq!(parse_completion(br#"{"prompt":"x"}"#).unwrap().max_tokens, Some(16));
        assert!(parse_completion(br#"{"prompt":["a","b"]}"#).is_err());
        assert_eq!(parse_embeddings(br#"{"input":"a"}"#).unwrap().input, vec!["a"]);
        assert_eq!(parse_embeddings(br#"{"model":"e","input":["a","b"]}"#).unwrap().input.len(), 2);
        assert!(parse_embeddings(br#"{"input":[]}"#).is_err());
        // The OpenAI Python and Node SDKs send base64 by default.
        assert_eq!(parse_embeddings(br#"{"input":"a","encoding_format":"base64"}"#).unwrap().format, EmbedFormat::Base64);
        assert_eq!(parse_embeddings(br#"{"input":"a","encoding_format":"float"}"#).unwrap().format, EmbedFormat::Float);
        assert!(parse_embeddings(br#"{"input":"a","encoding_format":"int8"}"#).unwrap_err().message.contains("float or base64"));
        // Token ids from another tokenizer: a clear 400, not a JSON error.
        for body in [r#"{"input":[1,2,3]}"#, r#"{"input":[[1,2],[3]]}"#] {
            let e = parse_embeddings(body.as_bytes()).unwrap_err();
            assert_eq!(e.status, 400);
            assert!(e.message.contains("Token id input is not supported"), "{}", e.message);
        }
    }

    #[test]
    fn embeddings_base64_is_little_endian_f32() {
        use base64::Engine as _;
        let v = embedding_value(&[1.0, -2.5], EmbedFormat::Base64);
        let bytes = base64::engine::general_purpose::STANDARD.decode(v.as_str().unwrap()).unwrap();
        let back: Vec<f32> = bytes.chunks(4).map(|c| f32::from_le_bytes(c.try_into().unwrap())).collect();
        assert_eq!(back, vec![1.0, -2.5]);
        assert_eq!(embedding_value(&[0.5], EmbedFormat::Float), json!([0.5]));
        let r = embeddings_response("hb-file-search-embedding", vec![
            EmbedOut { vector: vec![1.0], tokens: 3, truncated: false },
            EmbedOut { vector: vec![2.0], tokens: 512, truncated: true },
        ], EmbedFormat::Float);
        assert_eq!(r["model"], "hb-file-search-embedding");
        assert_eq!(r["usage"]["prompt_tokens"], 515);
        assert_eq!(r["usage"]["truncated_inputs"], json!([1]));
        assert_eq!(r["data"][1]["index"], 1);
    }

    // G-review-r1 P2-4: parsing never writes /think or /no_think; the backend applies the
    // request only for architectures that read it (engine::thinking::api_messages).
    #[test]
    fn thinking_request_flags_are_carried_not_written() {
        let p = |body: &str| { let p = parse_chat(body.as_bytes()).unwrap(); let Prompt::Chat(m, t) = p.prompt else { panic!() }; (m, t) };
        let (m, t) = p(r#"{"messages":[{"role":"user","content":"x"}],"chat_template_kwargs":{"enable_thinking":true}}"#);
        assert_eq!((m.len(), m[0].role.as_str(), t), (1, "user", Some(true)));
        let (m, t) = p(r#"{"messages":[{"role":"system","content":"Be brief."},{"role":"user","content":"x"}],"think":false}"#);
        assert_eq!((m[0].content.as_str(), t), ("Be brief.", Some(false)));
        assert_eq!(p(r#"{"messages":[{"role":"user","content":"x"}],"reasoning_effort":"high"}"#).1, Some(true));
        let (m, t) = p(r#"{"messages":[{"role":"user","content":"x"}],"reasoning_effort":"none"}"#);
        assert_eq!((m.len(), t), (1, Some(false)));
        // No flag: the server default.
        assert_eq!(p(r#"{"messages":[{"role":"user","content":"x"}]}"#), (vec![GenMessage { role: "user".into(), content: "x".into() }], None));
    }

    #[test]
    fn chat_reply_puts_thinking_in_reasoning_content() {
        let full = full_response(Kind::Chat, "id", "m", 1, "<think>\nplan\n</think>\n\nAnswer", Finish::Stop, 1, 2);
        assert_eq!(full["choices"][0]["message"]["content"], "Answer");
        assert_eq!(full["choices"][0]["message"]["reasoning_content"], "plan");
        let plain = full_response(Kind::Chat, "id", "m", 1, "Answer", Finish::Stop, 1, 2);
        assert!(plain["choices"][0]["message"].get("reasoning_content").is_none());
        let text = full_response(Kind::Text, "id", "m", 1, "<think>x</think> y", Finish::Stop, 1, 2);
        assert_eq!(text["choices"][0]["text"], "y");
        let mut sent = false;
        let parts = Parts { reasoning: "r".into(), content: "c".into() };
        let sse = part_chunks(Kind::Chat, "id", "m", 1, &parts, &mut sent);
        let lines: Vec<Value> = sse.split("\n\n").filter(|l| !l.is_empty()).map(|l| serde_json::from_str(l.trim_start_matches("data: ")).unwrap()).collect();
        assert_eq!(lines[0]["choices"][0]["delta"]["reasoning_content"], "r");
        assert_eq!(lines[0]["choices"][0]["delta"]["role"], "assistant");
        assert_eq!(lines[1]["choices"][0]["delta"]["content"], "c");
        assert!(lines[1]["choices"][0]["delta"].get("role").is_none());
        assert!(part_chunks(Kind::Text, "id", "m", 1, &Parts { reasoning: "r".into(), content: String::new() }, &mut sent).is_empty());
    }

    #[test]
    fn stream_chunks_follow_the_openai_shape() {
        let c = chunk(Kind::Chat, "id1", "m", 1, Some("hi"), true, None);
        let v: Value = serde_json::from_str(c.trim_start_matches("data: ").trim()).unwrap();
        assert_eq!(v["choices"][0]["delta"]["role"], "assistant");
        assert_eq!(v["choices"][0]["delta"]["content"], "hi");
        assert!(v["choices"][0]["finish_reason"].is_null());
        let end = chunk(Kind::Chat, "id1", "m", 1, None, false, Some(Finish::Length));
        assert!(end.contains(r#""finish_reason":"length""#));
        let full = full_response(Kind::Text, "id", "m", 1, "t", Finish::Stop, 2, 3);
        assert_eq!(full["usage"]["total_tokens"], 5);
        assert_eq!(full["choices"][0]["text"], "t");
    }
}

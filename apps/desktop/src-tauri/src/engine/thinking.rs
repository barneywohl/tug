//! Normal local chat reasoning policy and a bounded native thinking phase.
pub const MAX_THINKING_TOKENS: u32 = 1500;
pub const MAX_THINKING_MS: u64 = 60_000;

pub fn enabled(system: &str) -> bool {
    system.lines().rev().find(|l| !l.trim().is_empty()).map(str::trim) == Some("/think")
}
pub fn small_local(id: &str, name: &str) -> bool {
    if id.starts_with("ollama:") || id.starts_with("account:") { return false; }
    let text = format!("{id} {name}").to_lowercase();
    text.split(|c: char| !c.is_ascii_alphanumeric() && c != '.').any(|word| {
        word.strip_suffix('b').and_then(|n| n.trim_start_matches(|c: char| !c.is_ascii_digit()).parse::<f64>().ok())
            .is_some_and(|n| n > 0.0 && n <= 9.0)
    })
}
pub fn chat_system(id: &str, name: &str, system: &str) -> String {
    if small_local(id, name) { parameter_system(1, system) } else { system.to_owned() }
}
/// A renamed/imported file still follows its measured parameter count.
pub fn parameter_system(parameters: u64, system: &str) -> String {
    if parameters > 0 && parameters <= 9_000_000_000 && !enabled(system) {
        let clean = system.trim_end();
        if clean.lines().last().map(str::trim) == Some("/no_think") { clean.to_owned() }
        else if clean.is_empty() { "/no_think".into() } else { format!("{clean}\n/no_think") }
    } else { system.to_owned() }
}
pub fn exhausted(tokens: u32, elapsed_ms: u64, pending: bool) -> bool {
    pending && (tokens >= MAX_THINKING_TOKENS || elapsed_ms >= MAX_THINKING_MS)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn small_chat_defaults_off_and_toggle_overrides() {
        for name in ["Qwen3.5 4B", "Gemma 4 E4B", "Qwen3 1.7B", "Qwen 3.5 9B"] {
            assert!(chat_system("local", name, "Be helpful").ends_with("/no_think"), "{name}");
            assert_eq!(chat_system("local", name, "Be helpful\n/think"), "Be helpful\n/think");
        }
        assert_eq!(chat_system("local", "Qwen 32B", "Be helpful"), "Be helpful");
        assert_eq!(chat_system("account:cloud", "Gemma 4B", ""), "");
    }
    #[test] fn either_thinking_budget_forces_an_answer_but_finished_thoughts_do_not() {
        assert!(!exhausted(1499, 59_999, true));
        assert!(exhausted(1500, 20_000, true));
        assert!(exhausted(10, 60_000, true));
        assert!(!exhausted(1500, 60_000, false));
    }
}


#[cfg(test)]
mod parameter_tests {
    use super::*;
    #[test] fn renamed_models_follow_native_parameter_count_and_explicit_toggle() {
        assert_eq!(parameter_system(4_000_000_000, ""), "/no_think");
        assert_eq!(parameter_system(9_000_000_000, "Notes"), "Notes\n/no_think");
        assert_eq!(parameter_system(9_000_000_001, "Notes"), "Notes");
        assert_eq!(parameter_system(4_000_000_000, "Notes\n/think"), "Notes\n/think");
        assert_eq!(parameter_system(4_000_000_000, "/no_think"), "/no_think");
    }
}


/// App-authored boundary, explicitly labelled rather than attributed to model thinking.
pub fn answer_bridge(architecture: &str) -> &'static str {
    if architecture == "gemma4" {
        "\n[Tug: thinking budget reached. Give the final answer now.]\n<channel|>"
    } else { "\n[Tug: thinking budget reached. Give the final answer now.]\n</think>\n\n" }
}
#[cfg(test)]
mod bridge_tests {
    use super::*;
    #[test] fn budget_requests_an_answer_in_each_models_own_channel() {
        assert!(answer_bridge("gemma4").ends_with("<channel|>"));
        for arch in ["qwen3", "qwen35", "qwen35moe"] {
            assert!(answer_bridge(arch).ends_with("</think>\n\n"));
            assert!(answer_bridge(arch).contains("Tug: thinking budget reached"));
        }
    }
}

/// Runtime server (127.0.0.1:11435) parity with in-app chat for Qwen models.
pub const API_THINKING_ARCHS: [&str; 3] = ["qwen3", "qwen35", "qwen35moe"];

fn last_line(text: &str) -> Option<&str> {
    text.lines().rev().find(|l| !l.trim().is_empty()).map(str::trim)
}

/// An explicit API request (`chat_template_kwargs.enable_thinking`, `think`
/// or `reasoning_effort`) written the same way the chat toggle writes it: a
/// final `/think` or `/no_think` line in the system message.
pub fn request_system(system: &str, thinking: bool) -> String {
    let clean = system.trim_end();
    let marker = if thinking { "/think" } else { "/no_think" };
    if last_line(clean) == Some(marker) { clean.to_owned() }
    else if clean.is_empty() { marker.to_owned() } else { format!("{clean}\n{marker}") }
}

/// Apply API thinking to messages, for Qwen-family architectures only (others
/// never read `/think` or `/no_think`, and some templates reject a system
/// message). An explicit request (`request`: on or off) is written first; then
/// Qwen models of 9B or less get `/no_think` unless thinking was asked for.
/// Returns true when the prompt must also get the pre-closed empty think block
/// (any size), exactly like the chat engine's non-thinking generation prefix.
pub fn api_messages(architecture: &str, parameters: u64, request: Option<bool>, messages: &mut Vec<super::GenMessage>) -> bool {
    if !API_THINKING_ARCHS.contains(&architecture) { return false; }
    if let Some(on) = request {
        match messages.iter_mut().find(|m| m.role == "system") {
            Some(system) => system.content = request_system(&system.content, on),
            None => messages.insert(0, super::GenMessage { role: "system".into(), content: request_system("", on) }),
        }
    }
    if let Some(system) = messages.iter_mut().find(|m| m.role == "system") {
        system.content = parameter_system(parameters, &system.content);
    } else {
        let system = parameter_system(parameters, "");
        if !system.is_empty() { messages.insert(0, super::GenMessage { role: "system".into(), content: system }); }
    }
    messages.iter().any(|m| m.role == "system" && last_line(&m.content) == Some("/no_think"))
}

#[cfg(test)]
mod api_tests {
    use super::*;
    use crate::engine::GenMessage;
    fn msg(role: &str, content: &str) -> GenMessage { GenMessage { role: role.into(), content: content.into() } }

    #[test] fn api_small_qwen_defaults_to_no_think_like_chat() {
        for arch in ["qwen3", "qwen35", "qwen35moe"] {
            let mut m = vec![msg("user", "hi")];
            assert!(api_messages(arch, 4_000_000_000, None, &mut m), "{arch}");
            assert_eq!(m[0].role, "system");
            assert_eq!(m[0].content, "/no_think");
            let mut m = vec![msg("system", "Be brief."), msg("user", "hi")];
            assert!(api_messages(arch, 9_000_000_000, None, &mut m));
            assert_eq!(m[0].content, "Be brief.\n/no_think");
        }
    }
    // G-review-r1 P2-4: an API thinking request is honoured only where the arch reads it.
    #[test] fn api_thinking_request_only_reaches_qwen_family() {
        for arch in ["qwen3", "qwen35", "qwen35moe"] {
            let mut m = vec![msg("user", "hi")];
            assert!(!api_messages(arch, 4_000_000_000, Some(true), &mut m), "{arch}");
            assert_eq!((m[0].role.as_str(), m[0].content.as_str()), ("system", "/think"));
            let mut m = vec![msg("system", "Be brief."), msg("user", "hi")];
            assert!(api_messages(arch, 32_000_000_000, Some(false), &mut m), "{arch}");
            assert_eq!(m[0].content, "Be brief.\n/no_think");
        }
        for arch in ["llama", "gemma2", "gemma3", "mistral3", "phi3", ""] {
            for request in [Some(true), Some(false), None] {
                let mut m = vec![msg("user", "hi")];
                assert!(!api_messages(arch, 4_000_000_000, request, &mut m), "{arch}");
                assert_eq!(m, vec![msg("user", "hi")], "{arch} {request:?}");
                let mut m = vec![msg("system", "Be brief."), msg("user", "hi")];
                api_messages(arch, 4_000_000_000, request, &mut m);
                assert_eq!(m[0].content, "Be brief.", "{arch} {request:?}");
            }
        }
    }
    #[test] fn api_thinking_request_and_big_models_keep_thinking() {
        let mut m = vec![msg("system", &request_system("Be brief.", true)), msg("user", "hi")];
        assert!(!api_messages("qwen35", 4_000_000_000, None, &mut m));
        assert_eq!(m[0].content, "Be brief.\n/think");
        let mut m = vec![msg("user", "hi")];
        assert!(!api_messages("qwen3", 32_000_000_000, None, &mut m));
        assert_eq!(m.len(), 1, "big models are untouched");
        // An explicit off request pre-closes even a big model.
        let mut m = vec![msg("system", &request_system("", false)), msg("user", "hi")];
        assert!(api_messages("qwen3", 32_000_000_000, None, &mut m));
        // Other architectures are never touched.
        let mut m = vec![msg("user", "hi")];
        assert!(!api_messages("llama", 1_000_000_000, None, &mut m));
        assert_eq!(m.len(), 1);
        assert_eq!(request_system("x\n/no_think", false), "x\n/no_think");
    }
}

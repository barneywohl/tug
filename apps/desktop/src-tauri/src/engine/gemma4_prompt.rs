//! Text-only subset of the pinned unsloth Gemma 4 template.
//! llama.cpp 0.1.157 loads gemma4 tensors but its legacy chat formatter does
//! not recognize <|turn>. This app sends no tools or multimodal messages.
pub fn text_prompt(messages: &[(&str, &str)]) -> Result<String, &'static str> {
    let thinking = messages.iter().any(|(role, content)| *role == "system" && super::thinking::enabled(content));
    text_prompt_with_mode(messages, thinking)
}

pub fn text_prompt_with_mode(messages: &[(&str, &str)], thinking: bool) -> Result<String, &'static str> {
    let mut prompt = String::from("<bos>");
    if thinking && !messages.first().is_some_and(|(role, _)| matches!(*role, "system" | "developer")) {
        prompt.push_str("<|turn>system\n<|think|>\n<turn|>\n");
    }
    for (index, &(role, content)) in messages.iter().enumerate() {
        if !matches!(role, "system" | "developer" | "user" | "assistant") {
            return Err("Gemma 4 text chat does not support this message role.");
        }
        let mapped = if index == 0 && role == "developer" {
            "system"
        } else if role == "assistant" {
            "model"
        } else {
            role
        };
        let continuation = role == "assistant" && index > 0 && messages[index - 1].0 == "assistant";
        if !continuation {
            prompt.push_str(&format!("<|turn>{mapped}\n"));
        }
        if thinking && index == 0 && matches!(role, "system" | "developer") { prompt.push_str("<|think|>\n"); }
        if role == "assistant" {
            // Same strip_thinking macro as the exact file's embedded Jinja.
            let visible: String = content
                .split("<channel|>")
                .map(|part| part.split("<|channel>").next().unwrap_or(""))
                .collect();
            prompt.push_str(visible.trim());
        } else {
            prompt.push_str(content.trim());
        }
        if !(role == "assistant"
            && messages
                .get(index + 1)
                .is_some_and(|next| next.0 == "assistant"))
        {
            prompt.push_str("<turn|>\n");
        }
    }
    prompt.push_str("<|turn>model\n");
    Ok(prompt)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn system_user_and_history_use_gemma4_turns_and_one_bos() {
        assert_eq!(text_prompt(&[("system", " Be kind. "), ("user", "Hi"), ("assistant", "Hello"), ("user", "Again")]).unwrap(),
            "<bos><|turn>system\nBe kind.<turn|>\n<|turn>user\nHi<turn|>\n<|turn>model\nHello<turn|>\n<|turn>user\nAgain<turn|>\n<|turn>model\n");
    }
    #[test]
    fn developer_maps_to_first_system_and_assistant_continuations_stay_together() {
        assert_eq!(text_prompt(&[("developer", "Guide"), ("user", "Hi"), ("assistant", "One"), ("assistant", "Two")]).unwrap(),
            "<bos><|turn>system\nGuide<turn|>\n<|turn>user\nHi<turn|>\n<|turn>model\nOneTwo<turn|>\n<|turn>model\n");
    }
    #[test]
    fn removes_thought_channels_from_history() {
        assert_eq!(
            text_prompt(&[("assistant", "<|channel>thought\nprivate<channel|> Answer ")]).unwrap(),
            "<bos><|turn>model\nAnswer<turn|>\n<|turn>model\n"
        );
    }
    #[test]
    fn refuses_tool_and_multimodal_roles() {
        assert!(text_prompt(&[("tool", "output")]).is_err());
    }
}


#[cfg(test)]
mod thinking_tests {
    use super::*;
    #[test]
    fn gemma_toggle_uses_pinned_templates_first_system_thinking_token() {
        assert_eq!(text_prompt(&[("system", "Be helpful.\n/think"), ("user", "Hi")]).unwrap(),
            "<bos><|turn>system\n<|think|>\nBe helpful.\n/think<turn|>\n<|turn>user\nHi<turn|>\n<|turn>model\n");
        assert!(!text_prompt(&[("system", "/no_think"), ("user", "Hi")]).unwrap().contains("<|think|>"));
    }
}


#[cfg(test)]
mod trimmed_history_tests {
    use super::*;
    #[test] fn chat_thinking_mode_survives_trimming_old_system_turn() {
        assert_eq!(text_prompt_with_mode(&[("user", "Next question")], true).unwrap(),
            "<bos><|turn>system\n<|think|>\n<turn|>\n<|turn>user\nNext question<turn|>\n<|turn>model\n");
    }
}

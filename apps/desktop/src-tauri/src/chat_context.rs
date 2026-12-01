//! Chat history that fits the loaded model's context window.
//!
//! The engine's own fallback (engine/llama.rs `build_prompt`) drops messages
//! from index 0 when a prompt is too long, and index 0 is the system prompt.
//! A long chat then lost its instructions first. Here the host trims BEFORE
//! the engine sees the request: the system prompt always stays, the newest
//! turns are kept while a conservative token estimate fits, and room is left
//! for the reply. The engine's fallback should then never fire.

use crate::engine::GenMessage;
use std::collections::HashSet;
use std::sync::{Mutex, OnceLock};

/// Template tokens around each message (ChatML-style role markers use about 5).
const PER_MESSAGE_OVERHEAD: usize = 6;

/// Token estimate by character class, calibrated on the Qwen3 and LFM2 tokenizers.
/// Close for English prose (common words are one token each) and never low for
/// the text that splits finely: every digit, symbol and non-ASCII character
/// counts as a whole token (4-byte characters such as emoji as 3), and a
/// whitespace run counts unless it is the single space before a word.
/// Long runs of rare letters (random strings) can still be undercounted;
/// the margin in `prompt_budget` absorbs ordinary names and code.
pub fn estimate_text(text: &str) -> usize {
    let chars: Vec<char> = text.chars().collect();
    let mut total = 0.0f64;
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c.is_ascii_alphabetic() {
            let mut j = i;
            while j < chars.len() && chars[j].is_ascii_alphabetic() { j += 1; }
            // camelCase pieces tokenize apart; capitals cost more than lower case.
            let mut seg_start = i;
            for k in i..=j {
                let split = k == j || (k > seg_start && chars[k].is_ascii_uppercase() && chars[k - 1].is_ascii_lowercase());
                if split {
                    let seg = &chars[seg_start..k];
                    let upper = seg.iter().filter(|c| c.is_ascii_uppercase()).count();
                    let cost = if upper > 1 { (seg.len() - upper) as f64 * 0.2 + upper as f64 * 0.5 } else { seg.len() as f64 * 0.2 };
                    total += cost.max(1.0);
                    seg_start = k;
                }
            }
            i = j;
        } else if c.is_whitespace() {
            let mut j = i;
            while j < chars.len() && chars[j].is_whitespace() { j += 1; }
            let run = &chars[i..j];
            let before_word = run == [' '] && chars.get(j).is_some_and(|c| c.is_ascii_alphabetic());
            let newline = run.iter().any(|c| *c == '\n' || *c == '\r');
            let indent = newline && matches!(run.last(), Some(' ' | '\t'));
            if !before_word { total += if indent { 2.0 } else { 1.0 }; }
            i = j;
        } else {
            total += if (c as u32) < 0x10000 { 1.0 } else { 3.0 };
            i += 1;
        }
    }
    total.ceil() as usize
}

pub fn estimate_tokens(m: &GenMessage) -> usize {
    estimate_text(&m.content) + PER_MESSAGE_OVERHEAD
}

/// Prompt tokens allowed for a context window. engine/llama.rs `generation_limits`
/// keeps min(256, n/4) + 8 tokens for the reply when chat_send asks for the whole
/// window; the host keeps that too, plus a margin of n/32 + 8 for estimate error
/// and the generation prompt, so the engine never has to drop the system prompt.
pub fn prompt_budget(context_tokens: usize) -> usize {
    let engine_reply = (context_tokens / 4).min(256) + 8;
    context_tokens.saturating_sub(engine_reply + context_tokens / 32 + 8)
}

/// Keep the system prompt (if any) and the newest turns that fit `context_tokens`.
/// The last message (the current question) is always kept. The kept turns are a
/// contiguous tail that starts with a user turn. Returns (messages, trimmed).
pub fn fit_history(messages: Vec<GenMessage>, context_tokens: usize) -> (Vec<GenMessage>, bool) {
    let budget = prompt_budget(context_tokens);
    let (system, turns): (Vec<GenMessage>, Vec<GenMessage>) = {
        let mut system = Vec::new();
        let mut rest = messages;
        if rest.first().is_some_and(|m| m.role == "system") { system.push(rest.remove(0)); }
        (system, rest)
    };
    if turns.is_empty() { return (system, false); }
    let mut used: usize = system.iter().map(estimate_tokens).sum();
    let mut start = turns.len() - 1;
    used += estimate_tokens(&turns[start]);
    while start > 0 {
        let cost = estimate_tokens(&turns[start - 1]);
        if used + cost > budget { break; }
        used += cost;
        start -= 1;
    }
    // Chat templates expect the first turn after the system prompt to be the user's.
    while start < turns.len() - 1 && turns[start].role != "user" { start += 1; }
    let trimmed = start > 0;
    let mut out = system;
    out.extend(turns.into_iter().skip(start));
    (out, trimmed)
}

fn trimmed_replies() -> &'static Mutex<HashSet<String>> {
    static SET: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
    SET.get_or_init(|| Mutex::new(HashSet::new()))
}

/// Remember that this reply's request left older turns out, so the engine's
/// Complete event reports `history_complete: false` honestly.
pub fn mark_trimmed(message_id: &str) {
    if let Ok(mut set) = trimmed_replies().lock() { set.insert(message_id.to_owned()); }
}

/// True once for a reply whose request was trimmed by the host.
pub fn take_trimmed(message_id: &str) -> bool {
    trimmed_replies().lock().map(|mut set| set.remove(message_id)).unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn msg(role: &str, content: String) -> GenMessage { GenMessage { role: role.into(), content } }

    /// A 30-turn chat (user + assistant per turn) and the 31st question, over the window.
    fn long_chat() -> Vec<GenMessage> {
        let mut m = vec![msg("system", "You are a pirate. Always answer like a pirate.\n/no_think".into())];
        for i in 0..30 {
            m.push(msg("user", format!("Question {i}: {}", "tell me more about the sea ".repeat(10))));
            m.push(msg("assistant", format!("Answer {i}: {}", "arr the sea is wide and deep ".repeat(12))));
        }
        m.push(msg("user", "Question 30: who are you?".into()));
        m
    }

    #[test]
    fn long_chat_keeps_system_prompt_and_newest_turns_within_budget() {
        let all = long_chat();
        let total: usize = all.iter().map(estimate_tokens).sum();
        assert!(total > prompt_budget(4096), "fixture must overflow the window, total={total}");
        let (kept, trimmed) = fit_history(all.clone(), 4096);
        assert!(trimmed, "a chat over the window is reported as trimmed");
        assert_eq!(kept[0], all[0], "the system prompt is never dropped");
        assert_eq!(kept.last(), all.last(), "the current question is always sent");
        assert_eq!(kept[1].role, "user", "the kept tail starts with a user turn");
        // The kept turns are exactly the newest ones, in order.
        let tail = &all[all.len() - (kept.len() - 1)..];
        assert_eq!(&kept[1..], tail);
        let used: usize = kept.iter().map(estimate_tokens).sum();
        assert!(used <= prompt_budget(4096), "used={used}");
        // As many recent turns as fit: one more user+assistant pair would not.
        let next_pair: usize = all[all.len() - kept.len() - 1..all.len() - kept.len() + 1].iter().map(estimate_tokens).sum();
        assert!(used + next_pair > prompt_budget(4096));
        assert!(kept.len() >= 1 + 2 * 8 + 1, "keeps a useful number of turns, kept {}", kept.len());
    }

    #[test]
    fn reply_room_is_reserved() {
        assert_eq!(prompt_budget(4096), 4096 - (256 + 8) - 128 - 8);
        assert_eq!(prompt_budget(1024), 1024 - (256 + 8) - 32 - 8);
        assert!(prompt_budget(4096) < engine_prompt_budget(4096));
    }

    #[test]
    fn short_chat_is_unchanged() {
        let m = vec![msg("system", "Be brief.".into()), msg("user", "Hi".into()), msg("assistant", "Hello".into()), msg("user", "Bye".into())];
        assert_eq!(fit_history(m.clone(), 4096), (m, false));
    }

    #[test]
    fn oversized_question_still_keeps_system_and_question() {
        let m = vec![msg("system", "Be brief.".into()), msg("user", "old".into()), msg("assistant", "reply".into()), msg("user", "x".repeat(20_000))];
        let (kept, trimmed) = fit_history(m.clone(), 4096);
        assert!(trimmed);
        assert_eq!(kept, vec![m[0].clone(), m[3].clone()]);
    }

    #[test]
    fn no_system_prompt_is_fine() {
        let m: Vec<_> = long_chat().into_iter().skip(1).collect();
        let (kept, trimmed) = fit_history(m.clone(), 4096);
        assert!(trimmed);
        assert_eq!(kept[0].role, "user");
        assert_eq!(kept.last(), m.last());
    }

    // ---- Calibrated against the real tokenizers (Qwen/Qwen3-0.6B and LiquidAI/LFM2-350M
    // tokenizer.json, counted with HF `tokenizers`, max of the two per message).
    // ChatML wraps each message in about 5 tokens; the generation prompt adds 3.
    const REAL_WRAP: usize = 5;
    const REAL_GEN_PROMPT: usize = 3;
    /// What engine/llama.rs `generation_limits` keeps for the prompt when chat_send asks for
    /// the whole window: n_ctx - (min(256, n_ctx / 4) + 8).
    fn engine_prompt_budget(n_ctx: usize) -> usize { n_ctx - ((n_ctx / 4).min(256) + 8) }
    const SYSTEM: &str = "You are a pirate. Always answer like a pirate.\n/no_think";
    const SYSTEM_REAL: usize = 17;

    struct Shape { user: String, user_real: usize, asst: String, asst_real: usize }
    fn english() -> Shape { Shape {
        user: "Tell me more about the harbor, the boats and the people who work there.".into(), user_real: 16,
        asst: "When the tide comes in, the harbor fills with small boats and the fishermen begin their long day. Most of them have worked these waters for decades, and they know every rock and current by heart. In the evening, the light turns gold over the water, and the town gathers at the pier to watch the catch come in. Children run between the crates while older folks trade stories about storms they survived years ago.".into(), asst_real: 85 } }
    fn digits() -> Shape { Shape {
        user: format!("Add these up: {}", (1u64..=40).map(|i| ((i * 7919 * 104729) % 100_000_000).to_string()).collect::<Vec<_>>().join(" ")), user_real: 361,
        asst: (1..=12u64).map(|i| format!("| {i} | {:.4} | {} | 2026-11-{:02} |", i as f64 * 3.14159, i * i, i % 28 + 1)).collect::<Vec<_>>().join("\n"), asst_real: 348 } }
    fn cjk() -> Shape { Shape {
        user: "今天天气很好，我们去公园散步吧。海洋很大，很深，里面有很多鱼。".repeat(3), user_real: 81,
        asst: "今日はとても良い天気ですね。海は広くて深いです。".repeat(8), asst_real: 120 } }

    /// `turns` answered turns plus the current question; returns (messages, real token counts).
    fn shaped_chat(shape: &Shape, turns: usize) -> (Vec<GenMessage>, Vec<usize>) {
        let mut m = vec![msg("system", SYSTEM.into())];
        let mut real = vec![SYSTEM_REAL];
        for _ in 0..turns {
            m.push(msg("user", shape.user.clone())); real.push(shape.user_real);
            m.push(msg("assistant", shape.asst.clone())); real.push(shape.asst_real);
        }
        m.push(msg("user", shape.user.clone())); real.push(shape.user_real);
        (m, real)
    }
    fn real_prompt(counts: &[usize]) -> usize { counts.iter().map(|c| c + REAL_WRAP).sum::<usize>() + REAL_GEN_PROMPT }
    /// Real prompt tokens of what the host kept: the system prompt plus the kept tail.
    fn kept_real(all: &[usize], kept_len: usize) -> usize {
        let mut c = vec![all[0]];
        c.extend_from_slice(&all[all.len() - (kept_len - 1)..]);
        real_prompt(&c)
    }
    /// The most real prompt tokens any user-first tail plus the system prompt can use within the engine budget.
    fn best_real_fit(all: &[usize], budget: usize) -> usize {
        (1..all.len()).rev().step_by(2).map(|start| { let mut c = vec![all[0]]; c.extend_from_slice(&all[start..]); real_prompt(&c) })
            .filter(|t| *t <= budget).max().unwrap()
    }

    #[test]
    fn calibration_texts_match_the_counted_bytes() {
        assert_eq!(english().user.len(), 71); assert_eq!(english().asst.len(), 411);
        assert_eq!(digits().user.len(), 370); assert_eq!(digits().asst.len(), 407);
        assert_eq!(cjk().user.len(), 279); assert_eq!(cjk().asst.len(), 576);
        assert_eq!(SYSTEM.len(), 56);
    }

    #[test]
    fn english_long_chat_keeps_at_least_85_percent_of_what_fits() {
        // 40 turns: about 4500 real tokens, more than the 4096 window holds.
        let (m, real) = shaped_chat(&english(), 40);
        assert!(real_prompt(&real) > engine_prompt_budget(4096));
        let budget = engine_prompt_budget(4096);
        let (kept, trimmed) = fit_history(m.clone(), 4096);
        assert!(trimmed);
        assert_eq!(kept[0], m[0]);
        let used = kept_real(&real, kept.len());
        let best = best_real_fit(&real, budget);
        assert!(used <= budget, "used={used} budget={budget}");
        assert!(used * 100 >= best * 85, "kept {used} real tokens of {best} that fit ({} messages)", kept.len());
    }

    #[test]
    fn digit_heavy_chat_never_exceeds_the_engine_prompt_budget() {
        let (m, real) = shaped_chat(&digits(), 20);
        let (kept, _) = fit_history(m.clone(), 4096);
        assert_eq!(kept[0], m[0], "system prompt kept");
        let used = kept_real(&real, kept.len());
        assert!(used <= engine_prompt_budget(4096), "used={used} > {} so the engine would drop the system prompt", engine_prompt_budget(4096));
    }

    #[test]
    fn cjk_chat_never_exceeds_the_engine_prompt_budget() {
        let (m, real) = shaped_chat(&cjk(), 20);
        let (kept, _) = fit_history(m.clone(), 4096);
        assert_eq!(kept[0], m[0], "system prompt kept");
        let used = kept_real(&real, kept.len());
        assert!(used <= engine_prompt_budget(4096), "used={used}");
    }

    #[test]
    fn trimmed_marker_is_taken_once() {
        mark_trimmed("reply-x");
        assert!(take_trimmed("reply-x"));
        assert!(!take_trimmed("reply-x"));
    }
}

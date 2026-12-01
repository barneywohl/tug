//! Split model thinking from the answer for API replies.
//!
//! Qwen-style models write `<think>...</think>` before the answer. Chat
//! replies put that text in `reasoning_content` and only the answer in
//! `content`; the completions endpoint drops it. Same rules as the app's
//! splitter (src/w3/reasoning.ts): `<think>`, `<thinking>` and `<reasoning>`
//! tags, any case; a possible tag split across tokens is held until the next
//! token decides it; and a lone `</think>` means the chat template opened the
//! block before generation, so the text before it was thinking.

const TAGS: [(&str, bool); 6] = [
    ("<think>", true), ("</think>", false),
    ("<thinking>", true), ("</thinking>", false),
    ("<reasoning>", true), ("</reasoning>", false),
];

#[derive(Debug, Default, Clone, PartialEq)]
pub struct Parts {
    pub reasoning: String,
    pub content: String,
}

impl Parts {
    fn add(&mut self, other: Parts) {
        self.reasoning.push_str(&other.reasoning);
        self.content.push_str(&other.content);
    }
}

/// Streaming state machine (stop.rs style): feed text as it arrives.
pub struct ThinkSplit {
    held: String,
    depth: u32,
    /// Drop whitespace right after a tag (the model's own line breaks).
    trim_next: bool,
}

impl Default for ThinkSplit {
    fn default() -> Self { Self::new() }
}

impl ThinkSplit {
    pub fn new() -> Self { ThinkSplit { held: String::new(), depth: 0, trim_next: false } }

    /// The prompt already opened a thinking block (template-opened `<think>`).
    pub fn opened() -> Self { ThinkSplit { held: String::new(), depth: 1, trim_next: true } }

    fn emit(&mut self, out: &mut Parts, text: &str) {
        let text = if self.trim_next { text.trim_start() } else { text };
        if text.is_empty() { return; }
        self.trim_next = false;
        if self.depth > 0 { out.reasoning.push_str(text) } else { out.content.push_str(text) }
    }

    pub fn push(&mut self, text: &str) -> Parts {
        let mut out = Parts::default();
        self.held.push_str(text);
        loop {
            // ASCII lowercase keeps byte offsets identical.
            let lower = self.held.to_ascii_lowercase();
            let found = TAGS.iter()
                .filter_map(|(tag, open)| lower.find(tag).map(|at| (at, tag.len(), *open)))
                .min_by_key(|(at, _, _)| *at);
            if let Some((at, len, open)) = found {
                // Whitespace before a closing tag is not part of the thought.
                let before = if open { &self.held[..at] } else { self.held[..at].trim_end() }.to_owned();
                self.emit(&mut out, &before);
                self.held.drain(..at + len);
                if open { self.depth += 1 } else { self.depth = self.depth.saturating_sub(1) }
                self.trim_next = true;
                continue;
            }
            let hold = self.held.char_indices().map(|(i, _)| i)
                .find(|&i| lower[i..].starts_with('<') && TAGS.iter().any(|(tag, _)| tag.starts_with(&lower[i..])))
                .unwrap_or(self.held.len());
            // Inside a thought, also hold trailing whitespace: it is dropped
            // if a closing tag follows.
            let hold = if self.depth > 0 { self.held[..hold].trim_end().len() } else { hold };
            let ready = self.held[..hold].to_owned();
            self.emit(&mut out, &ready);
            self.held.drain(..hold);
            return out;
        }
    }

    /// The reply ended: whatever was held is real text in the current part.
    pub fn finish(&mut self) -> Parts {
        let mut out = Parts::default();
        let rest = std::mem::take(&mut self.held);
        self.emit(&mut out, &rest);
        out
    }
}

/// A whole reply (non-stream). A first tag that closes a block means the
/// template opened it, so everything before it is thinking.
pub fn split_full(text: &str) -> Parts {
    let lower = text.to_ascii_lowercase();
    let first = TAGS.iter().filter_map(|(tag, open)| lower.find(tag).map(|at| (at, *open))).min_by_key(|(at, _)| *at);
    let mut split = if matches!(first, Some((_, false))) { ThinkSplit::opened() } else { ThinkSplit::new() };
    let mut parts = split.push(text);
    parts.add(split.finish());
    parts.reasoning.truncate(parts.reasoning.trim_end().len());
    parts
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stream(split: &mut ThinkSplit, chunks: &[&str]) -> Parts {
        let mut all = Parts::default();
        for c in chunks { all.add(split.push(c)); }
        all.add(split.finish());
        all
    }

    #[test]
    fn whole_reply_moves_thinking_out_of_the_answer() {
        let p = split_full("<think>\nThe user greets me.\n</think>\n\nHello!");
        assert_eq!(p, Parts { reasoning: "The user greets me.".into(), content: "Hello!".into() });
        // Pre-closed empty block (the no-think prompt): answer only.
        assert_eq!(split_full("<think>\n\n</think>\n\nHi"), Parts { reasoning: String::new(), content: "Hi".into() });
        // No tags: untouched, including leading spaces that completions need.
        assert_eq!(split_full(" upon a time"), Parts { reasoning: String::new(), content: " upon a time".into() });
        // Literal angle brackets are not tags.
        assert_eq!(split_full("a < b and <thin ice>").content, "a < b and <thin ice>");
        // Other tag names and case.
        assert_eq!(split_full("<THINKING>x</THINKING>y"), Parts { reasoning: "x".into(), content: "y".into() });
    }

    #[test]
    fn whole_reply_with_template_opened_block() {
        // The prompt ended with "<think>\n": the reply starts inside the block.
        let p = split_full("Let me think about it.\n</think>\n\nThe answer is 4.");
        assert_eq!(p, Parts { reasoning: "Let me think about it.".into(), content: "The answer is 4.".into() });
    }

    #[test]
    fn stream_holds_tags_split_across_chunks() {
        let mut s = ThinkSplit::new();
        let first = s.push("<thi");
        assert_eq!(first, Parts::default(), "a possible tag is held");
        let p = stream(&mut s, &["nk>\nplan", "ning</th", "ink>", "\n\nAns", "wer <", "b>"]);
        assert_eq!(p, Parts { reasoning: "planning".into(), content: "Answer <b>".into() });
    }

    #[test]
    fn stream_reasoning_and_content_arrive_in_order() {
        let mut s = ThinkSplit::new();
        assert_eq!(s.push("<think>a"), Parts { reasoning: "a".into(), content: String::new() });
        assert_eq!(s.push("b</think>"), Parts { reasoning: "b".into(), content: String::new() });
        assert_eq!(s.push("\nc"), Parts { reasoning: String::new(), content: "c".into() });
    }

    #[test]
    fn stream_with_template_opened_block() {
        let mut s = ThinkSplit::opened();
        let p = stream(&mut s, &["\nI should add.", " 2+2=4.</", "think>\n\n", "4"]);
        assert_eq!(p, Parts { reasoning: "I should add. 2+2=4.".into(), content: "4".into() });
    }

    #[test]
    fn stream_flushes_a_held_non_tag_at_the_end() {
        let mut s = ThinkSplit::new();
        assert_eq!(s.push("x <th"), Parts { reasoning: String::new(), content: "x ".into() });
        assert_eq!(s.finish(), Parts { reasoning: String::new(), content: "<th".into() });
        // A lone close tag mid-stream is dropped, never shown.
        let mut s = ThinkSplit::new();
        assert_eq!(stream(&mut s, &["a</think>b"]).content, "ab");
    }
}

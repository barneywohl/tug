//! Hold a possible stop prefix until it can be disambiguated. Drop it at EOF.
pub struct StopBuffer {
    sequences: Vec<String>,
    pending: String,
    pub stopped: bool,
}
impl StopBuffer {
    pub fn new(mut sequences: Vec<String>) -> Self {
        sequences.extend(
            [
                "<|im_end|>",
                "<|im_end|>",
                "<|eot_id|>",
                "<|end|>",
                "</s>",
                "<end_of_turn>",
            ]
            .map(str::to_owned),
        );
        sequences.retain(|s| !s.is_empty());
        sequences.sort();
        sequences.dedup();
        Self {
            sequences,
            pending: String::new(),
            stopped: false,
        }
    }
    pub fn push(&mut self, text: &str) -> String {
        if self.stopped {
            return String::new();
        }
        self.pending.push_str(text);
        if let Some(at) = self
            .sequences
            .iter()
            .filter_map(|s| self.pending.find(s))
            .min()
        {
            self.stopped = true;
            let out = self.pending[..at].to_owned();
            self.pending.clear();
            return out;
        }
        let held = self
            .pending
            .char_indices()
            .map(|(at, _)| at)
            .find(|at| {
                self.sequences
                    .iter()
                    .any(|s| s.starts_with(&self.pending[*at..]))
            })
            .unwrap_or(self.pending.len());
        let out = self.pending[..held].to_owned();
        self.pending.drain(..held);
        out
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn every_split_stops_and_drops_partial_prefix_at_eof() {
        for marker in [
            "<|im_end|>",
            "<|im_end|>",
            "<|eot_id|>",
            "<|end|>",
            "</s>",
            "<end_of_turn>",
            "[custom-eot]",
        ] {
            for cut in 0..=marker.len() {
                let mut b = StopBuffer::new(vec!["[custom-eot]".into()]);
                let answer = b.push(&format!("hi{}", &marker[..cut]))
                    + &b.push(&format!("{}leak", &marker[cut..]));
                assert_eq!(answer, "hi");
                assert!(b.stopped);
            }
        }
        assert_eq!(StopBuffer::new(vec![]).push("hi<|im"), "hi");
        let mut b = StopBuffer::new(vec![]);
        assert_eq!(b.push("hé<"), "hé");
        assert_eq!(b.push("3 is fine"), "<3 is fine");
    }

    /// Chat-template end markers for qualified desktop families (GGUF path).
    #[test]
    fn family_template_markers_never_render_in_gguf_stream() {
        for (family, marker) in [
            ("gemma", "<end_of_turn>"),
            ("llama3", "<|eot_id|>"),
            ("qwen", "<|im_end|>"),
            ("phi", "<|end|>"),
        ] {
            let mut b = StopBuffer::new(vec![]);
            let answer = b.push(&format!("Visible answer.{marker}"));
            assert_eq!(answer, "Visible answer.");
            assert!(b.stopped, "family {}", family);
        }
    }
}

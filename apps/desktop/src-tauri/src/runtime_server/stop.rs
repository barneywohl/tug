//! Stop strings for API replies: hold back a possible stop prefix until it is
//! decided, cut the reply at the first stop, and flush the held text when the
//! reply ends for another reason (unlike the chat StopBuffer, which drops it).

pub struct StopText {
    stops: Vec<String>,
    pending: String,
    pub stopped: bool,
}

impl StopText {
    pub fn new(mut stops: Vec<String>) -> Self {
        // The same end-of-turn markers the chat engine hides.
        stops.extend(["<|im_end|>", "<|eot_id|>", "<|end|>", "</s>", "<end_of_turn>"].map(str::to_owned));
        stops.retain(|s| !s.is_empty());
        stops.sort();
        stops.dedup();
        StopText { stops, pending: String::new(), stopped: false }
    }

    pub fn push(&mut self, text: &str) -> String {
        if self.stopped { return String::new(); }
        self.pending.push_str(text);
        if let Some(at) = self.stops.iter().filter_map(|s| self.pending.find(s.as_str())).min() {
            self.stopped = true;
            let out = self.pending[..at].to_owned();
            self.pending.clear();
            return out;
        }
        let held = self.pending.char_indices().map(|(i, _)| i)
            .find(|&i| self.stops.iter().any(|s| s.starts_with(&self.pending[i..])))
            .unwrap_or(self.pending.len());
        let out = self.pending[..held].to_owned();
        self.pending.drain(..held);
        out
    }

    /// The reply ended without a stop: whatever was held is real text.
    pub fn flush(&mut self) -> String { std::mem::take(&mut self.pending) }
}

/// Take the longest valid UTF-8 prefix, keeping an incomplete trailing
/// character for the next token. Invalid bytes become U+FFFD.
pub fn take_valid_utf8(buf: &mut Vec<u8>) -> Option<String> {
    if buf.is_empty() { return None; }
    match std::str::from_utf8(buf) {
        Ok(s) => { let s = s.to_owned(); buf.clear(); Some(s) }
        Err(e) => {
            let good = e.valid_up_to();
            match e.error_len() {
                // Incomplete sequence at the end: wait for more bytes.
                None => {
                    if good == 0 { return None; }
                    let s = String::from_utf8_lossy(&buf[..good]).into_owned();
                    buf.drain(..good);
                    Some(s)
                }
                Some(bad) => {
                    let s = String::from_utf8_lossy(&buf[..good + bad]).into_owned();
                    buf.drain(..good + bad);
                    Some(s)
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stop_split_across_tokens() {
        let mut s = StopText::new(vec!["END".into()]);
        assert_eq!(s.push("hello E"), "hello ");
        assert_eq!(s.push("N"), "");
        assert_eq!(s.push("D more"), "");
        assert!(s.stopped);
    }

    #[test]
    fn held_prefix_is_flushed_when_not_a_stop() {
        let mut s = StopText::new(vec!["END".into()]);
        assert_eq!(s.push("ok E"), "ok ");
        assert_eq!(s.flush(), "E");
        let mut s = StopText::new(vec![]);
        assert_eq!(s.push("a<|im_end|>b"), "a");
    }

    #[test]
    fn utf8_waits_for_whole_characters() {
        let mut b = "é".as_bytes()[..1].to_vec();
        assert_eq!(take_valid_utf8(&mut b), None);
        b.push("é".as_bytes()[1]);
        assert_eq!(take_valid_utf8(&mut b).as_deref(), Some("é"));
        let mut b = vec![b'a', 0xff, b'b'];
        assert_eq!(take_valid_utf8(&mut b).as_deref(), Some("a\u{fffd}"));
    }
}

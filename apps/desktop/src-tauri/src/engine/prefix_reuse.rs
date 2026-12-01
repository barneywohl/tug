//! HB_TUG_SPEED_PROFILE: keep the evaluated start of a chat prompt so a warm turn only evaluates new text.
//!
//! Hybrid models (Qwen3.5 gated delta net) cannot drop the tail of a sequence, so the engine cannot just trim the
//! KV cache back to a shared prefix. Instead it snapshots the sequence state at fixed cut points while the prompt
//! is decoded (end of the system message, end of the last user message) and restores the longest snapshot whose
//! tokens are a prefix of the next prompt. Everything here is model free so it can be tested without a GGUF.

/// Snapshots kept per loaded model (system prefix and the latest turn).
pub const MAX_SNAPSHOTS: usize = 2;
/// A snapshot larger than this is not kept (bounded memory; the 4B default needs a few tens of MiB).
pub const MAX_SNAPSHOT_BYTES: usize = 96 * 1024 * 1024;
/// A shared prefix shorter than this is not worth a restore.
pub const MIN_REUSE_TOKENS: usize = 16;

/// Flag off (default) means the engine behaves exactly as before: the KV cache is cleared every turn.
pub fn enabled() -> bool {
    matches!(std::env::var("HB_TUG_SPEED_PROFILE").as_deref(), Ok("1"))
}

pub struct Snapshot<T, S> {
    pub tokens: Vec<T>,
    pub state: S,
    pub bytes: usize,
}

/// Index of the longest snapshot whose tokens are a strict prefix of `prompt` (at least one new token must remain
/// so the last prompt token still produces logits).
pub fn pick<T: PartialEq, S>(snaps: &[Snapshot<T, S>], prompt: &[T]) -> Option<usize> {
    snaps
        .iter()
        .enumerate()
        .filter(|(_, s)| s.tokens.len() >= MIN_REUSE_TOKENS && s.tokens.len() < prompt.len() && prompt.starts_with(&s.tokens))
        .max_by_key(|(_, s)| s.tokens.len())
        .map(|(i, _)| i)
}

/// Cut points to snapshot while decoding `prompt`: ascending, strictly inside the prompt, not at or before `from`
/// (the position already restored), and only where `prompt[..cut]` equals the matching template prefix.
pub fn cut_points<T: PartialEq>(prompt: &[T], candidates: &[Vec<T>], from: usize) -> Vec<usize> {
    let mut cuts: Vec<usize> = candidates
        .iter()
        .filter(|c| c.len() >= MIN_REUSE_TOKENS && c.len() > from && c.len() < prompt.len() && prompt.starts_with(c))
        .map(|c| c.len())
        .collect();
    cuts.sort_unstable();
    cuts.dedup();
    cuts
}

/// Store `snap`, replacing any snapshot with the same tokens, dropping the oldest beyond the bound.
pub fn remember<T: PartialEq, S>(snaps: &mut Vec<Snapshot<T, S>>, snap: Snapshot<T, S>) {
    if snap.bytes > MAX_SNAPSHOT_BYTES { return; }
    snaps.retain(|s| s.tokens != snap.tokens);
    snaps.push(snap);
    while snaps.len() > MAX_SNAPSHOTS { snaps.remove(0); }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn snap(n: usize) -> Snapshot<u32, ()> { Snapshot { tokens: (0..n as u32).collect(), state: (), bytes: 1 } }
    #[test]
    fn picks_longest_prefix_and_keeps_one_token_to_decode() {
        let snaps = vec![snap(20), snap(40)];
        let prompt: Vec<u32> = (0..60).collect();
        assert_eq!(pick(&snaps, &prompt), Some(1));
        assert_eq!(pick(&snaps, &prompt[..40]), Some(0), "equal length leaves nothing to decode");
        let mut other = prompt.clone(); other[5] = 999;
        assert_eq!(pick(&snaps, &other), None);
        assert_eq!(pick(&[snap(8)], &prompt), None, "too short to be worth a restore");
    }
    #[test]
    fn cut_points_are_inside_ascending_and_template_verified() {
        let prompt: Vec<u32> = (0..100).collect();
        let cands = vec![(0..50).collect(), (0..30).collect(), vec![7; 40], (0..100).collect()];
        assert_eq!(cut_points(&prompt, &cands, 0), vec![30, 50]);
        assert_eq!(cut_points(&prompt, &cands, 30), vec![50]);
    }
    #[test]
    fn remember_bounds_count_and_size() {
        let mut v: Vec<Snapshot<u32, ()>> = vec![];
        for n in [20, 30, 40] { remember(&mut v, snap(n)); }
        assert_eq!(v.iter().map(|s| s.tokens.len()).collect::<Vec<_>>(), vec![30, 40]);
        remember(&mut v, Snapshot { tokens: vec![1; 50], state: (), bytes: MAX_SNAPSHOT_BYTES + 1 });
        assert_eq!(v.len(), 2);
        remember(&mut v, snap(40));
        assert_eq!(v.len(), 2);
    }
    #[test]
    fn flag_defaults_off() {
        if std::env::var("HB_TUG_SPEED_PROFILE").is_err() { assert!(!enabled()); }
    }
}

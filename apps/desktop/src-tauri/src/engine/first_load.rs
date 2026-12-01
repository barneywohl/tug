//! First model load on a fresh install (`HB_TUG_FAST_FIRST_LOAD=1` at build time, default off).
//!
//! On Windows and Linux the first GPU-eligible load of a model size class measures
//! both backends (backend_choice.rs): the model is loaded on the CPU, loaded again
//! on the GPU with a cold shader cache, and then loaded a third time to answer.
//! On a fresh install that happens in front of the person's very first message.
//! Linux Iris Xe, 0.2.109, 19 Nov 2026: "hi" waited 13.6 s on "Loading model" for
//! a 0.5 GB file that was already on disk and verified.
//!
//! With the flag on, the first load ever on a machine, when the model is under
//! 1 GiB, answers on the CPU at once and leaves the measurement to the next load
//! of that size class. The CPU is the measured winner for this size on every
//! machine recorded so far (backend_choice.rs tests: UHD 630, Iris Xe cold and
//! warm; Iris Xe RPL-U 19 Nov 2026: GPU 953 ms / 19.0 ms, CPU 215 ms / 20.1 ms).
//! Nothing is cached as a choice: the deferred entry holds no choice, so the
//! normal benchmark still runs once, just not before the first answer.
//! Larger models are always measured first: there is no safe guess for them.

/// Only the small first-answer model may skip ahead of its measurement.
pub const SMALL_MODEL_BYTES: u64 = 1024 * 1024 * 1024;

pub fn enabled() -> bool {
    option_env!("HB_TUG_FAST_FIRST_LOAD") == Some("1")
}

/// May this load answer on the CPU now and measure later?
/// `cache_file_exists` false means no model was ever measured or deferred on this machine.
pub fn defer_benchmark(enabled: bool, forced: bool, cache_file_exists: bool, model_bytes: u64) -> bool {
    enabled && !forced && !cache_file_exists && model_bytes > 0 && model_bytes < SMALL_MODEL_BYTES
}

#[cfg(test)]
mod tests {
    use super::*;

    const STARTER: u64 = 484_219_808; // Qwen3 0.6B Q4_K_M
    const BUILDER: u64 = 2_740_937_888; // Qwen3.5 4B Q4_K_M

    #[test]
    fn off_by_default_and_never_without_the_flag() {
        assert!(!defer_benchmark(false, false, false, STARTER));
    }

    #[test]
    fn only_the_first_load_ever_of_a_small_model_skips_ahead() {
        assert!(defer_benchmark(true, false, false, STARTER));
        // Anything already measured or deferred on this machine: measure as before.
        assert!(!defer_benchmark(true, false, true, STARTER));
        // The coding model has no safe guess.
        assert!(!defer_benchmark(true, false, false, BUILDER));
        assert!(!defer_benchmark(true, false, false, SMALL_MODEL_BYTES));
        // HB_BACKEND wins, and an unreadable size is not small.
        assert!(!defer_benchmark(true, true, false, STARTER));
        assert!(!defer_benchmark(true, false, false, 0));
    }
}

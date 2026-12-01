//! CPU threads for the runtime server: the same plan as in-app chat.
//!
//! Copied from engine/llama.rs `thread_plan` (that file's bytes are pinned by
//! MLX evidence, so it cannot export the helper). Keep the two in step: the
//! tests below pin the same cases.

/// (decode_threads, prefill_threads).
/// macOS keeps the tuned `logical / 2` rule. Elsewhere: physical cores when the
/// OS reports them (CPUs without hyper-threading get every core), else
/// `logical / 2` only when it looks like SMT. Prefill is compute bound, so it
/// uses every logical CPU. Both are capped at 16.
pub fn thread_plan(logical: usize, physical: Option<usize>, apple: bool) -> (i32, i32) {
    let logical = logical.max(1);
    if apple {
        let t = (logical.max(2) / 2).clamp(2, 8) as i32;
        return (t, t);
    }
    let decode = match physical {
        Some(p) => p.min(logical),
        None if logical >= 4 => logical / 2,
        None => logical,
    }
    .clamp(2, 16);
    let prefill = logical.clamp(decode, 16);
    (decode as i32, prefill as i32)
}

pub fn logical_cpus() -> usize {
    std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4)
}

pub fn physical_cpus() -> Option<usize> {
    sysinfo::System::new().physical_core_count().filter(|n| *n > 0)
}

/// This machine's (decode, prefill) threads.
pub fn machine() -> (i32, i32) {
    thread_plan(logical_cpus(), physical_cpus(), cfg!(target_os = "macos"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thread_plan_matches_in_app_chat() {
        // i7-10700 (8C/16T): generation on physical cores, prefill on all 16.
        assert_eq!(thread_plan(16, Some(8), false), (8, 16));
        // No hyper-threading: every core, not half of them.
        assert_eq!(thread_plan(8, Some(8), false), (8, 8));
        assert_eq!(thread_plan(4, Some(4), false), (4, 4));
        // Big workstation: both capped at 16 (the old rule capped at 8).
        assert_eq!(thread_plan(64, Some(32), false), (16, 16));
        // Unknown physical count: SMT guess, prefill still uses all logical.
        assert_eq!(thread_plan(8, None, false), (4, 8));
        assert_eq!(thread_plan(2, None, false), (2, 2));
        assert_eq!(thread_plan(1, None, false), (2, 2));
        // macOS keeps the tuned logical / 2 rule for both.
        assert_eq!(thread_plan(10, Some(10), true), (5, 5));
        assert_eq!(thread_plan(24, Some(24), true), (8, 8));
    }

    #[test]
    fn machine_plan_is_sane() {
        let (decode, prefill) = machine();
        assert!(decode >= 2 && decode <= 16 && prefill >= decode && prefill <= 16, "{decode} {prefill}");
    }
}

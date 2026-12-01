//! The shared fit object (handoff §5.1): ONE place computes fit; every surface
//! (F2/F3/F8, the switcher, fit-fail, OOM `{fits}`) renders what it says.
//! F6 never computes fit.
//!
//! A default download fits iff its file size is at most 60% of physical RAM.
//! The displayed memory need is file size / 0.6; unknown sizes or RAM make no claim.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum FitClass {
    /// Fits with room: "Runs on your machine".
    Fits,
    /// Fits but nearly all memory: still runs, expect memory pressure.
    Tight,
    /// MoE expert streaming from SSD (mmap + CPU experts).
    Streams,
    /// Pooled RAM across paired computers.
    Cluster,
    /// Too big for this machine.
    TooBig,
    /// Size unmeasurable → no fit claim.
    Unknown,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Fit {
    pub class: FitClass,
    /// Estimated bytes needed to run (None when size is unknown).
    pub needs_bytes: Option<u64>,
    /// Machine total memory, measured at call time.
    pub machine_bytes: u64,
    /// Explicit origin of an opt-in service estimate; absent for local estimates.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
}

pub const GIB: u64 = 1024 * 1024 * 1024;

pub fn needs_bytes(file_bytes: u64) -> u64 {
    ((file_bytes as u128 * 5).div_ceil(3)).min(u64::MAX as u128) as u64
}

/// Shape-aware fit (§2.1). Dense and unknown shapes are byte-identical to
/// [`fit_for`]; only a MoE can get `Streams`, and only with a measured SSD.
/// `cluster_budget` is the pooled budget of paired computers (`None` = off);
/// it must already include the ×5/3 headroom rule, like `budget_bytes` does.
pub fn fit_for_shape(
    shape: Option<&crate::engine::model_shape::ModelShape>,
    machine_bytes: u64,
    ssd_mbps: Option<f64>,
    cluster_budget: Option<u64>,
) -> Fit {
    let base = fit_for(shape.map(|s| s.total_bytes), machine_bytes);
    if !matches!(base.class, FitClass::TooBig) {
        return base;
    }
    let Some(shape) = shape else { return base };
    let file = shape.total_bytes;
    if shape.is_moe() && ssd_mbps.is_some_and(|mbps| mbps.is_finite() && mbps >= 1000.0) {
        // Resident: shared weights + a hot set of 4 tokens' experts + KV/compute.
        let hot = shape.active_expert_bytes_per_token.saturating_mul(4);
        // f16 KV for the default 4096-token context, capped at 15 % of RAM.
        let kv = (shape.layers.max(1) as u64 * 4096 * 4096).min(machine_bytes / 100 * 15);
        let need = shape.shared_bytes.saturating_add(hot).saturating_add(kv);
        if need as u128 * 10 <= machine_bytes as u128 * 6 {
            return Fit { class: FitClass::Streams, ..base };
        }
    }
    if let Some(pool) = cluster_budget {
        if needs_bytes(file) <= pool {
            return Fit { class: FitClass::Cluster, ..base };
        }
    }
    base
}

pub fn fit_for(file_bytes: Option<u64>, machine_bytes: u64) -> Fit {
    fit_with_rule(file_bytes, machine_bytes, crate::device_guard::enabled())
}

/// With the device guard on, "fits" uses the guard's one rule (the file plus 20% inside
/// the memory left after keeping max(2 GB, 20%) free, capped at 75%), so the Library, the
/// cluster and the running job never disagree. Off, the 60%-of-memory rule stays.
fn fit_with_rule(file_bytes: Option<u64>, machine_bytes: u64, guard_rule: bool) -> Fit {
    let size = file_bytes.filter(|b| *b > 0);
    let class = match size {
        None => FitClass::Unknown,
        Some(_) if machine_bytes == 0 => FitClass::Unknown,
        Some(b) if guard_rule && !crate::device_guard::could_fit(b, machine_bytes) => FitClass::TooBig,
        Some(b) if !guard_rule && b as u128 * 5 > machine_bytes as u128 * 3 => FitClass::TooBig,
        Some(_) => FitClass::Fits,
    };
    Fit { class, needs_bytes: size.map(needs_bytes), machine_bytes, source: None }

}

/// `{fits}` = the biggest model that fits (L-W3-22/24/26), computed live from
/// measured sizes. Excludes `exclude_id` (the model that just failed).
pub fn biggest_that_fits<'a, I>(candidates: I, machine_bytes: u64, exclude_id: &str) -> Option<&'a str>
where
    I: IntoIterator<Item = (&'a str, Option<u64>)>,
{
    candidates
        .into_iter()
        .filter(|(id, _)| *id != exclude_id)
        .filter_map(|(id, size)| size.map(|s| (id, s)))
        .filter(|(_, s)| fit_for(Some(*s), machine_bytes).class == FitClass::Fits)
        .max_by_key(|(_, s)| *s)
        .map(|(id, _)| id)
}

/// Round bytes to the "about N GB" a person reads (L-W3-24 `about 20 GB`).
pub fn about_gb(bytes: u64) -> u64 {
    let gb = bytes as f64 / GIB as f64;
    (gb.round() as u64).max(1)
}

pub fn machine_memory_bytes() -> u64 {

    let mut sys = sysinfo::System::new();
    sys.refresh_memory();
    sys.total_memory()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guard_rule_matches_the_device_guard_and_the_old_rule_is_kept_when_off() {
        // 16 GB: the guard keeps 3.2 GB and caps at 12 GB, so a 10 GB file fits and 10.5 GB does not.
        assert_eq!(fit_with_rule(Some(10 * GIB), 16 * GIB, true).class, FitClass::Fits);
        assert_eq!(fit_with_rule(Some(10 * GIB + GIB / 2), 16 * GIB, true).class, FitClass::TooBig);
        // The old rule (file up to 60% of memory) refuses 10 GB on 16 GB.
        assert_eq!(fit_with_rule(Some(10 * GIB), 16 * GIB, false).class, FitClass::TooBig);
        // 4 GB machines keep the 2 GB minimum free.
        assert_eq!(fit_with_rule(Some(2 * GIB), 4 * GIB, true).class, FitClass::TooBig);
        assert_eq!(fit_with_rule(Some(2 * GIB), 4 * GIB, false).class, FitClass::Fits);
        assert_eq!(fit_with_rule(None, 16 * GIB, true).class, FitClass::Unknown);
        // Shipped default: the flag is off, so fit_for keeps today's behaviour.
        if !crate::device_guard::enabled() {
            assert_eq!(fit_for(Some(10 * GIB), 16 * GIB).class, FitClass::TooBig);
        }
    }



    #[test]
    fn classes_follow_measured_sizes() {
        let m = 16 * GIB;
        assert_eq!(fit_for(Some(400 * 1024 * 1024), m).class, FitClass::Fits);
        assert_eq!(fit_for(Some(11 * GIB), m).class, FitClass::TooBig);
        assert_eq!(fit_for(Some(20 * GIB), m).class, FitClass::TooBig);
        assert_eq!(fit_for(None, m).class, FitClass::Unknown);
    }

    #[test]
    fn sixty_percent_boundary_and_unknown_inputs() {
        // The 60% rule itself (the device guard's rule is covered above).
        assert_eq!(fit_with_rule(Some(600), 1000, false).class, FitClass::Fits);
        assert_eq!(fit_with_rule(Some(601), 1000, false).class, FitClass::TooBig);
        assert_eq!(fit_for(Some(600), 1000).needs_bytes, Some(1000));
        assert_eq!(fit_for(None, 8 * GIB).class, FitClass::Unknown);
        assert_eq!(fit_for(Some(0), 8 * GIB).class, FitClass::Unknown);
        assert_eq!(fit_for(Some(600), 0).class, FitClass::Unknown);
        assert_eq!(fit_for(Some(21_200_000_000), 8 * GIB).class, FitClass::TooBig);
        assert_eq!(biggest_that_fits([("zero", Some(0))], 8 * GIB, ""), None);
        assert_eq!(biggest_that_fits([("small", Some(600))], 0, ""), None);
    }

    #[test]
    fn biggest_that_fits_picks_largest_fitting_and_excludes_the_failed_one() {
        let m = 8 * GIB;
        let rows = vec![
            ("big", Some(20 * GIB)),
            ("mid", Some(3 * GIB)),
            ("small", Some(GIB)),
            ("unknown", None),
        ];
        assert_eq!(biggest_that_fits(rows.iter().cloned(), m, "big"), Some("mid"));
        assert_eq!(biggest_that_fits(rows.iter().cloned(), m, "mid"), Some("small"));
        assert_eq!(biggest_that_fits(vec![("big", Some(20 * GIB))], m, ""), None);
    }

    #[test]
    fn about_gb_rounds_and_floors_at_one() {
        assert_eq!(about_gb(GIB / 3), 1);
        assert_eq!(about_gb(19 * GIB + GIB / 2), 20);
    }
}

//! Device guard: one rule for "is it safe to keep working on this computer right now".
//!
//! Pure decision logic with no I/O so it can be unit tested and shared by every local
//! and mesh job (the engine, the cluster helper and requester, and the orchestrator,
//! which used three different headroom rules and only checked at admission time).
//! `super::Service` feeds it a reading once a second while any job runs. The guard runs on every sample
//! (target: once a second) while work is running and answers Run, Throttle, Pause or
//! Stop, with a plain-words reason.
//!
//! Roles matter. On the person's OWN computer, for work they asked for, Tug keeps going
//! while they type and only steps back for real memory or heat trouble. On a HELPER
//! (another computer lent to the mesh, maybe a family member's laptop), the owner always
//! wins: any keyboard or mouse use, battery, heat or memory pressure pauses work at once,
//! and work resumes only after the machine has been calm for a while.
//!
//! Std-only on purpose: `rustc --edition 2021 --test policy.rs` runs the tests standalone.

use std::time::Duration;

pub const GIB: u64 = 1024 * 1024 * 1024;
pub const MIB: u64 = 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Thermal {
    Nominal,
    Fair,
    Serious,
    Critical,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    /// The person's own computer, running work they asked for.
    Owner,
    /// A computer lent to the mesh. Its owner always comes first.
    Helper,
}

/// Ordered from least to most drastic.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Action {
    /// Keep going at full speed.
    Run,
    /// Keep going with fewer threads; take no new work.
    Throttle,
    /// Stop generating now, keep the model loaded, resume when calm.
    Pause,
    /// Free the memory now: unload the model and hand the work back.
    Stop,
}

/// One reading of the machine. `None` means the platform could not say.
#[derive(Clone, Debug, Default)]
pub struct Sample {
    pub at_ms: u64,
    pub total_bytes: u64,
    pub available_bytes: u64,
    pub swap_used_bytes: Option<u64>,
    /// Whole-machine CPU use, 0..=100.
    pub cpu_percent: Option<f32>,
    /// CPU used by Tug's own work, 0..=100 of the whole machine.
    pub own_cpu_percent: Option<f32>,
    pub thermal: Option<Thermal>,
    /// `None` = could not read. Desktops without a battery report `Some(false)`.
    pub on_battery: Option<bool>,
    pub battery_percent: Option<u8>,
    pub low_power_mode: Option<bool>,
    /// Time since the last keyboard or mouse input on this machine.
    pub user_idle_ms: Option<u64>,
    /// A video, call or presentation is holding the display awake (e.g. a display-sleep
    /// assertion on macOS). Counts as "someone is using this computer" on a helper.
    pub media_active: Option<bool>,
}

#[derive(Clone, Debug)]
pub struct Policy {
    /// Memory the guard always leaves free: max(min_free, total * free_percent / 100).
    pub min_free_bytes: u64,
    pub free_percent: u64,
    /// Below half the floor (or when swap climbs fast near the floor), stop at once.
    pub swap_growth_stop_bytes_per_s: u64,
    /// Others' CPU above this throttles a helper.
    pub busy_cpu_percent: f32,
    /// A helper's owner counts as present when idle is shorter than this.
    pub helper_idle_needed: Duration,
    /// A helper on battery may run only when the owner allowed it and above this charge.
    pub helper_battery_allowed: bool,
    pub helper_min_battery_percent: u8,
    /// How long readings must stay calm before a paused machine resumes (time, not samples).
    pub calm_to_resume: Duration,
    /// Extra free memory, as % of RAM, needed to resume after a memory pause (no flapping).
    pub resume_margin_percent: u64,
    /// Others' CPU above this pauses a helper outright.
    pub helper_pause_cpu_percent: f32,
    /// Samples closer together than this are not used to measure swap growth.
    pub min_swap_interval: Duration,
    /// A sample older than this counts as unknown, and unknown on a helper means pause.
    pub max_sample_age: Duration,
}

impl Default for Policy {
    fn default() -> Self {
        Policy {
            min_free_bytes: 2 * GIB,
            free_percent: 20,
            swap_growth_stop_bytes_per_s: 64 * MIB,
            busy_cpu_percent: 60.0,
            helper_idle_needed: Duration::from_secs(120),
            helper_battery_allowed: false,
            helper_min_battery_percent: 50,
            calm_to_resume: Duration::from_secs(10),
            resume_margin_percent: 5,
            helper_pause_cpu_percent: 85.0,
            min_swap_interval: Duration::from_millis(200),
            max_sample_age: Duration::from_secs(5),
        }
    }
}

impl Policy {
    /// The one headroom rule: memory the guard never lets work eat into.
    pub fn floor(&self, total: u64) -> u64 {
        self.min_free_bytes.max(total / 100 * self.free_percent)
    }

    /// Can a model of `model_bytes` start here? Weights plus 20% for context and graph
    /// (the same allowance the split planner uses) must fit above the floor.
    pub fn admit(&self, s: &Sample, model_bytes: u64) -> Result<(), String> {
        let need = model_bytes.saturating_add(model_bytes / 5);
        let floor = self.floor(s.total_bytes);
        // Never more than 75% of RAM, the same cap as the cluster budget.
        let room = s.available_bytes.saturating_sub(floor).min(s.total_bytes / 4 * 3);
        if need <= room {
            Ok(())
        } else {
            Err(format!(
                "needs {} free but only {} is spare after keeping {} for the computer",
                gb(need),
                gb(room),
                gb(floor)
            ))
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Decision {
    pub action: Action,
    /// Short plain-words reason, shown as "Paused on Sam's laptop: <why>".
    pub why: String,
}

fn gb(b: u64) -> String {
    let tenths = (b * 10 + GIB / 2) / GIB;
    format!("{}.{} GB", tenths / 10, tenths % 10)
}

/// Evaluate one sample on its own (no history).
pub fn assess(p: &Policy, role: Role, s: &Sample, prev: Option<&Sample>, now_ms: u64) -> Decision {
    let d = |action, why: &str| Decision { action, why: why.to_string() };
    let stale = now_ms.saturating_sub(s.at_ms) > p.max_sample_age.as_millis() as u64;
    if stale || s.total_bytes == 0 {
        return match role {
            Role::Helper => d(Action::Pause, "lost touch with this computer's readings"),
            Role::Owner => d(Action::Throttle, "can't read this computer's memory right now"),
        };
    }
    let floor = p.floor(s.total_bytes);

    // Memory: the thing that actually crashes machines.
    if s.available_bytes < floor / 2 {
        return d(Action::Stop, "memory is almost full");
    }
    if let (Some(prev), Some(now_swap)) = (prev, s.swap_used_bytes) {
        if let Some(was) = prev.swap_used_bytes {
            let dt_ms = s.at_ms.saturating_sub(prev.at_ms);
            let growth = if dt_ms >= p.min_swap_interval.as_millis() as u64 { now_swap.saturating_sub(was) * 1000 / dt_ms } else { 0 };
            if growth >= p.swap_growth_stop_bytes_per_s && s.available_bytes < floor {
                return d(Action::Stop, "the computer started swapping to disk");
            }
        }
    }
    if s.thermal == Some(Thermal::Critical) {
        return d(Action::Stop, "the computer is too hot");
    }

    let mut out = d(Action::Run, "");
    let raise = |out: &mut Decision, action: Action, why: &str| {
        if action > out.action {
            *out = Decision { action, why: why.to_string() };
        }
    };

    if s.available_bytes < floor {
        // A paused model still holds its memory. On a helper the owner wins, so free it.
        match role {
            Role::Helper => return d(Action::Stop, "memory is getting tight"),
            Role::Owner => raise(&mut out, Action::Pause, "memory is getting tight"),
        }
    }
    match s.thermal {
        Some(Thermal::Serious) => raise(&mut out, if role == Role::Helper { Action::Pause } else { Action::Throttle }, "the computer is running hot"),
        Some(Thermal::Fair) => raise(&mut out, Action::Throttle, "the computer is warm"),
        None if role == Role::Helper => raise(&mut out, Action::Throttle, "can't read this computer's temperature"),
        _ => {}
    }

    if role == Role::Helper {
        match s.user_idle_ms {
            None => raise(&mut out, Action::Pause, "can't tell if someone is using this computer"),
            Some(idle) if idle < p.helper_idle_needed.as_millis() as u64 => raise(&mut out, Action::Pause, "someone is using this computer"),
            _ => {}
        }
        if s.media_active == Some(true) {
            raise(&mut out, Action::Pause, "someone is watching or on a call");
        }
        match s.low_power_mode {
            Some(true) => raise(&mut out, Action::Pause, "Low Power Mode is on"),
            None => raise(&mut out, Action::Pause, "can't read this computer's power settings"),
            _ => {}
        }
        match s.on_battery {
            Some(true) => {
                let ok = p.helper_battery_allowed && s.battery_percent.map_or(false, |b| b >= p.helper_min_battery_percent);
                if !ok {
                    raise(&mut out, Action::Pause, "it is on battery");
                }
            }
            None => raise(&mut out, Action::Pause, "can't tell if it is on battery"),
            _ => {}
        }
        if let (Some(all), Some(own)) = (s.cpu_percent, s.own_cpu_percent) {
            let others = all - own;
            if others.is_finite() && others > p.helper_pause_cpu_percent {
                raise(&mut out, Action::Pause, "other apps need the processor");
            } else if others.is_finite() && others > p.busy_cpu_percent {
                raise(&mut out, Action::Throttle, "other apps need the processor");
            }
        }
    } else if s.low_power_mode == Some(true) || (s.on_battery == Some(true) && s.battery_percent.map_or(false, |b| b < 20)) {
        raise(&mut out, Action::Throttle, "saving battery");
    }
    out
}

/// Stateful guard: adds hysteresis so a paused machine only resumes after a calm stretch
/// of real time, never flaps, and fails safe when the sampler stops sending readings.
#[derive(Clone, Debug)]
pub struct Guard {
    pub policy: Policy,
    pub role: Role,
    state: Action,
    why: String,
    calm_since_ms: Option<u64>,
    prev: Option<Sample>,
}

impl Guard {
    pub fn new(policy: Policy, role: Role) -> Self {
        Guard { policy, role, state: Action::Run, why: String::new(), calm_since_ms: None, prev: None }
    }

    pub fn state(&self) -> Action {
        self.state
    }

    /// The scheduler reloaded work after a Stop. Start paused so the machine must stay calm
    /// for `calm_to_resume` before running again.
    pub fn restart(&mut self, now_ms: u64) {
        self.state = Action::Pause;
        self.why = "starting again once the computer stays calm".into();
        self.calm_since_ms = None;
        let _ = now_ms;
    }

    /// Dead-man check: call on a timer even when no sample arrives. A sampler that hangs
    /// must never leave a helper generating.
    pub fn tick(&mut self, now_ms: u64) -> Decision {
        let last = self.prev.as_ref().map(|s| s.at_ms);
        let silent = last.map_or(true, |at| now_ms.saturating_sub(at) > self.policy.max_sample_age.as_millis() as u64);
        if silent {
            let action = if self.role == Role::Helper { Action::Pause } else { Action::Throttle };
            if action > self.state {
                self.state = action;
                self.why = "lost touch with this computer's readings".into();
            }
            self.calm_since_ms = None;
        }
        Decision { action: self.state, why: self.why.clone() }
    }

    /// Feed one sample; returns what the running work must do now.
    pub fn observe(&mut self, s: Sample, now_ms: u64) -> Decision {
        let mut raw = assess(&self.policy, self.role, &s, self.prev.as_ref(), now_ms);
        // Resume margin: after a pause, memory must clear the floor by an extra margin.
        if self.state >= Action::Pause && raw.action < Action::Pause {
            let margin = s.total_bytes / 100 * self.policy.resume_margin_percent;
            if s.available_bytes < self.policy.floor(s.total_bytes).saturating_add(margin) {
                raw = Decision { action: Action::Pause, why: "memory is getting tight".into() };
            }
        }
        let stale = now_ms.saturating_sub(s.at_ms) > self.policy.max_sample_age.as_millis() as u64;
        if !stale {
            self.prev = Some(s);
        }
        if raw.action >= self.state {
            // Getting worse (or holding): act at once.
            self.calm_since_ms = None;
            self.state = raw.action;
            if raw.action != Action::Run {
                self.why = raw.why.clone();
            }
            return raw;
        }
        // A stopped model stays stopped; the scheduler calls `restart` when it reloads.
        if self.state == Action::Stop {
            return Decision { action: Action::Stop, why: self.why.clone() };
        }
        // Getting better: step down only after a calm stretch of real time.
        let since = *self.calm_since_ms.get_or_insert(now_ms);
        if now_ms.saturating_sub(since) >= self.policy.calm_to_resume.as_millis() as u64 {
            self.calm_since_ms = None;
            self.state = raw.action;
            if raw.action == Action::Run {
                self.why.clear();
            } else {
                self.why = raw.why.clone();
            }
            return raw;
        }
        Decision { action: self.state, why: format!("{} (waiting for it to stay calm)", self.why) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn calm(at_ms: u64) -> Sample {
        Sample {
            at_ms,
            total_bytes: 16 * GIB,
            available_bytes: 10 * GIB,
            swap_used_bytes: Some(0),
            cpu_percent: Some(30.0),
            own_cpu_percent: Some(25.0),
            thermal: Some(Thermal::Nominal),
            on_battery: Some(false),
            battery_percent: Some(100),
            low_power_mode: Some(false),
            user_idle_ms: Some(600_000),
            media_active: Some(false),
        }
    }

    #[test]
    fn floor_is_two_gib_or_twenty_percent() {
        let p = Policy::default();
        assert_eq!(p.floor(8 * GIB), 2 * GIB);
        assert_eq!(p.floor(64 * GIB), 64 * GIB / 100 * 20);
    }

    #[test]
    fn admit_keeps_the_floor_and_context_allowance() {
        let p = Policy::default();
        let s = calm(0); // 10 GiB free, floor 3.2 GiB, room 6.8 GiB
        assert!(p.admit(&s, 5 * GIB).is_ok()); // 6 GiB needed
        let err = p.admit(&s, 6 * GIB).unwrap_err(); // 7.2 GiB needed
        assert!(err.contains("keeping 3.2 GB"), "{err}");
    }

    #[test]
    fn calm_machine_runs_in_both_roles() {
        let p = Policy::default();
        for role in [Role::Owner, Role::Helper] {
            assert_eq!(assess(&p, role, &calm(1000), None, 1000).action, Action::Run);
        }
    }

    #[test]
    fn helper_pauses_the_moment_its_owner_touches_it() {
        let p = Policy::default();
        let mut s = calm(1000);
        s.user_idle_ms = Some(2_000);
        let d = assess(&p, Role::Helper, &s, None, 1000);
        assert_eq!(d.action, Action::Pause);
        assert_eq!(d.why, "someone is using this computer");
        // The same reading on the person's own computer keeps going.
        assert_eq!(assess(&p, Role::Owner, &s, None, 1000).action, Action::Run);
    }

    #[test]
    fn helper_with_unknown_idle_or_stale_readings_pauses() {
        let p = Policy::default();
        let mut s = calm(1000);
        s.user_idle_ms = None;
        assert_eq!(assess(&p, Role::Helper, &s, None, 1000).action, Action::Pause);
        let old = calm(0);
        assert_eq!(assess(&p, Role::Helper, &old, None, 60_000).action, Action::Pause);
        assert_eq!(assess(&p, Role::Owner, &old, None, 60_000).action, Action::Throttle);
    }

    #[test]
    fn memory_near_full_stops_everywhere() {
        let p = Policy::default();
        let mut s = calm(1000);
        s.available_bytes = GIB; // floor 3.2 GiB, half 1.6 GiB
        for role in [Role::Owner, Role::Helper] {
            let d = assess(&p, role, &s, None, 1000);
            assert_eq!(d.action, Action::Stop);
            assert_eq!(d.why, "memory is almost full");
        }
    }

    #[test]
    fn tight_memory_pauses_before_it_is_critical() {
        let p = Policy::default();
        let mut s = calm(1000);
        s.available_bytes = 3 * GIB;
        assert_eq!(assess(&p, Role::Owner, &s, None, 1000).action, Action::Pause);
    }

    #[test]
    fn fast_swap_growth_near_the_floor_stops() {
        let p = Policy::default();
        let prev = Sample { swap_used_bytes: Some(0), ..calm(0) };
        let s = Sample { swap_used_bytes: Some(200 * MIB), available_bytes: 3 * GIB, ..calm(1000) };
        let d = assess(&p, Role::Owner, &s, Some(&prev), 1000);
        assert_eq!(d.action, Action::Stop);
        assert!(d.why.contains("swapping"));
        // The same swap growth with plenty of free memory is not an emergency.
        let roomy = Sample { swap_used_bytes: Some(200 * MIB), ..calm(1000) };
        assert_eq!(assess(&p, Role::Owner, &roomy, Some(&prev), 1000).action, Action::Run);
    }

    #[test]
    fn heat_throttles_owner_and_pauses_helper() {
        let p = Policy::default();
        let s = Sample { thermal: Some(Thermal::Serious), ..calm(1000) };
        assert_eq!(assess(&p, Role::Owner, &s, None, 1000).action, Action::Throttle);
        assert_eq!(assess(&p, Role::Helper, &s, None, 1000).action, Action::Pause);
        let hot = Sample { thermal: Some(Thermal::Critical), ..calm(1000) };
        assert_eq!(assess(&p, Role::Owner, &hot, None, 1000).action, Action::Stop);
    }

    #[test]
    fn helper_on_battery_pauses_unless_allowed_and_charged() {
        let mut p = Policy::default();
        let s = Sample { on_battery: Some(true), battery_percent: Some(80), ..calm(1000) };
        assert_eq!(assess(&p, Role::Helper, &s, None, 1000).action, Action::Pause);
        p.helper_battery_allowed = true;
        assert_eq!(assess(&p, Role::Helper, &s, None, 1000).action, Action::Run);
        let low = Sample { battery_percent: Some(30), ..s.clone() };
        assert_eq!(assess(&p, Role::Helper, &low, None, 1000).action, Action::Pause);
    }

    #[test]
    fn busy_helper_throttles_counting_only_other_apps() {
        let p = Policy::default();
        // 90% total, 80% is ours: others use 10%, keep running.
        let ours = Sample { cpu_percent: Some(90.0), own_cpu_percent: Some(80.0), ..calm(1000) };
        assert_eq!(assess(&p, Role::Helper, &ours, None, 1000).action, Action::Run);
        let theirs = Sample { cpu_percent: Some(90.0), own_cpu_percent: Some(10.0), ..calm(1000) };
        assert_eq!(assess(&p, Role::Helper, &theirs, None, 1000).action, Action::Throttle);
    }

    #[test]
    fn guard_pauses_at_once_and_resumes_only_after_ten_calm_seconds() {
        let mut g = Guard::new(Policy::default(), Role::Helper);
        assert_eq!(g.observe(calm(0), 0).action, Action::Run);
        let busy = Sample { user_idle_ms: Some(500), ..calm(1000) };
        assert_eq!(g.observe(busy, 1000).action, Action::Pause);
        for t in (2000..12000).step_by(1000) {
            let d = g.observe(calm(t), t);
            assert_eq!(d.action, Action::Pause, "resumed too early at {t}");
            assert!(d.why.contains("waiting for it to stay calm"));
        }
        assert_eq!(g.observe(calm(12000), 12000).action, Action::Run);
    }

    #[test]
    fn resume_is_measured_in_time_not_samples() {
        let mut g = Guard::new(Policy::default(), Role::Helper);
        g.observe(Sample { user_idle_ms: Some(0), ..calm(0) }, 0);
        // Fifty fast samples over 5 s are not a calm stretch.
        for i in 1..=50u64 {
            let t = 100 * i;
            assert_eq!(g.observe(calm(t), t).action, Action::Pause);
        }
    }

    #[test]
    fn guard_never_flaps_when_a_calm_stretch_is_interrupted() {
        let mut g = Guard::new(Policy::default(), Role::Helper);
        g.observe(Sample { user_idle_ms: Some(0), ..calm(0) }, 0);
        for t in [1000, 2000, 3000] {
            g.observe(calm(t), t);
        }
        assert_eq!(g.observe(Sample { user_idle_ms: Some(0), ..calm(4000) }, 4000).action, Action::Pause);
        for t in (5000..15000).step_by(1000) {
            assert_eq!(g.observe(calm(t), t).action, Action::Pause);
        }
        assert_eq!(g.observe(calm(15000), 15000).action, Action::Run);
    }

    #[test]
    fn stopped_stays_stopped_until_restart_then_needs_a_calm_stretch() {
        let mut g = Guard::new(Policy::default(), Role::Owner);
        assert_eq!(g.observe(Sample { available_bytes: GIB, ..calm(0) }, 0).action, Action::Stop);
        for t in 1..20u64 {
            assert_eq!(g.observe(calm(t * 1000), t * 1000).action, Action::Stop);
        }
        g.restart(20_000);
        assert_eq!(g.observe(calm(21_000), 21_000).action, Action::Pause);
        assert_eq!(g.observe(calm(31_000), 31_000).action, Action::Run);
    }

    #[test]
    fn helper_frees_memory_instead_of_pausing_with_the_model_loaded() {
        let p = Policy::default();
        let s = Sample { available_bytes: 3 * GIB, ..calm(1000) }; // floor 3.2, above half
        assert_eq!(assess(&p, Role::Helper, &s, None, 1000).action, Action::Stop);
        assert_eq!(assess(&p, Role::Owner, &s, None, 1000).action, Action::Pause);
    }

    #[test]
    fn owner_resumes_only_with_a_memory_margin() {
        let mut g = Guard::new(Policy::default(), Role::Owner);
        assert_eq!(g.observe(Sample { available_bytes: 3 * GIB, ..calm(0) }, 0).action, Action::Pause);
        // Just over the 3.2 GiB floor but under floor + 5% (4.0 GiB): stays paused.
        let edge = 3 * GIB + 512 * MIB;
        for t in (1000..30000).step_by(1000) {
            assert_eq!(g.observe(Sample { available_bytes: edge, ..calm(t) }, t).action, Action::Pause);
        }
        g.observe(calm(30000), 30000);
        assert_eq!(g.observe(calm(40000), 40000).action, Action::Run);
    }

    #[test]
    fn unknown_power_readings_fail_closed_on_a_helper() {
        let p = Policy::default();
        for s in [
            Sample { on_battery: None, ..calm(1000) },
            Sample { low_power_mode: None, ..calm(1000) },
        ] {
            assert_eq!(assess(&p, Role::Helper, &s, None, 1000).action, Action::Pause);
            assert_eq!(assess(&p, Role::Owner, &s, None, 1000).action, Action::Run);
        }
        let no_temp = Sample { thermal: None, ..calm(1000) };
        assert_eq!(assess(&p, Role::Helper, &no_temp, None, 1000).action, Action::Throttle);
    }

    #[test]
    fn a_video_or_call_counts_as_someone_using_the_helper() {
        let p = Policy::default();
        let s = Sample { media_active: Some(true), ..calm(1000) };
        assert_eq!(assess(&p, Role::Helper, &s, None, 1000).why, "someone is watching or on a call");
    }

    #[test]
    fn very_busy_helper_pauses_not_just_throttles() {
        let p = Policy::default();
        let s = Sample { cpu_percent: Some(98.0), own_cpu_percent: Some(5.0), ..calm(1000) };
        assert_eq!(assess(&p, Role::Helper, &s, None, 1000).action, Action::Pause);
        let nan = Sample { cpu_percent: Some(f32::NAN), ..calm(1000) };
        assert_eq!(assess(&p, Role::Helper, &nan, None, 1000).action, Action::Run);
    }

    #[test]
    fn dead_man_tick_pauses_a_helper_when_readings_stop() {
        let mut g = Guard::new(Policy::default(), Role::Helper);
        g.observe(calm(0), 0);
        assert_eq!(g.tick(3000).action, Action::Run);
        assert_eq!(g.tick(6000).action, Action::Pause);
        let mut o = Guard::new(Policy::default(), Role::Owner);
        o.observe(calm(0), 0);
        assert_eq!(o.tick(6000).action, Action::Throttle);
    }

    #[test]
    fn duplicate_timestamps_never_look_like_a_swap_storm() {
        let p = Policy::default();
        let prev = Sample { swap_used_bytes: Some(0), ..calm(1000) };
        let s = Sample { swap_used_bytes: Some(MIB), available_bytes: 3 * GIB, ..calm(1000) };
        assert_eq!(assess(&p, Role::Owner, &s, Some(&prev), 1000).action, Action::Pause);
    }

    #[test]
    fn admit_never_uses_more_than_three_quarters_of_ram() {
        let p = Policy::default();
        let s = Sample { total_bytes: 128 * GIB, available_bytes: 128 * GIB, ..calm(0) };
        assert!(p.admit(&s, 80 * GIB).is_ok()); // 96 GiB needed, cap 96
        assert!(p.admit(&s, 81 * GIB).is_err());
    }

    #[test]
    fn worse_readings_escalate_immediately_through_levels() {
        let mut g = Guard::new(Policy::default(), Role::Owner);
        assert_eq!(g.observe(Sample { thermal: Some(Thermal::Fair), ..calm(0) }, 0).action, Action::Throttle);
        assert_eq!(g.observe(Sample { available_bytes: 3 * GIB, ..calm(1000) }, 1000).action, Action::Pause);
        assert_eq!(g.observe(Sample { available_bytes: GIB, ..calm(2000) }, 2000).action, Action::Stop);
    }
}

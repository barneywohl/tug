//! Owner-first device guard, wired into every local and mesh job (Tug orchestration phase 1).
//!
//! One rule for the whole app: always leave `max(2 GB, 20% of memory)` free. While any job
//! runs, one shared thread reads this computer once a second and asks [`policy::Guard`]
//! whether it is still safe to keep going. It replaces three rules that disagreed (the
//! cluster's "available minus 2 GiB", the orchestrator's "more than 25% free" and the fit
//! screen's "file up to 60% of memory").
//!
//! Who gives way:
//! - **Owner** jobs are work the person asked for on this computer (chat, the local API,
//!   Team turns, MCP). They keep going while the person types, and are stopped only when the
//!   computer is about to struggle: memory almost full, fast swapping near the floor, or
//!   critical heat. Tug never blocks agents for typing.
//! - **Helper** jobs are work this computer does for another computer (the mesh). The owner
//!   of this computer always wins: keyboard or mouse use, battery, heat, tight memory or an
//!   unknown reading pauses the job at once, and the requester takes it back.
//!
//! Behind the `deviceGuard` release flag (off until a later desktop release flips it).
//! `HB_DEVICE_GUARD=1` or `=0` overrides it for walks and tests.

pub mod policy;
mod sampler;

pub use policy::{Action, Decision, Guard, Policy, Role, Sample, Thermal, GIB};

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::Duration;

const RELEASE_FLAGS_JSON: &str = include_str!("../release-flags.json");

fn flag_from(env: Option<&str>, flags_json: &str) -> bool {
    match env {
        Some("1") => true,
        Some("0") => false,
        _ => serde_json::from_str::<serde_json::Value>(flags_json)
            .ok()
            .and_then(|v| v.get("deviceGuard").and_then(|b| b.as_bool()))
            .unwrap_or(false),
    }
}

/// Any boolean in `release-flags.json`, with an env override (`1` on, `0` off). Missing = off.
/// Read it once per process at the call site: the flags file is compiled in.
pub fn release_flag(key: &str, env: &str) -> bool {
    match std::env::var(env).ok().as_deref() {
        Some("1") => true,
        Some("0") => false,
        _ => serde_json::from_str::<serde_json::Value>(RELEASE_FLAGS_JSON)
            .ok()
            .and_then(|v| v.get(key).and_then(|b| b.as_bool()))
            .unwrap_or(false),
    }
}

/// Your computers view (orchestration phase 2): machines report what they are doing.
/// Release flag `yourComputers` (off), or `HB_TUG_YOUR_COMPUTERS=1/0`.
pub fn your_computers_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| false && release_flag("yourComputers", "HB_TUG_YOUR_COMPUTERS"))
}

/// What a computer is doing right now, as its owner would put it, from one guard reading.
/// The words come from the guard's own helper decision (`policy::assess`, Role::Helper), so
/// the view never says "idle" for a computer the guard would keep helper work off.
/// Order: the owner comes first, then work already running, then heat, battery and memory.
/// `presence_unknown`: the computer cannot say when someone is using it (Linux and Windows
/// today), or cannot read its power state or temperature, so the guard keeps helper work off.
pub fn machine_state(s: &Sample, p: &Policy, busy: bool) -> &'static str {
    let present = s.user_idle_ms.map(|ms| ms < p.helper_idle_needed.as_millis() as u64);
    if present == Some(true) || s.media_active == Some(true) {
        return "owner_active";
    }
    if busy {
        return "busy";
    }
    // A fresh reading: the cached sample is at most a few seconds old. Throttle also means
    // "take no new work" for a helper, so only Run counts as ready to help.
    let d = policy::assess(p, Role::Helper, s, None, s.at_ms);
    if d.action == Action::Run {
        return "idle";
    }
    if s.on_battery == Some(true) || s.low_power_mode == Some(true) {
        return "on_battery";
    }
    if matches!(s.thermal, Some(Thermal::Fair | Thermal::Serious | Thermal::Critical)) {
        return "too_hot";
    }
    if s.total_bytes > 0 && s.available_bytes < p.floor(s.total_bytes) {
        return "low_memory";
    }
    if d.why.contains("processor") {
        return "busy";
    }
    // Who is using it, its power state or its temperature can't be read.
    "presence_unknown"
}

/// A reading of this computer at most 3 seconds old, for status views. One shared sampler,
/// so a view polled every few seconds costs one reading, not a new battery helper each time.
pub fn cached_sample() -> Option<Sample> {
    static CACHE: OnceLock<Mutex<(sampler::RealSampler, Option<(std::time::Instant, Sample)>)>> = OnceLock::new();
    let cell = CACHE.get_or_init(|| Mutex::new((sampler::RealSampler::new(), None)));
    let mut guard = cell.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((at, s)) = &guard.1 {
        if at.elapsed() < Duration::from_secs(3) {
            return Some(s.clone());
        }
    }
    let s = guard.0.read(now_ms());
    guard.1 = Some((std::time::Instant::now(), s.clone()));
    Some(s)
}

/// Is the owner-first guard on in this build? Read once per process.
pub fn enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| guard_on(flag_from(std::env::var("HB_DEVICE_GUARD").ok().as_deref(), RELEASE_FLAGS_JSON), your_computers_enabled()))
}
/// Your computers puts other people's machines to work, so the owner-first guard is always on
/// with it, even when `deviceGuard` or `HB_DEVICE_GUARD=0` says off.
fn guard_on(guard_flag: bool, your_computers: bool) -> bool {
    guard_flag || your_computers
}

/// The one headroom rule: bytes a job may use right now, after keeping the floor free,
/// and never more than 75% of the computer.
pub fn budget(total: u64, available: u64) -> u64 {
    available.saturating_sub(Policy::default().floor(total)).min(total / 4 * 3)
}

/// The same rule on an empty computer: can a model file of this size ever run here?
/// It needs the file plus 20% for context, inside [`budget`] with everything else closed.
pub fn could_fit(file_bytes: u64, total: u64) -> bool {
    file_bytes.saturating_add(file_bytes / 5) <= budget(total, total)
}

/// One reading of this computer right now (for admission checks before a load).
pub fn sample_now() -> Sample {
    sampler::RealSampler::new().read(now_ms())
}

pub fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

/// Does this decision end the job for this role? Owners stop only on Stop; helpers give way
/// on Pause too, so the owner of a lent computer always wins.
pub fn trips(role: Role, action: Action) -> bool {
    match role {
        Role::Owner => action == Action::Stop,
        Role::Helper => action >= Action::Pause,
    }
}

struct Job {
    id: u64,
    guard: Mutex<Guard>,
    trip: Arc<AtomicBool>,
    tripped: Mutex<Option<Decision>>,
    last: Mutex<Option<Decision>>,
    /// Set (under `tripped`) when the watch is dropped, so a sample already in flight can
    /// never stop the next job that reuses the same stop flag.
    done: AtomicBool,
}

type SampleFn = Box<dyn FnMut(u64) -> Sample + Send>;

/// One sampling thread shared by every running job. It starts with the first job and ends
/// when the last one finishes, so an idle app reads nothing.
pub struct Service {
    jobs: Mutex<(Vec<Arc<Job>>, bool)>,
    wake: Condvar,
    sampler: Mutex<SampleFn>,
    period: Duration,
    clock: fn() -> u64,
    next_id: AtomicU64,
    policy: Policy,
    /// When the sampling thread last finished a reading (the watchdog's view).
    last_sample_ms: AtomicU64,
    /// A watchdog is running (set and cleared under the jobs lock).
    dog: AtomicBool,
}

impl Service {
    pub fn new(sampler: SampleFn, period: Duration, clock: fn() -> u64, policy: Policy) -> Arc<Self> {
        Arc::new(Service { jobs: Mutex::new((Vec::new(), false)), wake: Condvar::new(), sampler: Mutex::new(sampler), period, clock, next_id: AtomicU64::new(1), policy, last_sample_ms: AtomicU64::new(0), dog: AtomicBool::new(false) })
    }

    /// The app-wide service with the real readings, sampled once a second.
    pub fn global() -> Arc<Service> {
        static GLOBAL: OnceLock<Arc<Service>> = OnceLock::new();
        GLOBAL
            .get_or_init(|| {
                let mut real = sampler::RealSampler::new();
                Service::new(Box::new(move |now| real.read(now)), Duration::from_secs(1), now_ms, Policy::default())
            })
            .clone()
    }

    /// Watch one job. When the guard says this role must give way, `trip` is set (the job's
    /// own stop flag) and [`Watch::tripped`] says why. Dropping the watch ends it.
    pub fn watch(self: &Arc<Self>, role: Role, trip: Arc<AtomicBool>) -> Watch {
        let job = Arc::new(Job {
            id: self.next_id.fetch_add(1, Ordering::SeqCst),
            guard: Mutex::new(Guard::new(self.policy.clone(), role)),
            trip,
            tripped: Mutex::new(None),
            last: Mutex::new(None),
            done: AtomicBool::new(false),
        });
        let (start, rearm) = {
            let mut jobs = self.jobs.lock().unwrap_or_else(|e| e.into_inner());
            jobs.0.push(job.clone());
            let start = !jobs.1;
            jobs.1 = true;
            // A sampling thread that is stuck still counts as running: make sure a watchdog
            // covers the new job anyway, so a helper never runs unguarded after a hang.
            (start, !start && !self.dog.swap(true, Ordering::SeqCst))
        };
        if rearm {
            self.spawn_watchdog();
        }
        if start {
            let svc = self.clone();
            if std::thread::Builder::new().name("hb-device-guard".into()).spawn(move || svc.run()).is_err() {
                // No sampler means no guard: helpers fail closed, and the next watch tries again.
                self.stopped_sampling();
            }
        } else {
            self.wake.notify_all();
        }
        Watch { svc: self.clone(), job }
    }

    /// The sampling thread is gone (it could not start, or it panicked): helper jobs give way
    /// at once, owners keep going, and the next watch starts a new thread.
    fn stopped_sampling(&self) {
        let mut jobs = self.jobs.lock().unwrap_or_else(|e| e.into_inner());
        jobs.1 = false;
        for job in &jobs.0 {
            let helper = job.guard.lock().unwrap_or_else(|e| e.into_inner()).role == Role::Helper;
            let mut tripped = job.tripped.lock().unwrap_or_else(|e| e.into_inner());
            if helper && !job.done.load(Ordering::SeqCst) && !job.trip.swap(true, Ordering::SeqCst) {
                *tripped = Some(Decision { action: Action::Pause, why: "lost touch with this computer's readings".into() });
            }
        }
    }

    fn run(self: Arc<Self>) {
        struct Exit(Arc<Service>);
        impl Drop for Exit {
            fn drop(&mut self) {
                if std::thread::panicking() {
                    self.0.stopped_sampling();
                }
            }
        }
        let _exit = Exit(self.clone());
        self.last_sample_ms.store((self.clock)(), Ordering::SeqCst);
        // A reading that hangs (a stuck system call) must never leave a helper working: a separate
        // watchdog pauses helpers when no reading has finished for longer than a reading may be old.
        if !self.dog.swap(true, Ordering::SeqCst) {
            self.spawn_watchdog();
        }
        loop {
            let jobs = {
                let mut jobs = self.jobs.lock().unwrap();
                if jobs.0.is_empty() {
                    jobs.1 = false;
                    return;
                }
                jobs.0.clone()
            };
            let now = (self.clock)();
            let sample = (self.sampler.lock().unwrap_or_else(|e| e.into_inner()))(now);
            self.last_sample_ms.store((self.clock)(), Ordering::SeqCst);
            for job in &jobs {
                let (decision, role) = {
                    let mut guard = job.guard.lock().unwrap_or_else(|e| e.into_inner());
                    (guard.observe(sample.clone(), now), guard.role)
                };
                {
                    let mut tripped = job.tripped.lock().unwrap();
                    if !job.done.load(Ordering::SeqCst) && trips(role, decision.action) && !job.trip.swap(true, Ordering::SeqCst) {
                        *tripped = Some(decision.clone());
                    }
                }
                *job.last.lock().unwrap() = Some(decision);
            }
            let jobs = self.jobs.lock().unwrap();
            if jobs.0.is_empty() {
                drop(jobs);
                continue;
            }
            let _ = self.wake.wait_timeout(jobs, self.period).unwrap();
        }
    }

    fn spawn_watchdog(self: &Arc<Self>) {
        let dog = self.clone();
        if std::thread::Builder::new().name("hb-device-guard-watchdog".into()).spawn(move || dog.watchdog()).is_err() {
            self.dog.store(false, Ordering::SeqCst);
        }
    }

    fn watchdog(self: Arc<Self>) {
        loop {
            std::thread::sleep(self.period.max(Duration::from_millis(5)));
            let jobs = self.jobs.lock().unwrap_or_else(|e| e.into_inner());
            if jobs.0.is_empty() || !jobs.1 {
                self.dog.store(false, Ordering::SeqCst);
                return;
            }
            let now = (self.clock)();
            if now.saturating_sub(self.last_sample_ms.load(Ordering::SeqCst)) <= self.policy.max_sample_age.as_millis() as u64 {
                continue;
            }
            for job in &jobs.0 {
                let mut guard = job.guard.lock().unwrap_or_else(|e| e.into_inner());
                let decision = guard.tick(now);
                let mut tripped = job.tripped.lock().unwrap_or_else(|e| e.into_inner());
                if !job.done.load(Ordering::SeqCst) && trips(guard.role, decision.action) && !job.trip.swap(true, Ordering::SeqCst) {
                    *tripped = Some(decision);
                }
            }
        }
    }

    fn running(&self) -> bool {
        self.jobs.lock().unwrap().1
    }
}

/// A running job's ticket. Dropping it stops watching the job.
pub struct Watch {
    svc: Arc<Service>,
    job: Arc<Job>,
}

impl Watch {
    /// Why the guard ended this job, in plain words, if it did.
    pub fn tripped(&self) -> Option<Decision> {
        self.job.tripped.lock().unwrap().clone()
    }
    /// End the watch and return why the guard stopped the job, if it did. After this returns,
    /// the guard can no longer touch the job's stop flag, so the answer is final.
    pub fn finish(self) -> Option<Decision> {
        let tripped = self.job.tripped.lock().unwrap();
        self.job.done.store(true, Ordering::SeqCst);
        tripped.clone()
    }
    /// The latest decision, for status lines ("Paused: someone is using this computer").
    pub fn last(&self) -> Option<Decision> {
        self.job.last.lock().unwrap().clone()
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        {
            let _tripped = self.job.tripped.lock().unwrap();
            self.job.done.store(true, Ordering::SeqCst);
        }
        let mut jobs = self.svc.jobs.lock().unwrap();
        jobs.0.retain(|j| j.id != self.job.id);
        drop(jobs);
        self.svc.wake.notify_all();
    }
}

/// Watch a job with the app-wide service, when the guard is on in this build.
pub fn watch(role: Role, trip: Arc<AtomicBool>) -> Option<Watch> {
    enabled().then(|| Service::global().watch(role, trip))
}

/// The plain line the person sees when the guard stopped their work.
pub fn stopped_line(d: &Decision) -> String {
    format!("Tug stopped to keep this computer responsive: {}.", d.why)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicU64 as Clock;

    static NOW: Clock = Clock::new(1_000_000);
    fn fake_now() -> u64 {
        NOW.load(Ordering::SeqCst)
    }

    fn reading(available_gb: u64) -> impl FnMut(u64) -> Sample + Send {
        move |now| Sample {
            at_ms: now,
            total_bytes: 16 * GIB,
            available_bytes: available_gb * GIB,
            swap_used_bytes: Some(0),
            cpu_percent: Some(10.0),
            own_cpu_percent: Some(5.0),
            thermal: Some(Thermal::Nominal),
            on_battery: Some(false),
            battery_percent: None,
            low_power_mode: Some(false),
            user_idle_ms: Some(10_000_000),
            media_active: Some(false),
        }
    }

    fn wait_until(f: impl Fn() -> bool) -> bool {
        for _ in 0..200 {
            if f() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        false
    }

    #[test]
    fn one_rule_for_budget_and_fit() {
        // 16 GB: floor 3.2 GB, cap 12 GB.
        assert_eq!(Policy::default().floor(16 * GIB), 16 * GIB / 100 * 20);
        assert_eq!(budget(16 * GIB, 10 * GIB), 10 * GIB - 16 * GIB / 100 * 20);
        assert_eq!(budget(16 * GIB, 16 * GIB), 12 * GIB);
        // 8 GB: floor 2 GB (the 2 GB minimum wins over 20%).
        assert_eq!(budget(8 * GIB, 3 * GIB), GIB);
        assert!(could_fit(10 * GIB, 16 * GIB));
        assert!(!could_fit(10 * GIB + GIB / 2, 16 * GIB));
        assert!(could_fit(5 * GIB, 8 * GIB));
        assert!(!could_fit(5 * GIB + GIB / 4, 8 * GIB));
        // The 2 GB minimum keeps small machines usable.
        assert!(!could_fit(2 * GIB, 4 * GIB));
    }

    #[test]
    fn flag_is_off_by_default_and_env_overrides() {
        assert!(!flag_from(None, RELEASE_FLAGS_JSON), "deviceGuard must ship off until a release flips it");
        assert!(flag_from(Some("1"), RELEASE_FLAGS_JSON));
        assert!(!flag_from(Some("0"), r#"{"deviceGuard":true}"#));
        assert!(flag_from(None, r#"{"deviceGuard":true}"#));
        assert!(!flag_from(Some("yes"), "not json"));
    }

    #[test]
    fn owner_keeps_going_when_tight_and_stops_when_almost_full() {
        // 3 GB free on 16 GB is under the 3.2 GB floor: the owner is not stopped (Pause is advisory).
        let svc = Service::new(Box::new(reading(3)), Duration::from_millis(5), fake_now, Policy::default());
        let trip = Arc::new(AtomicBool::new(false));
        let w = svc.watch(Role::Owner, trip.clone());
        assert!(wait_until(|| w.last().is_some()));
        assert!(!trip.load(Ordering::SeqCst));
        assert_eq!(w.last().unwrap().action, Action::Pause);
        drop(w);
        // 1 GB free is below half the floor: stop at once.
        let svc = Service::new(Box::new(reading(1)), Duration::from_millis(5), fake_now, Policy::default());
        let trip = Arc::new(AtomicBool::new(false));
        let w = svc.watch(Role::Owner, trip.clone());
        assert!(wait_until(|| trip.load(Ordering::SeqCst)));
        assert_eq!(w.tripped().unwrap().why, "memory is almost full");
        assert_eq!(stopped_line(&w.tripped().unwrap()), "Tug stopped to keep this computer responsive: memory is almost full.");
    }

    #[test]
    fn helper_gives_way_when_someone_uses_the_computer() {
        let mut busy = reading(10);
        let svc = Service::new(Box::new(move |now| Sample { user_idle_ms: Some(2_000), ..busy(now) }), Duration::from_millis(5), fake_now, Policy::default());
        let trip = Arc::new(AtomicBool::new(false));
        let w = svc.watch(Role::Helper, trip.clone());
        assert!(wait_until(|| trip.load(Ordering::SeqCst)));
        assert_eq!(w.tripped().unwrap().why, "someone is using this computer");
        // The same reading never stops the person's own work.
        let owner_trip = Arc::new(AtomicBool::new(false));
        let o = svc.watch(Role::Owner, owner_trip.clone());
        assert!(wait_until(|| o.last().is_some()));
        assert!(!owner_trip.load(Ordering::SeqCst));
    }

    #[test]
    fn the_thread_ends_with_the_last_job_and_restarts_with_the_next() {
        let svc = Service::new(Box::new(reading(10)), Duration::from_millis(5), fake_now, Policy::default());
        let w = svc.watch(Role::Owner, Arc::new(AtomicBool::new(false)));
        assert!(svc.running());
        drop(w);
        assert!(wait_until(|| !svc.running()), "an idle app keeps no sampler running");
        let w = svc.watch(Role::Helper, Arc::new(AtomicBool::new(false)));
        assert!(svc.running());
        assert!(wait_until(|| w.last().is_some()));
    }

    #[test]
    fn a_finished_watch_can_never_trip_its_flag_again() {
        // Memory almost full: the first sample trips. A job that finishes first keeps its flag clear.
        let svc = Service::new(Box::new(reading(1)), Duration::from_millis(5), fake_now, Policy::default());
        let trip = Arc::new(AtomicBool::new(false));
        let w = svc.watch(Role::Owner, trip.clone());
        assert!(wait_until(|| trip.load(Ordering::SeqCst)));
        assert_eq!(w.finish().unwrap().why, "memory is almost full");
        // The engine clears the flag after a guard stop; nothing sets it again for the next job.
        trip.store(false, Ordering::SeqCst);
        std::thread::sleep(Duration::from_millis(40));
        assert!(!trip.load(Ordering::SeqCst), "a trip must never land on the next job's stop flag");
    }

    #[test]
    fn a_sampler_that_panics_pauses_helpers_and_the_next_watch_restarts_it() {
        let calls = Arc::new(AtomicU64::new(0));
        let c = calls.clone();
        let mut ok = reading(10);
        let svc = Service::new(Box::new(move |now| { if c.fetch_add(1, Ordering::SeqCst) == 0 { panic!("sampler broke") } ok(now) }), Duration::from_millis(5), fake_now, Policy::default());
        let helper = Arc::new(AtomicBool::new(false));
        let owner = Arc::new(AtomicBool::new(false));
        let h = svc.watch(Role::Helper, helper.clone());
        let o = svc.watch(Role::Owner, owner.clone());
        assert!(wait_until(|| helper.load(Ordering::SeqCst)), "a helper fails closed when sampling dies");
        assert_eq!(h.tripped().unwrap().why, "lost touch with this computer's readings");
        assert!(!owner.load(Ordering::SeqCst), "the person's own work keeps going");
        assert!(wait_until(|| !svc.running()));
        drop((h, o));
        let w = svc.watch(Role::Owner, Arc::new(AtomicBool::new(false)));
        assert!(wait_until(|| w.last().is_some()), "sampling restarts with the next job");
    }

    #[test]
    fn a_reading_that_hangs_pauses_helpers_through_the_watchdog() {
        static CLOCK: AtomicU64 = AtomicU64::new(5_000_000);
        fn moving() -> u64 { CLOCK.fetch_add(100, Ordering::SeqCst) }
        let mut first = true;
        let mut ok = reading(10);
        let svc = Service::new(Box::new(move |now| { if !first { std::thread::sleep(Duration::from_secs(3600)); } first = false; ok(now) }), Duration::from_millis(5), moving, Policy::default());
        let helper = Arc::new(AtomicBool::new(false));
        let owner = Arc::new(AtomicBool::new(false));
        let h = svc.watch(Role::Helper, helper.clone());
        let _o = svc.watch(Role::Owner, owner.clone());
        assert!(wait_until(|| helper.load(Ordering::SeqCst)), "a hung reading pauses helpers");
        assert_eq!(h.tripped().unwrap().why, "lost touch with this computer's readings");
        assert!(!owner.load(Ordering::SeqCst), "owners keep going");
        // The stuck thread still counts as running. Once every job is gone the watchdog stops,
        // and a later helper must still be covered (it is re-armed by the new watch).
        drop((h, _o));
        assert!(wait_until(|| !svc.dog.load(Ordering::SeqCst)));
        let later = Arc::new(AtomicBool::new(false));
        let l = svc.watch(Role::Helper, later.clone());
        assert!(wait_until(|| later.load(Ordering::SeqCst)), "a helper started after a hang is still paused");
        assert_eq!(l.tripped().unwrap().why, "lost touch with this computer's readings");
    }

    #[test]
    fn helper_and_owner_trip_rules() {
        assert!(!trips(Role::Owner, Action::Pause));
        assert!(!trips(Role::Owner, Action::Throttle));
        assert!(trips(Role::Owner, Action::Stop));
        assert!(trips(Role::Helper, Action::Pause));
        assert!(!trips(Role::Helper, Action::Throttle));
    }

    #[test]
    fn real_sampler_reads_this_computer() {
        let s = sample_now();
        assert!(s.total_bytes > 0 && s.available_bytes <= s.total_bytes);
        assert!(s.at_ms > 0);
    }
}

#[cfg(test)]
mod machine_state_tests {
    use super::*;
    fn calm() -> Sample {
        Sample { at_ms: 0, total_bytes: 16 * GIB, available_bytes: 10 * GIB, swap_used_bytes: Some(0), cpu_percent: Some(5.0), own_cpu_percent: Some(0.0), thermal: Some(Thermal::Nominal), on_battery: Some(false), battery_percent: None, low_power_mode: Some(false), user_idle_ms: Some(600_000), media_active: Some(false) }
    }
    #[test]
    fn one_word_per_computer_in_the_order_the_owner_cares_about() {
        let p = Policy::default();
        assert_eq!(machine_state(&calm(), &p, false), "idle");
        assert_eq!(machine_state(&calm(), &p, true), "busy");
        assert_eq!(machine_state(&Sample { user_idle_ms: Some(1_000), ..calm() }, &p, false), "owner_active");
        assert_eq!(machine_state(&Sample { media_active: Some(true), ..calm() }, &p, false), "owner_active");
        // The owner comes first, even over work already running and heat.
        assert_eq!(machine_state(&Sample { user_idle_ms: Some(0), ..calm() }, &p, true), "owner_active");
        assert_eq!(machine_state(&Sample { user_idle_ms: Some(0), thermal: Some(Thermal::Critical), ..calm() }, &p, false), "owner_active");
        assert_eq!(machine_state(&Sample { thermal: Some(Thermal::Serious), ..calm() }, &p, false), "too_hot");
        assert_eq!(machine_state(&Sample { on_battery: Some(true), ..calm() }, &p, false), "on_battery");
        assert_eq!(machine_state(&Sample { low_power_mode: Some(true), ..calm() }, &p, false), "on_battery");
        assert_eq!(machine_state(&Sample { available_bytes: 2 * GIB, ..calm() }, &p, false), "low_memory");
        assert_eq!(machine_state(&Sample { cpu_percent: Some(99.0), ..calm() }, &p, false), "busy");
        // No input reading (Linux, Windows today) or no power reading: never a guessed "idle".
        assert_eq!(machine_state(&Sample { user_idle_ms: None, ..calm() }, &p, false), "presence_unknown");
        assert_eq!(machine_state(&Sample { on_battery: None, ..calm() }, &p, false), "presence_unknown");
        assert_eq!(machine_state(&Sample { low_power_mode: None, ..calm() }, &p, false), "presence_unknown");
        // Warm: the guard takes no new helper work. No temperature reading: can't tell.
        assert_eq!(machine_state(&Sample { thermal: Some(Thermal::Fair), ..calm() }, &p, false), "too_hot");
        assert_eq!(machine_state(&Sample { thermal: None, ..calm() }, &p, false), "presence_unknown");
    }
    #[test]
    fn your_computers_keeps_the_owner_first_guard_on() {
        assert!(guard_on(false, true));
        assert!(guard_on(true, false));
        assert!(!guard_on(false, false));
    }
    #[test]
    fn approved_ask_best_is_on_and_your_computers_stays_off() {
        let v: serde_json::Value = serde_json::from_str(RELEASE_FLAGS_JSON).unwrap();
        assert_eq!(v["askBest"], true);
        assert_eq!(v["yourComputers"], false);
        assert_eq!(v["tugSplit"], false);
    }
}

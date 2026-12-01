//! Real readings for the device guard. Cheap reads (memory, swap, CPU, idle time, heat on
//! macOS) happen every call; anything that needs a helper process (`pmset`) is cached.
//!
//! A reading this platform cannot give stays `None`. The guard treats `None` as "unknown":
//! helpers fail closed (pause), owners are unaffected. Today:
//! - macOS: everything except media/calls.
//! - Linux: memory, swap, CPU, battery and heat from sysfs; no input idle time yet, so a
//!   Linux helper stays paused (fails closed) until a logind/X11 idle source is added.
//! - Windows: memory, swap and CPU only (helpers fail closed) until the Windows APIs are
//!   wired and tested on a Windows machine.

use super::policy::{Sample, Thermal};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[allow(dead_code)]
const SLOW_EVERY: Duration = Duration::from_secs(20);
/// A battery reading older than this counts as unknown (a wedged helper process never leaves stale "plugged in").
const SLOW_MAX_AGE: Duration = Duration::from_secs(70);
/// The very first battery read waits this long, so the first helper job does not start on "unknown".
const FIRST_WAIT: Duration = Duration::from_secs(2);

#[derive(Clone, Default)]
struct Slow {
    on_battery: Option<bool>,
    battery_percent: Option<u8>,
    at: Option<Instant>,
}

pub struct RealSampler {
    sys: sysinfo::System,
    pid: Option<sysinfo::Pid>,
    /// Battery readings come from a helper process, so they refresh on their own thread and
    /// the once-a-second reading never waits for it. A failed refresh keeps the last value.
    slow: Arc<Mutex<Slow>>,
    refreshing: Arc<AtomicBool>,
    slow_at: Option<Instant>,
}

impl RealSampler {
    pub fn new() -> Self {
        RealSampler { sys: sysinfo::System::new(), pid: sysinfo::get_current_pid().ok(), slow: Arc::default(), refreshing: Arc::default(), slow_at: None }
    }

    pub fn read(&mut self, now_ms: u64) -> Sample {
        self.sys.refresh_memory();
        self.sys.refresh_cpu_usage();
        let total = self.sys.total_memory();
        let available = crate::engine::runtime::available_memory_bytes(&self.sys);
        let cpus = self.sys.cpus().len().max(1) as f32;
        let cpu = self.sys.global_cpu_usage();
        // Split inference runs in child processes. Refresh the live process tree, including
        // new workers and removing exited ones, before attributing CPU to other apps.
        self.sys.refresh_processes_specifics(
            sysinfo::ProcessesToUpdate::All,
            true,
            sysinfo::ProcessRefreshKind::nothing().with_cpu(),
        );
        let readings: Vec<_> = self.sys.processes().iter()
            .map(|(&pid, p)| (pid, p.parent(), p.cpu_usage())).collect();
        let own = self.pid.and_then(|pid| owned_cpu_percent(pid, &readings, cpus));
        if self.slow_at.map_or(true, |at| at.elapsed() >= SLOW_EVERY) && !self.refreshing.swap(true, Ordering::SeqCst) {
            self.slow_at = Some(Instant::now());
            let first = self.slow.lock().unwrap_or_else(|e| e.into_inner()).at.is_none();
            let (slow, busy) = (self.slow.clone(), self.refreshing.clone());
            let (done_tx, done_rx) = std::sync::mpsc::channel::<()>();
            let started = std::thread::Builder::new().name("hb-device-guard-power".into()).spawn(move || {
                let next = read_power();
                if next.on_battery.is_some() {
                    *slow.lock().unwrap_or_else(|e| e.into_inner()) = Slow { at: Some(Instant::now()), ..next };
                }
                busy.store(false, Ordering::SeqCst);
                let _ = done_tx.send(());
            });
            if started.is_err() {
                self.refreshing.store(false, Ordering::SeqCst);
            } else if first {
                let _ = done_rx.recv_timeout(FIRST_WAIT);
            }
        }
        let mut slow = self.slow.lock().unwrap_or_else(|e| e.into_inner()).clone();
        if slow.at.map_or(true, |at| at.elapsed() > SLOW_MAX_AGE) {
            slow = Slow::default();
        }
        Sample {
            at_ms: now_ms,
            total_bytes: total,
            available_bytes: available,
            swap_used_bytes: Some(self.sys.used_swap()),
            cpu_percent: cpu.is_finite().then_some(cpu),
            own_cpu_percent: own.filter(|v| v.is_finite()),
            thermal: thermal(),
            on_battery: slow.on_battery,
            battery_percent: slow.battery_percent,
            low_power_mode: low_power(),
            user_idle_ms: idle_ms(),
            media_active: None,
        }
    }
}

/// Sum Tug and its descendants in the same machine-wide units as global_cpu_usage.
/// Parent links come from the current OS process snapshot, never a process name match.
fn owned_cpu_percent(root: sysinfo::Pid, readings: &[(sysinfo::Pid, Option<sysinfo::Pid>, f32)], cpus: f32) -> Option<f32> {
    use std::collections::{HashMap, HashSet};
    if !readings.iter().any(|(pid, _, _)| *pid == root) { return None; }
    let mut children = HashMap::<_, Vec<_>>::new();
    for &(pid, parent, cpu) in readings {
        if let Some(parent) = parent { children.entry(parent).or_default().push((pid, cpu)); }
    }
    let mut pending = vec![(root, readings.iter().find(|(pid, _, _)| *pid == root)?.2)];
    let mut seen = HashSet::new();
    let mut total = 0.0;
    while let Some((pid, cpu)) = pending.pop() {
        if !seen.insert(pid) { continue; }
        if !cpu.is_finite() { return None; }
        total += cpu;
        if let Some(next) = children.get(&pid) { pending.extend(next); }
    }
    Some(total / cpus.max(1.0))
}

/// `pmset -g batt`: "Now drawing from 'AC Power'" or "'Battery Power'", then " 85%;".
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn parse_pmset_batt(text: &str) -> Slow {
    let on_battery = if text.contains("'Battery Power'") {
        Some(true)
    } else if text.contains("'AC Power'") || text.contains("'UPS Power'") {
        Some(false)
    } else {
        None
    };
    let battery_percent = text
        .split(|c: char| c.is_whitespace() || c == '\t')
        .find_map(|w| w.strip_suffix("%;").and_then(|n| n.parse::<u8>().ok()));
    Slow { on_battery, battery_percent, at: None }
}

/// Linux `/sys/class/power_supply`: a desktop with no battery counts as plugged in.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn parse_power_supply(entries: &[(String, String, Option<String>)]) -> Slow {
    // (type, online-or-status, capacity)
    let mains = entries.iter().find(|(t, _, _)| t == "Mains");
    let battery = entries.iter().find(|(t, _, _)| t == "Battery");
    let on_battery = match (mains, battery) {
        (Some((_, online, _)), _) => Some(online.trim() != "1"),
        (None, Some((_, status, _))) => Some(status.trim() == "Discharging"),
        (None, None) => Some(false),
    };
    let battery_percent = battery.and_then(|(_, _, c)| c.as_deref()?.trim().parse::<u8>().ok());
    Slow { on_battery, battery_percent, at: None }
}

/// Linux thermal zones in millidegrees C: the hottest one counts.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn thermal_from_millideg(temps: &[i64]) -> Option<Thermal> {
    let hottest = temps.iter().copied().filter(|t| *t > 0 && *t < 150_000).max()?;
    Some(match hottest {
        t if t >= 95_000 => Thermal::Critical,
        t if t >= 85_000 => Thermal::Serious,
        t if t >= 75_000 => Thermal::Fair,
        _ => Thermal::Nominal,
    })
}

#[cfg(target_os = "macos")]
fn read_power() -> Slow {
    std::process::Command::new("/usr/bin/pmset")
        .args(["-g", "batt"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| parse_pmset_batt(&String::from_utf8_lossy(&o.stdout)))
        .unwrap_or_default()
}

#[cfg(target_os = "linux")]
fn read_power() -> Slow {
    let mut entries = Vec::new();
    if let Ok(dir) = std::fs::read_dir("/sys/class/power_supply") {
        for e in dir.flatten() {
            let p = e.path();
            let read = |name: &str| std::fs::read_to_string(p.join(name)).ok().map(|s| s.trim().to_string());
            let Some(kind) = read("type") else { continue };
            let state = if kind == "Mains" { read("online") } else { read("status") }.unwrap_or_default();
            entries.push((kind, state, read("capacity")));
        }
    }
    parse_power_supply(&entries)
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn read_power() -> Slow {
    Slow::default()
}

#[cfg(target_os = "macos")]
mod mac {
    use std::ffi::{c_char, c_void, CStr};

    #[link(name = "objc")]
    extern "C" {
        fn objc_getClass(name: *const c_char) -> *mut c_void;
        fn sel_registerName(name: *const c_char) -> *mut c_void;
        fn objc_msgSend();
    }
    #[link(name = "Foundation", kind = "framework")]
    extern "C" {}
    #[link(name = "CoreGraphics", kind = "framework")]
    extern "C" {
        fn CGEventSourceSecondsSinceLastEventType(state: i32, event_type: u32) -> f64;
    }

    fn sel(name: &CStr) -> *mut c_void {
        unsafe { sel_registerName(name.as_ptr()) }
    }

    fn process_info() -> Option<*mut c_void> {
        unsafe {
            let cls = objc_getClass(c"NSProcessInfo".as_ptr());
            if cls.is_null() {
                return None;
            }
            let send: unsafe extern "C" fn(*mut c_void, *mut c_void) -> *mut c_void = std::mem::transmute(objc_msgSend as *const ());
            let info = send(cls, sel(c"processInfo"));
            (!info.is_null()).then_some(info)
        }
    }

    fn responds(obj: *mut c_void, name: &CStr) -> bool {
        unsafe {
            let send: unsafe extern "C" fn(*mut c_void, *mut c_void, *mut c_void) -> i8 = std::mem::transmute(objc_msgSend as *const ());
            send(obj, sel(c"respondsToSelector:"), sel(name)) != 0
        }
    }

    /// NSProcessInfo.thermalState: 0 nominal, 1 fair, 2 serious, 3 critical.
    pub fn thermal_state() -> Option<isize> {
        let info = process_info()?;
        if !responds(info, c"thermalState") {
            return None;
        }
        unsafe {
            let send: unsafe extern "C" fn(*mut c_void, *mut c_void) -> isize = std::mem::transmute(objc_msgSend as *const ());
            Some(send(info, sel(c"thermalState")))
        }
    }

    pub fn low_power() -> Option<bool> {
        let info = process_info()?;
        if !responds(info, c"isLowPowerModeEnabled") {
            return Some(false);
        }
        unsafe {
            let send: unsafe extern "C" fn(*mut c_void, *mut c_void) -> i8 = std::mem::transmute(objc_msgSend as *const ());
            Some(send(info, sel(c"isLowPowerModeEnabled")) != 0)
        }
    }

    /// Seconds since the last keyboard, mouse or trackpad input in this login session.
    pub fn idle_seconds() -> Option<f64> {
        // kCGEventSourceStateCombinedSessionState = 0, kCGAnyInputEventType = ~0.
        let s = unsafe { CGEventSourceSecondsSinceLastEventType(0, u32::MAX) };
        (s.is_finite() && s >= 0.0).then_some(s)
    }
}

#[cfg(target_os = "macos")]
fn thermal() -> Option<Thermal> {
    Some(match mac::thermal_state()? {
        0 => Thermal::Nominal,
        1 => Thermal::Fair,
        2 => Thermal::Serious,
        _ => Thermal::Critical,
    })
}
#[cfg(target_os = "macos")]
fn low_power() -> Option<bool> {
    mac::low_power()
}
#[cfg(target_os = "macos")]
fn idle_ms() -> Option<u64> {
    mac::idle_seconds().map(|s| (s * 1000.0) as u64)
}

#[cfg(target_os = "linux")]
fn thermal() -> Option<Thermal> {
    let temps: Vec<i64> = std::fs::read_dir("/sys/class/thermal")
        .ok()?
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with("thermal_zone"))
        .filter_map(|e| std::fs::read_to_string(e.path().join("temp")).ok()?.trim().parse().ok())
        .collect();
    thermal_from_millideg(&temps)
}
#[cfg(target_os = "linux")]
fn low_power() -> Option<bool> {
    // No platform profile means the computer has no low power mode to be in.
    Some(std::fs::read_to_string("/sys/firmware/acpi/platform_profile").map_or(false, |p| p.trim() == "low-power"))
}
#[cfg(target_os = "linux")]
fn idle_ms() -> Option<u64> {
    None
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn thermal() -> Option<Thermal> {
    None
}
#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn low_power() -> Option<bool> {
    None
}
#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn idle_ms() -> Option<u64> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pmset_battery_lines() {
        let s = parse_pmset_batt("Now drawing from 'Battery Power'\n -InternalBattery-0 (id=123)\t47%; discharging; 3:10 remaining present: true\n");
        assert_eq!((s.on_battery, s.battery_percent), (Some(true), Some(47)));
        let s = parse_pmset_batt("Now drawing from 'AC Power'\n -InternalBattery-0 (id=1)\t100%; charged; 0:00 remaining present: true\n");
        assert_eq!((s.on_battery, s.battery_percent), (Some(false), Some(100)));
        // A desktop Mac has no battery line.
        let s = parse_pmset_batt("Now drawing from 'AC Power'\n");
        assert_eq!((s.on_battery, s.battery_percent), (Some(false), None));
        assert_eq!(parse_pmset_batt("garbage").on_battery, None);
    }

    #[test]
    fn linux_power_supply() {
        let s = parse_power_supply(&[("Mains".into(), "0".into(), None), ("Battery".into(), "Discharging".into(), Some("38".into()))]);
        assert_eq!((s.on_battery, s.battery_percent), (Some(true), Some(38)));
        let s = parse_power_supply(&[("Mains".into(), "1".into(), None), ("Battery".into(), "Charging".into(), Some("80".into()))]);
        assert_eq!(s.on_battery, Some(false));
        assert_eq!(parse_power_supply(&[]).on_battery, Some(false), "a desktop without a battery is plugged in");
        let s = parse_power_supply(&[("Battery".into(), "Discharging".into(), Some("12".into()))]);
        assert_eq!((s.on_battery, s.battery_percent), (Some(true), Some(12)));
    }

    #[test]
    fn linux_heat() {
        assert_eq!(thermal_from_millideg(&[45_000, 52_000]), Some(Thermal::Nominal));
        assert_eq!(thermal_from_millideg(&[45_000, 78_000]), Some(Thermal::Fair));
        assert_eq!(thermal_from_millideg(&[88_000]), Some(Thermal::Serious));
        assert_eq!(thermal_from_millideg(&[99_000]), Some(Thermal::Critical));
        assert_eq!(thermal_from_millideg(&[]), None);
        assert_eq!(thermal_from_millideg(&[-1, 200_000]), None, "nonsense sensors are ignored");
    }
    #[test]
    fn split_workers_count_as_tug_cpu_but_other_apps_do_not() {
        use sysinfo::Pid;
        let p = Pid::from_u32;
        let main = (p(10), Some(p(1)), 4.0);
        let worker = (p(11), Some(p(10)), 300.0);
        let grandchild = (p(12), Some(p(11)), 80.0);
        let other = (p(20), Some(p(1)), 16.0);
        assert_eq!(owned_cpu_percent(p(10), &[other, grandchild, main, worker], 4.0), Some(96.0));
        // A fresh snapshot after worker exit must not retain its previous CPU usage.
        assert_eq!(owned_cpu_percent(p(10), &[main, other], 4.0), Some(1.0));
        assert_eq!(owned_cpu_percent(p(99), &[main, other], 4.0), None);
        let own = owned_cpu_percent(p(10), &[main, worker, grandchild, other], 4.0);
        let sample = super::super::policy::Sample {
            at_ms: 1000, total_bytes: 16 * super::super::policy::GIB,
            available_bytes: 6 * super::super::policy::GIB,
            swap_used_bytes: Some(0), cpu_percent: Some(96.0), own_cpu_percent: own,
            thermal: Some(Thermal::Nominal), on_battery: Some(false), battery_percent: None,
            low_power_mode: Some(false), user_idle_ms: Some(300000), media_active: Some(false),
        };
        let decision = super::super::policy::assess(&super::super::policy::Policy::default(), super::super::policy::Role::Helper, &sample, None, 1000);
        assert_eq!(decision.action, super::super::policy::Action::Run);
        let other_busy = super::super::policy::Sample { own_cpu_percent: Some(1.0), ..sample };
        assert_eq!(super::super::policy::assess(&super::super::policy::Policy::default(), super::super::policy::Role::Helper, &other_busy, None, 1000).action, super::super::policy::Action::Pause);
    }

}

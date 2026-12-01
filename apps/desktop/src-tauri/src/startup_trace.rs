//! tug-windows-ux-r2: opt-in startup timing. Only when HB_STARTUP_TRACE names a file; writes "ms-since-run epoch-ms label".
use std::{io::Write, sync::OnceLock, time::{Instant, SystemTime, UNIX_EPOCH}};
static START: OnceLock<Instant> = OnceLock::new();
pub fn point(label: &str) {
    let Some(path) = std::env::var_os("HB_STARTUP_TRACE") else { return };
    let ms = START.get_or_init(Instant::now).elapsed().as_millis();
    let epoch = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
    if let Ok(mut file) = std::fs::OpenOptions::new().create(true).append(true).open(path) { let _ = writeln!(file, "{ms} {epoch} {label}"); }
}

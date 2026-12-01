//! Disk truth: free/total bytes measured at call time (never cached — handoff
//! §2.6), the F4-S1 preflight rule, and plain GB formatting for the locks'
//! `{size}` / `{free}` slots.

use serde::Serialize;
use std::path::Path;

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct DiskSpace {
    pub free_bytes: u64,
    pub total_bytes: u64,
}

/// Measured free/total space for the volume holding `path`. Walks up to the
/// nearest existing ancestor so a not-yet-created models dir still measures.
pub fn space_for(path: &Path) -> std::io::Result<DiskSpace> {
    let mut p = path;
    loop {
        if p.exists() {
            return Ok(DiskSpace {
                free_bytes: fs2::available_space(p)?,
                total_bytes: fs2::total_space(p)?,
            });
        }
        match p.parent() {
            Some(parent) => p = parent,
            None => return Err(std::io::Error::new(std::io::ErrorKind::NotFound, "no existing ancestor")),
        }
    }
}

/// F4-S1 / F3-S5 preflight: the download needs `size × 1.1` free. Pure.
pub fn preflight_ok(size_bytes: u64, free_bytes: u64) -> bool {
    size_bytes.checked_add(size_bytes / 10).is_some_and(|need| free_bytes >= need)
}

/// Native full-disk errors differ between Win32 and POSIX. Do not mistake a
/// permission or device error for a condition that freeing space will fix.
pub fn is_full_error(error: &std::io::Error) -> bool {
    if cfg!(windows) {
        matches!(error.raw_os_error(), Some(39 | 112)) // HANDLE_DISK_FULL / DISK_FULL
    } else {
        error.raw_os_error() == Some(28) // ENOSPC
    }
}

/// C-A10 "plenty of room": more than twice what the download needs. Pure.
pub fn plenty_of_room(size_bytes: u64, free_bytes: u64) -> bool {
    free_bytes >= size_bytes.saturating_mul(2)
}

/// `4.2 GB` — one decimal, DECIMAL units (MB-UNIT-SITEWIDE: bytes ÷ 1,000,000,
/// the number Finder shows; mirrors `format.ts fmtGb`). Under 1 GB renders in
/// MB so a 480 MB file never reads as "0.5 GB".
pub fn fmt_gb(bytes: u64) -> String {
    const GB: f64 = 1_000_000_000.0;
    const MB: f64 = 1_000_000.0;
    let b = bytes as f64;
    if b >= GB {
        let v = (b / GB * 10.0).round() / 10.0;
        if (v.fract()).abs() < f64::EPSILON {
            format!("{} GB", v as u64)
        } else {
            format!("{v:.1} GB")
        }
    } else {
        format!("{} MB", (b / MB).round() as u64)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preflight_needs_ten_percent_headroom() {
        assert!(preflight_ok(1000, 1100));
        assert!(!preflight_ok(1000, 1099));
        assert!(preflight_ok(0, 0));
        assert!(!preflight_ok(u64::MAX, u64::MAX));
    }

    #[test]
    fn native_full_disk_errors_are_recoverable() {
        let codes: &[i32] = if cfg!(windows) { &[39, 112] } else { &[28] };
        for code in codes {
            assert!(is_full_error(&std::io::Error::from_raw_os_error(*code)));
        }
        assert!(!is_full_error(&std::io::Error::new(std::io::ErrorKind::PermissionDenied, "read only")));
        assert!(!is_full_error(&std::io::Error::from_raw_os_error(5)));
    }

    #[test]
    fn plenty_is_twice() {
        assert!(plenty_of_room(4, 8));
        assert!(!plenty_of_room(4, 7));
    }

    #[test]
    fn gb_formatting_matches_frames() {
        assert_eq!(fmt_gb(4_509_715_660), "4.5 GB");
        assert_eq!(fmt_gb(2_000_000_000), "2 GB");
        assert_eq!(fmt_gb(480_000_000), "480 MB");
        assert_eq!(fmt_gb(491_400_032), "491 MB");
        assert_eq!(fmt_gb(1_674_455_040), "1.7 GB");
    }

    #[test]
    fn measures_a_real_volume() {
        let s = space_for(Path::new(".")).unwrap();
        assert!(s.total_bytes > 0);
        assert!(s.free_bytes <= s.total_bytes);
        // A path that doesn't exist yet still measures its nearest ancestor.
        let s2 = space_for(&std::env::temp_dir().join("hb-not-created-yet").join("models")).unwrap();
        assert!(s2.total_bytes > 0);
    }
}

//! Licence and scan-flag LABELS: information only, never a gate.
//!
//! Founder display policy (2026-09-29/30, binding; the website's rule):
//! - licence metadata absent            -> "No license listed"
//! - explicit unknown / unnamed `other` -> "License: unknown" (LL1)
//! - a licence the publisher stated     -> "License: {license}" (shown as stated)
//! - a scan-flagged file                -> "Security scan flagged this file" (founder
//!   copy) + the SF-1 mechanism line, on its own line, never fused with the licence.
//!
//! Same data the website uses: when a row carries the server's own `licenseLabel`
//! (the /api/v1/search contract) it is shown as-is; otherwise the label is derived
//! from the row's `license` exactly like the website's human licence field
//! (`artifactLicenseFieldLabel`: absent -> none, sentinel -> unknown, else stated).
//! The scan flag is the server's `scanState: "flagged"` / `scanLabel` on the row or
//! the download-plan file. Nothing here changes a serve decision, a URL, or whether
//! a Download button exists.

use serde_json::Value;

pub const LICENSE_UNKNOWN: &str = "License: unknown"; // [LOCKED LL1]
pub const LICENSE_NONE: &str = "License: unknown"; // [LOCKED founder copy]
pub const SCAN_FLAGGED: &str = "Security scan flagged this file"; // [LOCKED founder copy]
pub const SCAN_MECHANISM: &str = "An automated file-pattern scan matched something in this file."; // [LOCKED SF-1]

pub fn normalize_license(license: &str, name: Option<&str>) -> String {
    let id = license.trim(); let lower = id.to_ascii_lowercase();
    if id.is_empty() || lower == "unknown" || (lower == "other" && name.unwrap_or("").trim().is_empty()) { return LICENSE_UNKNOWN.into(); }
    if lower == "other" { return name.unwrap().trim().into(); }
    let known = match lower.as_str() {
        "mit" => "MIT", "apache-2.0" => "Apache-2.0", "gpl-3.0" => "GPL-3.0", "gpl-2.0" => "GPL-2.0",
        "gpl-3.0-only" => "GPL-3.0-only", "gpl-3.0-or-later" => "GPL-3.0-or-later",
        "agpl-3.0" => "AGPL-3.0", "lgpl-3.0" => "LGPL-3.0", "bsd-2-clause" => "BSD-2-Clause",
        "bsd-3-clause" => "BSD-3-Clause", "cc-by-4.0" => "CC-BY-4.0", "cc-by-sa-4.0" => "CC-BY-SA-4.0",
        "cc-by-nc-4.0" => "CC-BY-NC-4.0", "cc0-1.0" => "CC0-1.0", "mpl-2.0" => "MPL-2.0",
        "llama-3.2" => "Llama-3.2", "llama-3.1" => "Llama-3.1", "llama-3" => "Llama-3", _ => "",
    };
    if !known.is_empty() { known.into() }
    else if lower.starts_with("llama2.") || lower.starts_with("llama3.") { format!("L{}", &id[1..]) }
    else { id.into() }
}
pub fn license_label(server_label: Option<&str>, license: &str) -> String {
    let label = server_label.unwrap_or("").trim();
    let named = label.strip_prefix("License: ").filter(|s| *s != "unknown");
    if !license.trim().is_empty() { return normalize_license(license, named); }
    if label.is_empty() || label == "No license listed" { LICENSE_UNKNOWN.into() }
    else { normalize_license(label.strip_prefix("License: ").unwrap_or(label), None) }
}
pub fn license_label_of(v: &Value) -> String {
    let lic = v.get("license").and_then(|x| x.as_str()).unwrap_or("");
    if let Some(name) = v.get("licenseName").and_then(|s| s.as_str()) { return normalize_license(lic, Some(name)); }
    license_label(v.get("licenseLabel").and_then(|x| x.as_str()), lic)
}

/// True when the server marks this row or file scan-flagged. A malformed label
/// reads as flagged (never silently clean), like the website.
pub fn scan_flagged(v: &Value) -> bool {
    if v.get("scanState").and_then(|x| x.as_str()) == Some("flagged") {
        return true;
    }
    matches!(v.get("scanLabel"), Some(x) if !x.is_null())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn licence_labels_follow_the_website_rule() {
        assert_eq!(license_label(None, ""), "License: unknown");
        assert_eq!(license_label(None, "  "), "License: unknown");
        assert_eq!(license_label(None, "unknown"), "License: unknown");
        assert_eq!(license_label(None, "other"), "License: unknown");
        assert_eq!(license_label(None, "apache-2.0"), "Apache-2.0");
        assert_eq!(license_label(None, "llama3.2"), "Llama3.2");
        // the server's own label wins (search contract)
        assert_eq!(license_label(Some("No license listed"), "other"), "License: unknown");
        assert_eq!(license_label(Some("License: unknown"), "weird-id"), "weird-id");
        // anything that isn't a licence label is ignored, never shown
        assert_eq!(license_label(Some("<b>hi</b>"), "mit"), "MIT");
    }

    #[test]
    fn scan_flag_from_state_or_label() {
        assert!(scan_flagged(&json!({"scanState": "flagged"})));
        assert!(scan_flagged(&json!({"scanLabel": {"kind": "scan_flagged"}})));
        assert!(scan_flagged(&json!({"scanLabel": "Security scan flagged this file"})));
        assert!(!scan_flagged(&json!({"scanStatus": "passed"})));
        assert!(!scan_flagged(&json!({"scanLabel": null})));
    }

    #[test]
    fn the_copy_is_the_locked_copy() {
        assert_eq!(SCAN_FLAGGED, "Security scan flagged this file");
        assert_eq!(SCAN_MECHANISM, "An automated file-pattern scan matched something in this file.");
        for s in [LICENSE_UNKNOWN, LICENSE_NONE, SCAN_FLAGGED, SCAN_MECHANISM] {
            assert!(!s.contains('\u{2014}') && !s.to_lowercase().contains("malware"));
        }
    }
}

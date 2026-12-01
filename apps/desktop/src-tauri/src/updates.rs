//! The app update CHECK (W5 F10-3 / F9). One real HTTP request to the release
//! feed, journaled like everything else (L-W5-42: "is there a newer version
//! than {version}?").
//!
//! Honesty scope of this build:
//! - "You're up to date" (L-W5-4) renders ONLY after a real check whose newest
//!   version equals the running bundle version (P0-S3); this module produces
//!   that fact and nothing else produces it.
//! - The in-app DOWNLOAD + ATOMIC INSTALL + ASKED RESTART lifecycle (F9-B/C/D)
//!   needs the signed Tauri updater (a release-signing keypair the owner holds).
//!   Settings offers installation only for an installable feed. The native
//!   command authenticates that feed and verifies the archive before install.
//! - Metered detection has no honest source on this platform in this build, so
//!   L-W5-18 never renders (it is never faked either).

use crate::egress::EgressKind;
use crate::net::{Net, NetError};
use serde::{Deserialize, Serialize};
use std::cmp::Ordering;
use std::time::Duration;
use base64::Engine;

fn signing_key() -> Result<minisign_verify::PublicKey, String> {
    let config: serde_json::Value = serde_json::from_str(include_str!("../tauri.conf.json")).map_err(|_| "update_key_invalid")?;
    let encoded = config["plugins"]["updater"]["pubkey"].as_str().ok_or("update_key_missing")?;
    let decoded = base64::engine::general_purpose::STANDARD.decode(encoded).map_err(|_| "update_key_invalid")?;
    minisign_verify::PublicKey::decode(std::str::from_utf8(&decoded).map_err(|_| "update_key_invalid")?).map_err(|_| "update_key_invalid".into())
}

fn verify_signature(key: &minisign_verify::PublicKey, bytes: &[u8], signature: &str) -> Result<(), String> {
    if signature.len() > 8192 { return Err("update_signature_invalid".into()); }
    let signature = minisign_verify::Signature::decode(signature).map_err(|_| "update_signature_invalid")?;
    key.verify(bytes, &signature, false).map_err(|_| "update_signature_invalid".into())
}

/// Tauri base64-wrapped minisign over the exact feed bytes. The website
/// redirects latest.json.sig alongside latest.json; install authenticates both.
pub async fn authenticated_feed(net: &Net, url: &str, current: &str) -> Result<serde_json::Value, String> {
    let bytes = net.get_json_text(url, EgressKind::UpdateCheck, current, Duration::from_secs(15)).await.map_err(|_| "update_feed_unavailable")?;
    if bytes.len() > 1024 * 1024 { return Err("update_feed_too_large".into()); }
    let signature = net.get_json_text(&format!("{url}.sig"), EgressKind::UpdateCheck, current, Duration::from_secs(15)).await.map_err(|_| "update_feed_signature_missing")?;
    verify_tauri_signature(&signing_key()?, bytes.as_bytes(), &signature)?;
    serde_json::from_str(&bytes).map_err(|_| "update_feed_invalid".into())
}

/// The publisher must explicitly qualify the release before any updater download.
pub fn require_installable_feed(feed: &serde_json::Value) -> Result<(), String> {
    if feed.get("installable").and_then(serde_json::Value::as_bool) != Some(true) {
        return Err("update_not_installable".into());
    }
    Ok(())
}

pub fn bind_authenticated_feed(verified: &serde_json::Value, fetched: &serde_json::Value, package_url: &str) -> Result<(), String> {
    require_installable_feed(verified)?;
    if verified != fetched { return Err("update_feed_changed".into()); }
    let url = reqwest::Url::parse(package_url).map_err(|_| "update_package_url_invalid")?;
    if url.scheme() != "https" || !url.username().is_empty() || url.password().is_some() || url.fragment().is_some() {
        return Err("update_package_url_invalid".into());
    }
    Ok(())
}

fn verify_tauri_signature(key: &minisign_verify::PublicKey, bytes: &[u8], signature: &str) -> Result<(), String> {
    // Both feed and package .sig sidecars use Tauri’s base64 envelope.
    if signature.len() > 16384 { return Err("update_signature_invalid".into()); }
    let decoded = base64::engine::general_purpose::STANDARD.decode(signature.trim()).map_err(|_| "update_signature_invalid")?;
    verify_signature(key, bytes, std::str::from_utf8(&decoded).map_err(|_| "update_signature_invalid")?)
}

pub fn verify_package(bytes: &[u8], signature: &str) -> Result<(), String> {
    verify_tauri_signature(&signing_key()?, bytes, signature)
}

/// The release feed the owner publishes. A 404 here is "couldn't reach the
/// update server" (N-W5-6) — reported, never hidden — until the feed exists.
pub const FEED_URL: &str = "https://huggingbay.xyz/desktop/latest.json";

/// Preview has a separate identity and profile; it must never install stable
/// bytes in place. Check this before contacting the stable feed as well.
pub fn require_stable_channel(identifier: &str) -> Result<(), String> {
    if identifier.ends_with(".preview") {
        return Err("Preview updates are provided separately. Use the reviewed Preview installer.".into());
    }
    Ok(())
}

/// The feed every update check goes to. `HB_UPDATE_FEED` overrides it for a
/// local fixture origin (the P1-15 egress acceptance test, which must see
/// EVERY request the app makes land on one loopback origin it logs); the
/// journal records whichever host was really used. Same shape and rule as
/// `catalog::base_url` (`HB_API_BASE`).
/// A community builder can supply a validated HTTPS feed at compile time.
pub fn feed_url() -> String {
    #[cfg(any(test, feature = "review-hooks"))]
    if let Some(s) = std::env::var("HB_UPDATE_FEED").ok().filter(|s| s.starts_with("http")) {
        return s;
    }
    crate::community_endpoints::update_feed().unwrap_or(FEED_URL).to_string()
}

#[cfg(any(test, feature = "review-hooks"))]
fn review_update_origin_allowed(feed: &str) -> bool {
    reqwest::Url::parse(feed).ok().is_some_and(|url| url.scheme() == "https"
        && url.username().is_empty() && url.password().is_none()
        && matches!(url.host_str(), Some("127.0.0.1" | "localhost" | "[::1]")))
}

/// Extra trust is local to this armed review process and its loopback HTTPS
/// updater. Production builds contain neither this hook nor its optional client.

/// The two release gates, ONE file shared with the renderer
/// (`src/lib/convergence.ts` imports the same JSON): flipping a gate is a
/// one-line change in `release-flags.json`, never two constants that can drift.
///
/// - `signedUpdater` — the in-app install (tauri-plugin-updater, minisign-
///   verified against the public key in tauri.conf.json). False → the app
///   never downloads or installs an update itself; `update_install` refuses.
/// - `releaseFeedLive` — a real release feed exists at `FEED_URL`; arms the
///   `What’s new` door (renderer only).
#[derive(Debug, Clone, Copy, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ReleaseFlags {
    pub signed_updater: bool,
    pub release_feed_live: bool,
    pub run_anything_capability: bool,
    /// Big models on small machines (MoE expert streaming planner). Off until
    /// the live Mac/Linux/Windows runs and the founder's UI review.
    #[serde(default)]
    pub expert_streaming: bool,
}

pub const RELEASE_FLAGS_JSON: &str = include_str!("release-flags.json");

pub fn release_flags() -> ReleaseFlags {
    let flags: ReleaseFlags = serde_json::from_str(RELEASE_FLAGS_JSON).expect("src-tauri/src/release-flags.json is valid (unit-tested)");

    flags
}

/// The update archive's plain words in the journal's `what` column
/// (`downloading {detail}`). [NEEDS LOCK] with the in-app install copy.
pub fn update_download_detail(version: &str) -> String {
    format!("The Hugging Bay {version} update")
}

/// The silent daily check runs ONLY once a real feed exists (`releaseFeedLive`)
/// or the signed updater is on. Before that the feed URL is a 404, so a daily
/// check could only ever end in a false "Couldn't reach the update server"
/// (seen live in the 2026-09-30 ship audit). `Check for updates now` stays.
pub fn auto_check_enabled(flags: ReleaseFlags) -> bool {
    flags.release_feed_live || flags.signed_updater
}

/// Silent automatic checks run at most once a day (L-W5-42's "once a day").
pub const AUTO_CHECK_INTERVAL_SECS: u64 = 24 * 3600;
/// Is the silent daily check due? `last` is the persisted epoch of the last
/// check attempt (0 = never). At most once per `AUTO_CHECK_INTERVAL_SECS`; a
/// clock that moved BACKWARDS by more than a day (last is in the future) does
/// not silence the check forever — it counts as due.
pub fn auto_check_due(last: u64, now: u64) -> bool {
    if last == 0 {
        return true;
    }
    if last > now.saturating_add(AUTO_CHECK_INTERVAL_SECS) {
        return true;
    }
    now.saturating_sub(last) >= AUTO_CHECK_INTERVAL_SECS
}
/// D2 snooze: first `Not now` re-arms after 3 days.
pub const SNOOZE_SECS: u64 = 3 * 24 * 3600;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Feed {
    pub version: String,
    /// C-B9: the first line of the release's "What's new" — absent → no sub-line.
    #[serde(default)]
    pub whatsnew_headline: Option<String>,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub sha256: Option<String>,
    /// True only when a signed installer the app can apply exists in the feed.
    #[serde(default)]
    pub installable: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", tag = "kind")]
pub enum CheckOutcome {
    UpToDate { newest: String },
    Available { feed: Feed },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", tag = "kind")]
pub enum CheckError {
    /// L-W5-17 `Couldn't check for updates — you're offline.`
    Offline,
    /// N-W5-6 `Couldn't reach the update server.` (online, host/feed down)
    Unreachable { detail: String },
    /// The feed answered but made no sense — treated as unreachable in UI.
    Malformed,
}

/// SemVer precedence, retaining the older feed's optional v and short core.
pub fn compare_versions(a: &str, b: &str) -> Ordering {
    let parse = |s: &str| -> Option<semver::Version> {
        let s = s.trim_start_matches('v');
        let end = s.find(['-', '+']).unwrap_or(s.len());
        let mut core = s[..end].to_owned();
        for _ in core.split('.').count()..3 { core.push_str(".0"); }
        semver::Version::parse(&format!("{core}{}", &s[end..])).ok()
    };
    match (parse(a), parse(b)) {
        (Some(a), Some(b)) => a.cmp_precedence(&b),
        _ => Ordering::Equal, // An invalid version must never offer an install.
    }
}

pub fn parse_feed(json: &str) -> Result<Feed, CheckError> {
    let f: Feed = serde_json::from_str(json).map_err(|_| CheckError::Malformed)?;
    if f.version.trim().is_empty() {
        return Err(CheckError::Malformed);
    }
    Ok(f)
}

/// Tauri's stable feed carries one global version plus artifacts by target.
/// A newer version for another platform is not an update for this app.
pub fn updater_target(os: &str, arch: &str) -> Option<&'static str> {
    match (os, arch) {
        ("macos", "aarch64") => Some("darwin-aarch64"),
        ("linux", "x86_64") => Some("linux-x86_64"),
        ("windows", "x86_64") => Some("windows-x86_64"),
        _ => None,
    }
}

fn platform_availability(json: &str, target: Option<&str>) -> Result<Option<bool>, CheckError> {
    let value: serde_json::Value = serde_json::from_str(json).map_err(|_| CheckError::Malformed)?;
    let Some(platforms) = value.get("platforms") else {
        // Preserve the older website-only feed contract, which had no target map.
        return Ok(None);
    };
    let Some(platforms) = platforms.as_object() else {
        return Err(CheckError::Malformed);
    };
    Ok(Some(
        target.is_some_and(|target| platforms.contains_key(target)),
    ))
}

fn platform_availability_if_enabled(
    json: &str,
    target: Option<&str>,
    signed_updater: bool,
) -> Result<Option<bool>, CheckError> {
    if signed_updater {
        platform_availability(json, target)
    } else {
        Ok(None)
    }
}

/// Linux only applies the signed AppImage when actually running that package.
pub fn install_supported(os: &str, arch: &str, appimage: bool) -> bool {
    updater_target(os, arch).is_some() && (os != "linux" || appimage)
}

pub fn runtime_install_supported() -> bool {
    install_supported(std::env::consts::OS, std::env::consts::ARCH,
        std::env::var_os("APPIMAGE").is_some_and(|p| std::path::Path::new(&p).is_file()))
}

/// A split release keeps a platform on an older build under
/// `retainedPlatforms.<target>` (website only, never an updater target). An app
/// on that platform compares against the retained version, so a Windows 0.2.93
/// app is told it is current instead of being shown a Mac/Linux-only version
/// it cannot get. A platform with neither entry keeps the manual-download offer.
pub fn retained_for_target(value: &serde_json::Value, target: Option<&str>, mut feed: Feed) -> Feed {
    let Some(target) = target else { return feed };
    if value.get("platforms").and_then(|p| p.get(target)).is_some() {
        return feed;
    }
    let Some(version) = value.get("retainedPlatforms").and_then(|r| r.get(target))
        .and_then(|e| e.get("version")).and_then(|v| v.as_str())
        .map(str::trim).filter(|v| !v.is_empty())
    else { return feed };
    feed.version = version.to_string();
    feed.whatsnew_headline = None;
    feed.url = Some("https://huggingbay.xyz/desktop".to_string());
    feed.sha256 = None;
    feed.installable = false;
    feed
}

fn outcome_for_platform(current: &str, mut feed: Feed, platform_available: Option<bool>) -> CheckOutcome {
    if platform_available == Some(false) { feed.installable = false; }
    outcome_for(current, feed)
}

pub fn outcome_for(current: &str, feed: Feed) -> CheckOutcome {
    if compare_versions(&feed.version, current) == Ordering::Greater {
        CheckOutcome::Available { feed }
    } else {
        CheckOutcome::UpToDate { newest: feed.version }
    }
}

pub async fn check(net: &Net, current_version: &str) -> Result<CheckOutcome, CheckError> {
    let feed = feed_url();
    match net
        .get_json_text(&feed, EgressKind::UpdateCheck, current_version, Duration::from_secs(15))
        .await
    {
        Ok(text) => {
            let mut parsed = parse_feed(&text)?;
            let value: serde_json::Value = serde_json::from_str(&text).map_err(|_| CheckError::Malformed)?;
            let target = updater_target(std::env::consts::OS, std::env::consts::ARCH);
            let entry = target.and_then(|t| value.get("platforms")?.get(t));
            parsed.installable = parsed.installable && release_flags().signed_updater && runtime_install_supported()
                && entry.is_some_and(|e| e.get("signature").and_then(|s| s.as_str()).is_some_and(|s| !s.trim().is_empty()));
            // The top-level URL historically points to a Mac DMG. Other packages
            // and unsupported targets must get their own download or the website.
            if std::env::consts::OS != "macos" || entry.is_none() {
                parsed.url = Some(entry.and_then(|e| e.get("url")?.as_str()).unwrap_or("https://huggingbay.xyz/desktop").to_string());
            }
            if release_flags().signed_updater {
                parsed = retained_for_target(&value, target, parsed);
            }
            let platform_available = platform_availability_if_enabled(
                &text,
                updater_target(std::env::consts::OS, std::env::consts::ARCH),
                release_flags().signed_updater,
            )?;
            Ok(outcome_for_platform(
                current_version,
                parsed,
                platform_available,
            ))
        }
        Err(NetError::Unreachable(d)) | Err(NetError::Other(d)) => {
            // Online-but-host-down ≠ offline: probe the origin before saying "offline".
            if net.origin_reachable_as(&feed, EgressKind::UpdateCheck, current_version).await {
                Err(CheckError::Unreachable { detail: d })
            } else {
                Err(CheckError::Offline)
            }
        }
        Err(NetError::Timeout) => {
            if net.origin_reachable_as(&feed, EgressKind::UpdateCheck, current_version).await {
                Err(CheckError::Unreachable { detail: "timeout".into() })
            } else {
                Err(CheckError::Offline)
            }
        }
        Err(NetError::Status(code)) => Err(CheckError::Unreachable { detail: format!("status {code}") }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn safety_preview_refuses_stable_update_channel() {
        assert!(require_stable_channel("xyz.huggingbay.desktop.preview").is_err());
        assert!(require_stable_channel("xyz.huggingbay.desktop").is_ok());
    }

    #[test]
    fn safety_stable_follows_prerelease_and_build_metadata_has_no_precedence() {
        assert_eq!(compare_versions("0.2.48", "0.2.48-preview.1"), Ordering::Greater);
        assert_eq!(compare_versions("0.2.48-preview.10", "0.2.48-preview.2"), Ordering::Greater);
        assert_eq!(compare_versions("0.2.48+build.2", "0.2.48+build.1"), Ordering::Equal);
    }

    #[test]
    fn review_update_certificate_is_limited_to_loopback_https() {
        for url in ["https://127.0.0.1:43127/latest.json", "https://localhost/latest.json", "https://[::1]/latest.json"] {
            assert!(review_update_origin_allowed(url), "{url}");
        }
        for url in ["http://127.0.0.1/latest.json", "https://huggingbay.xyz/latest.json", "https://localhost.example/latest.json", "https://name:password@localhost/latest.json", "file:///tmp/latest.json", "invalid"] {
            assert!(!review_update_origin_allowed(url), "{url}");
        }
    }

    #[test]
    fn hardening_signatures_reject_changed_feed_package_or_wrong_key() {
        // Generated offline with a throwaway Ed25519 key. No private key is
        // retained; these bytes cannot authenticate a production release.
        let f: serde_json::Value = serde_json::from_str(include_str!("../tests/fixtures/update-signature.json")).unwrap();
        let key = minisign_verify::PublicKey::from_base64(f["publicKey"].as_str().unwrap()).unwrap();
        let feed = f["feed"].as_str().unwrap();
        let sig = f["signature"].as_str().unwrap();
        assert!(verify_signature(&key, feed.as_bytes(), sig).is_ok());
        let wrapped = base64::engine::general_purpose::STANDARD.encode(sig);
        assert!(verify_tauri_signature(&key, feed.as_bytes(), &wrapped).is_ok());
        assert!(verify_tauri_signature(&key, feed.as_bytes(), &format!("{wrapped}\n")).is_ok());
        assert!(verify_tauri_signature(&key, b"changed feed", &wrapped).is_err());
        assert!(verify_tauri_signature(&key, feed.as_bytes(), sig).is_err());
        assert!(verify_signature(&key, feed.replace("9.9.9", "9.9.8").as_bytes(), sig).is_err());
        assert!(verify_signature(&key, b"modified package bytes", sig).is_err());
        assert!(verify_signature(&signing_key().unwrap(), feed.as_bytes(), sig).is_err());
        for bad in ["", "unsigned", &"x".repeat(8193)] {
            assert!(verify_signature(&key, feed.as_bytes(), bad).is_err());
        }
        assert!(verify_package(b"unsigned archive", "").is_err());
    }

    #[test]
    fn hardening_install_requires_the_same_authenticated_feed_and_https_package() {
        let feed = serde_json::json!({"version":"1.0.0","installable":true,"platforms":{"darwin-aarch64":{"url":"https://example.invalid/a","signature":"s"}}});
        assert!(bind_authenticated_feed(&feed, &feed, "https://example.invalid/a").is_ok());
        let mut changed = feed.clone(); changed["version"] = "2.0.0".into();
        assert!(bind_authenticated_feed(&feed, &changed, "https://example.invalid/a").is_err());
        for url in ["http://example.invalid/a", "file:///tmp/a", "https://user:secret@example.invalid/a"] {
            assert!(bind_authenticated_feed(&feed, &feed, url).is_err());
        }
        let capabilities: serde_json::Value = serde_json::from_str(include_str!("../capabilities/default.json")).unwrap();
        assert!(capabilities["permissions"].as_array().unwrap().iter().all(|p| !p.as_str().unwrap().starts_with("updater:")));
        assert!(release_flags().signed_updater);
    }

    #[test]
    fn unqualified_feeds_refuse_install_even_when_signed() {
        for value in [serde_json::json!({}), serde_json::json!({"installable":false}),
                      serde_json::json!({"installable":"true"})] {
            assert_eq!(require_installable_feed(&value).unwrap_err(), "update_not_installable");
            assert!(bind_authenticated_feed(&value, &value, "https://example.invalid/update").is_err());
        }
        assert!(require_installable_feed(&serde_json::json!({"installable":true})).is_ok());
    }

    #[test]
    fn version_compare_is_numeric() {
        assert_eq!(compare_versions("1.2.10", "1.2.9"), Ordering::Greater);
        assert_eq!(compare_versions("0.1.0", "0.1.0"), Ordering::Equal);
        assert_eq!(compare_versions("v1.0", "1.0.0"), Ordering::Equal);
        assert_eq!(compare_versions("0.9", "1.0"), Ordering::Less);
    }

    #[test]
    fn auto_check_is_at_most_once_a_day() {
        let day = AUTO_CHECK_INTERVAL_SECS;
        let now = 1_800_000_000;
        assert!(auto_check_due(0, now), "never checked -> due");
        assert!(!auto_check_due(now, now), "just checked -> not due");
        assert!(!auto_check_due(now - day + 1, now), "23h59m59s ago -> not due");
        assert!(auto_check_due(now - day, now), "24h ago -> due");
        assert!(!auto_check_due(now + 60, now), "small clock skew -> not due");
        assert!(auto_check_due(now + 2 * day, now), "clock moved back >1 day -> due, never silenced");
    }

    #[test]
    fn no_daily_check_until_the_feed_or_signed_updater_is_live() {
        let off = ReleaseFlags { signed_updater: false, release_feed_live: false, run_anything_capability: false, expert_streaming: false };
        assert!(!auto_check_enabled(off));
        assert!(auto_check_enabled(ReleaseFlags { signed_updater: false, release_feed_live: true, run_anything_capability: false, expert_streaming: false }));
        assert!(auto_check_enabled(ReleaseFlags { signed_updater: true, release_feed_live: false, run_anything_capability: false, expert_streaming: false }));
        assert!(auto_check_enabled(release_flags()));
    }

    #[test]
    fn release_flags_enable_install_and_live_feed() {
        let f = release_flags();
        assert!(f.signed_updater, "0.2.9 must be able to install future qualified signed updates");
        assert!(f.release_feed_live, "0.2.93 ships the live feed and quiet update notice");
        assert!(f.run_anything_capability, "0.2.0 ships the native capability planner");
    }

    #[test]
    fn a_feed_carrying_tauri_platforms_still_parses() {
        // ONE latest.json serves both readers: this check (version, url,
        // sha256, installable, whatsnewHeadline) and tauri-plugin-updater
        // (version, notes, pub_date, platforms.*.{url,signature}).
        let j = r#"{"version":"0.2.0","notes":"n","pub_date":"2026-10-01T00:00:00Z","url":"https://huggingbay.xyz/desktop","installable":false,
            "platforms":{"darwin-aarch64":{"url":"https://x/y.app.tar.gz","signature":"sig"}}}"#;
        let f = parse_feed(j).unwrap();
        assert_eq!(f.version, "0.2.0");
        assert!(!f.installable);
        assert_eq!(f.url.as_deref(), Some("https://huggingbay.xyz/desktop"));
    }

    #[test]
    fn install_support_tracks_actual_package_type() {
        assert!(install_supported("macos", "aarch64", false));
        assert!(install_supported("windows", "x86_64", false));
        assert!(install_supported("linux", "x86_64", true));
        assert!(!install_supported("linux", "x86_64", false));
        assert!(!install_supported("macos", "x86_64", false));
        assert!(!install_supported("linux", "aarch64", true));
    }

    #[test]
    fn feed_outcomes() {
        let f = parse_feed(r#"{"version":"0.2.0","whatsnewHeadline":"Faster replies."}"#).unwrap();
        assert!(matches!(outcome_for("0.1.0", f.clone()), CheckOutcome::Available { .. }));
        assert!(matches!(outcome_for("0.2.0", f.clone()), CheckOutcome::UpToDate { .. }));
        assert!(matches!(outcome_for("0.3.0", f), CheckOutcome::UpToDate { .. }));
        assert_eq!(parse_feed(r#"{"nope":1}"#).unwrap_err(), CheckError::Malformed);
        assert_eq!(parse_feed(r#"{"version":""}"#).unwrap_err(), CheckError::Malformed);
    }

    #[test]
    fn a_platform_without_an_artifact_offers_manual_download() {
        let json = r#"{"version":"0.2.13","url":"https://huggingbay.xyz/desktop","installable":true,
            "platforms":{"darwin-aarch64":{"url":"https://example.invalid/mac.app.tar.gz","signature":"sig"},
                         "linux-x86_64":{"url":"https://example.invalid/linux.AppImage","signature":"sig"}}}"#;
        let feed = parse_feed(json).unwrap();
        assert_eq!(updater_target("macos", "aarch64"), Some("darwin-aarch64"));
        assert_eq!(updater_target("windows", "x86_64"), Some("windows-x86_64"));
        assert_eq!(
            platform_availability(json, updater_target("macos", "aarch64")).unwrap(),
            Some(true)
        );
        assert_eq!(
            platform_availability(json, updater_target("linux", "x86_64")).unwrap(),
            Some(true)
        );
        assert_eq!(
            platform_availability(json, updater_target("windows", "x86_64")).unwrap(),
            Some(false)
        );
        assert_eq!(
            platform_availability_if_enabled(json, Some("windows-x86_64"), false).unwrap(),
            None
        );
        assert_eq!(
            platform_availability_if_enabled(json, Some("windows-x86_64"), true).unwrap(),
            Some(false)
        );
        assert_eq!(
            outcome_for_platform(
                "0.2.12",
                feed.clone(),
                platform_availability(json, updater_target("macos", "aarch64")).unwrap()
            ),
            CheckOutcome::Available { feed: feed.clone() }
        );
        assert_eq!(
            outcome_for_platform(
                "0.2.12",
                feed.clone(),
                platform_availability(json, updater_target("windows", "x86_64")).unwrap()
            ),
            CheckOutcome::Available { feed: Feed { installable: false, ..feed } }
        );
    }

    #[test]
    fn a_retained_platform_compares_against_its_retained_version() {
        let json = r#"{"version":"0.2.95","url":"https://x/mac.dmg","sha256":"aa","whatsnewHeadline":"New","installable":true,
            "platforms":{"darwin-aarch64":{"url":"https://x/mac.app.tar.gz","signature":"sig"},
                         "linux-x86_64":{"url":"https://x/linux.AppImage","signature":"sig"}},
            "retainedPlatforms":{"windows-x86_64":{"version":"0.2.93","url":"https://x/win.exe","signature":"sig"}}}"#;
        let value: serde_json::Value = serde_json::from_str(json).unwrap();
        let feed = parse_feed(json).unwrap();
        let win = retained_for_target(&value, Some("windows-x86_64"), feed.clone());
        assert_eq!(win.version, "0.2.93");
        assert!(!win.installable);
        assert_eq!(win.whatsnew_headline, None);
        assert_eq!(win.url.as_deref(), Some("https://huggingbay.xyz/desktop"));
        let avail = platform_availability(json, Some("windows-x86_64")).unwrap();
        // Windows 0.2.93 is current: no banner for a version it cannot get.
        assert!(matches!(outcome_for_platform("0.2.93", win.clone(), avail), CheckOutcome::UpToDate { ref newest } if newest == "0.2.93"));
        // An older Windows app is still offered the retained build by download.
        assert!(matches!(outcome_for_platform("0.2.90", win, avail), CheckOutcome::Available { ref feed } if feed.version == "0.2.93" && !feed.installable));
        // Platforms in the updater map are untouched.
        assert_eq!(retained_for_target(&value, Some("darwin-aarch64"), feed.clone()), feed);
        assert_eq!(retained_for_target(&value, Some("linux-x86_64"), feed.clone()), feed);
        assert_eq!(retained_for_target(&value, None, feed.clone()), feed);
        // A blank or missing retained version keeps the old manual-download behavior.
        let blank: serde_json::Value = serde_json::from_str(r#"{"platforms":{},"retainedPlatforms":{"windows-x86_64":{"version":" "}}}"#).unwrap();
        assert_eq!(retained_for_target(&blank, Some("windows-x86_64"), feed.clone()), feed);
    }

    #[test]
    fn legacy_feed_without_platforms_keeps_its_existing_version_result() {
        let feed = parse_feed(r#"{"version":"0.2.13","installable":false}"#).unwrap();
        assert_eq!(
            platform_availability(
                r#"{"version":"0.2.13","installable":false}"#,
                Some("windows-x86_64")
            )
            .unwrap(),
            None
        );
        assert!(matches!(
            outcome_for_platform("0.2.12", feed, None),
            CheckOutcome::Available { .. }
        ));
    }
}

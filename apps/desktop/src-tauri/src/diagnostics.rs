//! Redact at diagnostic sinks, before persistence. Never log raw credentials.
use regex::Regex;
use std::sync::OnceLock;

pub fn redact(input: &str) -> String {
    static PATTERNS: OnceLock<Vec<(Regex, &'static str)>> = OnceLock::new();
    let patterns = PATTERNS.get_or_init(|| vec![
        (Regex::new(r"(?s)-----BEGIN [A-Z ]*PRIVATE KEY-----.*?(?:-----END [A-Z ]*PRIVATE KEY-----|$)").unwrap(), "[redacted private key]"),
        (Regex::new(r#"(?i)(\bbearer\s+)[^\s"'),;\]}]+"#).unwrap(), "${1}[redacted]"),
        (Regex::new(r#"(?i)(["']?(?:authorization|(?:local[_-]?)?api[_-]?(?:key|token)|(?:access[_-]?|refresh[_-]?)?token|password|secret|private[_-]?key)["']?\s*[:=]\s*)(?:"(?:\\.|[^"\\])*"|'(?:\\.|[^'\\])*'|[^\s,;}&]+)"#).unwrap(), "${1}[redacted]"),
        (Regex::new(r#"\b(?:sk-(?:proj-|ant-)?|hf_|hb_|gh[pousr]_|github_pat_)[^\s"'),;\]}&]+"#).unwrap(), "[redacted]"),
        // The local API token and Ed25519 private seeds are 32 random bytes.
        (Regex::new(r"\b[0-9a-fA-F]{64}\b").unwrap(), "[redacted]"),
    ]);
    let mut out = redact_tug_text(input);
    for (pattern, replacement) in patterns { out = pattern.replace_all(&out, *replacement).into_owned(); }
    out
}

// The renderer, task host and Team helper load this same policy.
struct CredentialRules {
    rules: std::collections::HashMap<String, Regex>,
    tokens: Vec<Regex>,
    redacted: String,
}

fn credential_rules() -> &'static CredentialRules {
    static RULES: OnceLock<CredentialRules> = OnceLock::new();
    RULES.get_or_init(|| {
        let data: serde_json::Value = serde_json::from_str(include_str!(
            "credential-rules.json"
        )).expect("valid credential policy");
        let compile = |pattern: &str| regex::RegexBuilder::new(pattern)
            .case_insensitive(true).build().expect("valid credential pattern");
        let rules = data.as_object().unwrap().iter()
            .filter(|(key, _)| !matches!(key.as_str(), "tokens" | "redacted" | "notice"))
            .map(|(key, value)| (key.clone(), compile(value.as_str().unwrap()))).collect();
        let tokens = data["tokens"].as_array().unwrap().iter()
            .map(|pattern| compile(pattern.as_str().unwrap())).collect();
        CredentialRules { rules, tokens, redacted: data["redacted"].as_str().unwrap().into() }
    })
}

pub fn redact_tug_text(input: &str) -> String {
    let policy = credential_rules();
    let rule = |name: &str| &policy.rules[name];
    let test = |name: &str, value: &str| rule(name).is_match(value);
    let supplied = |rest: &str| {
        let rest = rest.trim();
        !rest.is_empty() && rest != "?"
    };
    static EMPHASIS: OnceLock<Regex> = OnceLock::new();
    let emphasis = EMPHASIS.get_or_init(|| Regex::new(r"(?:\*{1,3}|_{2,3})([\p{L}][\p{L} _-]{0,48})(?:\*{1,3}|_{2,3})").unwrap());
    let emphasized = emphasis.replace_all(input, "$1");
    let empty_controls = rule("emptyPasswordControl").replace_all(&emphasized, "");
    let probe = rule("htmlClosingTag").replace_all(&empty_controls, "\n");
    let matches = |name: &str, check: &dyn Fn(&str) -> bool| {
        rule(name).find_iter(&probe).any(|m| check(&probe[m.end()..]))
    };

    if test("passwordControlValue", input) || test("credentialUse", &probe)
        || matches("translatedDeclaration", &supplied)
        || matches("credentialSyntax", &|rest| supplied(rest) && !test("prose", rest) && !test("status", rest))
        || rule("valueAsCredential").captures_iter(&probe).any(|m| !test("questionSubject", m[1].trim()))
        || rule("parenthesizedValue").captures_iter(&probe).any(|m| !test("prose", &m[1]) && !test("directHelp", &m[1]))
        || ["assignment", "qualifiedAssignment", "standaloneDeclaration", "explicitValue"].iter().any(|name| matches(name, &supplied))
        || ["declaration", "qualifiedDeclaration"].iter().any(|name|
            matches(name, &|rest| supplied(rest) && !test("status", rest)))
        || ["replacement", "qualifiedReplacement"].iter().any(|name|
            matches(name, &|rest| supplied(rest) && !test("replacementHelp", rest)))
        || rule("valueFirst").captures_iter(&probe).any(|m| {
            !test("questionSubject", m[1].trim())
                && !test("valueFirstHelp", &probe[m.get(0).unwrap().end()..])
        })
        || matches("direct", &|rest| test("directValue", rest) && !test("prose", rest))
        || ["directVerb", "transferVerb", "paired"].iter().any(|name| matches(name, &|rest|
            supplied(rest) && !test("prose", rest) && !test("directHelp", rest))) {
        return policy.redacted.clone();
    }

    let mut safe = input.to_owned();
    if test("tokenHint", input) {
        if matches("bearer", &|rest| test("bearerValue", rest) && !test("bearerHelp", rest)) {
            return policy.redacted.clone();
        }
        for token in &policy.tokens {
            safe = token.replace_all(&safe, policy.redacted.as_str()).into_owned();
        }
    }
    safe
}

pub(crate) fn is_tug_credential_field(field: &str) -> bool {
    credential_rules().rules["field"].is_match(field)
}

pub fn redact_tug_fields(value: &mut serde_json::Value) {
    match value {
        serde_json::Value::String(text) => *text = redact_serialized_text(text),
        serde_json::Value::Array(items) => items.iter_mut().for_each(redact_tug_fields),
        serde_json::Value::Object(fields) => {
            fields.retain(|key, _| redact_tug_text(key) == *key);
            for (key, item) in fields {
                if !item.is_null() && item.as_str() != Some("") && is_tug_credential_field(key) {
                    *item = serde_json::Value::String(credential_rules().redacted.clone());
                } else {
                    redact_tug_fields(item);
                }
            }
        }
        _ => {}
    }
}

/// Decode serialized user data before applying the same text policy.
pub fn redact_serialized_text(input: &str) -> String {
    if input.trim_start().starts_with(['{', '[', '"']) {
        if let Ok(value) = serde_json::from_str::<serde_json::Value>(input) {
            let mut safe = value.clone();
            redact_tug_fields(&mut safe);
            return if safe == value { input.to_owned() } else { safe.to_string() };
        }
    }
    redact_tug_text(input)
}

/// Rewrite a known app-owned JSON store without retaining a raw backup.
pub fn scrub_json_file(path: &std::path::Path) -> std::io::Result<()> {
    use std::io::{ErrorKind, Read};
    let file = match crate::paths::open_owned(path, false, false) {
        Ok(file) => file,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    };
    let mut bytes = Vec::new();
    file.take(32 * 1024 * 1024 + 1).read_to_end(&mut bytes)?;
    if bytes.len() > 32 * 1024 * 1024 {
        return Err(std::io::Error::new(ErrorKind::InvalidData, "Profile record exceeds its size limit."));
    }
    let raw = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes);
    let original: serde_json::Value = serde_json::from_slice(raw)
        .map_err(|_| std::io::Error::new(ErrorKind::InvalidData, "Profile record needs repair."))?;
    let mut safe = original.clone();
    redact_tug_fields(&mut safe);
    if safe != original { crate::prefs::write_atomic(path, &safe)?; }
    Ok(())
}

fn scrub_text_file(path: &std::path::Path, limit: u64) -> std::io::Result<()> {
    use std::io::{ErrorKind, Read, Write};
    let file = match crate::paths::open_owned(path, false, false) {
        Ok(file) => file,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    };
    let mut bytes = Vec::new();
    file.take(limit + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > limit {
        return Err(std::io::Error::new(ErrorKind::InvalidData, "Profile record exceeds its size limit."));
    }
    let text = String::from_utf8_lossy(&bytes);
    let safe = redact_serialized_text(text.trim_start_matches('\u{feff}'));
    if safe == text.trim_start_matches('\u{feff}') {
        return Ok(());
    }
    let parent = path.parent().ok_or(std::io::ErrorKind::NotFound)?;
    let mut stage = tempfile::NamedTempFile::new_in(parent)?;
    crate::win_paths::mark_defender_friendly_temp(stage.path());
    stage.write_all(safe.as_bytes())?;
    stage.as_file().sync_all()?;
    stage.persist(path).map_err(|error| error.error)?;
    Ok(())
}

/// Run under the desktop profile owner before opening stores or starting helpers.
pub fn upgrade_profile(data: &std::path::Path) -> std::io::Result<()> {
    let mut result = Ok(());
    for path in [
        "chats.json", "library.json", "tug-tasks.json", "task-index.pre-migration.v1.json", "prompt-presets.json",
        "tug-private/profile.json", "tug-private/shortcuts.json", "tug-private/rules.json",
        "tug-private/connections.json",
    ] {
        if let Err(error) = scrub_json_file(&data.join(path)) { result = Err(error); }
    }
    for (folder, files) in [
        ("builder-projects", &["artifact.json", "task-data.json"][..]),
        ("file-chat", &["index.json"][..]),
    ] {
        let root = data.join(folder);
        if !root.symlink_metadata().is_ok_and(|meta| meta.is_dir()) { continue; }
        match std::fs::read_dir(root) {
            Ok(entries) => for entry in entries.filter_map(Result::ok) {
                if !entry.file_type().is_ok_and(|kind| kind.is_dir()) { continue; }
                for name in files {
                    if let Err(error) = scrub_json_file(&entry.path().join(name)) { result = Err(error); }
                }
                if folder == "file-chat" {
                    if let Err(error) = scrub_text_file(&entry.path().join("index.tmp"), 32 * 1024 * 1024) { result = Err(error); }
                }
            },
            Err(error) => result = Err(error),
        }
    }
    let results = data.join("tug-results");
    if results.symlink_metadata().is_ok_and(|meta| meta.is_dir()) {
        match std::fs::read_dir(results) {
            Ok(entries) => for entry in entries.filter_map(Result::ok) {
                let path = entry.path();
                if path.extension().is_some_and(|extension| extension == "md")
                    && path.file_stem().and_then(std::ffi::OsStr::to_str).is_some_and(|name|
                        name.starts_with("personal-") && name.len() <= 100 && name.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')) {
                    if let Err(error) = scrub_text_file(&path, 256 * 1024) { result = Err(error); }
                }
            },
            Err(error) => result = Err(error),
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn tug_credential_custody_keeps_benign_help() {
        for benign in [
            "How can I tell if my password is reused?",
            "What do I do if my PIN is locked?",
            "My password is expired. Can you help?",
            "I need to know what is my PIN?",
        ] {
            assert_eq!(redact_tug_text(benign), benign);
        }
        for sensitive in [
            "My password for example.test is fixture value",
            "The code word to log in is fixture value",
            "The password I use is fixture value",
            "Set your password to fixture value",
            "Fixture value is the passphrase.",
            "Use password synthetic-sentinel to open the portal",
            "Use code word synthetic-sentinel to access the workspace",
            "Use password synthetic-sentinel.fixture",
            "Use password reset-synthetic-sentinel to open the portal",
            "Input password synthetic-sentinel then open Settings",
            "Bearer fixture",
            "Password: ?synthetic-sentinel",
            "My password is ?synthetic-sentinel",
            "Log in using password synthetic-sentinel then open Settings",
            "PIN: 42",
            "PIN 42",
            "Password: [redacted] fixture value",
        ] {
            assert_eq!(redact_tug_text(sensitive), "[redacted]");
        }
    }


    #[test]
    fn custody_corpus_and_private_profile_upgrade() {
        let corpus: serde_json::Value = serde_json::from_str(include_str!(
            "../tests/fixtures/credential-cases.json"
        )).unwrap();
        let canary = crate::store::new_id();
        for template in corpus["supplied"].as_array().unwrap() {
            let text = template.as_str().unwrap().replace("{value}", &canary);
            assert!(!redact_serialized_text(&text).contains(&canary), "credential corpus case leaked");
        }
        for text in corpus["ordinary"].as_array().unwrap() {
            let text = text.as_str().unwrap();
            assert!(redact_serialized_text(text) == text, "ordinary text was changed");
        }

        let profile = tempfile::tempdir().unwrap();
        let path = profile.path().join("tug-tasks.json");
        let original = serde_json::json!([{"request": format!("My password actually is {canary}"), "id": "fixture"}]);
        crate::prefs::write_atomic(&path, &original).unwrap();
        upgrade_profile(profile.path()).unwrap();
        let bytes = std::fs::read_to_string(&path).unwrap();
        assert!(!bytes.contains(&canary), "legacy record retained a credential");
        assert!(bytes.contains("fixture"));
        upgrade_profile(profile.path()).unwrap();
        assert!(std::fs::read_to_string(path).unwrap() == bytes);
    }

    #[test]
    fn credentials_and_private_keys_never_reach_diagnostics() {
        let token = "c8".repeat(32);
        let text = format!("bearer plain-bearer-value {{\"apiKey\":\"space containing secret\"}} token=short-secret sk-proj-fixture-secret hf_fixture-secret {token}\n-----BEGIN PRIVATE KEY-----\nprivate-material\n-----END PRIVATE KEY-----");
        let safe = redact(&text);
        for secret in ["plain-bearer-value", "space containing secret", "short-secret", "sk-proj-fixture-secret", "hf_fixture-secret", &token, "private-material"] {
            assert!(!safe.contains(secret), "leaked {secret}");
        }
        assert!(safe.contains("[redacted]"));
    }
}

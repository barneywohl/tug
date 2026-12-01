//! Known localStorage settings from the desktop renderer. Unknown storage and
//! browser-only account data never cross the upgrade boundary.

use crate::diagnostics::{is_tug_credential_field, redact_tug_fields, redact_tug_text};
use serde_json::Value;

const JSON_SETTINGS: &[&str] = &[
    "hb-keybindings-v1",
    "hb-orchestrator-board-cache-v1",
    "hb-orchestrator-input-drafts-v1",
    "hb-orchestrator-pending-commands-v1",
    "hb.desktop.a11y.v1",
    "hb.desktop.catalog.v1",
    "hb.desktop.discover.v1",
    "hb.model-requests.v1",
    "hb.oneMinute.sent",
    "hb.pendingModelLink.v1",
    "hb.pendingModelLink.v2",
    "hb.pendingModelLink.v3",
    "hb.pendingPrep.v1",
    "hb.runEvidence.sent",
    "hb.teammates.names.v1",
    "hb:always-on:chat-imported:v1",
    "hb:answer-receipts:v1",
    "hb:composer-compare:v1",
    "hb:conductor:helper:v1",
    "hb:conductor:skill-suggestions-dismissed:v1",
    "hb:conductor:skills:v1",
    "hb:conductor:task-signatures:v1",
    "hb:conversation-model:v1",
    "hb:crew-plan-decisions:v1",
    "hb:first-run:v1",
    "hb:helper-introduction:v1",
    "hb:helper-setup:v1",
    "hb:labs-flags:v1",
    "hb:measurement:state:v1",
    "hb:model-picker:v1",
    "hb:native-chat-widget-progress:v1",
    "hb:notify:issues:v1",
    "hb:notify:transitions:v1",
    "hb:recent-commands",
    "hb:saved-models:v1",
    "hb:task-color:v1",
    "hb:tasks:compare-groups:v1",
    "hb:tasks:known-cost:v1",
    "hb:tasks:lifecycle:v1",
    "hb:tasks:removed:v1",
    "hb:team-first-task:v1",
    "hb:team-projects:v1",
    "hb:team-tug-setup:v1",
    "hb:team:account-routes:v1",
    "hb:team:compare-pick:v1",
    "hb:team:composer:v1",
    "hb:team:connected-compare:v1",
    "hb:team:continue:v1",
    "hb:team:drafts:v1",
    "hb:team:model-choice:v1",
    "hb:team:model-favorites:v1",
    "hb:team:repo-run:v1",
    "hb:team:route-review:v1",
    "hb:team:sample:v1",
    "hb:team:thread-details:v1",
    "hb:tug-comfort:v1",
    "hb:tug-conversation-runs:v1",
    "hb:tug-instructions:v1",
    "hb:tug-picks:v1",
    "hb:tug-recipes:v1",
    "hb:tug-takeover-sent:v1",
    "hb:tug-watch-telegram-sent:v1",
    "hb:tug-workspace:v1",
    "hb:tug:brief:v1",
    "hb:tug:inbox-seen:v1",
    "hb:tug:local-model",
    "hb:tug:model",
    "hb:tug:routine-lines:v1",
    "hb:tug:schedules:v1",
    "hb:tug:switch-recent:v1",
    "hb:tug:task-limits:v1",
    "hb:workspace-attachments:v1",
    "tug.build-queue.v1",
    "tug.instant-edits.v1",
    "tug:kept-apps:1",
];

const JSON_BY_ID: &[&str] = &[
    "hb:composer-files:",
    "hb:library:chat-files:",
    "hb:team:review-notes:v1:",
    "hb:team:second-opinion:v1:",
    "hb:tug:sent-files:",
    "tug:app-data:1:",
    "tug:builder-revisions:1:",
    "tug:viewer-choice:",
];

const FLAGS: &[&str] = &[
    "hb.desktopCommandPalette",
    "hb.oneMinute.biggerOffered",
    "hb.oneMinute.countOff",
    "hb.oneMinute.countOn",
    "hb.oneMinute.hotkeyOffered",
    "hb.runEvidence.previewSeen",
    "hb.tug.privateSandbox",
    "hb:automode:stop-verdicts:v1",
    "hb:automode:tryouts:v1",
    "hb:conductor:memory-first-use:v1",
    "hb:conductor:never-learn:v1",
    "hb:counts:prompt-dismissed",
    "hb:measurement:opt-in:v1",
    "hb:offline-proof:dismissed",
    "hb:one-minute-plan-seen",
    "hb:sidebar:collapsed",
    "hb:tasks:advanced:v1",
    "hb:team-projects:empty-migration:v1",
    "hb:team-projects:empty-migration:v2",
    "hb:tug-learn",
    "hb:tug-messages:revoke-pending",
    "tug.arcade.muted",
    "tug.visualsEngine",
];

fn known_json(key: &str) -> bool {
    JSON_SETTINGS.contains(&key)
        || JSON_BY_ID.iter().any(|prefix| {
            key.strip_prefix(prefix).is_some_and(|id| {
                !id.is_empty()
                    && id.len() <= 160
                    && id
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"-_.:".contains(&b))
                    && !id.split(['.', ':']).any(is_tug_credential_field)
            })
        })
}

pub(super) fn migrate(key: String, value: String) -> Option<(String, String)> {
    if redact_tug_text(&key) != key {
        return None;
    }
    if matches!(
        key.as_str(),
        "hb:always-on:v1" | "hb:ask-history:v1" | "hb:conductor:prefs:v1"
    ) || known_json(&key)
    {
        let mut parsed: Value = serde_json::from_str(&value).ok()?;
        match key.as_str() {
            "hb:always-on:v1" => {
                let queue = parsed.as_object_mut()?;
                if !queue.get("pending").is_some_and(Value::is_array)
                    || !queue.get("tasks").is_some_and(Value::is_array)
                {
                    return None;
                }
                queue.retain(|field, _| {
                    matches!(
                        field.as_str(),
                        "pending" | "tasks" | "files" | "unverified" | "seenAt"
                    )
                });
            }
            "hb:conductor:prefs:v1" => parsed.as_object_mut()?.retain(|field, _| {
                matches!(
                    field.as_str(),
                    "privacyDefault"
                        | "explanation"
                        | "apiSpendOk"
                        | "preferredWorkers"
                        | "avoidWorkers"
                        | "notes"
                        | "noteRecords"
                        | "noteReceipt"
                )
            }),
            "hb:ask-history:v1" => parsed.as_array_mut()?.retain(|record| {
                record["id"].is_string()
                    && record["title"].is_string()
                    && record["lines"].is_array()
            }),
            _ if !parsed.is_object() && !parsed.is_array() => return None,
            _ => {}
        }
        redact_tug_fields(&mut parsed);
        return Some((key, parsed.to_string()));
    }
    let valid = match key.as_str() {
        "hb:desktop:appearance" | "hb:theme" => {
            matches!(value.as_str(), "light" | "dark" | "system")
        }
        "hb:helper-journey:v1" => matches!(value.as_str(), "setup" | "local" | "done"),
        "hb:tug-autonomy" => matches!(value.as_str(), "each-step" | "changes" | "within-limits"),
        "hb:show-all-controls" => matches!(value.as_str(), "true" | "false"),
        "hb.runEvidence.choice" => {
            matches!(value.as_str(), "on" | "off")
        }
        "hb.estimate.v1" => matches!(value.as_str(), "strong" | "weak"),
        "hb:update-dismissed-version" => value
            .parse::<semver::Version>()
            .is_ok_and(|v| v.pre.is_empty() && v.build.is_empty()),
        "hb.oneMinute.biggerNotNow"
        | "hb.oneMinute.firstAnswerAt"
        | "hb:tasks-chat-rule-since:v1" => value
            .parse::<u64>()
            .is_ok_and(|value| value <= 4_102_444_800_000),
        "hb:automode:tryouts:build-app:v1" => value.parse::<u8>().is_ok_and(|n| n <= 10),
        "hb:chat-history:width" => value
            .parse::<u16>()
            .is_ok_and(|n| (160..=1200).contains(&n)),
        _ => FLAGS.contains(&key.as_str()) && matches!(value.as_str(), "0" | "1"),
    };
    valid.then_some((key, value))
}

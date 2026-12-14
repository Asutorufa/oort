use serde_json::json;

use super::dispatch::call_summary;
use super::rules::*;

#[test]
fn quiet_hours_wrap_midnight_and_take_a_note() {
    assert_eq!(parse_quiet_hours("23:00 – 07:30 JST"), Some((1380, 450)));
    assert_eq!(parse_quiet_hours("9:05-17:00"), Some((545, 1020)));
    assert_eq!(parse_quiet_hours("25:00-07:00"), None);
    assert_eq!(parse_quiet_hours("night"), None);
    let r = Rules {
        quiet_hours: Some("23:00-07:30".into()),
        ..Rules::default()
    };
    assert!(!r.allows("needs_approval", None, 23 * 60 + 5));
    assert!(!r.allows("needs_approval", None, 3 * 60));
    assert!(r.allows("needs_approval", None, 7 * 60 + 30));
    let day = Rules {
        quiet_hours: Some("12:00-13:00".into()),
        ..Rules::default()
    };
    assert!(!day.allows("turn_completed", None, 12 * 60 + 30));
    assert!(day.allows("turn_completed", None, 13 * 60));
}

#[test]
fn rules_filter_events_and_short_turns() {
    let r = Rules {
        events: vec!["turn_completed".into()],
        min_turn_duration_secs: 15,
        quiet_hours: None,
        only_when_unattended: true,
    };
    assert!(!r.allows("session_halted", None, 600));
    assert!(!r.allows("turn_completed", Some(3), 600));
    assert!(r.allows("turn_completed", Some(15), 600));
    assert!(Rules::default().allows("scheduled_run_completed", Some(0), 0));
    let bad = Rules {
        events: vec!["deploy".into()],
        ..Rules::default()
    };
    assert!(bad.validate().is_err());
    let bad = Rules {
        quiet_hours: Some("late".into()),
        ..Rules::default()
    };
    assert!(bad.validate().is_err());
}

#[test]
fn chat_policy_guards_senders_and_groups() {
    let closed = ChatPolicy::default();
    assert!(closed.admit("usr_admin", true, false).is_err());
    let p = ChatPolicy {
        allowed_senders: vec!["usr_admin".into()],
        ..ChatPolicy::default()
    };
    assert!(p.admit("usr_admin", true, false).is_ok());
    assert!(p.admit("usr_admin", false, false).is_err());
    assert!(p.admit("usr_admin", false, true).is_ok());
    assert!(p.admit("stranger", false, true).is_err());
    let direct = ChatPolicy {
        group_policy: GroupPolicy::DirectOnly,
        ..p.clone()
    };
    assert!(direct.admit("usr_admin", false, true).is_err());
    let open = ChatPolicy {
        group_policy: GroupPolicy::Open,
        ..p
    };
    assert!(open.admit("usr_admin", false, false).is_ok());
    assert!(!DefaultApproval::WebOnly.remote());
    assert!(serde_json::from_value::<ChatPolicy>(json!({ "group_policy": "all" })).is_err());
}

#[test]
fn config_secrets_are_masked_and_kept_when_sent_back() {
    let schema = json!({
        "type": "object", "additionalProperties": false,
        "properties": {
            "endpoint": { "type": "string" },
            "secret_ref": { "type": "string", "x-secret": true },
            "bot_token": { "type": "string" }
        }
    });
    let stored = json!({ "endpoint": "loopback://local", "secret_ref": "env:HOOK", "bot_token": "abc123456789" });
    let shown = mask_config(&schema, &stored);
    assert_eq!(shown["endpoint"], "loopback://local");
    assert_eq!(shown["secret_ref"], SECRET_MASK);
    assert_eq!(shown["bot_token"], SECRET_MASK);
    assert!(!shown.to_string().contains("abc123"));

    let back = merge_config(&schema, &stored, &shown).unwrap();
    assert_eq!(back, stored);
    let changed = json!({ "endpoint": "x", "secret_ref": "env:OTHER", "bot_token": SECRET_MASK });
    let next = merge_config(&schema, &stored, &changed).unwrap();
    assert_eq!(next["secret_ref"], "env:OTHER");
    assert_eq!(next["bot_token"], "abc123456789");
    assert!(merge_config(&schema, &stored, &json!({ "nope": 1 })).is_err());
    assert!(merge_config(&schema, &stored, &json!([])).is_err());
}

#[test]
fn call_summaries_prefer_the_command() {
    assert_eq!(
        call_summary(&json!({ "command": "cargo test --release" })),
        "cargo test --release"
    );
    assert_eq!(
        call_summary(&json!({ "path": "a.rs", "content": "x" })),
        "a.rs"
    );
    assert!(call_summary(&json!({ "x": "y".repeat(500) })).ends_with('…'));
}

#[test]
fn kinds_no_active_plugin_provides_are_refused() {
    use super::adapter::{Capabilities, KindInfo};
    use super::api::{ChannelRequest, merged};
    let relay = KindInfo {
        kind: "relay".into(),
        name: "Relay".into(),
        source: "plugin:demo".into(),
        capabilities: Capabilities {
            send: true,
            edit: false,
            inbound: false,
            stickers: false,
            stream: false,
        },
        modes: vec!["notify_only"],
        config_schema: json!({"type": "object"}),
        available: false,
    };
    let req: ChannelRequest = serde_json::from_value(json!({"kind": "relay"})).unwrap();
    let err = merged(&[relay], None, req).unwrap_err().to_string();
    assert!(err.contains("no active plugin provides this kind"), "{err}");
}

#[test]
fn env_references_resolve_and_missing_ones_are_named() {
    use super::runtime::resolve_env;
    let home = std::env::var("HOME").unwrap_or_default();
    let v = resolve_env(&json!({"a": {"t": "env:HOME"}, "b": ["env:HOME", 1], "c": "env:"}));
    assert_eq!(
        v.unwrap(),
        json!({"a": {"t": home}, "b": [home, 1], "c": "env:"})
    );
    let e = resolve_env(&json!({"bot_token": "env:OORT_SURELY_UNSET_VAR"})).unwrap_err();
    assert!(
        e.contains("bot_token") && e.contains("OORT_SURELY_UNSET_VAR"),
        "{e}"
    );
}

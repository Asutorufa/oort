use serde_json::json;

use super::dispatch::call_summary;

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
    use super::api::{ChannelRequest, merged};
    use oort_channels::adapter::{Capabilities, KindInfo};
    let relay = KindInfo {
        kind: "relay".into(),
        name: "Relay".into(),
        source: "plugin:demo".into(),
        capabilities: Capabilities {
            send: true,
            ..Default::default()
        },
        modes: vec!["notify_only"],
        config_schema: json!({"type": "object"}),
        available: false,
    };
    let req: ChannelRequest = serde_json::from_value(json!({"kind": "relay"})).unwrap();
    let err = merged(&[relay], None, req).unwrap_err().to_string();
    assert!(err.contains("no active plugin provides this kind"), "{err}");
}

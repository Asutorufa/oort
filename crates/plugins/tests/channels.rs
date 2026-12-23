//! Channel plugin processes (#98): duplex NDJSON, restarts and shutdown.
#![cfg(unix)]

use std::path::PathBuf;
use std::time::Duration;

use oort_plugins::{DuplexProcess, DuplexSpec, DuplexStatus, RunError};
use serde_json::{Value, json};

struct Dir(PathBuf);

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Answers every request; after `init` it reports an inbound event, `crash` ends it.
const SCRIPT: &str = r#"echo $$ > pid
while read -r l; do
id=$(echo "$l" | sed 's/.*"id":"\([^"]*\)".*/\1/')
case "$l" in
*'"method":"init"'*)
  case "$l" in *'"token":"s3cret"'*) ;; *) echo "{\"id\":\"$id\",\"ok\":false,\"error\":\"bad token\"}"; continue;; esac
  echo "{\"id\":\"$id\",\"ok\":true,\"max_message_len\":4096}"
  echo '{"event":"inbound","payload":{"type":"message","text":"hi"}}'
  echo "not json"
  ;;
*'"method":"crash"'*) echo "going down" >&2; exit 3;;
*'"method":"refuse"'*) echo "{\"id\":\"$id\",\"ok\":false,\"error\":\"nope\"}";;
*'"method":"later"'*) echo "{\"id\":\"$id\",\"ok\":false,\"error\":\"busy\",\"retryable\":true,\"retry_after_ms\":1500}";;
*'"method":"set_commands"'*) echo "$l" >> setup; echo "{\"id\":\"$id\",\"ok\":false,\"error\":\"no\"}";;
*'"method":"shutdown"'*) echo "{\"id\":\"$id\",\"ok\":true}"; echo bye > stopped; exit 0;;
*) echo "{\"id\":\"$id\",\"ok\":true,\"ref\":{\"platform_message_id\":\"m-$$\",\"chat_id\":\"c\"}}";;
esac
done"#;

fn spec(token: &str) -> (Dir, DuplexSpec) {
    let d = Dir(std::env::temp_dir().join(format!("oort-chan-{}", uuid::Uuid::now_v7())));
    std::fs::create_dir_all(&d.0).unwrap();
    std::fs::write(d.0.join("c.sh"), SCRIPT).unwrap();
    let spec = DuplexSpec {
        plugin_id: "kit".into(),
        dir: d.0.clone(),
        command: "sh c.sh".into(),
        init: json!({ "channel_id": "ch", "config": { "token": token } }),
        timeout: Duration::from_secs(3),
    };
    (d, spec)
}

async fn until(p: &DuplexProcess, want: fn(&DuplexStatus) -> bool) -> DuplexStatus {
    for _ in 0..100 {
        let s = p.status();
        if want(&s) {
            return s;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("status stayed {:?}", p.status());
}

#[tokio::test]
async fn a_channel_process_answers_reports_and_comes_back() {
    let (dir, spec) = spec("s3cret");
    let (p, mut inbound) = DuplexProcess::start(spec);
    until(&p, |s| *s == DuplexStatus::Healthy).await;
    let event = tokio::time::timeout(Duration::from_secs(3), inbound.recv()).await;
    assert_eq!(
        event.unwrap().unwrap(),
        json!({"type": "message", "text": "hi"})
    );
    let t = Duration::from_secs(3);
    let sent = p.call("send", json!({ "message": {"text": "x"} }), t).await;
    let first = sent.unwrap()["ref"]["platform_message_id"].clone();
    assert!(matches!(
        p.call("refuse", Value::Null, t).await,
        Err(RunError::Refused(e)) if e == "nope"
    ));
    // A crash: backing off with what it said, then a new process.
    let _ = p.call("crash", Value::Null, t).await;
    let s = until(&p, |s| matches!(s, DuplexStatus::BackingOff { .. })).await;
    assert!(s.describe().contains("going down"), "{}", s.describe());
    assert!(matches!(
        p.call("send", Value::Null, t).await,
        Err(RunError::BackingOff(_))
    ));
    until(&p, |s| *s == DuplexStatus::Healthy).await;
    let again = p.call("send", Value::Null, t).await.unwrap();
    assert_ne!(again["ref"]["platform_message_id"], first);
    p.shutdown().await;
    assert_eq!(p.status(), DuplexStatus::Stopped);
    assert!(dir.0.join("stopped").exists(), "asked to shut down");
}

#[tokio::test]
async fn a_refused_init_backs_off() {
    let (_dir, spec) = spec("wrong");
    let (p, _inbound) = DuplexProcess::start(spec);
    let s = until(&p, |s| matches!(s, DuplexStatus::BackingOff { .. })).await;
    assert!(s.describe().contains("init: bad token"), "{}", s.describe());
    drop(p);
}

#[tokio::test]
async fn setup_follows_init_and_refusals_say_when_to_try_again() {
    let (d, spec) = spec("s3cret");
    let setup = vec![("set_commands".to_string(), json!({ "commands": ["new"] }))];
    let (p, _rx) = DuplexProcess::start_with(spec, setup);
    until(&p, |s| *s == DuplexStatus::Healthy).await;
    assert_eq!(p.init_answer()["max_message_len"], 4096);
    let secs = Duration::from_secs(3);
    match p.call("later", json!({}), secs).await {
        Err(RunError::Retry {
            message,
            retryable: Some(true),
            retry_after_ms: Some(1500),
        }) => assert_eq!(message, "busy"),
        other => panic!("{other:?}"),
    }
    // It was asked once, before anything else, and its refusal stopped nothing.
    let setup = std::fs::read_to_string(d.0.join("setup")).unwrap();
    assert_eq!(setup.lines().count(), 1);
    assert!(setup.contains(r#""commands":["new"]"#), "{setup}");
    p.shutdown().await;
}

#[test]
fn channel_schemas_are_checked_when_the_plugin_loads() {
    let d = Dir(std::env::temp_dir().join(format!("oort-chan-{}", uuid::Uuid::now_v7())));
    std::fs::create_dir_all(d.0.join("ch")).unwrap();
    let write = |schema_path: &str, schema: &str, extra: &str| {
        std::fs::write(d.0.join("ch/s.json"), schema).unwrap();
        std::fs::write(
            d.0.join("oort-plugin.toml"),
            format!(
                "[plugin]\nid = \"kit\"\nname = \"Kit\"\nversion = \"0.1.0\"\n\
                 [[channels]]\nkind = \"relay\"\nname = \"Relay\"\ncommand = \"sh c.sh\"\n\
                 capabilities = [\"inbound\"]\nconfig_schema = \"{schema_path}\"\n{extra}"
            ),
        )
        .unwrap();
        oort_plugins::load(&d.0).map_err(|e| e.to_string())
    };
    let schema = r#"{"type":"object","properties":{"token":{"type":"string","x-secret":true}}}"#;
    let p = write("ch/s.json", schema, "").unwrap();
    assert_eq!(
        p.channel_schemas["relay"]["properties"]["token"]["x-secret"],
        true
    );
    assert_eq!(p.manifest.channels[0].display_name(), "Relay");
    let err = |r: Result<oort_plugins::Plugin, String>| r.unwrap_err();
    assert!(err(write("../s.json", schema, "")).contains("not a path inside"));
    assert!(err(write("ch/s.json", "[1]", "")).contains("is an object"));
    assert!(err(write("ch/s.json", r#"{"type":"string"}"#, "")).contains("must be \"object\""));
    assert!(err(write("ch/s.json", r#"{"properties":{"a":1}}"#, "")).contains("`a`"));
    let slow = write("ch/s.json", schema, "media_timeout_secs = 90").unwrap();
    let timeout = slow.manifest.channels[0].media_timeout();
    assert_eq!(timeout, Duration::from_secs(90));
    assert!(err(write("ch/s.json", schema, "media_timeout_secs = 0")).contains("must be 5-600"));
    let twice = "[[channels]]\nkind = \"relay\"\ncommand = \"x\"";
    assert!(err(write("ch/s.json", schema, twice)).contains("declared twice"));
    let manifest = std::fs::read_to_string(d.0.join("oort-plugin.toml")).unwrap();
    let odd = manifest.replace("[\"inbound\"]", "[\"telepathy\"]");
    std::fs::write(d.0.join("oort-plugin.toml"), odd).unwrap();
    let odd = oort_plugins::load(&d.0).unwrap_err().to_string();
    assert!(odd.contains("unknown capability `telepathy`"), "{odd}");
    std::fs::write(
        d.0.join("oort-plugin.toml"),
        "[plugin]\nid = \"kit\"\nname = \"Kit\"\nversion = \"0.1.0\"\n\
         [[channels]]\nkind = \"loopback\"\ncommand = \"x\"",
    )
    .unwrap();
    assert!(
        oort_plugins::load(&d.0)
            .unwrap_err()
            .to_string()
            .contains("built into Oort")
    );
}

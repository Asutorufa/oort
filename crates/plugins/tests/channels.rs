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
  echo "{\"id\":\"$id\",\"ok\":true}"
  echo '{"event":"inbound","payload":{"type":"message","text":"hi"}}'
  echo "not json"
  ;;
*'"method":"crash"'*) echo "going down" >&2; exit 3;;
*'"method":"refuse"'*) echo "{\"id\":\"$id\",\"ok\":false,\"error\":\"nope\"}";;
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
    let twice = "[[channels]]\nkind = \"relay\"\ncommand = \"x\"";
    assert!(err(write("ch/s.json", schema, twice)).contains("declared twice"));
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

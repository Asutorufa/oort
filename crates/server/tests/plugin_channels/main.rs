//! Plugin channels (#98 Phase 3): the `oort-file-channel` example plugin as a real process,
//! from `init` to remote approvals, and the processes following channel and plugin changes.
#![cfg(unix)]

#[path = "../common/mod.rs"]
mod common;
mod rich;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use common::{Server, status, temp_dir};
use oort_storage::SqliteSessionStore;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

const PLUGIN: &str = "oort-file-channel";

async fn server(tag: &str) -> (Server, PathBuf) {
    let dir = temp_dir(tag);
    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let srv = Server::start_with(store, &dir, vec![], |r| {
        r.with_plugin_dir(dir.join("plugins"))
    })
    .await;
    oort_server::channels::start(&srv.manager);
    let from = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../examples/plugins")
        .join(PLUGIN);
    let to = dir.join("plugins").join(PLUGIN);
    std::fs::create_dir_all(&to).unwrap();
    for f in ["oort-plugin.toml", "schema.json", "channel.py"] {
        std::fs::copy(from.join(f), to.join(f)).unwrap();
    }
    (srv, dir)
}

async fn enable(s: &Server) {
    s.ok("POST", "/plugins/reload", None).await;
    let all = s.get("/plugins").await;
    let p = all["plugins"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["id"] == PLUGIN)
        .unwrap_or_else(|| panic!("{all}"))
        .clone();
    let digest = json!({ "digest": p["digest"] });
    s.ok("POST", &format!("/plugins/{PLUGIN}/enable"), Some(digest))
        .await;
}

/// Waits until `read()` satisfies `done`.
async fn until<T: std::fmt::Debug>(
    what: &str,
    mut read: impl AsyncFnMut() -> T,
    done: impl Fn(&T) -> bool,
) -> T {
    for _ in 0..500 {
        let v = read().await;
        if done(&v) {
            return v;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("{what}: not reached: {:?}", read().await);
}

/// The lines of `outbox.ndjson`.
fn outbox(dir: &Path) -> Vec<Value> {
    std::fs::read_to_string(dir.join("outbox.ndjson"))
        .unwrap_or_default()
        .lines()
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect()
}

fn inbox(dir: &Path, event: Value) {
    use std::io::Write;
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join("inbox.ndjson"))
        .unwrap();
    writeln!(f, "{event}").unwrap();
}

fn state(dir: &Path) -> Value {
    std::fs::read_to_string(dir.join("state.json"))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or(Value::Null)
}

#[tokio::test]
async fn a_plugin_channel_runs_as_a_process_and_chats_both_ways() {
    let (s, dir) = server("plugin-channel").await;
    let chat = dir.join("chat");
    let ws = dir.join("ws");
    std::fs::create_dir_all(&ws).unwrap();

    // Off, its kind is not offered; on, with its schema.
    let kinds = s.get("/channels/kinds").await;
    assert!(!kinds.to_string().contains("file-bridge"));
    enable(&s).await;
    let kinds = s.get("/channels/kinds").await;
    let kind = kinds
        .as_array()
        .unwrap()
        .iter()
        .find(|k| k["kind"] == "file-bridge")
        .unwrap();
    assert_eq!(kind["available"], true);
    assert_eq!(kind["name"], "File Bridge");
    assert_eq!(kind["source"], format!("plugin:{PLUGIN}"));
    assert_eq!(
        kind["capabilities"],
        json!({"send": true, "edit": true, "inbound": true, "stickers": false, "stream": false})
    );
    assert_eq!(
        kind["config_schema"]["properties"]["token"]["x-secret"],
        true
    );

    let body = json!({
        "kind": "file-bridge", "name": "Files", "mode": "bidirectional",
        "config": { "dir": chat.display().to_string(), "token": "env:HOME", "chat_id": "room",
                    "poll_ms": 50 },
        "chat_policy": { "allowed_senders": ["u1"], "group_policy": "open",
                         "default_approval": "ask_remote" },
    });
    let ch = s.ok("POST", "/channels", Some(body)).await;
    let cid = ch["id"].as_str().unwrap().to_string();
    assert_eq!(ch["config"]["token"], "••••••••", "secrets are masked");
    let path = format!("/channels/{cid}");
    let view = until(
        "healthy",
        async || s.get(&path).await,
        |v| v["health"] == "healthy",
    )
    .await;
    assert_eq!(view["runtime"]["plugin_id"], PLUGIN);
    assert_eq!(view["runtime"]["state"], "healthy");
    // `init` carried the resolved secret, never the reference.
    let st = state(&chat);
    let home = std::env::var("HOME").unwrap();
    let digest: String = Sha256::digest(home.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    assert_eq!(st["token_sha256"], digest);
    assert_eq!(st["mode"], "bidirectional");
    let first_pid = st["pid"].clone();

    // health_check + send.
    let r = s.ok("POST", &format!("/channels/{cid}/test"), None).await;
    assert_eq!(r, json!({"ok": true}));
    let sent = outbox(&chat);
    assert_eq!(sent[0]["op"], "send");
    assert_eq!(sent[0]["message"]["target"]["chat_id"], "room");

    // A chat message, read from the inbox by the process: /new starts a bound session.
    let msg = |text: &str| {
        json!({ "type": "message", "sender_id": "u1", "chat_id": "room", "thread_id": "t1",
                "message_id": format!("in-{text}"), "text": text, "is_direct": false })
    };
    inbox(
        &chat,
        json!({ "type": "message", "sender_id": "stranger", "chat_id": "room",
                         "text": "/new nope" }),
    );
    inbox(&chat, msg("/new hello plugin"));
    let bindings = until(
        "bound",
        async || s.get(&format!("/channels/{cid}/bindings")).await,
        |b| b.as_array().is_some_and(|a| a.len() == 1),
    )
    .await;
    assert_eq!(bindings[0]["external_thread_id"], "t1");
    let sid = bindings[0]["session_id"].as_str().unwrap().to_string();
    s.wait_for(&sid, |d| status(d) == "idle").await;
    // The answer of the turn comes back to the thread, without a duplicate `turn_completed`
    // notification on the same bound channel (the Web inbox still records it).
    until(
        "answer",
        async || outbox(&chat),
        |o| {
            o.iter().any(|m| {
                m["message"]["text"]
                    .as_str()
                    .is_some_and(|t| t.contains("hello plugin"))
                    && m["message"]["target"]["thread_id"] == "t1"
            })
        },
    )
    .await;
    until(
        "web inbox turn_completed",
        async || s.get("/notifications").await,
        |n| {
            n["items"]
                .as_array()
                .is_some_and(|a| a.iter().any(|i| i["event_type"] == "turn_completed"))
        },
    )
    .await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(
        !outbox(&chat).iter().any(|m| {
            m["message"]["title"]
                .as_str()
                .is_some_and(|t| t.contains("turn completed"))
        }),
        "bound channel should not receive a duplicate turn_completed notification"
    );
    assert_eq!(
        s.get("/sessions").await.to_string().matches("nope").count(),
        0
    );

    // An approval request goes out with buttons; pressing Approve in the chat answers it, and the
    // message is edited.
    let sid2 = s
        .create(json!({
            "provider_id": "mock", "builtin_tools": false, "widgets": false,
            "builtin_groups": ["workspace"], "workspace_root": ws.display().to_string(),
            "approval_policy": "auto_all",
        }))
        .await;
    inbox(&chat, msg(&format!("/bind {sid2}")));
    until(
        "rebound",
        async || s.get(&format!("/channels/{cid}/bindings")).await,
        |b| b[0]["session_id"] == sid2.as_str(),
    )
    .await;
    // Leaving the sandbox asks even with auto_all.
    let cmd = format!(
        "@run_command {}",
        json!({"command": "echo remote", "sandbox": false})
    );
    inbox(&chat, msg(&cmd));
    let out = until(
        "approval request",
        async || outbox(&chat),
        |o| o.iter().any(|m| m["message"]["actions"].is_array()),
    )
    .await;
    let req = out
        .iter()
        .find(|m| m["message"]["actions"].is_array())
        .unwrap()
        .clone();
    let approve = req["message"]["actions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["label"] == "Approve")
        .unwrap()["id"]
        .clone();
    inbox(
        &chat,
        json!({ "type": "action", "sender_id": "u1", "chat_id": "room",
                         "message_id": req["id"], "action_id": approve }),
    );
    s.wait_for(&sid2, |d| status(d) == "idle").await;
    let out = until(
        "edited",
        async || outbox(&chat),
        |o| o.iter().any(|m| m["op"] == "edit" && m["id"] == req["id"]),
    )
    .await;
    let edit = out.iter().find(|m| m["op"] == "edit").unwrap();
    assert!(
        edit["message"]["text"]
            .as_str()
            .unwrap()
            .contains("Approved by u1")
    );
    assert_eq!(s.get("/notifications").await["counts"]["approval"], 0);

    // A changed configuration restarts the process with a new `init`.
    let patch = json!({ "config": { "dir": chat.display().to_string(), "token": "••••••••",
                                    "chat_id": "room2", "poll_ms": 50 } });
    s.ok("PATCH", &path, Some(patch)).await;
    let st = until(
        "restarted",
        async || state(&chat),
        |st| st["chat_id"] == "room2",
    )
    .await;
    assert_ne!(st["pid"], first_pid);
    assert_eq!(
        st["token_sha256"], digest,
        "the masked token kept its value"
    );
    until(
        "healthy again",
        async || s.get(&path).await,
        |v| v["health"] == "healthy",
    )
    .await;
    assert!(
        outbox(&chat).iter().any(|m| m["op"] == "shutdown"),
        "asked to stop first"
    );

    // Paused: stopped. On again: running.
    s.ok("PATCH", &path, Some(json!({"enabled": false}))).await;
    assert_eq!(s.get(&path).await["health"], "stopped");
    assert!(s.get(&path).await.get("runtime").is_none());
    s.ok("PATCH", &path, Some(json!({"enabled": true}))).await;
    until(
        "on again",
        async || s.get(&path).await,
        |v| v["health"] == "healthy",
    )
    .await;

    // Reloading after editing plugin files restarts the channel automatically (even though the
    // command digest in `oort-plugin.toml` did not change).
    let pid_before = until(
        "pid before reload",
        async || state(&chat),
        |st| st["pid"].is_number(),
    )
    .await["pid"]
        .clone();
    let stops_before_reload = outbox(&chat)
        .iter()
        .filter(|m| m["op"] == "shutdown")
        .count();
    {
        use std::io::Write;
        let script = dir.join("plugins").join(PLUGIN).join("channel.py");
        let mut f = std::fs::OpenOptions::new()
            .append(true)
            .open(script)
            .unwrap();
        writeln!(f, "\n# reloaded").unwrap();
    }
    s.ok("POST", "/plugins/reload", None).await;
    let reloaded = until(
        "restarted on plugin reload",
        async || state(&chat),
        |st| st["pid"] != pid_before,
    )
    .await;
    assert_ne!(reloaded["pid"], pid_before);
    until(
        "healthy after reload",
        async || s.get(&path).await,
        |v| v["health"] == "healthy",
    )
    .await;
    assert_eq!(
        outbox(&chat)
            .iter()
            .filter(|m| m["op"] == "shutdown")
            .count(),
        stops_before_reload + 1,
        "asked to stop before restarting on reload"
    );

    // Its plugin off: the process stops and the channel says why.
    let stops = outbox(&chat)
        .iter()
        .filter(|m| m["op"] == "shutdown")
        .count();
    s.ok("POST", &format!("/plugins/{PLUGIN}/disable"), None)
        .await;
    let v = until(
        "plugin off",
        async || s.get(&path).await,
        |v| {
            v["health"]
                .as_str()
                .is_some_and(|h| h.contains("no active plugin"))
        },
    )
    .await;
    assert!(v.get("runtime").is_none(), "{v}");
    until(
        "process stopped",
        async || {
            outbox(&chat)
                .iter()
                .filter(|m| m["op"] == "shutdown")
                .count()
        },
        |n| *n == stops + 1,
    )
    .await;
    // It can still be paused or deleted.
    s.ok("PATCH", &path, Some(json!({"enabled": false}))).await;
    s.ok("DELETE", &path, None).await;
}

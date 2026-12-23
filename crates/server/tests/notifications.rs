//! Web Notification Center and the loopback IM channel (#98) over the HTTP API.

mod common;

use std::sync::Arc;
use std::time::Duration;

use common::{Server, status, temp_dir};
use oort_storage::SqliteSessionStore;
use serde_json::{Value, json};

async fn server(tag: &str) -> (Server, std::path::PathBuf) {
    let ws = temp_dir(tag);
    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let srv = Server::start(store, &ws, vec![]).await;
    oort_server::channels::start(&srv.manager);
    (srv, ws)
}

async fn session(s: &Server, ws: &std::path::Path, policy: &str) -> String {
    s.create(json!({
        "provider_id": "mock", "builtin_tools": false, "widgets": false,
        "builtin_groups": ["workspace"], "workspace_root": ws.display().to_string(),
        "approval_policy": policy,
    }))
    .await
}

/// Waits until `GET path` satisfies `done`.
async fn until(s: &Server, path: &str, done: impl Fn(&Value) -> bool) -> Value {
    for _ in 0..400 {
        let v = s.get(path).await;
        if done(&v) {
            return v;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("not reached: {}", s.get(path).await);
}

/// A command that asks even under auto_all: it leaves the sandbox.
fn command(cmd: &str) -> String {
    format!(
        "@run_command {}",
        json!({ "command": cmd, "sandbox": false })
    )
}

#[tokio::test]
async fn inbox_records_turns_and_approvals_and_answers_them() {
    let (s, ws) = server("notify-inbox").await;
    let id = session(&s, &ws, "auto_all").await;
    s.steer(&id, "hello").await;
    let list = until(&s, "/notifications", |v| v["counts"]["all"] == 1).await;
    let n = &list["items"][0];
    assert_eq!(n["event_type"], "turn_completed");
    assert_eq!(n["severity"], "ok");
    assert_eq!(n["session_id"], id.as_str());
    assert_eq!(list["counts"]["unread"], 1);

    // Leaving the sandbox asks even with auto_all: answered from the inbox.
    s.steer(&id, &command("echo from-inbox")).await;
    let list = until(&s, "/notifications?filter=approval", |v| {
        v["counts"]["approval"] == 1
    })
    .await;
    let a = &list["items"][0];
    assert_eq!(a["payload"]["tool"], "run_command");
    assert_eq!(a["payload"]["summary"], "echo from-inbox");
    let nid = a["id"].as_str().unwrap();
    s.ok("POST", &format!("/notifications/{nid}/approve"), None)
        .await;
    s.wait_for(&id, |d| status(d) == "idle").await;
    let list = until(&s, "/notifications", |v| {
        v["counts"]["approval"] == 0 && v["counts"]["all"] == 3
    })
    .await;
    let answered = list["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|n| n["id"] == nid)
        .unwrap();
    assert!(answered["resolved_at"].is_i64());
    // Answering twice is refused.
    let again = s
        .send("POST", &format!("/notifications/{nid}/approve"), None)
        .await;
    assert_eq!(again.status(), 409);

    // Approved in the session view: the inbox item settles by itself.
    s.steer(&id, &command("echo from-chat")).await;
    let d = s.wait_for(&id, |d| status(d) == "needs_approval").await;
    let call = d["pending_approvals"][0]["call"]["id"].clone();
    let input = json!({ "type": "deny", "call_id": call, "decision": "deny", "reason": "no" });
    let mut input = input;
    input["type"] = json!("approval");
    s.ok("POST", &format!("/sessions/{id}/input"), Some(input))
        .await;
    until(&s, "/notifications", |v| {
        v["counts"]["approval"] == 0 && v["counts"]["all"] == 5
    })
    .await;

    let counts = s.ok("POST", "/notifications/read-all", None).await;
    assert_eq!(counts["unread"], 0);
    let cleared = s.ok("DELETE", "/notifications?read_only=true", None).await;
    assert_eq!(cleared["removed"].as_array().unwrap().len(), 5);
    assert_eq!(s.get("/notifications").await["counts"]["all"], 0);
}

#[tokio::test]
async fn inbox_rules_drop_what_is_not_wanted() {
    let (s, ws) = server("notify-rules").await;
    let rules = json!({ "rules": { "events": ["needs_approval"], "min_turn_duration_secs": 0 } });
    s.ok("PATCH", "/channels/web", Some(rules)).await;
    let id = session(&s, &ws, "auto_all").await;
    s.steer(&id, "hello").await;
    s.wait_for(&id, |d| status(d) == "idle").await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(s.get("/notifications").await["counts"]["all"], 0);
    // The inbox keeps its name and cannot go.
    let r = s
        .send("PATCH", "/channels/web", Some(json!({ "name": "x" })))
        .await;
    assert_eq!(r.status(), 400);
    assert_eq!(s.send("DELETE", "/channels/web", None).await.status(), 409);
}

#[tokio::test]
async fn channel_api_masks_secrets_and_checks_input() {
    let (s, _) = server("notify-channels").await;
    let kinds = s.get("/channels/kinds").await;
    let lb = kinds
        .as_array()
        .unwrap()
        .iter()
        .find(|k| k["kind"] == "loopback")
        .unwrap();
    assert_eq!(lb["capabilities"]["inbound"], true);
    let body = json!({
        "kind": "loopback", "name": "Loopback Bridge (Dev)", "mode": "bidirectional",
        "config": { "endpoint": "loopback://local", "secret_ref": "env:LOOPBACK_SECRET" },
    });
    let ch = s.ok("POST", "/channels", Some(body)).await;
    assert_eq!(ch["config"]["secret_ref"], "••••••••");
    assert_eq!(ch["health"], "healthy");
    let id = ch["id"].as_str().unwrap();
    // The mask sent back keeps the stored secret.
    let patch = json!({ "config": ch["config"], "name": "LB" });
    s.ok("PATCH", &format!("/channels/{id}"), Some(patch)).await;
    let row: (String,) =
        sqlx::query_as("SELECT config_json FROM notification_channels WHERE id = ?")
            .bind(id)
            .fetch_one(s.store.pool())
            .await
            .unwrap();
    assert!(row.0.contains("env:LOOPBACK_SECRET"));
    let listed = s.get("/channels").await.to_string();
    assert!(!listed.contains("LOOPBACK_SECRET"));

    for bad in [
        json!({ "kind": "telegram" }),
        json!({ "kind": "web" }),
        json!({ "kind": "loopback", "mode": "both" }),
        json!({ "kind": "loopback", "config": { "token": 1 } }),
        json!({ "kind": "loopback", "rules": { "quiet_hours": "late" } }),
        json!({ "kind": "loopback", "chat_policy": { "group_policy": "all" } }),
    ] {
        assert_eq!(
            s.send("POST", "/channels", Some(bad.clone()))
                .await
                .status(),
            400,
            "{bad}"
        );
    }
    let test = s.ok("POST", &format!("/channels/{id}/test"), None).await;
    assert_eq!(test["ok"], true);
    let outbox = s.get(&format!("/channels/{id}/outbox")).await;
    assert_eq!(outbox[0]["message"]["title"], "Test notification");
    let failing = json!({ "config": { "fail": true } });
    s.ok("PATCH", &format!("/channels/{id}"), Some(failing))
        .await;
    let test = s.ok("POST", &format!("/channels/{id}/test"), None).await;
    assert_eq!(test["ok"], false);
    let web = s.ok("POST", "/channels/web/test", None).await;
    assert_eq!(web["ok"], true);
    assert_eq!(
        s.get("/notifications").await["items"][0]["event_type"],
        "test"
    );
}

#[tokio::test]
async fn loopback_chat_binds_sessions_routes_messages_and_approves_remotely() {
    let (s, ws) = server("notify-loopback").await;
    let body = json!({
        "kind": "loopback", "name": "Loopback", "mode": "bidirectional",
        "config": { "chat_id": "room_ops" },
        "chat_policy": { "allowed_senders": ["usr_admin"], "group_policy": "mention_only",
                         "default_approval": "ask_remote" },
    });
    let ch = s.ok("POST", "/channels", Some(body)).await;
    let cid = ch["id"].as_str().unwrap().to_string();
    let inbound = |ev: Value| {
        let path = format!("/channels/{cid}/inbound");
        let s = &s;
        async move { s.ok("POST", &path, Some(ev)).await }
    };
    let msg = |sender: &str, text: &str, mentioned: bool| {
        json!({ "type": "message", "sender_id": sender, "chat_id": "room_ops",
                "thread_id": "42", "message_id": format!("m-{text}"), "text": text,
                "mentioned_bot": mentioned })
    };

    // Strangers and unmentioned group messages are dropped without an answer.
    let out = inbound(msg("stranger", "hi", true)).await;
    assert_eq!(out["accepted"], false);
    let out = inbound(msg("usr_admin", "hi", false)).await;
    assert_eq!(out["accepted"], false);
    let out = inbound(msg("usr_admin", "hi", true)).await;
    assert_eq!(out["accepted"], true);
    assert!(out["replies"][0].as_str().unwrap().contains("not bound"));

    let sid = session(&s, &ws, "auto_all").await;
    let out = inbound(msg("usr_admin", &format!("/bind {sid}"), true)).await;
    assert_eq!(out["session_id"], sid.as_str());
    let bindings = s.get(&format!("/channels/{cid}/bindings")).await;
    assert_eq!(bindings[0]["external_thread_id"], "42");

    // A message goes to the session; the answer comes back to the thread.
    let out = inbound(msg("usr_admin", "hello from chat", true)).await;
    assert_eq!(out["session_id"], sid.as_str());
    let outbox = until(&s, &format!("/channels/{cid}/outbox"), |o| {
        o.as_array().unwrap().iter().any(|m| {
            m["message"]["text"]
                .as_str()
                .is_some_and(|t| t.contains("hello from chat"))
        })
    })
    .await;
    let answer = outbox.as_array().unwrap().last().unwrap();
    assert_eq!(answer["message"]["target"]["thread_id"], "42");
    assert_eq!(
        answer["message"]["target"]["reply_to_message_id"],
        "m-hello from chat"
    );

    // An approval request carries buttons; pressing Approve runs the call.
    let out = inbound(msg("usr_admin", &command("echo remote"), true)).await;
    assert_eq!(out["accepted"], true);
    let outbox = until(&s, &format!("/channels/{cid}/outbox"), |o| {
        o.as_array().unwrap().iter().any(|m| {
            !m["message"]["actions"]
                .as_array()
                .is_none_or(|a| a.is_empty())
        })
    })
    .await;
    let req = outbox
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["message"]["actions"].is_array())
        .unwrap();
    assert_eq!(req["message"]["target"]["thread_id"], "42");
    let approve = req["message"]["actions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["label"] == "Approve")
        .unwrap();
    // Only allowed senders may press it.
    let stranger = json!({ "type": "action", "sender_id": "stranger", "chat_id": "room_ops", "action_id": approve["id"] });
    assert_eq!(inbound(stranger).await["accepted"], false);
    let press = json!({ "type": "action", "sender_id": "usr_admin", "chat_id": "room_ops", "action_id": approve["id"] });
    assert_eq!(inbound(press).await["accepted"], true,);
    s.wait_for(&sid, |d| status(d) == "idle").await;
    let edited = until(&s, &format!("/channels/{cid}/outbox"), |o| {
        o.as_array().unwrap().iter().any(|m| m["edits"] == 1)
    })
    .await;
    assert!(edited.to_string().contains("Approved by usr_admin"));
    assert_eq!(s.get("/notifications").await["counts"]["approval"], 0);

    // Unbind from the settings.
    let bid = bindings[0]["id"].as_str().unwrap();
    s.ok("DELETE", &format!("/channels/{cid}/bindings/{bid}"), None)
        .await;
    assert_eq!(s.get(&format!("/channels/{cid}/bindings")).await, json!([]));

    // /new starts a bound session with the first enabled provider.
    let out = inbound(msg("usr_admin", "/new say hi", true)).await;
    let new = out["session_id"].as_str().unwrap();
    assert_ne!(new, sid);
    s.wait_for(new, |d| status(d) == "idle").await;
    let d = s.get(&format!("/sessions/{new}")).await;
    assert_eq!(d["approval_policy"], "auto_readonly");
}

/// Reads the inbox's event stream until an event satisfies `done`.
async fn next_event(
    body: &mut (impl futures_util::Stream<Item = reqwest::Result<tokio_util::bytes::Bytes>> + Unpin),
    buf: &mut String,
    done: impl Fn(&Value) -> bool,
) -> Value {
    use futures_util::StreamExt;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        while let Some(end) = buf.find("\n\n") {
            let block: String = buf.drain(..end + 2).collect();
            for line in block.lines() {
                if let Some(data) = line.strip_prefix("data:")
                    && let Ok(v) = serde_json::from_str::<Value>(data.trim())
                    && done(&v)
                {
                    return v;
                }
            }
        }
        let chunk = tokio::time::timeout_at(deadline, body.next())
            .await
            .expect("an event in time")
            .unwrap()
            .unwrap();
        buf.push_str(&String::from_utf8_lossy(&chunk));
    }
}

#[tokio::test]
async fn opening_a_session_reads_its_notifications_for_every_tab() {
    let (s, ws) = server("notify-session-read").await;
    let (a, b) = (
        session(&s, &ws, "auto_all").await,
        session(&s, &ws, "auto_all").await,
    );
    s.steer(&a, "one").await;
    s.steer(&b, "two").await;
    until(&s, "/notifications", |v| v["counts"]["unread"] == 2).await;
    let stream = reqwest::get(format!("{}/notifications/events", s.base))
        .await
        .unwrap();
    let mut body = Box::pin(stream.bytes_stream());
    let mut buf = String::new();
    next_event(&mut body, &mut buf, |e| e["kind"] == "reset").await;

    s.ok("POST", &format!("/sessions/{a}/read"), None).await;
    let e = next_event(&mut body, &mut buf, |e| e["kind"] == "updated").await;
    let read = e["notifications"].as_array().unwrap();
    assert_eq!(read.len(), 1);
    assert_eq!(read[0]["session_id"], a.as_str());
    assert_eq!(read[0]["is_read"], true);
    assert_eq!(e["counts"]["unread"], 1);
    let list = s.get("/notifications?filter=unread").await;
    assert_eq!(list["items"][0]["session_id"], b.as_str());
    // Nothing left to read: no event, no error.
    s.ok("POST", &format!("/sessions/{a}/read"), None).await;
}

#[tokio::test]
async fn a_session_watched_in_a_foreground_tab_is_not_notified() {
    let (s, ws) = server("notify-focus").await;
    let body = json!({ "kind": "loopback", "name": "Loopback", "mode": "notify_only",
                       "config": { "chat_id": "room" } });
    let ch = s.ok("POST", "/channels", Some(body)).await;
    let outbox = format!("/channels/{}/outbox", ch["id"].as_str().unwrap());
    let (a, b) = (
        session(&s, &ws, "auto_all").await,
        session(&s, &ws, "auto_all").await,
    );
    let focus = |session: &str, visible: bool| json!({ "client_id": "tab-1", "session_id": session, "visible": visible });
    s.ok("PUT", "/notifications/focus", Some(focus(&a, true)))
        .await;

    // Watched: nothing in the inbox or the channel. The other session still is.
    s.steer(&a, "while watching").await;
    s.wait_for(&a, |d| status(d) == "idle").await;
    s.steer(&b, "elsewhere").await;
    let list = until(&s, "/notifications", |v| v["counts"]["all"] == 1).await;
    assert_eq!(list["items"][0]["session_id"], b.as_str());
    until(&s, &outbox, |o| o.as_array().unwrap().len() == 1).await;

    // Hidden tab: notified again.
    s.ok("PUT", "/notifications/focus", Some(focus(&a, false)))
        .await;
    s.steer(&a, "while hidden").await;
    until(&s, "/notifications", |v| v["counts"]["all"] == 2).await;
    until(&s, &outbox, |o| o.as_array().unwrap().len() == 2).await;

    // `only_when_unattended: false`: the inbox notifies even while watched.
    s.ok("PUT", "/notifications/focus", Some(focus(&a, true)))
        .await;
    let rules = json!({ "rules": { "only_when_unattended": false } });
    s.ok("PATCH", "/channels/web", Some(rules)).await;
    s.steer(&a, "watched but wanted").await;
    until(&s, "/notifications", |v| v["counts"]["all"] == 3).await;
    s.wait_for(&a, |d| status(d) == "idle").await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(
        s.get(&outbox).await.as_array().unwrap().len(),
        2,
        "the channel still waits"
    );

    // The tab's event stream ends: it no longer watches.
    let stream = reqwest::get(format!("{}/notifications/events?client_id=tab-1", s.base))
        .await
        .unwrap();
    let mut body = Box::pin(stream.bytes_stream());
    next_event(&mut body, &mut String::new(), |e| e["kind"] == "reset").await;
    drop(body);
    tokio::time::sleep(Duration::from_millis(200)).await;
    s.steer(&a, "tab closed").await;
    until(&s, &outbox, |o| o.as_array().unwrap().len() == 3).await;
}

#[tokio::test]
async fn a_sticker_from_a_chat_reaches_the_session_as_its_marker() {
    let (s, ws) = server("notify-sticker-in").await;
    let body = json!({
        "kind": "loopback", "name": "Loopback", "mode": "bidirectional",
        "chat_policy": { "allowed_senders": ["u1"], "group_policy": "open" },
    });
    let ch = s.ok("POST", "/channels", Some(body)).await;
    let inbound = format!("/channels/{}/inbound", ch["id"].as_str().unwrap());
    let sid = session(&s, &ws, "auto_all").await;
    let bind = json!({ "type": "message", "sender_id": "u1", "chat_id": "c", "text": format!("/bind {sid}") });
    s.ok("POST", &inbound, Some(bind)).await;
    // `wave` is in the built-in pack; the set name does not match it, the id does.
    let sticker = json!({ "type": "message", "sender_id": "u1", "chat_id": "c",
                          "sticker": { "id": "wave", "set": "Elsewhere", "emoji": "👋" } });
    let out = s.ok("POST", &inbound, Some(sticker)).await;
    assert_eq!(out["session_id"], sid.as_str(), "{out}");
    let d = s.wait_for(&sid, |d| status(d) == "idle").await;
    assert!(d.to_string().contains("[sticker:oort-basic/wave]"), "{d}");
}

/// A provider that offers `models`.
async fn provider_with(s: &Server, models: &[&str]) -> String {
    let data: Vec<_> = models.iter().map(|m| json!({ "id": m })).collect();
    let app = axum::Router::new().route(
        "/v1/models",
        axum::routing::get(async move || axum::Json(json!({ "data": data }))),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}/v1", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let body = json!({ "name": "Stub", "kind": "openai_compatible", "base_url": base,
        "api_key": "k", "default_model": models[0] });
    let p = s.ok("POST", "/providers", Some(body)).await;
    p["id"].as_str().unwrap().to_string()
}

#[tokio::test]
async fn chat_commands_list_what_there_is_and_take_a_number() {
    let (s, ws) = server("notify-pickers").await;
    let body = json!({ "kind": "loopback", "name": "Loopback", "mode": "bidirectional",
        "chat_policy": { "allowed_senders": ["u1"] } });
    let ch = s.ok("POST", "/channels", Some(body)).await;
    let path = format!("/channels/{}/inbound", ch["id"].as_str().unwrap());
    let ask = async |text: &str| {
        let msg = json!({ "type": "message", "sender_id": "u1", "chat_id": "c",
            "is_direct": true, "text": text });
        let out = s.ok("POST", &path, Some(msg)).await;
        out["replies"][0].as_str().unwrap_or_default().to_string()
    };
    /// The number in front of the line with `name`.
    fn nth(list: &str, name: &str) -> String {
        let line = list.lines().find(|l| l.contains(name));
        let line = line.unwrap_or_else(|| panic!("no {name} in {list}"));
        line.split_once('.').unwrap().0.to_string()
    }

    // Presets, with bots told apart.
    let preset = |name: &str| json!({ "name": name, "provider_id": "mock", "model": "mock" });
    s.ok("POST", "/presets", Some(preset("Writer"))).await;
    let mut mia = preset("life-steward");
    mia["is_bot"] = true.into();
    mia["display_name"] = "Mia".into();
    s.ok("POST", "/presets", Some(mia)).await;
    assert!(ask("/preset 1").await.contains("Send /preset first"));
    let list = ask("/preset").await;
    assert!(
        list.starts_with("New sessions here use the default."),
        "{list}"
    );
    assert!(list.contains("Mia · bot\n"), "{list}");
    let out = ask(&format!("/preset {}", nth(&list, "Mia"))).await;
    assert!(out.starts_with("New sessions here use Mia."), "{out}");
    assert!(ask("/preset").await.contains("Mia · bot ← current"));

    // Projects.
    for name in ["Garden", "House"] {
        s.ok("POST", "/projects", Some(json!({ "name": name })))
            .await;
    }
    let list = ask("/project").await;
    ask(&format!("/project {}", nth(&list, "House"))).await;
    assert!(ask("/project").await.contains("House ← current"));
    assert!(ask("/project nope").await.contains("Nothing is called"));

    // Models of the session's provider.
    let pid = provider_with(&s, &["alpha-1", "beta-1", "beta-2"]).await;
    let new = async |title: &str| {
        s.create(json!({ "provider_id": pid, "title": title,
            "workspace_root": ws.display().to_string() }))
            .await
    };
    let (sid, other) = (new("One").await, new("Two").await);
    assert!(ask("/model").await.contains("not bound"));
    ask("/sessions one").await;
    let list = ask("/model").await;
    assert_eq!(
        list,
        "Current model: alpha-1 (Stub)\n1. alpha-1 ← current\n2. beta-1\n3. beta-2\n\
         Send /model <number> or <name> to choose."
    );
    let model = async |id: &str| s.get(&format!("/sessions/{id}")).await["model"].clone();
    assert_eq!(ask("/model 3").await, "Model set to beta-2.");
    assert_eq!(model(&sid).await, "beta-2");
    assert!(
        ask("/model beta")
            .await
            .starts_with("Several match:\n2. beta-1")
    );
    ask("/model alpha").await;
    assert_eq!(model(&sid).await, "alpha-1");
    assert!(ask("/model gamma").await.contains("does not list it"));
    assert_eq!(model(&sid).await, "gamma");
    // Another session's list has not been shown.
    let list = ask("/sessions").await;
    ask(&format!("/sessions {}", nth(&list, "Two"))).await;
    assert!(ask("/model 2").await.contains("Send /model first"));
    assert_eq!(model(&other).await, "alpha-1");
    // Without a list a model can still be typed.
    let gone = json!({ "base_url": "http://127.0.0.1:9/v1" });
    s.ok("PUT", &format!("/providers/{pid}"), Some(gone)).await;
    let list = ask("/model").await;
    assert!(list.contains("could not be listed"), "{list}");
    assert!(list.contains("1. alpha-1 ← current"), "{list}");
    assert_eq!(ask("/model beta-1").await, "Model set to beta-1.");

    let help = ask("/help").await;
    assert!(
        help.contains("/agent [number or name] — List external agents"),
        "{help}"
    );
}

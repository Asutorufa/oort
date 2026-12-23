//! Proactive outreach (#293): what a bot writes to a chat by itself, over the loopback channel.

mod common;

use std::sync::Arc;
use std::time::Duration;

use chrono_tz::Tz;
use common::{Server, status, temp_dir, text_of};
use oort_server::channels::proactive;
use oort_storage::SqliteSessionStore;
use oort_storage::notifications::{ChannelBinding, ChannelStore};
use serde_json::{Value, json};

struct Fixture {
    s: Server,
    channel: String,
}

impl Fixture {
    async fn new(tag: &str) -> Self {
        let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
        let s = Server::start(store, &temp_dir(tag), vec![]).await;
        oort_server::channels::start(&s.manager);
        let body = json!({ "kind": "loopback", "name": "Loopback", "mode": "bidirectional",
            "chat_policy": { "allowed_senders": ["u1"], "group_policy": "open" } });
        let ch = s.ok("POST", "/channels", Some(body)).await;
        let channel = ch["id"].as_str().unwrap().to_string();
        Self { s, channel }
    }

    async fn says(&self, chat: &str, text: &str, direct: bool) -> Value {
        let msg = json!({ "type": "message", "sender_id": "u1", "chat_id": chat,
            "is_direct": direct, "message_id": format!("in-{text}"), "text": text });
        let path = format!("/channels/{}/inbound", self.channel);
        self.s.ok("POST", &path, Some(msg)).await
    }

    /// A session bound to `chat` by a command from there.
    async fn bound(&self, chat: &str, direct: bool) -> String {
        let id = self
            .s
            .create(json!({ "provider_id": "mock", "builtin_tools": false }))
            .await;
        self.says(chat, &format!("/bind {id}"), direct).await;
        id
    }

    async fn binding(&self, chat: &str) -> ChannelBinding {
        self.s
            .store
            .find_binding(&self.channel, chat, "")
            .await
            .unwrap()
            .expect("bound")
    }

    async fn send(&self, chat: &str, text: &str) -> Result<(), String> {
        let b = self.binding(chat).await;
        proactive::send(&self.s.manager, &b, text, Tz::UTC, async |_| Ok(()))
            .await
            .map(drop)
            .map_err(|e| e.to_string())
    }

    /// The texts the chats got.
    async fn outbox(&self) -> Vec<String> {
        let path = format!("/channels/{}/outbox", self.channel);
        let all = self.s.get(&path).await;
        let texts = all.as_array().unwrap().iter();
        texts
            .map(|m| m["message"]["text"].as_str().unwrap().to_string())
            .collect()
    }
}

#[tokio::test]
async fn a_message_reaches_the_chat_and_its_session_knows() {
    let f = Fixture::new("proactive-send").await;
    let id = f.bound("c", true).await;
    f.says("c", "hello", true).await;
    f.s.wait_for(&id, |d| status(d) == "idle").await;
    f.send("c", "How did the talk go?").await.unwrap();
    assert!(f.outbox().await.contains(&"How did the talk go?".into()));

    let d = f.s.get(&format!("/sessions/{id}")).await;
    let note = d["raw"].as_array().unwrap().last().unwrap().clone();
    assert_eq!(note["role"], "user");
    assert_eq!(
        note["tag"],
        json!({ "source": "proactive_outreach", "text": "How did the talk go?" })
    );
    assert!(text_of(&note).starts_with("[You sent this proactively at "));
    // Nothing ran for it, and it is not the user's to edit.
    assert_eq!(status(&d), "idle");
    let edit = format!("/sessions/{id}/messages/{}/edit", note["seq"]);
    let r =
        f.s.send("POST", &edit, Some(json!({ "content": "x" })))
            .await;
    assert_eq!(r.status(), 400, "{}", r.text().await.unwrap());

    // The answer to it comes after it, and a fork and the exports keep what it was.
    f.says("c", "went well", true).await;
    let n = d["raw"].as_array().unwrap().len();
    f.s.wait_for(&id, |d| status(d) == "idle" && common::raw_len(d) == n + 2)
        .await;
    let fork = format!("/sessions/{id}/fork");
    let fork = f.s.ok("POST", &fork, Some(json!({}))).await;
    let fork = fork["id"].as_str().unwrap();
    let d = f.s.get(&format!("/sessions/{fork}")).await;
    assert_eq!(d["raw"][n - 1]["tag"]["source"], "proactive_outreach");
    assert_eq!(d["raw"][n]["tag"], Value::Null);
    let export = format!("/sessions/{id}/export?format=md");
    let md = f.s.send("GET", &export, None).await.text().await.unwrap();
    assert!(md.contains("How did the talk go?"), "{md}");
    assert!(!md.contains("proactively"), "{md}");
}

#[tokio::test]
async fn only_known_direct_chats_get_messages() {
    let f = Fixture::new("proactive-direct").await;
    f.bound("group", false).await;
    let e = f.send("group", "hi").await.unwrap_err();
    assert!(e.contains("not a direct chat"), "{e}");

    // As bound before the kind of chat was stored.
    let id =
        f.s.create(json!({ "provider_id": "mock", "builtin_tools": false }))
            .await;
    f.s.store
        .bind_chat(&f.channel, "old", "", &id)
        .await
        .unwrap();
    let e = f.send("old", "hi").await.unwrap_err();
    assert!(e.contains("not known yet"), "{e}");
    let path = format!("/channels/{}/bindings", f.channel);
    let list = f.s.get(&path).await;
    let old = |list: &Value| {
        let all = list.as_array().unwrap().iter();
        let mut old = all.filter(|b| b["external_chat_id"] == "old");
        old.next().unwrap().clone()
    };
    assert_eq!(old(&list)["is_direct"], Value::Null);
    // Its next message tells; a command is not conversation.
    f.says("old", "/status", true).await;
    let b = old(&f.s.get(&path).await);
    assert_eq!(
        (&b["is_direct"], &b["last_inbound_at"]),
        (&json!(true), &Value::Null)
    );
    f.send("old", "hi").await.unwrap();

    let off = json!({ "enabled": false });
    let ch = format!("/channels/{}", f.channel);
    f.s.ok("PATCH", &ch, Some(off)).await;
    let e = f.send("old", "again").await.unwrap_err();
    assert!(e.contains("switched off"), "{e}");
}

#[tokio::test]
async fn a_reply_waits_until_the_message_is_recorded() {
    let f = Fixture::new("proactive-turns").await;
    let id = f.bound("c", true).await;
    let b = f.binding("c").await;
    let send = proactive::send(&f.s.manager, &b, "first", Tz::UTC, async |_| {
        tokio::time::sleep(Duration::from_millis(300)).await;
        Ok(())
    });
    let reply = async {
        tokio::time::sleep(Duration::from_millis(100)).await;
        f.says("c", "second", true).await
    };
    let (sent, _) = tokio::join!(send, reply);
    sent.unwrap();
    let d =
        f.s.wait_for(&id, |d| status(d) == "idle" && common::raw_len(d) == 3)
            .await;
    assert_eq!(d["raw"][0]["tag"]["text"], "first");
    assert_eq!(text_of(&d["raw"][1]), "second");

    // What the check finds stops it, and leaves nothing behind.
    let no = proactive::send(&f.s.manager, &b, "third", Tz::UTC, async |_| {
        Err(oort_server::api::ApiError::Conflict("too late".into()))
    });
    assert_eq!(no.await.unwrap_err().to_string(), "too late");
    let d = f.s.get(&format!("/sessions/{id}")).await;
    assert_eq!(common::raw_len(&d), 3);
}

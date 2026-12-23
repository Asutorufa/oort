//! Proactive outreach (#293): what a bot writes to a chat by itself, over the loopback channel.

mod common;

use std::sync::Arc;
use std::time::Duration;

use chrono_tz::Tz;
use common::{Server, status, temp_dir, text_of};
use oort_server::channels::proactive;
use oort_server::proactive::gate;
use oort_storage::SqliteSessionStore;
use oort_storage::notifications::{ChannelBinding, ChannelStore};
use oort_storage::proactive::{ChatKey, NewRun, OutreachStore};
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

    /// A bot that may write first, whatever the hour.
    async fn bot(&self, settings: Value) -> String {
        let bot = json!({ "name": "mia", "display_name": "Mia", "is_bot": true,
            "provider_id": "mock", "builtin_groups": ["memory"], "allowed_tools": ["memory"] });
        let bot = self.s.ok("POST", "/presets", Some(bot)).await;
        let id = bot["id"].as_str().unwrap().to_string();
        let mut all = json!({ "enabled": true, "quiet_hours": null, "cooldown_secs": 0 });
        let (all_map, more) = (all.as_object_mut().unwrap(), settings.as_object().unwrap());
        all_map.extend(more.clone());
        let path = format!("/bots/{id}/proactive");
        self.s.ok("PUT", &path, Some(all)).await;
        id
    }

    /// A session with the bot, bound to `chat`.
    async fn talking(&self, bot: &str, chat: &str, direct: bool) -> String {
        let id = self.s.create(json!({ "preset_id": bot })).await;
        self.says(chat, &format!("/bind {id}"), direct).await;
        id
    }

    async fn proactive(&self, bot: &str) -> Value {
        self.s.get(&format!("/bots/{bot}/proactive")).await
    }

    /// Decides to send `text`, as a run of its own.
    async fn decides(&self, bot: &str, chat: &str, text: &str) -> Result<(), String> {
        let b = self.binding(chat).await;
        let run = NewRun {
            id: format!("run-{text}"),
            bot_id: bot.into(),
            kind: "test",
            chat: ChatKey::from(&b),
        };
        self.s.store.begin_outreach(&run).await.unwrap();
        let seen = gate::Seen::now(&self.s.manager, &b).await.unwrap();
        gate::send(&self.s.manager, bot, &run.id, &b, &seen, text)
            .await
            .map_err(|e| e.to_string())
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

#[tokio::test]
async fn a_bot_keeps_within_its_limits() {
    let f = Fixture::new("proactive-limits").await;
    let bot = f
        .bot(json!({ "daily_limit": 3, "max_unanswered": 2 }))
        .await;
    let id = f.talking(&bot, "c", true).await;

    f.decides(&bot, "c", "one").await.unwrap();
    f.decides(&bot, "c", "two").await.unwrap();
    let e = f.decides(&bot, "c", "three").await.unwrap_err();
    assert!(e.contains("not answered"), "{e}");
    let v = f.proactive(&bot).await;
    assert_eq!(
        (&v["sent_today"], &v["chats"][0]["unanswered"]),
        (&json!(2), &json!(2))
    );
    assert_eq!(v["chats"][0]["is_direct"], true);
    assert_eq!(v["runs"][1]["status"], "sent");
    assert_eq!(v["runs"][1]["text"], "two");

    // A command is no answer; words are.
    f.says("c", "/status", true).await;
    assert!(f.decides(&bot, "c", "four").await.is_err());
    f.says("c", "sorry, busy", true).await;
    f.s.wait_for(&id, |d| status(d) == "idle" && common::raw_len(d) == 4)
        .await;
    let e = f.decides(&bot, "c", "five").await.unwrap_err();
    assert!(e.contains("middle of a conversation"), "{e}");
}

#[tokio::test]
async fn an_answer_lets_it_write_again_until_the_day_is_used_up() {
    let f = Fixture::new("proactive-day").await;
    let bot = f
        .bot(json!({ "daily_limit": 2, "max_unanswered": 1 }))
        .await;
    f.talking(&bot, "c", true).await;
    f.talking(&bot, "d", true).await;
    f.decides(&bot, "c", "one").await.unwrap();
    assert!(f.decides(&bot, "c", "two").await.is_err());
    // The limit is the bot's, for all chats.
    f.decides(&bot, "d", "three").await.unwrap();
    let e = f.decides(&bot, "d", "four").await.unwrap_err();
    assert!(e.contains("not answered"), "{e}");
    let up = json!({ "max_unanswered": 5 });
    f.s.ok("PUT", &format!("/bots/{bot}/proactive"), Some(up))
        .await;
    let e = f.decides(&bot, "d", "five").await.unwrap_err();
    assert!(e.contains("today"), "{e}");
}

#[tokio::test]
async fn what_happened_meanwhile_stops_a_message() {
    let f = Fixture::new("proactive-stale").await;
    let bot = f.bot(json!({})).await;
    let id = f.talking(&bot, "c", true).await;
    let b = f.binding("c").await;
    let seen = gate::Seen::now(&f.s.manager, &b).await.unwrap();
    let run = NewRun {
        id: "r".into(),
        bot_id: bot.clone(),
        kind: "test",
        chat: ChatKey::from(&b),
    };
    f.s.store.begin_outreach(&run).await.unwrap();
    let send = async || {
        gate::send(&f.s.manager, &bot, "r", &b, &seen, "hi")
            .await
            .map_err(|e| e.to_string())
    };

    // Something was said in the web UI.
    f.s.steer(&id, "hello").await;
    f.s.wait_for(&id, |d| status(d) == "idle" && common::raw_len(d) == 2)
        .await;
    let e = send().await.unwrap_err();
    assert!(e.contains("went on"), "{e}");
    // The chat talks to another session now.
    f.says("c", "/new", true).await;
    assert!(send().await.is_err());
    let v = f.proactive(&bot).await;
    assert_eq!((&v["sent_today"], &v["chats"]), (&json!(0), &json!([])));
    assert_eq!(v["runs"][0]["status"], "running");
    assert!(!f.outbox().await.contains(&"hi".into()));
}

#[tokio::test]
async fn the_chat_can_switch_it_off() {
    let f = Fixture::new("proactive-off").await;
    let bot = f
        .bot(json!({ "quiet_hours": "01:00-01:01", "timezone": "Asia/Tokyo" }))
        .await;
    f.talking(&bot, "c", true).await;
    let last = async || f.outbox().await.last().unwrap().clone();
    f.says("c", "/proactive", true).await;
    let text = last().await;
    assert!(
        text.contains("Mia may write here first") && text.contains("Asia/Tokyo"),
        "{text}"
    );
    f.says("c", "/proactive off", true).await;
    let e = f.decides(&bot, "c", "hi").await.unwrap_err();
    assert!(e.contains("switched off in the chat"), "{e}");
    // It is the chat's choice, not the binding's.
    f.says("c", "/unbind", true).await;
    f.talking(&bot, "c", true).await;
    assert_eq!(f.proactive(&bot).await["chats"][0]["muted"], true);
    f.says("c", "/proactive on", true).await;
    f.decides(&bot, "c", "hi again").await.unwrap();

    f.says("g", "/proactive", false).await;
    assert!(last().await.contains("only write first in direct chats"));
}

#[tokio::test]
async fn settings_are_checked() {
    let f = Fixture::new("proactive-settings").await;
    let bot = f.bot(json!({ "timezone": " Asia/Tokyo " })).await;
    let path = format!("/bots/{bot}/proactive");
    for bad in [
        json!({ "timezone": "Mars" }),
        json!({ "quiet_hours": "late" }),
        json!({ "daily_limit": 0 }),
        json!({ "nope": 1 }),
    ] {
        let r = f.s.send("PUT", &path, Some(bad.clone())).await;
        assert_eq!(r.status(), 400, "{bad}");
    }
    let v = f.proactive(&bot).await;
    assert_eq!(v["settings"]["timezone"], "Asia/Tokyo");
    assert_eq!(
        (&v["configured"], &v["settings"]["enabled"]),
        (&json!(true), &json!(true))
    );
    let plain = json!({ "name": "plain", "provider_id": "mock" });
    let plain = f.s.ok("POST", "/presets", Some(plain)).await;
    let path = format!("/bots/{}/proactive", plain["id"].as_str().unwrap());
    assert_eq!(f.s.send("GET", &path, None).await.status(), 400);
}

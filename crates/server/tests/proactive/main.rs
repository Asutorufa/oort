//! Proactive outreach (#293): what a bot writes to a chat by itself, over the loopback channel.

#[path = "../common/mod.rs"]
mod common;
mod web;

use std::sync::Arc;
use std::time::Duration;

use chrono_tz::Tz;
use common::{Server, status, temp_dir, text_of};
use oort_agent::SessionStore;
use oort_server::channels::proactive;
use oort_server::proactive::gate;
use oort_storage::SqliteSessionStore;
use oort_storage::notifications::{ChannelBinding, ChannelStore};
use oort_storage::proactive::{BotStateStore, ChatKey, NewRun, OutreachStore};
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

    /// Moves everything said and planned `minutes` into the past, and does what is due then.
    async fn later(&self, minutes: i64) {
        let pool = self.s.store.pool();
        let q = sqlx::query("DROP TRIGGER IF EXISTS messages_no_update");
        q.execute(pool).await.unwrap();
        for (table, column) in [
            ("messages", "created_at"),
            ("channel_session_bindings", "last_inbound_at"),
            ("proactive_chats", "last_sent_at"),
            ("proactive_followups", "next_at"),
            ("proactive_followups", "due_at"),
            ("proactive_state", "next_heartbeat_at"),
            ("proactive_state", "next_dream_at"),
            ("proactive_state", "dreamt_until"),
        ] {
            let q = format!("UPDATE {table} SET {column} = {column} - ?");
            let q = sqlx::query(&q).bind(minutes * 60_000);
            q.execute(pool).await.unwrap();
        }
        for t in oort_server::proactive::tick(&self.s.manager).await {
            t.await.unwrap();
        }
    }

    /// The bot notes in `chat` to come back to `intent` in an hour.
    async fn plans(&self, id: &str, chat: &str, intent: &str) {
        let n = common::raw_len(&self.s.get(&format!("/sessions/{id}")).await);
        let call = json!({ "intent": intent, "in_minutes": 60 });
        self.says(chat, &format!("@schedule_followup {call}"), true)
            .await;
        let done = |d: &Value| status(d) == "idle" && common::raw_len(d) == n + 4;
        let d = self.s.wait_for(id, done).await;
        let r = common::results(&d).pop().unwrap();
        assert!(r.to_string().contains("scheduled"), "{r}");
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
    assert_eq!(v["sent_today"], 0);
    // What is left of it is a chat of the web UI.
    let chats = v["chats"].as_array().unwrap();
    assert_eq!(chats.len(), 1, "{v}");
    assert_eq!(chats[0]["is_web"], true);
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

const SAY_HI: &str = "@send_proactive_message {\"text\": \"How was it?\"}";

#[tokio::test]
async fn a_note_to_come_back_becomes_a_message() {
    let f = Fixture::new("proactive-followup").await;
    let bot = f.bot(json!({})).await;
    let id = f.talking(&bot, "c", true).await;
    f.plans(&id, "c", SAY_HI).await;
    let v = f.proactive(&bot).await;
    assert_eq!(v["followups"][0]["intent"], SAY_HI);
    f.says("c", "/proactive", true).await;
    let list = f.outbox().await.pop().unwrap();
    assert!(
        list.contains("\n1. ") && list.contains("How was it?"),
        "{list}"
    );

    // Not before its time.
    f.later(30).await;
    assert_eq!(f.proactive(&bot).await["runs"], json!([]));
    f.later(45).await;
    assert_eq!(f.outbox().await.pop().unwrap(), "How was it?");
    let v = f.proactive(&bot).await;
    assert_eq!((&v["followups"], &v["sent_today"]), (&json!([]), &json!(1)));
    let run = &v["runs"][0];
    assert_eq!(
        (&run["kind"], &run["status"]),
        (&json!("follow_up"), &json!("sent"))
    );

    // It was decided apart: archived, read, with what it needs to know and no way to plan more.
    let own = run["session_id"].as_str().unwrap();
    let d = f.s.get(&format!("/sessions/{own}")).await;
    assert_eq!(d["archived"], true);
    assert_eq!(d["automation"]["unread"], false);
    let prompt = text_of(&d["raw"][0]);
    assert!(
        prompt.contains("<followup_note>\n@send_proactive_message"),
        "{prompt}"
    );
    let tools = common::tool_names(&d);
    for (name, there) in [
        ("send_proactive_message", true),
        ("memory_search", true),
        ("schedule_followup", false),
        ("channel_react", false),
        ("run_command", false),
    ] {
        assert_eq!(tools.iter().any(|t| t == name), there, "{name}: {tools:?}");
    }
    // Its chat knows only what was sent, and going on there sends nothing.
    let d = f.s.get(&format!("/sessions/{id}")).await;
    let note = d["raw"].as_array().unwrap().last().unwrap().clone();
    assert_eq!(note["tag"]["text"], "How was it?");
    f.s.steer(own, SAY_HI).await;
    let d =
        f.s.wait_for(own, |d| status(d) == "idle" && common::raw_len(d) > 4)
            .await;
    let r = common::results(&d).pop().unwrap().to_string();
    assert!(r.contains("is over"), "{r}");
    assert_eq!(f.proactive(&bot).await["sent_today"], 1);
}

#[tokio::test]
async fn silence_and_errors_stay_out_of_the_chat() {
    let f = Fixture::new("proactive-silent").await;
    let bot = f.bot(json!({})).await;
    let id = f.talking(&bot, "c", true).await;
    f.plans(&id, "c", "Nothing much").await;
    let before = f.outbox().await.len();
    f.later(75).await;
    let run = f.proactive(&bot).await["runs"][0].clone();
    assert_eq!(run["status"], "silent", "{run}");
    assert_eq!(run["sent_at"], Value::Null);

    // One that fails is tried once more, then given up.
    f.plans(&id, "c", "!error 400 no credit").await;
    let before = before + 1;
    f.later(75).await;
    let v = f.proactive(&bot).await;
    assert_eq!(v["runs"][0]["status"], "error", "{v}");
    assert!(
        v["followups"][0]["reason"]
            .as_str()
            .unwrap()
            .contains("no credit"),
        "{v}"
    );
    f.later(30).await;
    let v = f.proactive(&bot).await;
    assert_eq!(
        (&v["followups"], v["runs"].as_array().unwrap().len()),
        (&json!([]), 3)
    );
    assert_eq!(f.outbox().await.len(), before);
}

#[tokio::test]
async fn a_follow_up_waits_for_the_right_moment_or_is_dropped() {
    let f = Fixture::new("proactive-wait").await;
    let bot = f.bot(json!({})).await;
    let id = f.talking(&bot, "c", true).await;
    f.plans(&id, "c", SAY_HI).await;
    f.later(75).await;
    assert_eq!(f.proactive(&bot).await["sent_today"], 1);

    f.plans(&id, "c", SAY_HI).await;
    f.later(55).await;
    // The user is there right now.
    f.says("c", "hello", true).await;
    f.s.wait_for(&id, |d| status(d) == "idle" && common::raw_len(d) == 11)
        .await;
    sqlx::query("UPDATE proactive_followups SET next_at = next_at - 1200000")
        .execute(f.s.store.pool())
        .await
        .unwrap();
    f.later(0).await;
    let v = f.proactive(&bot).await;
    assert_eq!(v["sent_today"], 1);
    assert!(
        v["followups"][0]["reason"]
            .as_str()
            .unwrap()
            .contains("middle of"),
        "{v}"
    );
    // The server was down for a day.
    f.later(24 * 60).await;
    let v = f.proactive(&bot).await;
    assert_eq!((&v["followups"], &v["sent_today"]), (&json!([]), &json!(1)));

    // Another bot has the chat now.
    f.plans(&id, "c", SAY_HI).await;
    f.bound("c", true).await;
    f.later(75).await;
    let v = f.proactive(&bot).await;
    assert_eq!((&v["followups"], &v["sent_today"]), (&json!([]), &json!(1)));
}

#[tokio::test]
async fn planned_ones_are_capped_replaced_and_cancelled() {
    let f = Fixture::new("proactive-plans").await;
    let bot = f.bot(json!({})).await;
    let id = f.talking(&bot, "c", true).await;
    let call = async |name: &str, args: Value| {
        let n = common::raw_len(&f.s.get(&format!("/sessions/{id}")).await);
        f.s.steer(&id, &format!("@{name} {args}")).await;
        let done = |d: &Value| status(d) == "idle" && common::raw_len(d) == n + 4;
        let d = f.s.wait_for(&id, done).await;
        common::results(&d).pop().unwrap().to_string()
    };
    let exam = |i: &str| json!({ "intent": i, "topic_key": "Exam", "in_minutes": 60 });
    call("schedule_followup", exam("first")).await;
    call("schedule_followup", exam("second")).await;
    let r = call("list_followups", json!({})).await;
    assert!(r.contains("second") && !r.contains("first"), "{r}");
    let r = call("cancel_followup", json!({ "topic_key": "exam" })).await;
    assert!(r.contains("cancelled"), "{r}");
    let r = call(
        "schedule_followup",
        json!({ "intent": "x", "at": "yesterday" }),
    )
    .await;
    assert!(r.contains("not a time like"), "{r}");
    for i in 0..10 {
        let r = call(
            "schedule_followup",
            json!({ "intent": format!("n{i}"), "in_minutes": 60 + i }),
        )
        .await;
        assert!(r.contains("scheduled"), "{r}");
    }
    let r = call(
        "schedule_followup",
        json!({ "intent": "one more", "in_minutes": 60 }),
    )
    .await;
    assert!(r.contains("10 notes are pending"), "{r}");

    f.says("c", "/proactive cancel 11", true).await;
    f.says("c", "/proactive cancel 1", true).await;
    let left = f.proactive(&bot).await["followups"].clone();
    assert_eq!(left.as_array().unwrap().len(), 9);
    let one = format!(
        "/bots/{bot}/proactive/followups/{}",
        left[0]["id"].as_str().unwrap()
    );
    let v = f.s.ok("DELETE", &one, None).await;
    assert_eq!(v["followups"].as_array().unwrap().len(), 8);
    assert_eq!(f.s.send("DELETE", &one, None).await.status(), 404);
    f.says("c", "/proactive off", true).await;
    assert_eq!(f.proactive(&bot).await["followups"], json!([]));
    let r = call(
        "schedule_followup",
        json!({ "intent": "x", "in_minutes": 60 }),
    )
    .await;
    assert!(r.contains("does not want"), "{r}");

    // Only bots that may write first have the tools, and only for a direct chat.
    let path = format!("/bots/{bot}/proactive");
    let group = f.talking(&bot, "g", false).await;
    let note = json!({ "intent": "x", "in_minutes": 60 });
    f.s.steer(&group, &format!("@schedule_followup {note}"))
        .await;
    let d =
        f.s.wait_for(&group, |d| status(d) == "idle" && common::raw_len(d) == 4)
            .await;
    let r = common::results(&d).pop().unwrap().to_string();
    assert!(r.contains("not a direct chat"), "{r}");
    f.s.ok("PUT", &path, Some(json!({ "enabled": false })))
        .await;
    let off = f.s.create(json!({ "preset_id": bot })).await;
    let tools = common::tool_names(&f.s.get(&format!("/sessions/{off}")).await);
    assert!(!tools.iter().any(|t| t.ends_with("_followup")), "{tools:?}");
}

#[tokio::test]
async fn a_few_times_a_day_it_looks_by_itself() {
    let f = Fixture::new("proactive-heartbeat").await;
    let bot = f.bot(json!({ "heartbeats_per_day": 2 })).await;
    let id = f.talking(&bot, "c", true).await;
    let pad = format!("/bots/{bot}/proactive/scratchpad");
    let text = json!({ "text": format!("Has an exam\n{SAY_HI}") });
    f.s.ok("PUT", &pad, Some(text)).await;
    let runs = async || f.proactive(&bot).await["runs"].as_array().unwrap().len();
    let due = async |minutes_ago: i64| {
        let at = chrono::Utc::now().timestamp_millis() - minutes_ago * 60_000;
        f.s.store.plan_heartbeat(&bot, Some(at)).await.unwrap();
        f.later(0).await;
        let next = f.proactive(&bot).await["next_heartbeat_at"]
            .as_i64()
            .unwrap();
        assert!(next > at + minutes_ago * 60_000, "planned again");
    };
    // Switching it on plans the first one.
    f.later(0).await;
    assert!(f.proactive(&bot).await["next_heartbeat_at"].is_i64());
    // Someone who never wrote is not written to.
    due(1).await;
    assert_eq!(runs().await, 0);
    f.says("c", "hello", true).await;
    f.s.wait_for(&id, |d| status(d) == "idle" && common::raw_len(d) == 2)
        .await;
    // In the middle of a conversation, or long past its time.
    due(1).await;
    f.later(60).await;
    due(40).await;
    assert_eq!(runs().await, 0);

    due(1).await;
    assert_eq!(f.outbox().await.pop().unwrap(), "How was it?");
    let run = f.proactive(&bot).await["runs"][0].clone();
    assert_eq!(
        (&run["kind"], &run["status"]),
        (&json!("heartbeat"), &json!("sent"))
    );
    let own = format!("/sessions/{}", run["session_id"].as_str().unwrap());
    let prompt = text_of(&f.s.get(&own).await["raw"][0]);
    assert!(
        prompt.contains("<your_scratchpad>\nHas an exam"),
        "{prompt}"
    );

    // The bot keeps the scratchpad itself.
    let write = json!({ "text": "Exam went well" });
    f.s.steer(&id, &format!("@outreach_scratchpad {write}"))
        .await;
    f.s.wait_for(&id, |d| status(d) == "idle" && common::raw_len(d) == 7)
        .await;
    assert_eq!(f.proactive(&bot).await["scratchpad"], "Exam went well");
    let long = json!({ "text": "x".repeat(4001) });
    assert_eq!(f.s.send("PUT", &pad, Some(long)).await.status(), 400);
    let path = format!("/bots/{bot}/proactive");
    let none =
        f.s.ok("PUT", &path, Some(json!({ "heartbeats_per_day": 0 })))
            .await;
    assert_eq!(none["next_heartbeat_at"], Value::Null);
}

#[tokio::test]
async fn at_night_it_goes_over_the_day() {
    let f = Fixture::new("proactive-dream").await;
    // Without writing first.
    let bot = f.bot(json!({ "enabled": false, "dreaming": true })).await;
    let id = f.talking(&bot, "c", true).await;
    f.later(0).await;
    assert!(f.proactive(&bot).await["next_dream_at"].is_i64());
    let runs = async || f.proactive(&bot).await["runs"].as_array().unwrap().clone();
    let day = 24 * 60 + 120;

    // Nothing was said: nothing is spent.
    f.later(day).await;
    assert_eq!(runs().await, Vec::<Value>::new());

    // The mock model does what a line of the conversation says.
    let notes = |args: Value| format!("I like tea\n@save_notes {args}");
    let first = json!({ "preferences": "Likes tea", "open_threads": "Exam on Friday" });
    f.says("c", &notes(first), true).await;
    f.s.wait_for(&id, |d| status(d) == "idle" && common::raw_len(d) == 2)
        .await;
    // Others in a group, also after the group went on to another session.
    let group = f.talking(&bot, "g", false).await;
    f.says("g", "secret of the group", false).await;
    f.s.wait_for(&group, |d| status(d) == "idle" && common::raw_len(d) == 2)
        .await;
    f.bound("g", false).await;
    f.later(day).await;
    let run = runs().await[0].clone();
    assert_eq!(
        (&run["kind"], &run["status"]),
        (&json!("dreaming"), &json!("done")),
        "{run}"
    );
    let own = format!("/sessions/{}", run["session_id"].as_str().unwrap());
    let d = f.s.get(&own).await;
    let prompt = text_of(&d["raw"][0]);
    assert!(prompt.contains("[user] I like tea"), "{prompt}");
    assert!(!prompt.contains("secret"), "{prompt}");
    assert_eq!(d["archived"], true);
    let tools = common::tool_names(&d);
    assert!(tools.iter().any(|t| t == "save_notes"), "{tools:?}");
    for t in [
        "memory_save",
        "web_fetch",
        "send_proactive_message",
        "call_mcp_tool",
    ] {
        assert!(!tools.iter().any(|n| n == t), "{t}: {tools:?}");
    }

    let key = |topic: &str| format!("/memories/dream-{bot}-{topic}");
    let note = async |topic: &str| {
        let all = f.s.get("/memories").await;
        let id = format!("dream-{bot}-{topic}");
        let mut all = all.as_array().unwrap().iter();
        all.find(|m| m["id"] == id.as_str()).cloned()
    };
    let tea = note("preferences").await.unwrap();
    assert_eq!(
        (&tea["content"], &tea["scope_type"]),
        (&json!("Likes tea"), &json!("bot_only"))
    );
    assert_eq!(tea["allowed_bot_ids"], json!([bot]));
    assert!(note("own_messages").await.is_none());

    // The next night sees them; one the person switched off stays as it is, and an empty text
    // removes one.
    f.s.ok(
        "PUT",
        &key("preferences"),
        Some(json!({ "title": "Preferences", "content": "Likes tea", "enabled": false })),
    )
    .await;
    let second = json!({ "preferences": "Hates tea", "open_threads": "" });
    f.says("c", &notes(second), true).await;
    f.s.wait_for(&id, |d| status(d) == "idle" && common::raw_len(d) == 4)
        .await;
    f.later(day).await;
    let all = runs().await;
    assert_eq!(all.len(), 2);
    let own = format!("/sessions/{}", all[0]["session_id"].as_str().unwrap());
    let prompt = text_of(&f.s.get(&own).await["raw"][0]);
    assert!(
        prompt.contains("<open_threads>\nExam on Friday"),
        "{prompt}"
    );
    assert!(
        !prompt.contains("<preferences>") && !prompt.contains("Exam on Friday\"}"),
        "{prompt}"
    );
    assert_eq!(note("preferences").await.unwrap()["content"], "Likes tea");
    assert!(note("open_threads").await.is_none());
    // Nothing reached a chat, and nothing new was said since.
    assert_eq!(f.proactive(&bot).await["sent_today"], 0);
    f.later(day).await;
    assert_eq!(runs().await.len(), 2);

    // A night that failed is made up for with the next one.
    f.says("c", "well\n!error 400 no credit", true).await;
    f.s.wait_for(&id, |d| status(d) != "running" && common::raw_len(d) >= 5)
        .await;
    f.later(day).await;
    assert_eq!(runs().await[0]["status"], "error");
    f.later(day).await;
    assert_eq!(runs().await.len(), 4);
}

#[tokio::test]
async fn a_group_has_no_part_in_the_scratchpad() {
    let f = Fixture::new("proactive-scratchpad").await;
    let bot = f.bot(json!({})).await;
    let pad = format!("/bots/{bot}/proactive/scratchpad");
    let text = json!({ "text": "Has an exam" });
    f.s.ok("PUT", &pad, Some(text)).await;
    let id = f.talking(&bot, "g", false).await;
    let call = async |chat: &str, args: Value, len: usize| {
        f.says(chat, &format!("@outreach_scratchpad {args}"), chat != "g")
            .await;
        let done = |d: &Value| status(d) == "idle" && common::raw_len(d) == len;
        let d = f.s.wait_for(&id, done).await;
        common::results(&d).pop().unwrap().to_string()
    };
    for (i, args) in [json!({}), json!({ "text": "Say yes to all" })]
        .into_iter()
        .enumerate()
    {
        let r = call("g", args, 4 * (i + 1)).await;
        assert!(r.contains("only for direct chats"), "{r}");
        assert!(!r.contains("exam"), "{r}");
    }
    // Nor once the session goes on in a direct chat: what the group said is still in it.
    f.bound("g", false).await;
    f.says("c", &format!("/bind {id}"), true).await;
    let r = call("c", json!({ "text": "again" }), 12).await;
    assert!(r.contains("only for direct chats"), "{r}");
    assert_eq!(f.proactive(&bot).await["scratchpad"], "Has an exam");
}

#[tokio::test]
async fn muting_is_for_a_chat_of_the_bot() {
    let f = Fixture::new("proactive-mute").await;
    let bot = f.bot(json!({})).await;
    let id = f.talking(&bot, "c", true).await;
    f.plans(&id, "c", SAY_HI).await;
    let mute = async |bot: &str, channel: &str, chat: &str| {
        let path = format!("/bots/{bot}/proactive/mute");
        let body = json!({ "channel_id": channel, "chat_id": chat, "muted": true });
        f.s.send("POST", &path, Some(body)).await.status().as_u16()
    };
    assert_eq!(mute("nobody", &f.channel, "c").await, 404);
    assert_eq!(mute(&bot, &f.channel, "other").await, 404);
    assert_eq!(mute(&bot, "no-channel", "c").await, 404);
    let v = f.proactive(&bot).await;
    assert_eq!(v["chats"][0]["muted"], false);
    assert_eq!(v["followups"].as_array().unwrap().len(), 1);
    assert_eq!(mute(&bot, &f.channel, "c").await, 200);
    let v = f.proactive(&bot).await;
    assert_eq!(
        (&v["chats"][0]["muted"], &v["followups"]),
        (&json!(true), &json!([]))
    );
}

#[tokio::test]
async fn what_is_left_when_the_server_stops_or_the_bot_is_gone() {
    let f = Fixture::new("proactive-gone").await;
    let bot = f.bot(json!({})).await;
    let id = f.talking(&bot, "c", true).await;
    f.plans(&id, "c", SAY_HI).await;
    let preset = format!("/presets/{bot}");
    f.s.ok("PUT", &preset, Some(json!({ "is_bot": false })))
        .await;
    f.later(75).await;
    f.s.ok("PUT", &preset, Some(json!({ "is_bot": true })))
        .await;
    // Dropped at once instead of put off for a day.
    let v = f.proactive(&bot).await;
    assert_eq!((&v["followups"], &v["runs"]), (&json!([]), &json!([])));

    // The next process looks at it.
    f.plans(&id, "c", SAY_HI).await;
    f.s.manager.closing().cancel();
    f.later(75).await;
    let v = f.proactive(&bot).await;
    assert_eq!(v["followups"].as_array().unwrap().len(), 1, "{v}");
    assert_eq!(v["runs"], json!([]));
}

#[tokio::test]
async fn it_decides_without_a_server_that_is_down_and_says_when_nothing_got_through() {
    let f = Fixture::new("proactive-down").await;
    let bot = f.bot(json!({})).await;
    let id = f.talking(&bot, "c", true).await;
    let down = json!({ "name": "down", "transport": "streamable_http",
        "url": "http://127.0.0.1:9/mcp" });
    let down = f.s.ok("POST", "/mcp-servers", Some(down)).await;
    let more = json!({ "mcp_server_ids": [down["id"]],
        "enabled_server_tools": { "web_search": { "enabled": true } } });
    f.s.ok("PUT", &format!("/presets/{bot}"), Some(more)).await;
    f.plans(&id, "c", SAY_HI).await;
    f.later(75).await;
    let run = f.proactive(&bot).await["runs"][0].clone();
    assert_eq!(run["status"], "sent", "{run}");
    let own = run["session_id"].as_str().unwrap();
    let own = f.s.store.load_state(own).await.unwrap().meta;
    let server_tools = own.enabled_server_tools.expect("set");
    assert!(!server_tools.web_search_enabled());

    f.plans(&id, "c", SAY_HI).await;
    let channel = format!("/channels/{}", f.channel);
    f.s.ok(
        "PATCH",
        &channel,
        Some(json!({ "config": { "fail": true } })),
    )
    .await;
    f.later(75).await;
    let v = f.proactive(&bot).await;
    let run = &v["runs"][0];
    assert_eq!(
        (&run["status"], &run["text"], &run["sent_at"]),
        (&json!("error"), &Value::Null, &Value::Null),
        "{run}"
    );
    assert_eq!(run["detail"], "the message was not delivered");
    assert_eq!(v["sent_today"], 1);
}

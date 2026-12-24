//! The same in chats of the web UI, and the chat chosen for the looks.

use super::*;

impl Fixture {
    /// A session with the bot, where the user said hello an hour ago.
    async fn web_chat(&self, bot: &str, title: &str) -> String {
        let new = json!({ "preset_id": bot, "title": title });
        let id = self.s.create(new).await;
        self.tells(&id, "hello", 2).await;
        self.later(60).await;
        id
    }

    /// Says `text` in the web UI and waits for `more` messages.
    async fn tells(&self, id: &str, text: &str, more: usize) -> Value {
        let n = common::raw_len(&self.s.get(&format!("/sessions/{id}")).await);
        self.s.steer(id, text).await;
        let done = |d: &Value| status(d) == "idle" && common::raw_len(d) == n + more;
        self.s.wait_for(id, done).await
    }

    async fn last(&self, id: &str) -> Value {
        let d = self.s.get(&format!("/sessions/{id}")).await;
        d["raw"].as_array().unwrap().last().unwrap().clone()
    }

    /// The inbox's notifications of messages a bot sent by itself.
    async fn told(&self) -> Vec<Value> {
        let all = self.s.get("/notifications").await["items"].clone();
        let mut all = all.as_array().unwrap().clone();
        all.retain(|n| n["event_type"] == "proactive_message");
        all
    }

    async fn chat(&self, bot: &str, chat_id: &str) -> Value {
        let v = self.proactive(bot).await;
        let mut chats = v["chats"].as_array().unwrap().iter();
        let found = chats.find(|c| c["chat_id"] == chat_id);
        found.unwrap_or(&Value::Null).clone()
    }

    async fn mute(&self, bot: &str, id: &str, muted: bool) {
        let path = format!("/bots/{bot}/proactive/mute");
        let body = json!({ "channel_id": "web", "chat_id": id, "muted": muted });
        self.s.ok("POST", &path, Some(body)).await;
    }

    async fn archive(&self, id: &str, archived: bool) {
        let path = format!("/sessions/{id}");
        let body = json!({ "archived": archived });
        self.s.ok("PATCH", &path, Some(body)).await;
    }
}

#[tokio::test]
async fn a_note_made_in_a_web_chat_comes_back_there() {
    let f = Fixture::new("proactive-web").await;
    // Tells everything, like a push service would.
    let sink = json!({ "kind": "loopback", "name": "Push", "mode": "notify_only" });
    let sink = f.s.ok("POST", "/channels", Some(sink)).await;
    let sink = format!("/channels/{}/outbox", sink["id"].as_str().unwrap());
    // Hears about every session, but is a chat with limits of its own.
    let all = json!({ "rules": { "scope": "all" }, "config": { "chat_id": "c" } });
    f.s.ok("PATCH", &format!("/channels/{}", f.channel), Some(all))
        .await;
    let bot = f.bot(json!({})).await;
    let id = f.web_chat(&bot, "Exams").await;
    let c = f.chat(&bot, &id).await;
    assert_eq!(
        (&c["channel_id"], &c["is_web"], &c["title"], &c["open"]),
        (&json!("web"), &json!(true), &json!("Exams"), &json!(true))
    );

    let note = json!({ "intent": SAY_HI, "in_minutes": 60 });
    let d = f.tells(&id, &format!("@schedule_followup {note}"), 4).await;
    let r = common::results(&d).pop().unwrap().to_string();
    assert!(r.contains("scheduled"), "{r}");
    let d = f.tells(&id, "@list_followups {}", 4).await;
    let r = common::results(&d).pop().unwrap().to_string();
    assert!(r.contains("How was it?"), "{r}");
    let v = f.proactive(&bot).await;
    assert_eq!(v["followups"][0]["channel_id"], "web");
    assert_eq!(v["followups"][0]["chat_id"], id.as_str());

    f.later(75).await;
    let v = f.proactive(&bot).await;
    assert_eq!((&v["followups"], &v["sent_today"]), (&json!([]), &json!(1)));
    assert_eq!(v["runs"][0]["status"], "sent", "{v}");
    let note = f.last(&id).await;
    assert_eq!(
        note["tag"],
        json!({ "source": "proactive_outreach", "text": "How was it?" })
    );
    assert_eq!(f.chat(&bot, &id).await["unanswered"], 1);

    let told = f.told().await;
    assert_eq!(told.len(), 1, "{told:?}");
    let n = &told[0];
    assert_eq!(
        (&n["title"], &n["body"], &n["is_read"]),
        (&json!("Mia"), &json!("How was it?"), &json!(false))
    );
    assert_eq!(n["session_id"], id.as_str());
    assert_eq!(n["payload"]["session_title"], "Exams");
    let mut pushed = Value::Null;
    for _ in 0..100 {
        pushed = f.s.get(&sink).await;
        if pushed.to_string().contains("How was it?") {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(pushed.to_string().contains("How was it?"), "{pushed}");
    assert!(!f.outbox().await.contains(&"How was it?".into()));

    // An answer resets the count.
    f.tells(&id, "fine", 2).await;
    assert_eq!(f.chat(&bot, &id).await["unanswered"], 0);
}

#[tokio::test]
async fn nothing_is_told_about_a_chat_someone_looks_at() {
    let f = Fixture::new("proactive-web-watched").await;
    let bot = f.bot(json!({})).await;
    let id = f.web_chat(&bot, "Open").await;
    f.s.manager
        .registry()
        .channels
        .set_focus("tab", Some(&id), true);
    let chat = f.s.store.web_chat(&id).await.unwrap().unwrap();
    proactive::send(&f.s.manager, &chat, "hi", Tz::UTC, async |_| Ok(()))
        .await
        .unwrap();
    assert_eq!(f.last(&id).await["tag"]["text"], "hi");
    assert!(f.told().await.is_empty());
}

#[tokio::test]
async fn a_web_chat_that_went_on_gets_nothing() {
    let f = Fixture::new("proactive-web-stale").await;
    let bot = f.bot(json!({})).await;
    let id = f.web_chat(&bot, "Stale").await;
    let chat = f.s.store.web_chat(&id).await.unwrap().unwrap();
    let run = NewRun {
        id: "r".into(),
        bot_id: bot.clone(),
        kind: "test",
        chat: ChatKey::from(&chat),
    };
    f.s.store.begin_outreach(&run).await.unwrap();
    let seen = gate::Seen::now(&f.s.manager, &chat).await.unwrap();
    // Between the last check and the writing.
    let e = proactive::send(&f.s.manager, &chat, "hi", Tz::UTC, async |_| {
        f.tells(&id, "one more thing", 2).await;
        Ok(())
    });
    let e = e.await.unwrap_err().to_string();
    assert!(e.contains("went on"), "{e}");
    // While it was deciding.
    f.later(60).await;
    let e = gate::send(&f.s.manager, &bot, "r", &chat, &seen, "hi").await;
    let e = e.unwrap_err().to_string();
    assert!(e.contains("went on"), "{e}");
    // Archived meanwhile.
    f.archive(&id, true).await;
    let seen = gate::Seen::now(&f.s.manager, &chat).await.unwrap();
    let e = gate::send(&f.s.manager, &bot, "r", &chat, &seen, "hi").await;
    let e = e.unwrap_err().to_string();
    assert!(e.contains("no longer"), "{e}");
    f.archive(&id, false).await;

    let v = f.proactive(&bot).await;
    assert_eq!(v["sent_today"], 0);
    assert_eq!(v["chats"][0]["last_sent_at"], Value::Null);
    assert!(f.told().await.is_empty());
    // The run may still send, once.
    let send = async || gate::send(&f.s.manager, &bot, "r", &chat, &seen, "hi").await;
    send().await.unwrap();
    assert!(send().await.is_err());
    assert_eq!(f.last(&id).await["tag"]["text"], "hi");
}

#[tokio::test]
async fn a_message_that_cannot_be_written_does_not_count() {
    let f = Fixture::new("proactive-web-refused").await;
    let bot = f.bot(json!({})).await;
    let id = f.web_chat(&bot, "Refused").await;
    let q = "CREATE TRIGGER refuse BEFORE INSERT ON message_tags \
             BEGIN SELECT RAISE(ABORT, 'full'); END";
    let note = json!({ "intent": SAY_HI, "in_minutes": 60 });
    f.tells(&id, &format!("@schedule_followup {note}"), 4).await;
    sqlx::query(q).execute(f.s.store.pool()).await.unwrap();
    f.later(75).await;
    let v = f.proactive(&bot).await;
    let run = &v["runs"][0];
    assert_eq!(
        (&run["status"], &run["sent_at"], &v["sent_today"]),
        (&json!("error"), &Value::Null, &json!(0)),
        "{v}"
    );
    assert!(f.last(&id).await["tag"].is_null());
    assert!(f.told().await.is_empty());
}

#[tokio::test]
async fn follow_ups_end_with_their_web_chat() {
    let f = Fixture::new("proactive-web-gone").await;
    let bot = f.bot(json!({})).await;
    let note = json!({ "intent": SAY_HI, "in_minutes": 60 });
    let note = format!("@schedule_followup {note}");
    let archived = f.web_chat(&bot, "Archived").await;
    let bound = f.web_chat(&bot, "Bound").await;
    let muted = f.web_chat(&bot, "Muted").await;
    for id in [&archived, &bound, &muted] {
        f.tells(id, &note, 4).await;
    }
    f.archive(&archived, true).await;
    f.says("c", &format!("/bind {bound}"), true).await;
    f.mute(&bot, &muted, true).await;
    let v = f.proactive(&bot).await;
    // Muting drops them at once; the bound session shows as the messaging-app chat only.
    assert_eq!(v["followups"].as_array().unwrap().len(), 2, "{v}");
    let chats = v["chats"].as_array().unwrap();
    assert_eq!(chats.len(), 2, "{v}");
    let of = |id: &str| {
        let mut all = chats.iter().filter(|c| c["session_id"] == id);
        (all.next().unwrap().clone(), all.count())
    };
    assert_eq!((&of(&bound).0["is_web"], of(&bound).1), (&json!(false), 0));
    assert_eq!(of(&muted).0["muted"], true);
    f.later(75).await;
    let v = f.proactive(&bot).await;
    assert_eq!((&v["followups"], &v["runs"]), (&json!([]), &json!([])));
}

#[tokio::test]
async fn private_chats_have_no_part_in_it() {
    let f = Fixture::new("proactive-web-private").await;
    let bot = f.bot(json!({})).await;
    let new = json!({ "preset_id": bot, "ephemeral": true });
    let id = f.s.create(new).await;
    let d = f.s.get(&format!("/sessions/{id}")).await;
    let tools = common::tool_names(&d);
    assert!(!tools.iter().any(|t| t.ends_with("_followup")), "{tools:?}");
    assert_eq!(f.proactive(&bot).await["chats"], json!([]));
    assert_eq!(f.s.store.web_chat(&id).await.unwrap(), None);
}

#[tokio::test]
async fn looks_go_to_the_chosen_chat_while_it_is_open() {
    let f = Fixture::new("proactive-web-pin").await;
    let limits = json!({ "heartbeats_per_day": 3, "daily_limit": 24, "max_unanswered": 20 });
    let bot = f.bot(limits).await;
    let path = format!("/bots/{bot}/proactive");
    let pad = json!({ "text": SAY_HI });
    f.s.ok("PUT", &format!("{path}/scratchpad"), Some(pad))
        .await;
    let chosen = f.web_chat(&bot, "Chosen").await;
    let web = f.web_chat(&bot, "Web").await;
    let im = f.talking(&bot, "c", true).await;
    f.says("c", "hello", true).await;
    f.s.wait_for(&im, |d| status(d) == "idle" && common::raw_len(d) == 2)
        .await;
    f.later(60).await;
    // Where the next look sends its message.
    let look = async || {
        let n = f.proactive(&bot).await["runs"].as_array().unwrap().len();
        let at = chrono::Utc::now().timestamp_millis() - 60_000;
        f.s.store.plan_heartbeat(&bot, Some(at)).await.unwrap();
        f.later(0).await;
        let v = f.proactive(&bot).await;
        assert_eq!(v["runs"].as_array().unwrap().len(), n + 1, "{v}");
        assert_eq!(v["runs"][0]["status"], "sent", "{v}");
        let run = f.s.store.list_outreach(&bot, 1).await.unwrap().remove(0);
        run.chat_id
    };
    let put = async |body: Value| f.s.send("PUT", &path, Some(body)).await.status().as_u16();
    let pin = |channel: &str, chat: &str| json!({ "heartbeat_channel_id": channel, "heartbeat_chat_id": chat });

    // None chosen: the one last heard from, wherever that is.
    assert_eq!(look().await, "c");
    f.tells(&web, "hello again", 2).await;
    f.later(60).await;
    assert_eq!(look().await, web);

    assert_eq!(put(pin("web", "nope")).await, 400);
    assert_eq!(put(pin("nope", &chosen)).await, 400);
    assert_eq!(put(json!({ "heartbeat_chat_id": chosen })).await, 400);
    assert_eq!(put(pin("web", &chosen)).await, 200);
    let v = f.proactive(&bot).await;
    assert_eq!(v["settings"]["heartbeat_chat_id"], chosen.as_str());
    assert_eq!(look().await, chosen);
    assert_eq!(f.last(&chosen).await["tag"]["text"], "How was it?");

    // Closed for a while: the default. It stays chosen, and other settings can be changed.
    f.mute(&bot, &chosen, true).await;
    assert_eq!(f.chat(&bot, &chosen).await["open"], false);
    assert_eq!(look().await, web);
    assert_eq!(put(json!({ "cooldown_secs": 0 })).await, 200);
    f.mute(&bot, &chosen, false).await;
    assert_eq!(look().await, chosen);
    f.archive(&chosen, true).await;
    assert_eq!(look().await, web);
    f.archive(&chosen, false).await;
    assert_eq!(look().await, chosen);

    // A messaging-app chat can be chosen, too, until it is switched off.
    assert_eq!(put(pin(&f.channel, "c")).await, 200);
    assert_eq!(look().await, "c");
    let channel = format!("/channels/{}", f.channel);
    f.s.ok("PATCH", &channel, Some(json!({ "enabled": false })))
        .await;
    assert_eq!(look().await, web);

    // Deleted, or none chosen any more.
    assert_eq!(put(pin("web", &chosen)).await, 200);
    f.s.send("DELETE", &format!("/sessions/{chosen}"), None)
        .await;
    assert_eq!(look().await, web);
    let v = f.proactive(&bot).await;
    assert_eq!(v["settings"]["heartbeat_chat_id"], Value::Null);
    assert_eq!(put(pin("web", &web)).await, 200);
    let none = json!({ "heartbeat_channel_id": null, "heartbeat_chat_id": null });
    assert_eq!(put(none).await, 200);
    let v = f.proactive(&bot).await;
    assert_eq!(v["settings"]["heartbeat_channel_id"], Value::Null);
}

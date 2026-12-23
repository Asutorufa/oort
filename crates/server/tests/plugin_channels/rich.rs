//! What a channel with every capability gets (#282): files, voice, signs of life, questions,
//! edits and deletions, webhooks and commands.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine;
use oort_storage::SqliteSessionStore;
use serde_json::{Value, json};

use super::common::{Server, results, status, temp_dir, text_of};
use super::until;

const MANIFEST: &str = r#"
[plugin]
id = "rich"
name = "Rich"
version = "0.1.0"

[[channels]]
kind = "rich"
command = "python3 channel.py"
media_timeout_secs = 30
capabilities = ["edit", "inbound", "attachments", "typing", "delete", "voice", "reactions", "webhook", "commands"]
"#;

struct Rich {
    s: Server,
    dir: PathBuf,
    /// Where the plugin runs, logs and reads.
    home: PathBuf,
    channel: String,
}

/// A server with the plugin on and one channel of it.
async fn rich(tag: &str, policy: Value) -> Rich {
    with_manifest(tag, policy, MANIFEST).await
}

async fn with_manifest(tag: &str, policy: Value, manifest: &str) -> Rich {
    let dir = temp_dir(tag);
    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let s = Server::start_with(store, &dir, vec![], |r| {
        r.with_plugin_dir(dir.join("plugins"))
    })
    .await;
    oort_server::channels::start(&s.manager);
    let home = dir.join("plugins/rich");
    std::fs::create_dir_all(&home).unwrap();
    std::fs::write(home.join("oort-plugin.toml"), manifest).unwrap();
    std::fs::write(home.join("channel.py"), include_str!("rich_channel.py")).unwrap();
    s.ok("POST", "/plugins/reload", None).await;
    let all = s.get("/plugins").await;
    let p = &all["plugins"][0];
    let digest = json!({ "digest": p["digest"] });
    s.ok("POST", "/plugins/rich/enable", Some(digest)).await;
    let mut chat_policy = json!({ "allowed_senders": ["u1"], "stream_mode": "off" });
    chat_policy
        .as_object_mut()
        .unwrap()
        .extend(policy.as_object().unwrap().clone());
    let body = json!({ "kind": "rich", "name": "Rich", "mode": "bidirectional",
        "chat_policy": chat_policy });
    let channel = s.ok("POST", "/channels", Some(body)).await["id"]
        .as_str()
        .unwrap()
        .to_string();
    let path = format!("/channels/{channel}");
    until(
        "healthy",
        async || s.get(&path).await,
        |v| v["health"] == "healthy",
    )
    .await;
    Rich {
        s,
        dir,
        home,
        channel,
    }
}

impl Rich {
    /// What Oort asked with `method` so far.
    fn asked(&self, method: &str) -> Vec<Value> {
        std::fs::read_to_string(self.home.join("log.ndjson"))
            .unwrap_or_default()
            .lines()
            .filter_map(|l| serde_json::from_str::<Value>(l).ok())
            .filter(|r| r["method"] == method)
            .collect()
    }

    async fn wait(&self, method: &str, done: impl Fn(&Value) -> bool) -> Value {
        let all = until(method, async || self.asked(method), |l| l.iter().any(&done)).await;
        all.into_iter().find(|r| done(r)).unwrap()
    }

    /// Waits for a message with `text` in it.
    async fn said(&self, text: &str) -> Value {
        self.wait("send", |r| {
            r["message"]["text"]
                .as_str()
                .is_some_and(|t| t.contains(text))
        })
        .await
    }

    fn event(&self, event: Value) {
        use std::io::Write;
        let mut f = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.home.join("inbox.ndjson"))
            .unwrap();
        writeln!(f, "{event}").unwrap();
    }

    /// A direct message with `extra` fields.
    fn message(&self, id: &str, text: &str, extra: Value) {
        let mut m = json!({ "type": "message", "sender_id": "u1", "chat_id": "c", "message_id": id,
            "text": text, "is_direct": true });
        m.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        self.event(m);
    }

    fn plan(&self, answers: Value) {
        std::fs::write(self.home.join("answers.json"), answers.to_string()).unwrap();
    }

    fn staging(&self) -> PathBuf {
        self.asked("init")[0]["staging_dir"]
            .as_str()
            .unwrap()
            .into()
    }

    /// A session bound to the chat.
    async fn bound(&self, config: Value) -> String {
        let mut body = json!({ "provider_id": "mock", "builtin_tools": false, "widgets": false });
        body.as_object_mut()
            .unwrap()
            .extend(config.as_object().unwrap().clone());
        let sid = self.s.create(body).await;
        self.message("bind", &format!("/bind {sid}"), json!({}));
        self.said(&format!("Bound to session {sid}")).await;
        sid
    }

    async fn detail(&self, sid: &str) -> Value {
        self.s.get(&format!("/sessions/{sid}")).await
    }

    /// Waits until a user message with `text` is in the history, and returns it.
    async fn told(&self, sid: &str, text: &str) -> Value {
        let find = |d: &Value| {
            let raw = d["raw"].as_array().unwrap();
            raw.iter()
                .find(|m| m["role"] == "user" && text_of(m).contains(text))
                .cloned()
        };
        let d = self.s.wait_for(sid, |d| find(d).is_some()).await;
        find(&d).unwrap()
    }

    async fn idle(&self, sid: &str) -> Value {
        self.s.wait_for(sid, |d| status(d) == "idle").await
    }
}

fn entries(dir: &Path) -> usize {
    std::fs::read_dir(dir).map_or(0, |d| d.count())
}

#[tokio::test]
async fn files_and_signs_of_life_go_both_ways() {
    let r = rich("rich-files", json!({})).await;
    let kinds = r.s.get("/channels/kinds").await;
    let kind = kinds
        .as_array()
        .unwrap()
        .iter()
        .find(|k| k["kind"] == "rich");
    let caps = &kind.unwrap()["capabilities"];
    for c in [
        "attachments",
        "typing",
        "delete",
        "voice",
        "reactions",
        "webhook",
        "commands",
    ] {
        assert_eq!(caps[c], true, "{c}");
    }
    let set = r.wait("set_commands", |_| true).await;
    let names = set["commands"].as_array().unwrap();
    assert!(names.iter().any(|c| c["name"] == "sessions"));

    std::fs::write(r.dir.join("report.txt"), "the report").unwrap();
    let sid = r
        .bound(json!({ "builtin_groups": ["workspace"], "workspace_root": r.dir }))
        .await;
    let staging = r.staging();
    assert!(staging.is_dir());

    // A file by path, one inline, one that is not the channel's to send; who sent it is told.
    std::fs::write(staging.join("in.txt"), "from the chat").unwrap();
    let inline = base64::engine::general_purpose::STANDARD.encode("inline");
    r.message(
        "f1",
        "look at these",
        json!({
            "sender_name": "Alice", "sender_username": "alice", "chat_title": "Team",
            "reply_to_text": "send me\nthe files",
            "attachments": [
                { "kind": "file", "mime": "text/plain", "filename": "in.txt", "path": staging.join("in.txt") },
                { "kind": "file", "mime": "text/plain", "data": inline, "caption": "the second" },
                { "kind": "file", "path": r.dir.join("report.txt") },
            ],
        }),
    );
    let refused = r.said("Not taken").await;
    assert!(refused.to_string().contains("outside"), "{refused}");
    let m = r.told(&sid, "look at these").await;
    assert_eq!(
        text_of(&m).trim(),
        "[From Alice (@alice) in \"Team\"]\n[In reply to: send me the files]\nlook at these\nthe second"
    );
    let parts = m["content"].as_array().unwrap();
    let files: Vec<_> = parts.iter().filter(|p| p["kind"] == "document").collect();
    assert_eq!(files.len(), 2, "{m}");
    assert_eq!(files[0]["filename"], "in.txt");
    assert!(!staging.join("in.txt").exists(), "taken over");
    assert!(
        r.dir.join("report.txt").exists(),
        "not the channel's to delete"
    );

    // Seen, then done.
    let on = |emoji: &'static str, remove: bool| {
        move |q: &Value| {
            q["emoji"] == emoji
                && q["remove"] == remove
                && q["target"]["platform_message_id"] == "f1"
        }
    };
    for (emoji, remove, status) in [
        ("👀", false, "seen"),
        ("👀", true, "seen"),
        ("✅", false, "done"),
    ] {
        assert_eq!(r.wait("react", on(emoji, remove)).await["status"], status);
    }
    let typing = r.wait("typing", |q| q["action"] == "typing").await;
    assert_eq!(typing["target"]["chat_id"], "c");

    // Files alone are a message too.
    std::fs::write(staging.join("b.txt"), "b").unwrap();
    r.idle(&sid).await;
    r.message(
        "f2",
        "",
        json!({ "attachments": [{ "kind": "file", "path": "b.txt" }] }),
    );
    r.s.wait_for(&sid, |d| d["raw"].to_string().contains("b.txt"))
        .await;
    r.idle(&sid).await;

    // What the model delivers follows the answer.
    r.message("f3", r#"@present_file {"path": "report.txt"}"#, json!({}));
    let sent = r
        .wait("send", |q| q["message"]["attachments"].is_array())
        .await;
    let a = &sent["message"]["attachments"][0];
    assert_eq!(
        (&a["kind"], &a["content"]),
        (&json!("file"), &json!("the report"))
    );
    assert_eq!(a["filename"], "report.txt");
    assert!(Path::new(a["path"].as_str().unwrap()).starts_with(&staging));
    r.wait("typing", |q| q["action"] == "upload_file").await;
    until("cleaned up", async || entries(&staging), |n| *n == 0).await;

    // The channel goes, and its folder with it.
    r.s.ok("DELETE", &format!("/channels/{}", r.channel), None)
        .await;
    assert!(!staging.exists());
}

#[tokio::test]
async fn long_answers_are_split_and_failures_heeded() {
    let r = rich("rich-retry", json!({})).await;
    let sid = r.bound(json!({})).await;
    let long = format!(
        "Code:\n```rust\n{}```\nThat is all.",
        "let answer = 42;\n".repeat(40)
    );
    r.message("l1", &long, json!({}));
    let last = r.said("offline mock model").await;
    let parts: Vec<Value> = r
        .asked("send")
        .into_iter()
        .filter(|q| q["message"]["format"] == "markdown")
        .collect();
    assert!(parts.len() > 2, "{}", parts.len());
    for p in &parts {
        let t = p["message"]["text"].as_str().unwrap();
        assert!(t.chars().count() <= 300, "{t}");
        assert_eq!(t.matches("```").count() % 2, 0, "{t}");
    }
    assert_eq!(parts.last().unwrap()["ref"], last["ref"], "in order");
    assert_eq!(parts[0]["message"]["target"]["reply_to_message_id"], "l1");
    r.idle(&sid).await;

    // Refused for good: once. Told to wait: again after that.
    let count = |text: &str| {
        let has = |q: &&Value| q["message"]["text"].to_string().contains(text);
        r.asked("send").iter().filter(has).count()
    };
    r.plan(json!({ "send": [{ "ok": false, "error": "blocked", "retryable": false }] }));
    r.message("l2", "never arrives", json!({}));
    r.said("never arrives").await;
    r.idle(&sid).await;
    r.plan(json!({ "send": [{ "ok": false, "error": "slow down", "retry_after_ms": 50 }] }));
    let start = std::time::Instant::now();
    r.message("l3", "arrives later", json!({}));
    until("again", async || count("arrives later"), |n| *n == 2).await;
    assert!(
        start.elapsed() < Duration::from_millis(950),
        "not the usual second"
    );
    tokio::time::sleep(Duration::from_millis(800)).await;
    assert_eq!(count("never arrives"), 1);
}

#[tokio::test]
async fn edits_deletions_and_reactions_become_notes() {
    let r = rich("rich-events", json!({ "ack_reactions": "off" })).await;
    let sid = r.bound(json!({})).await;
    r.message("e1", "first wording", json!({}));
    let answer = r.said("first wording").await;
    r.idle(&sid).await;
    let edit = |sender: &str, text: &str| {
        r.event(
            json!({ "type": "message_edited", "message_id": "e1", "chat_id": "c",
            "sender_id": sender, "text": text }),
        );
    };
    edit("stranger", "stranger's wording");
    edit("u1", "/stop");
    edit("u1", "second wording");
    r.told(
        &sid,
        "I edited my message \"first wording\". It now reads:]\nsecond wording",
    )
    .await;
    let d = r.idle(&sid).await;
    let turns = |d: &Value| {
        let raw = d["raw"].as_array().unwrap().clone();
        raw.iter().filter(|m| m["role"] == "assistant").count()
    };
    let before = turns(&d);

    // Notes do not start a turn.
    let react = |id: &Value, added: bool| {
        r.event(
            json!({ "type": "reaction", "sender_id": "u1", "chat_id": "c", "message_id": id,
            "emoji": "👍", "added": added }),
        );
    };
    react(&json!("unknown"), true);
    react(&answer["ref"], false);
    react(&answer["ref"], true);
    r.told(&sid, "[I reacted 👍 to your message \"You said")
        .await;
    r.event(json!({ "type": "message_deleted", "message_id": "e1", "chat_id": "c" }));
    r.told(&sid, "I deleted my message").await;
    let d = r.detail(&sid).await;
    assert_eq!((status(&d), turns(&d)), ("idle", before));
    assert_eq!(d["raw"].to_string().matches("I reacted").count(), 1);
    assert!(!d["raw"].to_string().contains("stranger"));
    assert!(r.asked("react").is_empty(), "switched off");
}

/// The result of a session's latest tool call, once there are `n` and the turn is over.
async fn outcome(r: &Rich, sid: &str, n: usize) -> Value {
    let over = |d: &Value| status(d) == "idle" && results(d).len() == n;
    results(&r.s.wait_for(sid, over).await).pop().unwrap()
}

/// #288: the model reacts itself, only in its own chat, and Oort's marks stay out of its way.
#[tokio::test]
async fn the_model_reacts_to_messages_of_its_chat() {
    let r = rich("rich-react", json!({})).await;
    let tools = json!({ "builtin_tools": true });
    let sid = r.bound(tools.clone()).await;
    let on = |id: &str| -> Vec<Value> {
        let all = r.asked("react").into_iter();
        all.filter(|q| q["target"]["platform_message_id"] == id)
            .map(|q| json!([q["emoji"], q["remove"], q["status"]]))
            .collect()
    };

    // The message that started the turn, not the one before (`bind`).
    r.message("r1", r#"@channel_react {"emoji": "🎉"}"#, json!({}));
    let out = outcome(&r, &sid, 1).await;
    assert_eq!(out["is_error"], false, "{out}");
    let said: Value = serde_json::from_str(out["content"].as_str().unwrap()).unwrap();
    assert_eq!(
        said,
        json!({ "status": "added", "emoji": "🎉", "message_id": "r1", "channel_id": r.channel })
    );

    // An earlier message by its id; the one that asked gets the usual marks.
    let call = r#"@channel_react {"emoji": "🎉", "message_id": "r1", "remove": true}"#;
    r.message("r2", call, json!({}));
    let out = outcome(&r, &sid, 2).await;
    assert_eq!(out["is_error"], false, "{out}");
    until("r2 marked", async || on("r2"), |l| l.len() == 3).await;
    assert_eq!(on("r2")[2], json!(["✅", false, "done"]));
    assert_eq!(
        on("r1"),
        [
            json!(["👀", false, "seen"]),
            json!(["👀", true, "seen"]),
            json!(["🎉", false, null]),
            json!(["🎉", true, null]),
        ],
        "no ✅ over the model's own"
    );

    // Refused by the platform: the model is told why, and the turn's mark comes after all.
    let refused = json!({ "ok": false, "error": "REACTION_INVALID" });
    r.plan(json!({ "react": [{ "ok": true }, { "ok": true }, refused] }));
    r.message("r3", r#"@channel_react {"emoji": "🦖"}"#, json!({}));
    let out = outcome(&r, &sid, 3).await;
    assert_eq!(out["is_error"], true, "{out}");
    assert!(out.to_string().contains("REACTION_INVALID"), "{out}");
    until(
        "r3 marked",
        async || on("r3"),
        |l| l.last() == Some(&json!(["✅", false, "done"])),
    )
    .await;

    // Nothing outside the session's own chats.
    let other =
        r.s.create(json!({ "provider_id": "mock", "builtin_tools": true, "widgets": false }))
            .await;
    r.s.steer(
        &other,
        r#"@channel_react {"emoji": "🎉", "message_id": "r1"}"#,
    )
    .await;
    let out = outcome(&r, &other, 1).await;
    assert!(out.to_string().contains("not bound to a chat"), "{out}");
    let before = on("r1").len();
    r.message("rebind", &format!("/bind {other}"), json!({}));
    r.said(&format!("Bound to session {other}")).await;
    for (n, (args, why)) in [
        (r#"{"emoji": "🎉"}"#, "no message was received"),
        (
            r#"{"emoji": "🎉", "message_id": "r1"}"#,
            "not a recent message",
        ),
        (
            r#"{"emoji": "🎉", "channel_id": "x"}"#,
            "not bound to a chat of channel",
        ),
    ]
    .into_iter()
    .enumerate()
    {
        r.s.steer(&other, &format!("@channel_react {args}")).await;
        let out = outcome(&r, &other, n + 2).await;
        assert_eq!(out["is_error"], true, "{out}");
        assert!(out.to_string().contains(why), "{out}");
    }
    assert_eq!(on("r1").len(), before);
}

#[tokio::test]
async fn a_channel_without_reactions_says_so_to_the_model() {
    let manifest = MANIFEST.replace("\"reactions\", ", "");
    let r = with_manifest("rich-no-react", json!({}), &manifest).await;
    let sid = r.bound(json!({ "builtin_tools": true })).await;
    r.message("n1", r#"@channel_react {"emoji": "🎉"}"#, json!({}));
    let out = outcome(&r, &sid, 1).await;
    assert_eq!(out["is_error"], true, "{out}");
    assert!(
        out.to_string().contains("does not support reactions"),
        "{out}"
    );

    // Paused: as good as not there.
    let path = format!("/channels/{}", r.channel);
    r.s.ok("PATCH", &path, Some(json!({ "enabled": false })))
        .await;
    r.s.steer(&sid, r#"@channel_react {"emoji": "🎉"}"#).await;
    let out = outcome(&r, &sid, 2).await;
    assert!(out.to_string().contains("switched off"), "{out}");
    assert!(r.asked("react").is_empty());
}

/// An OpenAI-style speech endpoint; returns its base URL and what it was asked to say.
async fn speech_server() -> (String, Arc<Mutex<Vec<Value>>>) {
    use axum::routing::post;
    let said = Arc::new(Mutex::new(vec![]));
    let log = said.clone();
    let app = axum::Router::new()
        .route(
            "/v1/audio/transcriptions",
            post(async || axum::Json(json!({ "text": "what is the weather" }))),
        )
        .route(
            "/v1/audio/speech",
            post(async move |axum::Json(b): axum::Json<Value>| {
                log.lock().unwrap().push(b);
                "mp3 bytes"
            }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}/v1", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await });
    (base, said)
}

#[tokio::test]
async fn voice_messages_are_read_and_answered_by_voice() {
    let r = rich("rich-voice", json!({ "voice_replies": "voice" })).await;
    let sid = r.bound(json!({})).await;
    let voice = |id: &str| {
        let data = base64::engine::general_purpose::STANDARD.encode(b"OggS\0\0\0\0\0\0\0\0");
        r.message(
            id,
            "",
            json!({ "attachments": [{ "kind": "voice", "mime": "audio/ogg", "duration_secs": 11.2,
                "data": data }] }),
        );
    };
    // Nothing is set up: the recording still arrives.
    voice("v1");
    let m = r
        .told(&sid, "[Voice message, 12 s; it could not be transcribed]")
        .await;
    assert_eq!(m["content"][0]["filename"], "voice.ogg");
    r.idle(&sid).await;

    let (base, said) = speech_server().await;
    let audio = json!({
        "voice": { "whisperProviderId": "__custom__", "whisperBaseUrl": base },
        "tts": { "providerId": "__custom__", "baseUrl": base, "voice": "nova" },
    });
    r.s.ok("PUT", "/audio/settings", Some(audio)).await;
    voice("v2");
    r.told(&sid, "[Voice message, 12 s] what is the weather")
        .await;
    let sent = r
        .wait("send", |q| q["message"]["attachments"].is_array())
        .await;
    let a = &sent["message"]["attachments"][0];
    assert_eq!(
        (&a["kind"], &a["content"]),
        (&json!("voice"), &json!("mp3 bytes"))
    );
    r.wait("typing", |q| q["action"] == "record_voice").await;
    assert_eq!(said.lock().unwrap()[0]["voice"], "nova");
    r.idle(&sid).await;
    // A typed message is answered in text only.
    r.message("v3", "typed", json!({}));
    r.said("typed").await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(said.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn webhooks_reach_the_plugin_only_while_it_takes_them() {
    let r = rich("rich-webhook", json!({})).await;
    let path = format!("/channels/{}", r.channel);
    let url = r.s.get(&path).await["webhook_url"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(url, format!("{}{path}/webhook", r.s.base));
    assert_eq!(r.asked("init")[0]["webhook_url"], url);
    let http = reqwest::Client::new();
    let post = |to: String, body: Vec<u8>| http.post(to).header("x-sig", "s1").body(body).send();
    let got = post(format!("{url}/events?a=1"), b"hi".to_vec())
        .await
        .unwrap();
    assert_eq!(got.status(), 202);
    assert_eq!(got.headers()["x-from"], "plugin");
    assert_eq!(got.text().await.unwrap(), "POST /events hi");
    let req = &r.asked("webhook")[0]["request"];
    assert_eq!(
        (&req["headers"]["x-sig"], &req["query"]["a"]),
        (&json!("s1"), &json!("1"))
    );
    let got = http.get(&url).send().await.unwrap();
    assert_eq!(got.text().await.unwrap(), "GET / ");

    let status = async |to: &str, body: Vec<u8>| post(to.into(), body).await.unwrap().status();
    assert_eq!(status(&url, vec![0; 3 * 1024 * 1024]).await, 413);
    r.plan(json!({ "webhook": [{ "ok": false, "error": "secret detail" }, { "ok": true, "status": 7 }] }));
    let failed = post(url.clone(), vec![]).await.unwrap();
    assert_eq!(failed.status(), 502);
    assert!(!failed.text().await.unwrap().contains("secret"));
    assert_eq!(status(&url, vec![]).await, 502);
    assert_eq!(status(&url.replace(&r.channel, "nope"), vec![]).await, 404);
    r.s.ok("PATCH", &path, Some(json!({ "enabled": false })))
        .await;
    assert_eq!(status(&url, vec![]).await, 404);
    let other = json!({ "kind": "loopback", "name": "L" });
    let other = r.s.ok("POST", "/channels", Some(other)).await;
    let other = url.replace(&r.channel, other["id"].as_str().unwrap());
    assert_eq!(status(&other, vec![]).await, 404);
}

#[tokio::test]
async fn questions_of_tools_are_answered_from_the_chat() {
    let r = rich("rich-ask", json!({})).await;
    std::fs::write(r.dir.join("ask.py"), include_str!("ask_mcp.py")).unwrap();
    let server = json!({ "name": "ask", "transport": "stdio", "command": "python3",
        "args": [r.dir.join("ask.py")] });
    let mcp = r.s.ok("POST", "/mcp-servers", Some(server)).await;
    let sid = r
        .bound(json!({ "mcp_server_ids": [mcp["id"]], "approval_policy": "auto_all" }))
        .await;
    let d = r.detail(&sid).await;
    let tools = super::common::tool_names(&d);
    let tool = tools.iter().find(|t| t.contains("ask")).unwrap();
    let ask = |id: &str, schema: Value| {
        r.message(
            id,
            &format!("@{tool} {}", json!({ "schema": schema })),
            json!({}),
        );
    };
    let one = |field: Value| json!({ "type": "object", "properties": { "x": field } });
    let card = async |n: usize| {
        let all = until(
            "a question",
            async || {
                let all = r.asked("send").into_iter();
                all.filter(|q| q["message"]["title"] == "A tool asks a question")
                    .collect::<Vec<_>>()
            },
            |l| l.len() == n,
        )
        .await;
        all[n - 1].clone()
    };
    let result = async |n: usize| {
        let d =
            r.s.wait_for(&sid, |d| status(d) == "idle" && results(d).len() == n)
                .await;
        results(&d)[n - 1]["content"].to_string()
    };
    let edited = async |card: &Value, how: &str| {
        r.wait("edit", |q| {
            q["target"]["platform_message_id"] == card["ref"]
                && q["message"]["text"]
                    .as_str()
                    .is_some_and(|t| t.contains(how))
        })
        .await
    };

    // A button.
    ask(
        "q1",
        one(json!({ "type": "string", "enum": ["red", "blue"] })),
    );
    let c = card(1).await;
    let buttons = c["message"]["actions"].as_array().unwrap();
    assert_eq!(buttons[1]["label"], "blue");
    let press = json!({ "type": "action", "sender_id": "u1", "chat_id": "c",
        "action_id": buttons[1]["id"] });
    r.event(press.clone());
    assert!(result(1).await.contains("blue"));
    edited(&c, "Answered by u1").await;
    r.event(press);

    // Text, as a reply to the card; what does not fit is said.
    ask("q2", one(json!({ "type": "integer" })));
    let c = card(2).await;
    let reply = json!({ "reply_to_message_id": c["ref"] });
    r.message("a1", "many", reply.clone());
    r.said("takes a number").await;
    r.message("a2", "7", reply);
    assert!(result(2).await.contains(r#"\"x\": 7"#));

    // A command, and a refusal.
    ask("q3", one(json!({ "type": "string" })));
    card(3).await;
    r.message("a3", "/answer free text", json!({}));
    assert!(result(3).await.contains("free text"));
    ask("q4", one(json!({ "type": "string" })));
    card(4).await;
    r.message("a4", "/deny", json!({}));
    assert!(result(4).await.contains("decline"));

    // Answered in Oort: the card and the inbox follow.
    ask("q5", one(json!({ "type": "boolean" })));
    let c = card(5).await;
    let open = |v: &Value| {
        let items = v["items"].as_array().unwrap().clone();
        items
            .into_iter()
            .find(|n| n["event_type"] == "elicitation_required" && n["resolved_at"].is_null())
    };
    let n = open(&r.s.get("/notifications").await).expect("in the inbox");
    let id = n["id"].as_str().unwrap();
    let body = json!({ "action": "accept", "content": { "x": true } });
    let to = format!("/sessions/{sid}/elicitations/{id}");
    assert!(
        r.s.send("POST", &to, Some(body))
            .await
            .status()
            .is_success()
    );
    edited(&c, "Settled in Oort").await;
    assert!(open(&r.s.get("/notifications").await).is_none());
}

#[tokio::test]
async fn commands_manage_sessions_and_approvals() {
    let r = rich("rich-commands", json!({})).await;
    let first = r
        .bound(
            json!({ "title": "First one", "builtin_groups": ["workspace"],
            "workspace_root": r.dir, "approval_policy": "auto_all" }),
        )
        .await;
    r.s.create(json!({ "provider_id": "mock", "title": "Second one" }))
        .await;
    let say = |text: &str| r.message("x", text, json!({}));
    say("/sessions");
    let list = r.said("Send /sessions <number>").await;
    let list = list["message"]["text"].as_str().unwrap().to_string();
    assert!(list.contains("← this chat"), "{list}");
    let nth = list.lines().position(|l| l.contains("Second one")).unwrap() + 1;
    say(&format!("/sessions {nth}"));
    r.said("(Second one)").await;
    say(&format!("/sessions@oort_bot {first}"));
    r.said("(First one)").await;

    // Two calls wait: which one has to be said.
    let run = |c: &str| format!("@run_command {}", json!({ "command": c, "sandbox": false }));
    say(&format!("{}\n{}", run("echo one"), run("echo two")));
    r.s.wait_for(&first, |d| {
        d["pending_approvals"]
            .as_array()
            .is_some_and(|p| p.len() == 2)
    })
    .await;
    say("/approve");
    r.said("Which one? Send /approve <number>.\n1. run_command: echo one")
        .await;
    say("/deny 2 not now");
    r.said("Denied: run_command").await;
    say("/approve");
    r.said("Approved: run_command").await;
    let d = r.idle(&first).await;
    let out = results(&d);
    assert!(out[0].to_string().contains("one"), "{out:?}");
    assert!(out[1].to_string().contains("not now"), "{out:?}");
    say("/approve");
    r.said("Nothing waits for approval").await;
    say("/usage");
    r.said("tokens in").await;
    say("/retry");
    r.said("Nothing failed").await;
    say("/compact");
    r.said("Compacting").await;

    // What the chat chose counts for its next session, and outlives this process.
    let project =
        r.s.ok("POST", "/projects", Some(json!({ "name": "Garden" })))
            .await;
    let preset = json!({ "name": "Gardener", "provider_id": "mock", "model": "mock-2",
        "system_prompt": "You garden." });
    r.s.ok("POST", "/presets", Some(preset)).await;
    say("/project garden");
    r.said("New sessions here use Garden").await;
    say("/preset gard");
    r.said("New sessions here use Gardener").await;
    say("/new plant a tree");
    let started = r.said("Started session").await;
    let text = started["message"]["text"].as_str().unwrap();
    let id = text.split_whitespace().nth(2).unwrap();
    let d = r.idle(id).await;
    assert!(d["system_prompt"].as_str().unwrap().contains("You garden."));
    assert_eq!(
        d["project_id"]
            .as_str()
            .or(d["lineage"]["project_id"].as_str()),
        project["id"].as_str(),
        "{d}"
    );
    say("/preset default");
    r.said("use the default").await;
}

/// A plugin from before #282 is asked nothing new, and nothing is lost on the chat.
#[tokio::test]
async fn a_plain_channel_is_asked_nothing_new() {
    let caps = MANIFEST.find("capabilities").unwrap();
    let plain = format!("{}capabilities = [\"inbound\"]\n", &MANIFEST[..caps]);
    let r = with_manifest("rich-plain", json!({ "voice_replies": "always" }), &plain).await;
    std::fs::write(r.dir.join("report.txt"), "the report").unwrap();
    let sid = r
        .bound(
            json!({ "builtin_groups": ["workspace"], "workspace_root": r.dir,
            "approval_policy": "auto_all" }),
        )
        .await;
    let init = &r.asked("init")[0];
    assert!(init.get("staging_dir").is_none() && init.get("webhook_url").is_none());
    let view = r.s.get(&format!("/channels/{}", r.channel)).await;
    assert!(view.get("webhook_url").is_none());
    let url = format!("{}/channels/{}/webhook", r.s.base, r.channel);
    assert_eq!(reqwest::get(url).await.unwrap().status(), 404);

    r.message("p1", r#"@present_file {"path": "report.txt"}"#, json!({}));
    r.idle(&sid).await;
    let call = json!({ "command": "echo hi", "sandbox": false });
    r.message("p2", &format!("@run_command {call}"), json!({}));
    let card = r.wait("send", |q| q["message"]["actions"].is_array()).await;
    let press = json!({ "type": "action", "sender_id": "u1", "chat_id": "c",
        "action_id": card["message"]["actions"][0]["id"] });
    r.event(press);
    r.idle(&sid).await;
    r.message("p3", "good bye", json!({}));
    r.said("good bye").await;
    r.idle(&sid).await;
    let log = std::fs::read_to_string(r.home.join("log.ndjson")).unwrap();
    for line in log.lines() {
        let q: Value = serde_json::from_str(line).unwrap();
        assert!(q["method"] == "init" || q["method"] == "send", "{q}");
        assert!(q["message"].get("attachments").is_none(), "{q}");
    }
}

use std::collections::BTreeMap;

use oort_agent::{
    AgentState, BotProfile, ConfigStore, FrozenToolset, Lineage, LocalToolExecutor, NewSession,
    PresetRecord, ProviderKind, ProviderRecord, SessionStore,
};

use super::*;
use crate::notifications::{ChannelStore, WEB_CHANNEL};

const DAY_MS: i64 = 86_400_000;

struct Fixture {
    s: SqliteSessionStore,
    chat: ChatKey,
}

impl Fixture {
    /// With the bot `b` and a chat of an existing channel.
    async fn new() -> Self {
        let s = SqliteSessionStore::in_memory().await.unwrap();
        let provider = ProviderRecord {
            id: "p".into(),
            name: "p".into(),
            kind: ProviderKind::OpenaiCompatible,
            vendor: Default::default(),
            catalog_id: None,
            base_url: None,
            api_key: None,
            default_model: "m".into(),
            extra_headers: BTreeMap::new(),
            default_server_tools: Default::default(),
            extra_body: None,
            is_enabled: true,
            auto_retry: Default::default(),
            defaults: Default::default(),
            created_at: 1,
            updated_at: 1,
        };
        s.create_provider(&provider).await.unwrap();
        s.create_preset(&bot()).await.unwrap();
        let channel = s.list_channels().await.unwrap().remove(0);
        let chat = ChatKey {
            channel_id: channel.id,
            chat_id: "c".into(),
            thread_id: String::new(),
        };
        Self { s, chat }
    }

    async fn run(&self, id: &str) {
        let run = NewRun {
            id: id.into(),
            bot_id: "b".into(),
            kind: "test",
            chat: self.chat.clone(),
        };
        self.s.begin_outreach(&run).await.unwrap();
    }

    async fn claim(&self, run: &str, unanswered: u32) -> bool {
        let claimed = self.s.claim_outreach(run, "hi", unanswered, 0, 100);
        claimed.await.unwrap()
    }

    async fn finish(&self, run: &str, status: &'static str) {
        let end = RunEnd {
            status,
            ..Default::default()
        };
        self.s.finish_outreach(run, &end).await.unwrap();
    }

    async fn state(&self) -> ChatState {
        self.s.chat_state("b", &self.chat).await.unwrap()
    }

    async fn runs(&self) -> Vec<ProactiveRun> {
        self.s.list_outreach("b", i64::MAX).await.unwrap()
    }

    async fn plan(&self, id: &str, topic: Option<&str>) {
        let f = NewFollowUp {
            id: id.into(),
            bot_id: "b".into(),
            chat: self.chat.clone(),
            session_id: self.session(None).await,
            intent: "ask".into(),
            topic_key: topic.map(str::to_string),
            due_at: 1,
        };
        assert!(self.s.add_followup(&f, 10).await.unwrap().is_some());
    }

    async fn followup(&self, id: &str) -> FollowUp {
        sqlx::query_as("SELECT * FROM proactive_followups WHERE id = ?")
            .bind(id)
            .fetch_one(self.s.pool())
            .await
            .unwrap()
    }

    /// With the message `hi`.
    async fn session(&self, forked_from: Option<&str>) -> String {
        self.session_with(serde_json::json!({}), forked_from).await
    }

    /// The same, with the bot.
    async fn talk(&self) -> String {
        self.session_with(serde_json::json!({ "memory": { "bot_id": "b" } }), None)
            .await
    }

    async fn session_with(&self, config: serde_json::Value, forked_from: Option<&str>) -> String {
        let tools = FrozenToolset::freeze(&LocalToolExecutor::new()).unwrap();
        let mut messages = vec![Message::user("hi")];
        if let Some(from) = forked_from {
            messages = (self.s.load_state(from).await.unwrap().state)
                .messages()
                .to_vec();
        }
        let state = AgentState::with_tools("sys", messages, &tools);
        let new = NewSession {
            id: None,
            title: "t".into(),
            title_source: Default::default(),
            provider: "mock".into(),
            model: "m".into(),
            config,
            approval_policy: Default::default(),
            lineage: Lineage {
                forked_from: forked_from.map(str::to_string),
                ..Default::default()
            },
            reasoning_effort: Default::default(),
            enabled_server_tools: None,
            session_mode: Default::default(),
        };
        self.s.create_session(new, &state).await.unwrap()
    }
}

fn bot() -> PresetRecord {
    PresetRecord {
        workspace_roots: Vec::new(),
        id: "b".into(),
        name: "b".into(),
        description: String::new(),
        provider_id: "p".into(),
        model: String::new(),
        system_prompt: String::new(),
        mcp_server_ids: vec![],
        builtin_tools: false,
        approval_policy: Default::default(),
        skill_ids: vec![],
        builtin_groups: vec![],
        workspace_root: None,
        reasoning_effort: Default::default(),
        visuals: Default::default(),
        enabled_server_tools: None,
        sticker_packs: None,
        session_mode: Default::default(),
        bot: BotProfile {
            is_bot: true,
            ..Default::default()
        },
        created_at: 1,
        updated_at: 1,
    }
}

#[tokio::test]
async fn the_right_to_send_is_taken_once_and_given_back() {
    let f = Fixture::new().await;
    f.run("a").await;
    assert!(f.claim("a", 1).await);
    assert!(!f.claim("a", 1).await, "once per run");
    let sent = f.state().await;
    assert_eq!(sent.unanswered, 1);
    f.finish("a", "error").await;
    assert_eq!(f.runs().await[0].status, "sent");

    // One that was not delivered leaves the chat as it was, and no text.
    f.run("b").await;
    assert!(f.claim("b", 2).await);
    f.s.release_outreach("b", &sent).await.unwrap();
    assert_eq!(f.state().await, sent);
    let b = f.runs().await.into_iter().find(|r| r.id == "b").unwrap();
    assert_eq!((b.sent_at, b.text, &*b.status), (None, None, "running"));

    // One that has ended sends nothing any more.
    f.finish("b", "cancelled").await;
    assert!(!f.claim("b", 2).await);
    assert_eq!(f.state().await, sent);
}

#[tokio::test]
async fn giving_back_leaves_a_later_message_alone() {
    let f = Fixture::new().await;
    f.run("a").await;
    let before = f.state().await;
    assert!(f.claim("a", 1).await);
    sqlx::query("UPDATE proactive_chats SET unanswered = 2, last_sent_at = last_sent_at + 1")
        .execute(f.s.pool())
        .await
        .unwrap();
    let later = f.state().await;
    f.s.release_outreach("a", &before).await.unwrap();
    assert_eq!(f.state().await, later);
}

#[tokio::test]
async fn only_old_ended_runs_are_pruned() {
    let f = Fixture::new().await;
    for i in 0..205 {
        f.run(&format!("r{i:03}")).await;
        if i != 0 {
            f.finish(&format!("r{i:03}"), "silent").await;
        }
    }
    assert_eq!(f.runs().await.len(), 205, "today's all count");
    sqlx::query("UPDATE proactive_runs SET started_at = started_at - ?")
        .bind(3 * DAY_MS)
        .execute(f.s.pool())
        .await
        .unwrap();
    f.run("new").await;
    let left = f.runs().await;
    // The newest 200, and the one still going on.
    assert_eq!(left.len(), 201);
    assert!(left.iter().any(|r| r.id == "r000"));
    assert!(!left.iter().any(|r| r.id == "r001"));
}

#[tokio::test]
async fn a_postponed_follow_up_gives_way_to_a_newer_plan() {
    let f = Fixture::new().await;
    f.plan("a", Some("exam")).await;
    assert!(f.s.start_followup("a").await.unwrap());
    f.s.postpone_followup("a", 5, "busy").await.unwrap();
    let a = f.followup("a").await;
    assert_eq!((&*a.status, a.next_at, a.attempts), ("pending", 5, 1));

    assert!(f.s.start_followup("a").await.unwrap());
    f.plan("b", Some("exam")).await;
    sqlx::query("UPDATE proactive_followups SET updated_at = 1")
        .execute(f.s.pool())
        .await
        .unwrap();
    f.s.postpone_followup("a", 9, "busy").await.unwrap();
    let a = f.followup("a").await;
    assert_eq!(
        (&*a.status, a.reason.as_deref()),
        ("cancelled", Some("replaced"))
    );
    assert!(a.updated_at > 1);
    assert_eq!(f.followup("b").await.status, "pending");
}

#[tokio::test]
async fn only_bots_are_due() {
    let f = Fixture::new().await;
    let on = ProactiveSettings {
        enabled: true,
        heartbeats_per_day: 1,
        dreaming: true,
        ..Default::default()
    };
    f.s.save_proactive_settings("b", &on).await.unwrap();
    assert_eq!(f.s.bots_with_due_heartbeat(1).await.unwrap(), ["b"]);
    assert_eq!(f.s.bots_with_due_dream(1).await.unwrap(), ["b"]);
    let plain = PresetRecord {
        bot: Default::default(),
        ..bot()
    };
    f.s.update_preset(&plain).await.unwrap();
    assert!(f.s.bots_with_due_heartbeat(1).await.unwrap().is_empty());
    assert!(f.s.bots_with_due_dream(1).await.unwrap().is_empty());
}

#[tokio::test]
async fn a_session_with_a_group_is_known_for_good() {
    let f = Fixture::new().await;
    let id = f.session(None).await;
    let others = async || f.s.may_have_others(&id).await.unwrap();
    assert!(!others().await, "bound to nothing");
    let (ch, chat) = (&f.chat.channel_id, &f.chat.chat_id);
    f.s.bind_chat(ch, chat, "", &id).await.unwrap();
    assert!(others().await, "not known yet");
    f.s.note_inbound(ch, chat, "", true, true).await.unwrap();
    assert!(!others().await);
    f.s.note_inbound(ch, chat, "", false, true).await.unwrap();
    assert!(others().await);
    // The group goes on to another session.
    let next = f.session(None).await;
    f.s.bind_chat(ch, chat, "", &next).await.unwrap();
    assert!(others().await);
}

#[tokio::test]
async fn a_fork_takes_the_tags_along() {
    let f = Fixture::new().await;
    let id = f.session(None).await;
    let tag = MessageTag {
        source: OUTREACH.into(),
        text: "How was it?".into(),
    };
    let note = Message::user("[You sent this] How was it?");
    f.s.append_tagged_message(&id, 1, &note, &tag)
        .await
        .unwrap();
    let fork = f.session(Some(&id)).await;
    let tags = f.s.message_tags(&fork).await.unwrap();
    assert_eq!(tags, BTreeMap::from([(1, tag)]));
}

impl Fixture {
    async fn sql(&self, q: &str, id: &str) {
        let q = sqlx::query(q).bind(id);
        q.execute(self.s.pool()).await.unwrap();
    }

    /// The sessions of the bot's chats in the web UI, after checking that each is found alone.
    async fn web(&self) -> Vec<String> {
        let mut out = vec![];
        for c in self.s.bot_chats("b").await.unwrap() {
            if c.key() != web(&c.binding.session_id) {
                continue;
            }
            let found = self.s.web_chat(&c.binding.session_id).await.unwrap();
            assert_eq!(found, Some(c.binding.clone()));
            out.push(c.binding.session_id);
        }
        out
    }
}

fn web(session: &str) -> ChatKey {
    ChatKey {
        channel_id: WEB_CHANNEL.into(),
        chat_id: session.into(),
        thread_id: String::new(),
    }
}

#[tokio::test]
async fn sessions_where_only_the_user_talks_to_the_bot_are_chats() {
    let f = Fixture::new().await;
    f.session(None).await;
    let id = f.talk().await;
    let chats = f.s.bot_chats("b").await.unwrap();
    assert_eq!(chats.len(), 1, "not the one without the bot");
    let c = &chats[0];
    assert_eq!((c.key(), &*c.title), (web(&id), "t"));
    assert_eq!((c.binding.is_direct, c.archived), (Some(true), false));
    assert_eq!(
        c.last_user_at,
        f.s.last_user_message(&id).await.unwrap(),
        "as the limits read it"
    );
    assert!(c.last_user_at.is_some());
    assert!(f.s.bot_chats("other").await.unwrap().is_empty());

    for (what, q) in [
        ("archived", "UPDATE sessions SET archived = 1 WHERE id = ?"),
        (
            "branch",
            "UPDATE sessions SET is_branch_hidden = 1 WHERE id = ?",
        ),
        ("deleted", "UPDATE sessions SET deleting = 1 WHERE id = ?"),
        (
            "group",
            "INSERT INTO group_sessions (session_id) VALUES (?)",
        ),
        (
            "schedule",
            "INSERT INTO session_automation (session_id, source, source_id, source_name, run_id, \
             tool_policy, max_turns, status, started_at) \
             VALUES (?, 'schedule', 's', 's', 'r', 'none', 1, 'ok', '')",
        ),
    ] {
        let other = f.talk().await;
        assert_eq!(f.web().await.len(), 2, "{what}");
        f.sql(q, &other).await;
        assert_eq!(f.web().await, [id.as_str()], "{what}");
        assert_eq!(f.s.web_chat(&other).await.unwrap(), None, "{what}");
    }
    let deciding = serde_json::json!({ "memory": { "bot_id": "b" },
        "prefix_source": { "outreach": "decide" } });
    f.session_with(deciding, None).await;
    assert_eq!(f.web().await, [id.as_str()]);

    // Bound to a messaging app it is that chat, and only that one.
    let (ch, chat) = (&f.chat.channel_id, &f.chat.chat_id);
    f.s.bind_chat(ch, chat, "", &id).await.unwrap();
    let chats = f.s.bot_chats("b").await.unwrap();
    assert_eq!(chats.len(), 1);
    assert_eq!(chats[0].key(), f.chat);
    assert_eq!(f.s.web_chat(&id).await.unwrap(), None);
}

#[tokio::test]
async fn the_chat_last_heard_from_is_first_wherever_it_is() {
    let f = Fixture::new().await;
    let (ch, chat) = (&f.chat.channel_id, &f.chat.chat_id);
    let first = async || f.s.bot_chats("b").await.unwrap().remove(0);
    let bound = f.talk().await;
    f.s.bind_chat(ch, chat, "", &bound).await.unwrap();
    f.s.note_inbound(ch, chat, "", true, true).await.unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    let id = f.talk().await;
    assert_eq!(first().await.key(), web(&id));
    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    f.s.note_inbound(ch, chat, "", true, true).await.unwrap();
    assert_eq!(first().await.key(), f.chat);

    // What the bot wrote by itself is not the user's, and it all shows in the list.
    let (heard, note) = (first().await.last_user_at, Message::user("note"));
    let tag = MessageTag {
        source: OUTREACH.into(),
        text: "note".into(),
    };
    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    f.s.append_tagged_message(&id, 1, &note, &tag)
        .await
        .unwrap();
    f.s.set_chat_muted(&web(&id), true).await.unwrap();
    f.run("a").await;
    assert!(f.claim("a", 1).await);
    let chats = f.s.bot_chats("b").await.unwrap();
    assert_eq!(
        (chats[0].key(), chats[0].last_user_at),
        (f.chat.clone(), heard)
    );
    assert_eq!(chats[0].state, f.state().await);
    assert_eq!(chats[0].state.unanswered, 1);
    assert!(chats[1].state.muted);
}

#[tokio::test]
async fn a_web_chat_stays_the_same_across_branches_until_it_is_deleted() {
    let mut f = Fixture::new().await;
    let old = f.talk().await;
    f.chat = web(&old);
    let mut settings = ProactiveSettings {
        heartbeat_channel_id: Some(WEB_CHANNEL.into()),
        heartbeat_chat_id: Some(old.clone()),
        ..Default::default()
    };
    f.s.save_proactive_settings("b", &settings).await.unwrap();
    assert_eq!(settings.heartbeat_chat(), Some(web(&old)));
    f.run("a").await;
    assert!(f.claim("a", 1).await);
    f.plan("f", Some("exam")).await;
    f.s.set_chat_muted(&f.chat, true).await.unwrap();
    let before = f.state().await;

    // A message was edited.
    let new = f.talk().await;
    f.s.set_branch_root(&old, &old).await.unwrap();
    f.s.set_branch_root(&new, &old).await.unwrap();
    f.s.switch_active_branch(&old, &new).await.unwrap();
    assert_eq!(f.state().await, ChatState::default());
    f.chat = web(&new);
    assert_eq!(f.state().await, before);
    assert_eq!(f.followup("f").await.chat(), f.chat);
    let sent = f.s.recent_outreach("b", &f.chat, 5).await.unwrap();
    assert_eq!(sent.len(), 1);
    settings.heartbeat_chat_id = Some(new.clone());
    let stored = async || f.s.proactive_settings("b").await.unwrap().unwrap();
    assert_eq!(stored().await, settings);

    // The branch shown is deleted: the other one shows again. Then that one is, too.
    f.s.delete_session(&new).await.unwrap();
    assert_eq!(stored().await.heartbeat_chat(), Some(web(&old)));
    assert_eq!(f.s.chat_state("b", &web(&old)).await.unwrap(), before);
    f.s.delete_session(&old).await.unwrap();
    assert_eq!(stored().await, ProactiveSettings::default());
    assert!(f.s.pending_followups("b").await.unwrap().is_empty());
    assert_eq!(
        f.s.chat_state("b", &web(&old)).await.unwrap(),
        ChatState::default()
    );
}

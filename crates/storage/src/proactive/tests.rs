use std::collections::BTreeMap;

use oort_agent::{
    AgentState, BotProfile, ConfigStore, FrozenToolset, Lineage, LocalToolExecutor, NewSession,
    PresetRecord, ProviderKind, ProviderRecord, SessionStore,
};

use super::*;
use crate::notifications::ChannelStore;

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
            config: serde_json::json!({}),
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

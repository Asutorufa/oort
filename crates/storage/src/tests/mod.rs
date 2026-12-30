use std::sync::Arc;

use oort_agent::store::canonical_tools_json;
use oort_agent::testing::{Behavior, Gate, MockModel, MockTool, MockTurn, executor};
use oort_agent::*;
use oort_llm::{ChatRequest, ContentPart, Message, PromptCacheConfig, Role, StreamEvent};
use tokio::sync::Notify;

use super::*;

pub(super) const SYSTEM: &str = "You are a careful coding agent.";

pub(super) fn context() -> DefaultContextManager {
    DefaultContextManager::new(RequestParams {
        model: Some("mock-model".into()),
        prompt_cache: Some(PromptCacheConfig::enabled()),
        ..Default::default()
    })
}

pub(super) fn bytes<T: serde::Serialize>(v: &T) -> Vec<u8> {
    serde_json::to_vec(v).unwrap()
}

/// `next` must be a strict byte-level extension of `prev` (ignoring moving cache markers).
pub(super) fn assert_prefix_stable(prev: &ChatRequest, next: &ChatRequest) {
    let mut a = prev.clone();
    let mut b = next.clone();
    a.cache_breakpoints.clear();
    b.cache_breakpoints.clear();
    assert!(b.messages.len() >= a.messages.len());
    b.messages.truncate(a.messages.len());
    assert_eq!(bytes(&a), bytes(&b));
}

pub(super) struct Harness {
    store: Arc<SqliteSessionStore>,
    tools: Vec<Arc<MockTool>>,
}

impl Harness {
    pub(super) async fn new(tools: Vec<Arc<MockTool>>) -> Self {
        Self {
            store: Arc::new(SqliteSessionStore::in_memory().await.unwrap()),
            tools,
        }
    }

    /// Builds an agent that persists to `id`, starting from `state` (as stored).
    pub(super) fn agent(
        &self,
        model: Arc<MockModel>,
        id: &str,
        state: &AgentState,
        extra: Vec<Arc<dyn LoopHook>>,
    ) -> Agent {
        let mut b =
            Agent::builder(model, executor(&self.tools)).context_manager(Arc::new(context()));
        for h in extra {
            b = b.hook(h);
        }
        b.hook(Arc::new(PersistenceHook::new(
            self.store.clone(),
            id.to_string(),
            state,
        )))
        .build()
        .unwrap()
    }

    pub(super) async fn create(&self, initial: Vec<Message>) -> (SessionId, AgentState) {
        let frozen = FrozenToolset::freeze(executor(&self.tools).as_ref()).unwrap();
        let state = AgentState::with_tools(SYSTEM, initial, &frozen);
        let id = self
            .store
            .create_session(
                NewSession {
                    title: "t".into(),
                    provider: "mock".into(),
                    model: "mock-model".into(),
                    ..Default::default()
                },
                &state,
            )
            .await
            .unwrap();
        (id, state)
    }
}

#[tokio::test]
pub(super) async fn needs_approval_pause_reload_resume_keeps_prefix() {
    let read = MockTool::new("read", true, Behavior::Ok("r".into()));
    let write = MockTool::new("write", false, Behavior::Ok("w".into()));
    let h = Harness::new(vec![write.clone(), read.clone()]).await;
    let policy: Arc<dyn LoopHook> = Arc::new(ApprovalPolicy::default());
    let (id, mut state) = h.create(vec![Message::user("edit the file")]).await;

    // --- run until the approval pause; every step is committed by PersistenceHook.
    let model1 = MockModel::new(vec![MockTurn::tools(
        &[("c1", "read", "{}"), ("c2", "write", "{}")],
        100,
    )]);
    let agent1 = h.agent(model1, &id, &state, vec![policy.clone()]);
    agent1
        .run_loop(&mut state, &mut Inbox::detached())
        .await
        .unwrap();
    assert!(matches!(state.phase, Phase::AwaitingApproval { .. }));
    let preview_before = agent1.preview_request(&state);
    drop(agent1);

    // --- reload: the state round-trips exactly, including the pending approval.
    let stored = h.store.load_state(&id).await.unwrap();
    assert_eq!(stored.meta.status, SessionStatus::NeedsApproval);
    assert_eq!(stored.state, state);
    assert_eq!(
        stored.message_usage[1].as_ref().map(|u| u.input_tokens),
        Some(100)
    );
    assert_eq!(stored.message_usage[0], None);

    // Frozen prefix is byte-identical: stored JSON == executor catalog, and the next request matches.
    let model2 = MockModel::new(vec![MockTurn::text("edited", 120)]);
    let agent2 = h.agent(model2.clone(), &id, &stored.state, vec![policy]);
    let frozen: String = sqlx::query_scalar("SELECT frozen_tools FROM sessions WHERE id = ?")
        .bind(&id)
        .fetch_one(h.store.pool())
        .await
        .unwrap();
    assert_eq!(frozen, canonical_tools_json(agent2.tools().definitions()));
    assert_eq!(
        bytes(&agent2.preview_request(&stored.state)),
        bytes(&preview_before)
    );

    // --- approve and finish.
    let mut state = stored.state;
    let (tx, mut inbox) = Inbox::channel(4);
    tx.send(LoopInput::Approval {
        call_id: "c2".into(),
        decision: ApprovalDecision::Approve,
    })
    .await
    .unwrap();
    drop(tx);
    agent2.run_loop(&mut state, &mut inbox).await.unwrap();
    assert_eq!((read.runs(), write.runs()), (1, 1));
    assert_prefix_stable(&preview_before, &model2.requests()[0]);

    let done = h.store.load_state(&id).await.unwrap();
    assert_eq!(done.meta.status, SessionStatus::Idle);
    assert_eq!(done.state, state);
    let roles: Vec<Role> = done.state.messages().iter().map(|m| m.role).collect();
    assert_eq!(
        roles,
        [
            Role::User,
            Role::Assistant,
            Role::Tool,
            Role::Tool,
            Role::Assistant
        ]
    );
    assert_eq!(
        done.message_usage[4].as_ref().map(|u| u.input_tokens),
        Some(120)
    );
}

#[tokio::test]
pub(super) async fn compaction_is_persisted_and_resumes_in_same_epoch() {
    let read = MockTool::new("read", true, Behavior::Ok("r".into()));
    let h = Harness::new(vec![read]).await;
    let (id, mut state) = h.create(vec![Message::user("long task")]).await;
    let mut policy = CompactionPolicy::new(1000);
    policy.keep_recent_messages = 2;

    let model = MockModel::new(vec![
        MockTurn::tools(&[("c1", "read", "{}")], 100),
        MockTurn::tools(&[("c2", "read", "{}")], 900),
        MockTurn::text("paused", 200),
    ]);
    let build = |model: Arc<MockModel>, state: &AgentState| {
        Agent::builder(model, executor(&h.tools))
            .context_manager(Arc::new(context().with_compaction(policy.clone())))
            .compactor(Arc::new(RuleBasedCompactor {
                max_chars_per_message: 40,
            }))
            .hook(Arc::new(PersistenceHook::new(
                h.store.clone(),
                id.clone(),
                state,
            )))
            .build()
            .unwrap()
    };
    let agent = build(model.clone(), &state);
    agent
        .run_loop(&mut state, &mut Inbox::detached())
        .await
        .unwrap();
    assert_eq!(state.checkpoints().len(), 1);
    let preview = agent.preview_request(&state);

    let stored = h.store.load_state(&id).await.unwrap();
    assert_eq!(stored.state, state, "raw history and checkpoint survive");
    assert_eq!(stored.state.messages().len(), 6);
    assert_eq!(stored.state.checkpoints()[0].up_to_index, 3);

    // After reload, the next turn extends the *new epoch's* prefix byte-for-byte.
    let model2 = MockModel::new(vec![MockTurn::text("resumed", 210)]);
    let agent2 = build(model2.clone(), &stored.state);
    assert_eq!(
        bytes(&agent2.preview_request(&stored.state)),
        bytes(&preview)
    );
    let mut state = stored.state;
    let (tx, mut inbox) = Inbox::channel(4);
    tx.send(LoopInput::Steer(Message::user("continue")))
        .await
        .unwrap();
    drop(tx);
    agent2.run_loop(&mut state, &mut inbox).await.unwrap();
    let req = &model2.requests()[0];
    assert_eq!(req.messages[0], state.checkpoints()[0].summary_message);
    assert_prefix_stable(&preview, req);
    assert_eq!(h.store.load_state(&id).await.unwrap().state, state);
}

#[tokio::test]
pub(super) async fn schema_enforces_append_only_and_frozen_prefix() {
    let h = Harness::new(vec![]).await;
    let (id, state) = h
        .create(vec![Message::user("a"), Message::assistant("b")])
        .await;
    let pool = h.store.pool();

    for sql in [
        "UPDATE messages SET content_json = '[]' WHERE session_id = ?",
        "DELETE FROM messages WHERE session_id = ?",
        "UPDATE sessions SET system_prompt = 'changed' WHERE id = ?",
        "UPDATE sessions SET frozen_tools = '[{\"name\":\"x\"}]' WHERE id = ?",
        "DELETE FROM sessions WHERE id = ?",
        "UPDATE sessions SET config_json = '{}' WHERE id = ?",
    ] {
        let err = sqlx::query(sql)
            .bind(&id)
            .execute(pool)
            .await
            .expect_err(sql);
        assert!(err.to_string().contains("oort:"), "{sql}: {err}");
    }

    // Gaps and duplicates are conflicts, not silent overwrites.
    let msg = Message::user("c");
    assert!(matches!(
        h.store.append_message(&id, 5, &msg, None).await,
        Err(StoreError::Conflict(_))
    ));
    assert!(matches!(
        h.store.append_message(&id, 1, &msg, None).await,
        Err(StoreError::Conflict(_))
    ));
    h.store.append_message(&id, 2, &msg, None).await.unwrap();

    // Checkpoints must advance within the history.
    let cp = |up_to| CompactionCheckpoint {
        up_to_index: up_to,
        summary_message: Message::user("s"),
    };
    assert!(matches!(
        h.store.save_compaction(&id, 1, &cp(9)).await,
        Err(StoreError::Conflict(_))
    ));
    assert!(matches!(
        h.store.save_compaction(&id, 2, &cp(1)).await,
        Err(StoreError::Conflict(_))
    ));
    h.store.save_compaction(&id, 1, &cp(1)).await.unwrap();
    assert!(matches!(
        h.store.save_compaction(&id, 2, &cp(1)).await,
        Err(StoreError::Conflict(_))
    ));

    // Unaffected rows are still intact.
    let loaded = h.store.load_state(&id).await.unwrap();
    assert_eq!(loaded.state.messages()[..2], state.messages()[..]);
    assert_eq!(loaded.state.system_prompt(), SYSTEM);
}

#[tokio::test]
pub(super) async fn list_and_not_found_and_catalog_mismatch() {
    let read = MockTool::new("read", true, Behavior::Ok("r".into()));
    let h = Harness::new(vec![read]).await;
    let (a, _) = h.create(vec![Message::user("first")]).await;
    let (b, sb) = h.create(vec![Message::user("second")]).await;
    h.store
        .update_session_status(&a, &SessionSnapshot::from_state(&sb))
        .await
        .unwrap();

    let list = h.store.list_sessions().await.unwrap();
    assert_eq!(list.len(), 2);
    assert!(
        list.iter()
            .any(|m| m.id == b && m.message_count == 1 && m.status == SessionStatus::Running)
    );
    assert!(list[0].updated_at >= list[1].updated_at);
    assert!(matches!(
        h.store.load_state("nope").await,
        Err(StoreError::NotFound(_))
    ));

    // Resuming with a different catalog is refused before any request is sent.
    let stored = h.store.load_state(&b).await.unwrap();
    let other = Harness {
        store: h.store.clone(),
        tools: vec![MockTool::new("other", true, Behavior::Ok("".into()))],
    };
    let agent = other.agent(MockModel::new(vec![]), &b, &stored.state, vec![]);
    let mut state = stored.state;
    assert!(matches!(
        agent.step(&mut state, &mut Inbox::detached()).await,
        Err(AgentError::ToolCatalogMismatch(_))
    ));
}

#[tokio::test]
pub(super) async fn file_database_uses_wal_and_foreign_keys() {
    let dir = std::env::temp_dir().join(format!("oort-storage-{}", uuid::Uuid::now_v7()));
    std::fs::create_dir_all(&dir).unwrap();
    let url = format!("sqlite://{}", dir.join("t.db").display());
    let store = SqliteSessionStore::connect(&url).await.unwrap();
    let mode: String = sqlx::query_scalar("PRAGMA journal_mode")
        .fetch_one(store.pool())
        .await
        .unwrap();
    let fk: i64 = sqlx::query_scalar("PRAGMA foreign_keys")
        .fetch_one(store.pool())
        .await
        .unwrap();
    assert_eq!(mode, "wal");
    assert_eq!(fk, 1);
    // Orphan rows are rejected by the foreign key.
    let err = store
        .append_message("missing", 0, &Message::user("x"), None)
        .await
        .unwrap_err();
    assert!(matches!(err, StoreError::Conflict(_)), "{err}");
    drop(store);
    std::fs::remove_dir_all(dir).ok();
}

#[test]
pub(super) fn canonical_tool_json_is_key_sorted() {
    let def = oort_llm::ToolDefinition::new(
        "t",
        "d",
        serde_json::from_str(r#"{"type":"object","properties":{"z":{},"a":{}}}"#).unwrap(),
    );
    let json = canonical_tools_json(&[def]);
    assert!(json.find("\"a\"").unwrap() < json.find("\"z\"").unwrap());
}

// ----- workbench additions ---------------------------------------------------------------

#[tokio::test]
pub(super) async fn llm_calls_are_committed_with_their_step() {
    let h = Harness::new(vec![]).await;
    let (id, mut state) = h.create(vec![Message::user("hi")]).await;
    let model = MockModel::new(vec![MockTurn::text("hello", 42)]);
    let agent = h.agent(model, &id, &state, vec![]);
    agent
        .run_loop(&mut state, &mut Inbox::detached())
        .await
        .unwrap();
    let calls = h.store.list_llm_calls(&id).await.unwrap();
    assert_eq!(calls.len(), 1);
    assert_eq!((calls[0].turn, calls[0].seq), (1, 1));
    assert_eq!(calls[0].request.messages, 1);
    assert_eq!(calls[0].usage.as_ref().unwrap().input_tokens, 42);
    // Append-only like the rest of the history.
    let err = sqlx::query("UPDATE llm_calls SET latency_ms = 0")
        .execute(h.store.pool())
        .await
        .unwrap_err();
    assert!(err.to_string().contains("append-only"), "{err}");
}

/// think₁ → content₁ → tool₁ → think₂ → tool₂ → content₂: every step streams under its own
/// block id, reasoning is delivered while the call is still running, and SQLite keeps the
/// exact order of the steps.
#[tokio::test]
pub(super) async fn multi_step_blocks_stream_live_and_persist_in_order() {
    let tool = MockTool::new("look", true, Behavior::Ok("seen".into()));
    let h = Harness::new(vec![tool]).await;
    let (id, mut state) = h.create(vec![Message::user("go")]).await;

    let step = |thinking: &str, text: Option<&str>, call: Option<&str>| {
        let mut events = vec![StreamEvent::ThinkingDelta(thinking.into())];
        events.extend(text.map(|t| StreamEvent::TextDelta(t.into())));
        if let Some(call_id) = call {
            events.push(StreamEvent::ToolCallStart {
                index: 0,
                id: call_id.into(),
                name: "look".into(),
            });
            events.push(StreamEvent::ToolCallDelta {
                index: 0,
                arguments_delta: "{}".into(),
            });
        }
        events.push(StreamEvent::Done { stop_reason: None });
        MockTurn { events, gate: None }
    };
    let reached = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    // The first call stalls right after its first reasoning chunk.
    let model = MockModel::new(vec![
        step("think one", Some("content one"), Some("c1")).with_gate(Gate::Pause {
            after: 1,
            reached: reached.clone(),
            release: release.clone(),
        }),
        step("think two", None, Some("c2")),
        MockTurn::text("content two", 10),
    ]);
    let (events, mut rx) = tokio::sync::mpsc::channel(256);
    let agent = Agent::builder(model, executor(&h.tools))
        .context_manager(Arc::new(context()))
        .hook(Arc::new(PersistenceHook::new(
            h.store.clone(),
            id.clone(),
            &state,
        )))
        .events(events)
        .build()
        .unwrap();
    let run = tokio::spawn(async move {
        agent
            .run_loop(&mut state, &mut Inbox::detached())
            .await
            .unwrap();
    });

    // Delivered while the stream is still open.
    reached.notified().await;
    let mut seen = Vec::new();
    loop {
        let event = tokio::time::timeout(std::time::Duration::from_secs(5), rx.recv())
            .await
            .expect("the thinking delta arrives before the call finishes")
            .unwrap();
        let first = matches!(event, AgentEvent::ThinkingDelta { .. });
        seen.push(event);
        if first {
            break;
        }
    }
    release.notify_one();
    run.await.unwrap();
    while let Some(event) = rx.recv().await {
        seen.push(event);
    }

    let blocks: Vec<String> = seen
        .iter()
        .filter_map(|e| match e {
            AgentEvent::ThinkingDelta {
                step_index,
                block_id,
                delta,
            }
            | AgentEvent::TextDelta {
                step_index,
                block_id,
                delta,
            } => Some(format!("{step_index} {block_id} {delta}")),
            AgentEvent::ThinkingEnd { block_id, .. } => Some(format!("end {block_id}")),
            AgentEvent::ToolStarted { call } => Some(format!("tool {}", call.id)),
            _ => None,
        })
        .collect();
    assert_eq!(
        blocks,
        [
            "1 1:thinking think one",
            "end 1:thinking",
            "1 1:text content one",
            "tool c1",
            "2 3:thinking think two",
            "end 3:thinking",
            "tool c2",
            "3 5:text content two",
        ]
    );

    let stored = h.store.load_state(&id).await.unwrap();
    let history: Vec<String> = stored
        .state
        .messages()
        .iter()
        .flat_map(|m| {
            m.content.iter().map(move |part| {
                let what = match part {
                    ContentPart::Thinking { thinking, .. } => thinking.clone(),
                    ContentPart::Text { text, .. } => text.clone(),
                    ContentPart::ToolCall(c) => format!("call {}", c.id),
                    ContentPart::ToolResult(r) => format!("result {}", r.tool_call_id),
                    _ => "other".into(),
                };
                format!("{:?}: {what}", m.role)
            })
        })
        .collect();
    assert_eq!(
        history,
        [
            "User: go",
            "Assistant: think one",
            "Assistant: content one",
            "Assistant: call c1",
            "Tool: result c1",
            "Assistant: think two",
            "Assistant: call c2",
            "Tool: result c2",
            "Assistant: content two",
        ]
    );

    // Reasoning time is stored with the call, under the message's seq.
    let calls = h.store.list_llm_calls(&id).await.unwrap();
    let timed: Vec<(usize, bool)> = calls
        .iter()
        .map(|c| (c.seq, c.thinking_ms.is_some()))
        .collect();
    assert_eq!(timed, [(1, true), (3, true), (5, false)]);
}

#[tokio::test]
pub(super) async fn title_and_policy_are_mutable_prefix_is_not() {
    let h = Harness::new(vec![]).await;
    let (id, _) = h.create(vec![Message::user("hi")]).await;
    h.store.set_title(&id, "renamed").await.unwrap();
    h.store
        .set_approval_policy(&id, ApprovalPolicyKind::AlwaysAsk)
        .await
        .unwrap();
    let meta = h.store.load_state(&id).await.unwrap().meta;
    assert_eq!(meta.title, "renamed");
    assert_eq!(meta.approval_policy, ApprovalPolicyKind::AlwaysAsk);
    assert!(matches!(
        h.store.set_title("nope", "x").await,
        Err(StoreError::NotFound(_))
    ));
    let err = sqlx::query("UPDATE sessions SET system_prompt = 'x'")
        .execute(h.store.pool())
        .await
        .unwrap_err();
    assert!(err.to_string().contains("immutable"));
}

#[tokio::test]
pub(super) async fn delete_session_removes_everything_but_raw_deletes_stay_blocked() {
    let h = Harness::new(vec![]).await;
    let (id, mut state) = h.create(vec![Message::user("hi")]).await;
    let (other, _) = h.create(vec![Message::user("keep")]).await;
    let agent = h.agent(
        MockModel::new(vec![MockTurn::text("yo", 5)]),
        &id,
        &state,
        vec![],
    );
    agent
        .run_loop(&mut state, &mut Inbox::detached())
        .await
        .unwrap();

    for sql in [
        "DELETE FROM messages",
        "DELETE FROM llm_calls",
        "DELETE FROM sessions",
    ] {
        let err = sqlx::query(sql).execute(h.store.pool()).await.unwrap_err();
        assert!(err.to_string().contains("oort:"), "{sql}: {err}");
    }

    h.store.delete_session(&id).await.unwrap();
    assert!(matches!(
        h.store.load_state(&id).await,
        Err(StoreError::NotFound(_))
    ));
    for table in ["messages", "llm_calls", "compactions"] {
        let n: i64 = sqlx::query_scalar(&format!(
            "SELECT COUNT(*) FROM {table} WHERE session_id = ?"
        ))
        .bind(&id)
        .fetch_one(h.store.pool())
        .await
        .unwrap();
        assert_eq!(n, 0, "{table}");
    }
    assert_eq!(
        h.store
            .load_state(&other)
            .await
            .unwrap()
            .state
            .messages()
            .len(),
        1
    );
    assert!(matches!(
        h.store.delete_session(&id).await,
        Err(StoreError::NotFound(_))
    ));
}

mod concurrency;
mod config_and_memory;
mod notices;
mod reply_peers;
mod session_list;

#[tokio::test]
pub(super) async fn a_prefix_refresh_rewrites_only_the_prefix() {
    let read = MockTool::new("read", true, Behavior::Ok("r".into()));
    let write = MockTool::new("write", false, Behavior::Ok("w".into()));
    let h = Harness::new(vec![read.clone()]).await;
    let (id, _) = h
        .create(vec![Message::user("a"), Message::assistant("b")])
        .await;
    let tools = FrozenToolset::freeze(executor(&[write, read]).as_ref()).unwrap();
    let update = PrefixUpdate {
        system_prompt: "You are refreshed.".into(),
        tools: tools.definitions().to_vec(),
        config: serde_json::json!({"model": "m", "provider": "mock"}),
        builtin_groups: vec!["utilities".into()],
    };
    h.store.update_session_prefix(&id, &update).await.unwrap();

    let stored = h.store.load_state(&id).await.unwrap();
    assert_eq!(stored.state.system_prompt(), "You are refreshed.");
    let names: Vec<_> = stored
        .state
        .tool_snapshot()
        .unwrap()
        .iter()
        .map(|d| d.name.as_str())
        .collect();
    assert_eq!(names, ["read", "write"]);
    assert_eq!(stored.meta.config, update.config);
    assert_eq!(stored.meta.lineage.builtin_groups, ["utilities"]);
    // The history is the same, and stays append-only.
    assert_eq!(
        stored.state.messages(),
        [Message::user("a"), Message::assistant("b")]
    );
    let pool = h.store.pool();
    let frozen: String = sqlx::query_scalar("SELECT frozen_tools FROM sessions WHERE id = ?")
        .bind(&id)
        .fetch_one(pool)
        .await
        .unwrap();
    assert_eq!(frozen, canonical_tools_json(tools.definitions()));
    for sql in [
        "UPDATE messages SET content_json = '[]' WHERE session_id = ?",
        "DELETE FROM messages WHERE session_id = ?",
        "UPDATE sessions SET system_prompt = 'raw' WHERE id = ?",
        "UPDATE sessions SET enabled_builtin_groups_json = '[]' WHERE id = ?",
        // Only one step at a time: a skipped version is no refresh.
        "UPDATE sessions SET system_prompt = 'x', prefix_version = prefix_version + 2 WHERE id = ?",
        "UPDATE sessions SET workspace_root = '/x', prefix_version = prefix_version + 1 WHERE id = ?",
    ] {
        let err = sqlx::query(sql)
            .bind(&id)
            .execute(pool)
            .await
            .expect_err(sql);
        assert!(err.to_string().contains("oort:"), "{sql}: {err}");
    }
    assert!(matches!(
        h.store.update_session_prefix("nope", &update).await,
        Err(StoreError::NotFound(_))
    ));
}

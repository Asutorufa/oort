use super::*;
use oort_agent::{
    AgentState, ApprovalPolicyKind, LocalToolExecutor, Phase, ReasoningEffort, SessionMeta,
    SessionStatus, StateParts, StoredSession, UsageLedger,
};
use oort_llm::{ContentPart, Message, ToolCall, Usage};

use crate::api::SessionDetail;
use serde_json::json;

fn make_usage(input_tokens: u64) -> Usage {
    Usage {
        input_tokens,
        output_tokens: 100,
        total_tokens: Some(input_tokens + 100),
        ..Usage::default()
    }
}

fn build_state(messages: Vec<Message>, last: Option<Usage>) -> AgentState {
    AgentState::from_parts(StateParts {
        system_prompt: "You are a helpful assistant.".into(),
        tool_snapshot: None,
        messages,
        checkpoints: Vec::new(),
        phase: Phase::Idle,
        pending_steers: Default::default(),
        compaction_requested: false,
        turn: 2,
        usage: UsageLedger {
            last,
            ..UsageLedger::default()
        },
        loaded_skills: Default::default(),
    })
    .unwrap()
}

#[tokio::test]
async fn server_tool_cumulative_usage_does_not_inflate_context_breakdown() {
    let store = Arc::new(oort_storage::SqliteSessionStore::in_memory().await.unwrap());
    let reg = Arc::new(crate::registry::Registry::new(
        store.clone(),
        Arc::new(LocalToolExecutor::new()),
    ));
    let mgr = SessionManager::new(store, reg);
    let cfg = SessionConfig {
        provider: "openai".into(),
        provider_id: None,
        model: "deepseek-flash".into(),
        max_context_tokens: 200_000,
        max_tokens: None,
        builtin_tools: true,
        mcp_servers: Vec::new(),
        widgets: false,
        skills: Vec::new(),
        approval: None,
        sticker_packs: vec![],
        sticker_choice: None,
        spawn_depth: 0,
        memory: None,
        prefix_source: None,
    };

    // Turn 1: single-pass tool call (`web_fetch` returning ~16 KB).
    let fetched = "a".repeat(16_000);
    let mut messages = vec![
        Message::user("fetch"),
        Message::assistant_parts(vec![ContentPart::ToolCall(ToolCall::new(
            "c1",
            "web_fetch",
            json!({ "url": "https://example.com" }),
        ))]),
        Message::tool_result("c1", Some("web_fetch"), &fetched, false),
        Message::assistant("Fetched."),
        // Turn 2: provider-executed server tool loop billing 109k cumulative input tokens.
        Message::user("search prices"),
        Message::assistant_parts(vec![
            ContentPart::ServerToolUse {
                id: "srv_1".into(),
                name: "web_search_call".into(),
                action: Some("search".into()),
                input: json!({ "queries": ["deepseek flash price"] }),
                raw_provider_payload: None,
            },
            ContentPart::ServerToolResult {
                tool_use_id: "srv_1".into(),
                name: "web_search_call".into(),
                summary: "completed".into(),
                is_error: false,
                raw_provider_payload: None,
            },
            ContentPart::text("Done."),
        ]),
    ];

    let state = build_state(messages.clone(), Some(make_usage(109_147)));
    let meta = SessionMeta {
        id: "s1".into(),
        title: String::new(),
        title_source: oort_agent::TitleSource::Default,
        provider: "openai".into(),
        model: "deepseek-flash".into(),
        status: SessionStatus::Idle,
        approval_policy: ApprovalPolicyKind::AutoReadonly,
        reasoning_effort: ReasoningEffort::Default,
        enabled_server_tools: None,
        session_mode: Default::default(),
        turn: 2,
        message_count: state.messages().len() as u64,
        config: serde_json::to_value(&cfg).unwrap(),
        lineage: Default::default(),
        created_at: 0,
        updated_at: 0,
        pinned: false,
        archived: false,
        is_branch_hidden: false,
        branch_count: 1,
    };
    let mut stored = StoredSession {
        meta: meta.clone(),
        state,
        message_usage: vec![
            None,
            Some(make_usage(2_000)),
            None,
            Some(make_usage(6_000)),
            None,
            Some(make_usage(109_147)),
        ],
    };

    let breakdown = mgr.context_breakdown(&stored, &cfg).await.unwrap();
    assert!(
        breakdown.estimated,
        "server-tool turn must fall back to local estimate"
    );
    assert!(
        breakdown.used_tokens < 15_000,
        "breakdown must not scale to 109k cumulative tokens: {breakdown:?}"
    );
    let wf = breakdown
        .top_tool_results
        .iter()
        .find(|r| r.name == "web_fetch")
        .expect("web_fetch entry");
    assert!(
        wf.tokens <= 5_000,
        "16 KB web_fetch should stay ~4k tokens, got {}",
        wf.tokens
    );
    assert_eq!(
        breakdown.delta_since_prev_turn,
        Some(breakdown.used_tokens as i64 - 6_000)
    );

    let detail = SessionDetail::build(
        meta.clone(),
        false,
        cfg.clone(),
        &stored.state,
        &stored.message_usage,
        &[],
        None,
    );
    assert_eq!(
        detail.context.tokens, None,
        "context meter should show estimated value instead of cumulative server-tool usage"
    );
    assert_eq!(detail.usage.per_turn[0].server_tool_calls, 0);
    assert_eq!(detail.usage.per_turn[1].server_tool_calls, 0);
    assert_eq!(detail.usage.per_turn[2].server_tool_calls, 1);

    // Turn 3: a normal single-pass turn restores exact billed calibration and skips the
    // server-tool turn when computing `delta_since_prev_turn`.
    messages.push(Message::user("follow-up"));
    messages.push(Message::assistant("ok"));
    stored.state = build_state(messages, Some(make_usage(7_200)));
    stored.message_usage.push(None);
    stored.message_usage.push(Some(make_usage(7_200)));

    let breakdown = mgr.context_breakdown(&stored, &cfg).await.unwrap();
    assert!(!breakdown.estimated);
    assert_eq!(breakdown.used_tokens, 7_200);
    assert_eq!(breakdown.delta_since_prev_turn, Some(1_200));
}

#[tokio::test]
async fn gemini_server_tool_turns_keep_billed_calibration_and_proportioned_breakdown() {
    let store = Arc::new(oort_storage::SqliteSessionStore::in_memory().await.unwrap());
    let reg = Arc::new(crate::registry::Registry::new(
        store.clone(),
        Arc::new(LocalToolExecutor::new()),
    ));
    let mgr = SessionManager::new(store, reg);
    let cfg = SessionConfig {
        provider: "gemini".into(),
        provider_id: None,
        model: "gemini-2.5-pro".into(),
        max_context_tokens: 200_000,
        max_tokens: None,
        builtin_tools: true,
        mcp_servers: Vec::new(),
        widgets: false,
        skills: Vec::new(),
        approval: None,
        sticker_packs: vec![],
        sticker_choice: None,
        spawn_depth: 0,
        memory: None,
        prefix_source: None,
    };

    let huge_result = "web search snippet text ".repeat(3_000);
    let search_turn = |id: &str, query: &str, answer: &str| {
        Message::assistant_parts(vec![
            ContentPart::ServerToolUse {
                id: id.into(),
                name: "GOOGLE_SEARCH_WEB".into(),
                action: Some("GOOGLE_SEARCH_WEB".into()),
                input: json!({ "queries": [query] }),
                raw_provider_payload: Some(json!({
                    "toolCall": {
                        "id": id,
                        "toolType": "GOOGLE_SEARCH_WEB",
                        "args": { "queries": [query] }
                    }
                })),
            },
            ContentPart::ServerToolResult {
                tool_use_id: id.into(),
                name: "GOOGLE_SEARCH_WEB".into(),
                summary: "10 results".into(),
                is_error: false,
                raw_provider_payload: Some(json!({
                    "toolResponse": {
                        "id": id,
                        "toolType": "GOOGLE_SEARCH_WEB",
                        "response": { "results": [{ "snippet": huge_result }] }
                    }
                })),
            },
            ContentPart::text(answer),
        ])
    };

    let messages = vec![
        Message::user("hello ".repeat(40)),
        Message::assistant("Hi there. ".repeat(40)),
        Message::user("first search"),
        search_turn("st_1", "query 1", "First answer."),
        Message::user("second search"),
        search_turn("st_2", "query 2", "Second answer."),
    ];

    let state = build_state(messages, Some(make_usage(11_767)));
    let meta = SessionMeta {
        id: "s-gemini".into(),
        title: String::new(),
        title_source: oort_agent::TitleSource::Default,
        provider: "gemini".into(),
        model: "gemini-2.5-pro".into(),
        status: SessionStatus::Idle,
        approval_policy: ApprovalPolicyKind::AutoReadonly,
        reasoning_effort: ReasoningEffort::Default,
        enabled_server_tools: None,
        session_mode: Default::default(),
        turn: 3,
        message_count: state.messages().len() as u64,
        config: serde_json::to_value(&cfg).unwrap(),
        lineage: Default::default(),
        created_at: 0,
        updated_at: 0,
        pinned: false,
        archived: false,
        is_branch_hidden: false,
        branch_count: 1,
    };
    let stored = StoredSession {
        meta: meta.clone(),
        state,
        message_usage: vec![
            None,
            Some(make_usage(10_511)),
            None,
            Some(make_usage(10_680)),
            None,
            Some(make_usage(11_767)),
        ],
    };

    let breakdown = mgr.context_breakdown(&stored, &cfg).await.unwrap();
    assert!(
        !breakdown.estimated,
        "Gemini server-tool turns report single-request promptTokenCount and should stay calibrated"
    );
    assert_eq!(breakdown.used_tokens, 11_767);
    assert_eq!(breakdown.delta_since_prev_turn, Some(1_087));

    let tool_results = breakdown
        .categories
        .iter()
        .find(|c| c.id == oort_agent::ContextCategory::ToolResults)
        .expect("tool_results category");
    assert!(
        tool_results.tokens < 5_000,
        "unbilled Gemini toolResponse JSON must not dominate scaled ToolResults: {breakdown:?}"
    );

    let detail = SessionDetail::build(
        meta,
        false,
        cfg,
        &stored.state,
        &stored.message_usage,
        &[],
        None,
    );
    assert_eq!(detail.context.tokens, Some(11_767));
}

#[tokio::test]
async fn activate_replaces_stale_closed_inbox() {
    let store = Arc::new(oort_storage::SqliteSessionStore::in_memory().await.unwrap());
    let reg = Arc::new(crate::registry::Registry::new(
        store.clone(),
        Arc::new(LocalToolExecutor::new()),
    ));
    let mgr = SessionManager::new(store, reg);
    let id = mgr
        .create(crate::api::CreateSessionRequest {
            provider_id: Some("mock".into()),
            ..Default::default()
        })
        .await
        .unwrap();

    // Simulate a dead runner leaving a closed inbox in `self.active`.
    let (dead_tx, dead_rx) = mpsc::channel::<LoopInput>(1);
    drop(dead_rx);
    assert!(dead_tx.is_closed());
    mgr.active.lock().await.insert(
        id.clone(),
        ActiveSession {
            inbox: dead_tx,
            cancel: CancellationToken::new(),
            approval: ApprovalHandle::new(ApprovalPolicyKind::AutoReadonly),
            thinking: Arc::new(std::sync::RwLock::new(None)),
            model: Arc::new(std::sync::RwLock::new("mock".into())),
            server_tools: Arc::new(std::sync::RwLock::new(None)),
            title_wanted: crate::title::TitleHook::wanted_flag(false),
            finished: CancellationToken::new(),
            generation: 0,
            stopped_by_user: Default::default(),
        },
    );

    let live_inbox = mgr.ensure_active(&id).await.unwrap();
    assert!(!live_inbox.is_closed());
    mgr.shutdown().await;
}

async fn status_of(mgr: &SessionManager, id: &str) -> SessionStatus {
    mgr.store.load_state(id).await.unwrap().meta.status
}

/// Waits (up to 5 s) until `f` holds.
async fn eventually<F: AsyncFn() -> bool>(f: F) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while !f().await {
        assert!(
            tokio::time::Instant::now() < deadline,
            "condition not reached"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

#[tokio::test]
async fn a_stopped_turn_stays_stopped_on_the_next_visit() {
    let store = Arc::new(oort_storage::SqliteSessionStore::in_memory().await.unwrap());
    let reg = Arc::new(crate::registry::Registry::new(
        store.clone(),
        Arc::new(LocalToolExecutor::new()),
    ));
    let mgr = SessionManager::new(store, reg);
    let id = mgr
        .create(crate::api::CreateSessionRequest {
            provider_id: Some("mock".into()),
            message: Some(format!("slow {}", "word ".repeat(400))),
            ..Default::default()
        })
        .await
        .unwrap();
    eventually(async || mgr.active.lock().await.contains_key(&id)).await;
    assert_eq!(status_of(&mgr, &id).await, SessionStatus::Running);

    // The person stops it mid-stream.
    assert!(mgr.cancel(&id).await.unwrap());
    eventually(async || !mgr.active.lock().await.contains_key(&id)).await;
    eventually(async || status_of(&mgr, &id).await == SessionStatus::Idle).await;

    // Coming back (a reload, a reconnect) does not run it again.
    let sub = mgr.subscribe(&id, None).await.unwrap();
    match sub.hello {
        crate::api::Envelope::Hello { status, active, .. } => {
            assert_eq!(status, SessionStatus::Idle);
            assert!(!active);
        }
        other => panic!("{other:?}"),
    }
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(!mgr.active.lock().await.contains_key(&id));

    // A turn left marked running with no loop (an older stop): stopping settles it too.
    let mut stored = mgr.store.load_state(&id).await.unwrap();
    stored.state.phase = oort_agent::Phase::Ready;
    mgr.store
        .update_session_status(&id, &oort_agent::SessionSnapshot::from_state(&stored.state))
        .await
        .unwrap();
    assert_eq!(status_of(&mgr, &id).await, SessionStatus::Running);
    assert!(!mgr.cancel(&id).await.unwrap());
    assert_eq!(status_of(&mgr, &id).await, SessionStatus::Idle);
    mgr.subscribe(&id, None).await.unwrap();
    assert!(!mgr.active.lock().await.contains_key(&id));
    mgr.shutdown().await;
}

#[tokio::test]
async fn a_shutdown_still_resumes_the_turn() {
    let store = Arc::new(oort_storage::SqliteSessionStore::in_memory().await.unwrap());
    let reg = Arc::new(crate::registry::Registry::new(
        store.clone(),
        Arc::new(LocalToolExecutor::new()),
    ));
    let mgr = SessionManager::new(store, reg);
    let id = mgr
        .create(crate::api::CreateSessionRequest {
            provider_id: Some("mock".into()),
            message: Some(format!("slow {}", "word ".repeat(400))),
            ..Default::default()
        })
        .await
        .unwrap();
    eventually(async || mgr.active.lock().await.contains_key(&id)).await;
    // An internal stop (not the person's) keeps the turn to resume.
    mgr.stop_loop(&id).await.unwrap();
    assert_eq!(status_of(&mgr, &id).await, SessionStatus::Running);
    mgr.shutdown().await;
}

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

use serde_json::json;

use super::*;

#[test]
fn outgoing_request_omits_jsonrpc_field() {
    let req = OutgoingRequest {
        method: "initialize",
        id: RpcId::Int(1),
        params: Some(json!({ "clientInfo": { "name": "oort", "version": "0.1.0" } })),
    };
    let v = serde_json::to_value(&req).unwrap();
    assert!(v.get("jsonrpc").is_none());
    assert_eq!(v["method"], "initialize");
    assert_eq!(v["id"], 1);
}

#[test]
fn classifies_incoming_frames() {
    let resp = IncomingFrame::parse(json!({ "id": 1, "result": { "ok": true } })).unwrap();
    assert!(matches!(
        resp,
        IncomingFrame::Response {
            id: RpcId::Int(1),
            ..
        }
    ));

    let req = IncomingFrame::parse(json!({
        "id": "srv-1",
        "method": "item/commandExecution/requestApproval",
        "params": { "itemId": "i1", "command": "ls" }
    }))
    .unwrap();
    assert!(matches!(
        req,
        IncomingFrame::ServerRequest {
            id: RpcId::Str(_),
            ..
        }
    ));

    let notif = IncomingFrame::parse(json!({
        "method": "item/agentMessage/delta",
        "params": { "delta": "hi" }
    }))
    .unwrap();
    assert!(matches!(notif, IncomingFrame::Notification { .. }));
}

#[test]
fn unknown_notification_and_item_degrade_gracefully() {
    let n = CodexNotification::parse("future/newEvent".into(), json!({ "x": 1 }));
    assert!(matches!(n, CodexNotification::Unknown { method, .. } if method == "future/newEvent"));

    let item: ThreadItem = serde_json::from_value(json!({
        "type": "futureWidgetItem",
        "id": "w1",
        "payload": { "a": 1 }
    }))
    .unwrap();
    assert!(matches!(item, ThreadItem::Unknown(_)));
}

#[test]
fn parses_real_world_codex_app_server_fixtures() {
    // Fixture 1: item/started commandExecution
    let n = CodexNotification::parse(
        "item/started".into(),
        json!({
            "threadId": "thr_1",
            "turnId": "turn_1",
            "item": {
                "type": "commandExecution",
                "id": "call_1",
                "command": "cargo test",
                "cwd": "/repo",
                "status": "inProgress",
                "commandActions": []
            }
        }),
    );
    assert!(matches!(
        n,
        CodexNotification::ItemStarted {
            item: ThreadItem::CommandExecution { command, .. },
            ..
        } if command == "cargo test"
    ));

    // Fixture 2: thread/goal/updated
    let g = CodexNotification::parse(
        "thread/goal/updated".into(),
        json!({
            "threadId": "thr_1",
            "goal": {
                "threadId": "thr_1",
                "objective": "Ship Phase 3",
                "status": "active",
                "tokenBudget": 100000,
                "tokensUsed": 4200,
                "timeUsedSeconds": 18
            }
        }),
    );
    assert!(matches!(
        g,
        CodexNotification::ThreadGoalUpdated { goal, .. }
            if goal.objective == "Ship Phase 3" && goal.tokens_used == Some(4200)
    ));

    // Fixture 3: thread/tokenUsage/updated
    let u = CodexNotification::parse(
        "thread/tokenUsage/updated".into(),
        json!({
            "threadId": "thr_1",
            "turnId": "turn_1",
            "tokenUsage": {
                "total": {
                    "totalTokens": 1500,
                    "inputTokens": 1000,
                    "cachedInputTokens": 200,
                    "outputTokens": 500,
                    "reasoningOutputTokens": 100
                },
                "modelContextWindow": 200000
            }
        }),
    );
    assert!(matches!(
        u,
        CodexNotification::ThreadTokenUsageUpdated { token_usage, .. }
            if token_usage.model_context_window == Some(200_000)
                && token_usage.total.as_ref().is_some_and(|t| t.input_tokens == 1000)
    ));
}

#[test]
fn warning_notification_keeps_its_thread() {
    let n = CodexNotification::parse(
        "warning".into(),
        json!({ "message": "MCP server x failed to start", "threadId": "thr_1" }),
    );
    match n {
        CodexNotification::Warning {
            message, thread_id, ..
        } => {
            assert_eq!(message, "MCP server x failed to start");
            assert_eq!(thread_id.as_deref(), Some("thr_1"));
        }
        other => panic!("expected Warning, got {other:?}"),
    }
    let n = CodexNotification::parse("warning".into(), json!({ "message": "global" }));
    assert!(matches!(
        n,
        CodexNotification::Warning {
            thread_id: None,
            ..
        }
    ));
}

#[test]
fn rate_limits_parse_either_case_and_merge_sparse_updates() {
    let n = CodexNotification::parse(
        "account/rateLimits/updated".into(),
        json!({ "rateLimits": {
            "primary": { "usedPercent": 28, "windowDurationMins": 300, "resetsAt": 1_800_000_000 },
            "secondary": { "used_percent": 12.5, "window_duration_mins": 10080, "resets_at": null },
            "credits": { "hasCredits": true, "unlimited": false, "balance": "5.00" },
            "planType": "plus",
        }}),
    );
    let CodexNotification::AccountRateLimitsUpdated {
        rate_limits: mut rl,
    } = n
    else {
        panic!("expected AccountRateLimitsUpdated");
    };
    let p = rl.primary.clone().unwrap();
    assert_eq!(
        (p.used_percent, p.window_duration_mins, p.resets_at),
        (Some(28.0), Some(300), Some(1_800_000_000))
    );
    let s = rl.secondary.clone().unwrap();
    assert_eq!(
        (s.used_percent, s.window_duration_mins, s.resets_at),
        (Some(12.5), Some(10080), None)
    );
    assert_eq!(
        rl.credits.as_ref().unwrap().balance.as_deref(),
        Some("5.00")
    );
    assert_eq!(rl.plan_type.as_deref(), Some("plus"));

    // A rolling update with only the primary window keeps the rest.
    let update = RateLimitsSnapshot::parse(&json!({
        "primary": { "usedPercent": 100 }, "rateLimitReachedType": "rate_limit_reached",
    }))
    .unwrap();
    rl.merge(update);
    assert_eq!(rl.primary.as_ref().unwrap().used_percent, Some(100.0));
    assert_eq!(rl.secondary.as_ref().unwrap().used_percent, Some(12.5));
    assert_eq!(rl.plan_type.as_deref(), Some("plus"));
    assert_eq!(
        rl.rate_limit_reached_type.as_deref(),
        Some("rate_limit_reached")
    );

    // Fresh windows below the limit clear the reached state.
    rl.merge(RateLimitsSnapshot::parse(&json!({ "primary": { "usedPercent": 3 } })).unwrap());
    assert_eq!(rl.rate_limit_reached_type, None);
}

#[test]
fn known_internal_notifications_are_ignored_not_unknown() {
    for m in ["thread/status/changed", "hook/started", "account/updated"] {
        let n = CodexNotification::parse(m.into(), json!({}));
        assert!(matches!(n, CodexNotification::Ignored { .. }), "{m}: {n:?}");
    }
    let n = CodexNotification::parse("future/thing".into(), json!({}));
    assert!(matches!(n, CodexNotification::Unknown { .. }));
}

#[test]
fn parses_mcp_startup_status_and_hook_completion() {
    let n = CodexNotification::parse(
        "mcpServer/startupStatus/updated".into(),
        json!({ "name": "docs", "status": "failed", "error": "spawn ENOENT", "threadId": null }),
    );
    match n {
        CodexNotification::McpServerStartupStatus {
            name,
            status,
            error,
            thread_id,
        } => {
            assert_eq!((name.as_str(), status.as_str()), ("docs", "failed"));
            assert_eq!(error.as_deref(), Some("spawn ENOENT"));
            assert_eq!(thread_id, None);
        }
        other => panic!("{other:?}"),
    }
    let n = CodexNotification::parse(
        "hook/completed".into(),
        json!({ "threadId": "thr_a", "turnId": "t1", "run": {
            "id": "h1", "eventName": "preToolUse", "status": "failed",
            "statusMessage": "exit 1", "entries": []
        } }),
    );
    match n {
        CodexNotification::HookCompleted {
            thread_id,
            event_name,
            status,
            status_message,
        } => {
            assert_eq!(thread_id.as_deref(), Some("thr_a"));
            assert_eq!(event_name.as_deref(), Some("preToolUse"));
            assert_eq!(status, "failed");
            assert_eq!(status_message.as_deref(), Some("exit 1"));
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn parses_collab_agent_tool_call_item() {
    let item = ThreadItem::from_value(json!({
        "type": "collabAgentToolCall",
        "id": "call_123",
        "tool": "spawnAgent",
        "status": "completed",
        "senderThreadId": "thr_parent",
        "receiverThreadIds": ["thr_child_1"],
        "prompt": "Check cargo workspace crates",
        "model": "gpt-5.4",
        "reasoningEffort": "medium",
        "agentsStates": {
            "thr_child_1": {
                "status": "completed",
                "message": "Found 11 crates"
            }
        }
    }));
    match item {
        ThreadItem::CollabToolCall {
            id,
            tool,
            status,
            sender_thread_id,
            receiver_thread_ids,
            prompt,
            model,
            reasoning_effort,
            agent_status,
            ..
        } => {
            assert_eq!(id, "call_123");
            assert_eq!(tool, "spawnAgent");
            assert_eq!(status, "completed");
            assert_eq!(sender_thread_id.as_deref(), Some("thr_parent"));
            assert_eq!(receiver_thread_ids, vec!["thr_child_1"]);
            assert_eq!(prompt.as_deref(), Some("Check cargo workspace crates"));
            assert_eq!(model.as_deref(), Some("gpt-5.4"));
            assert_eq!(reasoning_effort.as_deref(), Some("medium"));
            assert_eq!(
                agent_status
                    .as_ref()
                    .and_then(|v| v.pointer("/thr_child_1/message"))
                    .and_then(|v| v.as_str()),
                Some("Found 11 crates")
            );
        }
        other => panic!("expected CollabToolCall, got {other:?}"),
    }
}

#[test]
fn parses_and_roundtrips_sleep_item() {
    let raw = json!({
        "type": "sleep",
        "id": "call_sleep_1",
        "durationMs": 10000,
        "startedAtMs": 1796970793843_u64,
        "completedAtMs": null
    });
    let item = ThreadItem::from_value(raw.clone());
    match &item {
        ThreadItem::Sleep {
            id,
            duration_ms,
            started_at_ms,
            completed_at_ms,
            ..
        } => {
            assert_eq!(id, "call_sleep_1");
            assert_eq!(*duration_ms, Some(10_000));
            assert_eq!(*started_at_ms, Some(1796970793843));
            assert_eq!(*completed_at_ms, None);
        }
        other => panic!("expected Sleep, got {other:?}"),
    }
    assert_eq!(serde_json::to_value(&item).unwrap(), raw);
}

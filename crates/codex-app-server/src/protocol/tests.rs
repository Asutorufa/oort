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

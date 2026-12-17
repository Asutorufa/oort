//! The scripted turns: `turn/start` runs [`run_mock_turn`], whose prompt keywords pick what it
//! streams; `review/start` and `thread/compact/start` run [`run_quick_turn`].

use std::sync::Arc;
use std::sync::atomic::Ordering;

use serde_json::{Value, json};
use tokio::sync::{mpsc, oneshot};

use super::ServerState;

/// A turn that only completes one item, answering request `id` with the turn first.
pub(super) async fn run_quick_turn(state: &ServerState, id: Option<Value>, tid: &str, item: Value) {
    let turn_id = format!("turn_{}", state.next_id.fetch_add(1, Ordering::Relaxed));
    let turn =
        |status: &str| json!({ "id": turn_id, "status": status, "items": [], "error": null });
    if let Some(id) = id {
        let resp = if item["type"] == "exitedReviewMode" {
            json!({ "turn": turn("inProgress"), "reviewThreadId": tid })
        } else {
            json!({})
        };
        state.respond(id, resp).await;
    }
    state
        .notify(
            "turn/started",
            json!({ "threadId": tid, "turn": turn("inProgress") }),
        )
        .await;
    let params = json!({ "threadId": tid, "turnId": turn_id, "item": item });
    let compaction = item["type"] == "contextCompaction";
    if compaction {
        state.notify("item/started", params.clone()).await;
    }
    state.notify("item/completed", params).await;
    if compaction {
        // Codex tells it twice: Oort shows it once.
        let params = json!({ "threadId": tid, "turnId": turn_id });
        state.notify("thread/compacted", params).await;
    }
    state
        .notify(
            "turn/completed",
            json!({ "threadId": tid, "turn": turn("completed") }),
        )
        .await;
}

pub(super) fn extract_prompt_text(params: &Value) -> String {
    params
        .get("input")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|i| match i.get("type").and_then(Value::as_str) {
                    Some("skill") => Some(format!("skill:{}", i["name"].as_str().unwrap_or(""))),
                    _ => i.get("text").and_then(Value::as_str).map(str::to_string),
                })
                .collect::<Vec<_>>()
                .join("\n")
        })
        .unwrap_or_default()
}

pub(super) async fn run_mock_turn(
    state: Arc<ServerState>,
    tid: String,
    turn_id: String,
    prompt: String,
    mut steer_rx: mpsc::Receiver<String>,
    mut interrupt_rx: oneshot::Receiver<()>,
) {
    let mut final_text = String::new();
    let mut status = "completed";

    if prompt.contains("unknown_notif") {
        state
            .notify("future/experimentalProgress", json!({ "pct": 50 }))
            .await;
        state
            .notify(
                "item/started",
                json!({
                    "threadId": tid,
                    "turnId": turn_id,
                    "item": { "type": "futureWidget", "id": "fw_1", "data": true }
                }),
            )
            .await;
    }

    if prompt.contains("plan") {
        state
            .notify(
                "turn/plan/updated",
                json!({
                    "threadId": tid,
                    "turnId": turn_id,
                    "explanation": "Executing mock plan",
                    "plan": [
                        { "step": "Inspect files", "status": "completed" },
                        { "step": "Apply patch", "status": "inProgress" }
                    ]
                }),
            )
            .await;
    }

    if prompt.contains("ask_input") {
        let reply = state
            .server_request(
                "item/tool/requestUserInput",
                json!({
                    "itemId": "ask_1",
                    "threadId": tid,
                    "turnId": turn_id,
                    "questions": [
                        {
                            "id": "db",
                            "header": "Database",
                            "question": "Which database should we use?",
                            "isOther": true,
                            "options": [
                                { "label": "SQLite", "description": "Local embedded database" },
                                { "label": "Postgres", "description": "Networked relational database" }
                            ]
                        },
                        {
                            "id": "token",
                            "header": "API Token",
                            "question": "Enter API token",
                            "isSecret": true
                        }
                    ]
                }),
            )
            .await;
        let answers = reply
            .as_ref()
            .and_then(|r| r.get("result"))
            .and_then(|r| r.get("answers"));
        let db = answers
            .and_then(|a| a.get("db"))
            .and_then(|v| v.get("answers"))
            .and_then(Value::as_array)
            .and_then(|arr| arr.first())
            .and_then(Value::as_str)
            .unwrap_or("none");
        let token = answers
            .and_then(|a| a.get("token"))
            .and_then(|v| v.get("answers"))
            .and_then(Value::as_array)
            .and_then(|arr| arr.first())
            .and_then(Value::as_str)
            .unwrap_or("none");
        final_text.push_str(&format!("ask:{db}:{token}"));
    }

    if prompt.contains("auto_review") {
        let review_id = format!("rev_{}", state.next_id.fetch_add(1, Ordering::Relaxed));
        let action = json!({
            "type": "command",
            "source": "shell",
            "command": "git status",
            "cwd": "/tmp"
        });
        state
            .notify(
                "item/autoApprovalReview/started",
                json!({
                    "threadId": tid,
                    "turnId": turn_id,
                    "startedAtMs": 1_700_000_000_000i64,
                    "reviewId": review_id,
                    "targetItemId": "cmd_reviewed",
                    "review": {
                        "status": "inProgress",
                        "riskLevel": null,
                        "userAuthorization": null,
                        "rationale": null
                    },
                    "action": action
                }),
            )
            .await;
        state
            .notify(
                "item/autoApprovalReview/completed",
                json!({
                    "threadId": tid,
                    "turnId": turn_id,
                    "startedAtMs": 1_700_000_000_000i64,
                    "completedAtMs": 1_700_000_000_050i64,
                    "reviewId": review_id,
                    "targetItemId": "cmd_reviewed",
                    "decisionSource": "agent",
                    "review": {
                        "status": "approved",
                        "riskLevel": "low",
                        "userAuthorization": "high",
                        "rationale": "Read-only workspace status check"
                    },
                    "action": action
                }),
            )
            .await;
        final_text.push_str("auto_review:approved");
    }

    if prompt.contains("stream_cmd") {
        let item_id = format!("scmd_{}", state.next_id.fetch_add(1, Ordering::Relaxed));
        state
            .notify(
                "item/started",
                json!({
                    "threadId": tid,
                    "turnId": turn_id,
                    "item": {
                        "type": "commandExecution",
                        "id": item_id,
                        "command": "printf 'part1\npart2\n'",
                        "cwd": "/tmp",
                        "status": "inProgress"
                    }
                }),
            )
            .await;
        for chunk in ["part1\n", "part2\n"] {
            state
                .notify(
                    "item/commandExecution/outputDelta",
                    json!({
                        "threadId": tid,
                        "turnId": turn_id,
                        "itemId": item_id,
                        "delta": chunk
                    }),
                )
                .await;
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        state
            .notify(
                "item/completed",
                json!({
                    "threadId": tid,
                    "turnId": turn_id,
                    "item": {
                        "type": "commandExecution",
                        "id": item_id,
                        "command": "printf 'part1\npart2\n'",
                        "cwd": "/tmp",
                        "status": "completed",
                        "aggregatedOutput": "",
                        "exitCode": 0,
                        "durationMs": 45
                    }
                }),
            )
            .await;
        final_text.push_str("stream_cmd:ok");
    }

    if prompt.contains("cmd") && !prompt.contains("stream_cmd") {
        let item_id = format!("cmd_{}", state.next_id.fetch_add(1, Ordering::Relaxed));
        let reply = state
            .server_request(
                "item/commandExecution/requestApproval",
                json!({
                    "itemId": item_id,
                    "threadId": tid,
                    "turnId": turn_id,
                    "command": "echo hello",
                    "cwd": "/tmp",
                    "reason": "Run mock command"
                }),
            )
            .await;
        let decision = reply
            .as_ref()
            .and_then(|r| r.get("result"))
            .and_then(|r| r.get("decision"))
            .and_then(Value::as_str)
            .unwrap_or("decline");
        let cmd_status = if decision == "accept" || decision == "acceptForSession" {
            "completed"
        } else {
            "declined"
        };
        state
            .notify(
                "item/started",
                json!({
                    "threadId": tid,
                    "turnId": turn_id,
                    "item": {
                        "type": "commandExecution",
                        "id": item_id,
                        "command": "echo hello",
                        "cwd": "/tmp",
                        "status": "inProgress"
                    }
                }),
            )
            .await;
        if cmd_status == "completed" {
            state
                .notify(
                    "item/commandExecution/outputDelta",
                    json!({
                        "threadId": tid,
                        "turnId": turn_id,
                        "itemId": item_id,
                        "delta": "hello\n"
                    }),
                )
                .await;
        }
        state
            .notify(
                "item/completed",
                json!({
                    "threadId": tid,
                    "turnId": turn_id,
                    "item": {
                        "type": "commandExecution",
                        "id": item_id,
                        "command": "echo hello",
                        "cwd": "/tmp",
                        "status": cmd_status,
                        "aggregatedOutput": if cmd_status == "completed" { "hello\n" } else { "" },
                        "exitCode": if cmd_status == "completed" { 0 } else { 1 },
                        "durationMs": 12
                    }
                }),
            )
            .await;
        final_text.push_str(&format!("cmd:{decision}"));
    }

    if prompt.contains("edit") {
        let item_id = format!("fc_{}", state.next_id.fetch_add(1, Ordering::Relaxed));
        let reply = state
            .server_request(
                "item/fileChange/requestApproval",
                json!({
                    "itemId": item_id,
                    "threadId": tid,
                    "turnId": turn_id,
                    "reason": "Update README.md"
                }),
            )
            .await;
        let decision = reply
            .as_ref()
            .and_then(|r| r.get("result"))
            .and_then(|r| r.get("decision"))
            .and_then(Value::as_str)
            .unwrap_or("decline");
        state
            .notify(
                "item/started",
                json!({
                    "threadId": tid,
                    "turnId": turn_id,
                    "item": {
                        "type": "fileChange",
                        "id": item_id,
                        "status": "inProgress",
                        "changes": [{
                            "path": "README.md",
                            "kind": "update",
                            "diff": "--- a/README.md\n+++ b/README.md\n@@ -1 +1 @@\n-old\n+new\n"
                        }]
                    }
                }),
            )
            .await;
        state
            .notify(
                "turn/diff/updated",
                json!({
                    "threadId": tid,
                    "turnId": turn_id,
                    "diff": "--- a/README.md\n+++ b/README.md\n@@ -1 +1 @@\n-old\n+new\n"
                }),
            )
            .await;
        state
            .notify(
                "item/completed",
                json!({
                    "threadId": tid,
                    "turnId": turn_id,
                    "item": {
                        "type": "fileChange",
                        "id": item_id,
                        "status": if decision == "accept" || decision == "acceptForSession" { "completed" } else { "declined" },
                        "changes": [{
                            "path": "README.md",
                            "kind": "update",
                            "diff": "--- a/README.md\n+++ b/README.md\n@@ -1 +1 @@\n-old\n+new\n"
                        }]
                    }
                }),
            )
            .await;
        final_text.push_str(&format!("edit:{decision}"));
    }

    if prompt.contains("followup") {
        final_text.push_str(&super::subagent::followup(&state, &tid, &turn_id).await);
    }
    if prompt.contains("subagent") {
        final_text.push_str(&super::subagent::run(&state, &tid, &turn_id).await);
    }

    if prompt.contains("collab") {
        let item_id = format!("col_{}", state.next_id.fetch_add(1, Ordering::Relaxed));
        state
            .notify(
                "item/started",
                json!({
                    "threadId": tid,
                    "turnId": turn_id,
                    "item": {
                        "type": "collabToolCall",
                        "id": item_id,
                        "tool": "spawn_agent",
                        "status": "inProgress",
                        "senderThreadId": tid,
                        "newThreadId": "thr_sub_1",
                        "prompt": "Check tests"
                    }
                }),
            )
            .await;
        state
            .notify(
                "item/completed",
                json!({
                    "threadId": tid,
                    "turnId": turn_id,
                    "item": {
                        "type": "collabToolCall",
                        "id": item_id,
                        "tool": "spawn_agent",
                        "status": "completed",
                        "senderThreadId": tid,
                        "newThreadId": "thr_sub_1",
                        "prompt": "Check tests",
                        "agentStatus": { "state": "completed" }
                    }
                }),
            )
            .await;
    }

    if prompt.contains("mcp") {
        let item_id = format!("mcp_{}", state.next_id.fetch_add(1, Ordering::Relaxed));
        state
            .notify(
                "item/started",
                json!({
                    "threadId": tid,
                    "turnId": turn_id,
                    "item": {
                        "type": "mcpToolCall",
                        "id": item_id,
                        "server": "oort",
                        "tool": "memory_search",
                        "status": "inProgress",
                        "arguments": { "query": "rust" }
                    }
                }),
            )
            .await;
        state
            .notify(
                "item/completed",
                json!({
                    "threadId": tid,
                    "turnId": turn_id,
                    "item": {
                        "type": "mcpToolCall",
                        "id": item_id,
                        "server": "oort",
                        "tool": "memory_search",
                        "status": "completed",
                        "arguments": { "query": "rust" },
                        "result": { "content": [{ "type": "text", "text": "found 1" }] },
                        "durationMs": 5
                    }
                }),
            )
            .await;
    }

    if prompt.contains("quota") {
        // A sparse update: only the 5-hour window moved.
        let limits = json!({ "primary": { "usedPercent": 85, "windowDurationMins": 300 } });
        state
            .notify(
                "account/rateLimits/updated",
                json!({ "rateLimits": limits }),
            )
            .await;
        state
            .notify(
                "warning",
                json!({ "message": "quota is getting low", "threadId": tid }),
            )
            .await;
        state
            .notify("thread/status/changed", json!({ "threadId": tid }))
            .await;
    }

    if prompt.contains("bad_model") {
        // Like codex rejecting an account-unsupported model: an `error` notification, then a
        // failed turn whose own `error` is null.
        let err = json!({ "message": "The 'x' model is not supported." });
        let params =
            json!({ "threadId": tid, "turnId": turn_id, "willRetry": false, "error": err });
        state.notify("error", params).await;
        status = "failed";
    }

    let late = if prompt.contains("late_resolve") {
        final_text.push_str("late_resolve:done");
        Some(super::notices::late_ask(&state, &tid, &turn_id).await)
    } else {
        None
    };

    if prompt.contains("notices") {
        final_text.push_str(&super::notices::run(&state, &tid, &turn_id).await);
    }

    if prompt.contains("echo_dev") {
        let dev = state.developer.lock().await.get(&tid).cloned();
        final_text.push_str(&format!("dev={} prompt={prompt}", dev.unwrap_or_default()));
    }

    if prompt.contains("echo_args") {
        final_text.push_str(&format!("args={}", state.cli_args.join(" ")));
    }

    if prompt.contains("slow") {
        state
            .notify(
                "item/agentMessage/delta",
                json!({ "threadId": tid, "turnId": turn_id, "itemId": "msg_slow", "delta": "working..." }),
            )
            .await;
        tokio::select! {
            Some(steered) = steer_rx.recv() => {
                final_text.push_str(&format!("steered:{steered}"));
            }
            _ = &mut interrupt_rx => {
                status = "interrupted";
            }
            _ = tokio::time::sleep(std::time::Duration::from_secs(5)) => {
                final_text.push_str("timeout");
            }
        }
    }

    if status == "completed" {
        if final_text.is_empty() {
            final_text = format!("echo:{prompt}");
        }
        state
            .notify(
                "item/reasoning/summaryTextDelta",
                json!({ "threadId": tid, "turnId": turn_id, "itemId": "rs_1", "delta": "thinking..." }),
            )
            .await;
        state
            .notify(
                "item/agentMessage/delta",
                json!({ "threadId": tid, "turnId": turn_id, "itemId": "msg_1", "delta": final_text }),
            )
            .await;
        state
            .notify(
                "item/completed",
                json!({
                    "threadId": tid,
                    "turnId": turn_id,
                    "item": { "type": "agentMessage", "id": "msg_1", "text": final_text }
                }),
            )
            .await;
        state
            .notify(
                "thread/tokenUsage/updated",
                json!({
                    "threadId": tid,
                    "turnId": turn_id,
                    "tokenUsage": {
                        "total": {
                            "totalTokens": 150,
                            "inputTokens": 100,
                            "cachedInputTokens": 20,
                            "outputTokens": 50,
                            "reasoningOutputTokens": 10
                        },
                        "last": {
                            "totalTokens": 150,
                            "inputTokens": 100,
                            "cachedInputTokens": 20,
                            "outputTokens": 50,
                            "reasoningOutputTokens": 10
                        },
                        "modelContextWindow": 200000
                    }
                }),
            )
            .await;
    }

    if let Some(td) = state.threads.lock().await.get_mut(&tid) {
        td.turns.push(json!({
            "id": turn_id,
            "status": status,
            "items": [
                { "type": "userMessage", "id": "u1", "content": [{ "type": "text", "text": prompt }] },
                { "type": "agentMessage", "id": "a1", "text": final_text }
            ]
        }));
    }

    state.active_turns.lock().await.remove(&tid);
    if let Some(id) = late {
        state
            .notify(
                "serverRequest/resolved",
                json!({ "threadId": tid, "requestId": id }),
            )
            .await;
    }
    state
        .notify(
            "turn/completed",
            json!({
                "threadId": tid,
                "turn": {
                    "id": turn_id,
                    "status": status,
                    "items": [],
                    "error": null
                }
            }),
        )
        .await;
}

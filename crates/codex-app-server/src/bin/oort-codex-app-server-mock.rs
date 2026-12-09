//! Deterministic mock `codex app-server` binary for unit and integration testing (#176).
//!
//! Speaks the official newline-delimited JSON-RPC protocol (with `"jsonrpc": "2.0"` omitted)
//! over stdio, supporting `initialize`, `model/list`, `account/*`, `thread/*`, `thread/goal/*`,
//! `turn/start`, `turn/steer`, `turn/interrupt`, server-initiated approvals, elicitations,
//! `-32001` overload simulation, and unknown notification/item resilience testing.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::sync::{Mutex, mpsc, oneshot};

struct ThreadData {
    id: String,
    cwd: String,
    name: Option<String>,
    goal: Option<Value>,
    turns: Vec<Value>,
}

struct ActiveTurn {
    turn_id: String,
    steered_tx: mpsc::Sender<String>,
    interrupt_tx: oneshot::Sender<()>,
}

struct ServerState {
    cli_args: Vec<String>,
    next_id: AtomicU64,
    overload_once: AtomicBool,
    threads: Mutex<BTreeMap<String, ThreadData>>,
    active_turns: Mutex<BTreeMap<String, ActiveTurn>>,
    pending_client_replies: Mutex<BTreeMap<i64, oneshot::Sender<Value>>>,
    out_tx: mpsc::Sender<Value>,
}

impl ServerState {
    async fn send(&self, v: Value) {
        let _ = self.out_tx.send(v).await;
    }

    async fn notify(&self, method: &str, params: Value) {
        self.send(json!({ "method": method, "params": params }))
            .await;
    }

    async fn respond(&self, id: Value, result: Value) {
        self.send(json!({ "id": id, "result": result })).await;
    }

    async fn respond_error(&self, id: Value, code: i64, message: &str) {
        self.send(json!({
            "id": id,
            "error": { "code": code, "message": message }
        }))
        .await;
    }

    async fn server_request(&self, method: &str, params: Value) -> Option<Value> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed) as i64;
        let (tx, rx) = oneshot::channel();
        self.pending_client_replies.lock().await.insert(id, tx);
        self.send(json!({ "id": id, "method": method, "params": params }))
            .await;
        rx.await.ok()
    }
}

#[tokio::main]
async fn main() {
    let cli_args: Vec<String> = std::env::args().skip(1).collect();
    let (out_tx, mut out_rx) = mpsc::channel::<Value>(256);
    tokio::spawn(async move {
        let mut stdout = tokio::io::stdout();
        while let Some(v) = out_rx.recv().await {
            if let Ok(line) = serde_json::to_string(&v) {
                let _ = stdout.write_all(line.as_bytes()).await;
                let _ = stdout.write_all(b"\n").await;
                let _ = stdout.flush().await;
            }
        }
    });

    let state = Arc::new(ServerState {
        cli_args,
        next_id: AtomicU64::new(1000),
        overload_once: AtomicBool::new(false),
        threads: Mutex::new(BTreeMap::new()),
        active_turns: Mutex::new(BTreeMap::new()),
        pending_client_replies: Mutex::new(BTreeMap::new()),
        out_tx,
    });

    let mut lines = BufReader::new(tokio::io::stdin()).lines();
    while let Ok(Some(line)) = lines.next_line().await {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(msg) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };
        let has_method = msg.get("method").and_then(Value::as_str).is_some();
        let id = msg.get("id").cloned();
        if !has_method && let Some(id_val) = id.as_ref().and_then(Value::as_i64) {
            if let Some(tx) = state.pending_client_replies.lock().await.remove(&id_val) {
                let _ = tx.send(msg);
            }
            continue;
        }
        let method = msg
            .get("method")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let params = msg.get("params").cloned().unwrap_or(Value::Null);
        let st = Arc::clone(&state);
        tokio::spawn(async move {
            handle_message(st, id, method, params).await;
        });
    }
}

async fn handle_message(state: Arc<ServerState>, id: Option<Value>, method: String, params: Value) {
    match method.as_str() {
        "initialize" => {
            if let Some(id) = id {
                state
                    .respond(
                        id,
                        json!({
                            "userAgent": "codex-app-server-mock/0.1.0",
                            "platformFamily": "unix",
                            "platformOs": std::env::consts::OS,
                        }),
                    )
                    .await;
            }
        }
        "initialized" => {}
        "model/list" => {
            if let Some(id) = id {
                state
                    .respond(
                        id,
                        json!({
                            "data": [
                                {
                                    "id": "gpt-5.3-codex",
                                    "model": "gpt-5.3-codex",
                                    "displayName": "GPT-5.3 Codex",
                                    "hidden": false,
                                    "isDefault": true,
                                    "defaultReasoningEffort": "medium",
                                    "supportedReasoningEfforts": [
                                        { "reasoningEffort": "low", "description": "Fast responses" },
                                        { "reasoningEffort": "medium", "description": "Balanced" },
                                        { "reasoningEffort": "high", "description": "Deep reasoning" }
                                    ],
                                    "inputModalities": ["text", "image"]
                                },
                                {
                                    "id": "gpt-5.1-codex-mini",
                                    "model": "gpt-5.1-codex-mini",
                                    "displayName": "GPT-5.1 Codex Mini",
                                    "hidden": false,
                                    "isDefault": false,
                                    "defaultReasoningEffort": "low",
                                    "supportedReasoningEfforts": [
                                        { "reasoningEffort": "low", "description": "Fast" },
                                        { "reasoningEffort": "medium", "description": "Balanced" }
                                    ],
                                    "inputModalities": ["text"]
                                }
                            ],
                            "nextCursor": null
                        }),
                    )
                    .await;
            }
        }
        "account/read" => {
            if let Some(id) = id {
                state
                    .respond(
                        id,
                        json!({
                            "account": { "type": "apiKey" },
                            "requiresOpenaiAuth": false
                        }),
                    )
                    .await;
            }
        }
        "account/logout" => {
            if let Some(id) = id {
                state.respond(id, json!({})).await;
            }
        }
        "mcpServerStatus/list" => {
            if let Some(id) = id {
                state
                    .respond(id, json!({ "data": [], "nextCursor": null }))
                    .await;
            }
        }
        "thread/start" => {
            let tid = format!("thr_{}", state.next_id.fetch_add(1, Ordering::Relaxed));
            let cwd = params
                .get("cwd")
                .and_then(Value::as_str)
                .unwrap_or("/")
                .to_string();
            let model = params
                .get("model")
                .and_then(Value::as_str)
                .unwrap_or("gpt-5.3-codex")
                .to_string();
            let td = ThreadData {
                id: tid.clone(),
                cwd: cwd.clone(),
                name: None,
                goal: None,
                turns: vec![],
            };
            state.threads.lock().await.insert(tid.clone(), td);
            let thread = json!({
                "id": tid,
                "sessionId": tid,
                "cwd": cwd,
                "preview": "",
                "createdAt": 1730910000
            });
            state
                .notify("thread/started", json!({ "thread": thread.clone() }))
                .await;
            if let Some(id) = id {
                state
                    .respond(
                        id,
                        json!({
                            "thread": thread,
                            "model": model,
                            "approvalPolicy": "on-request",
                            "reasoningEffort": "medium"
                        }),
                    )
                    .await;
            }
        }
        "thread/resume" => {
            let tid = params
                .get("threadId")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let exists = state.threads.lock().await.contains_key(&tid);
            if !exists {
                // Allow resuming any threadId in mock mode by recreating an entry
                let cwd = params
                    .get("cwd")
                    .and_then(Value::as_str)
                    .unwrap_or("/")
                    .to_string();
                state.threads.lock().await.insert(
                    tid.clone(),
                    ThreadData {
                        id: tid.clone(),
                        cwd,
                        name: None,
                        goal: None,
                        turns: vec![],
                    },
                );
            }
            let threads = state.threads.lock().await;
            let td = &threads[&tid];
            let resp = json!({
                "thread": {
                    "id": td.id,
                    "cwd": td.cwd,
                    "name": td.name,
                },
                "model": "gpt-5.3-codex",
                "approvalPolicy": "on-request",
                "reasoningEffort": "medium"
            });
            drop(threads);
            if let Some(id) = id {
                state.respond(id, resp).await;
            }
        }
        "thread/fork" => {
            let src_id = params
                .get("threadId")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let new_id = format!("thr_fork_{}", state.next_id.fetch_add(1, Ordering::Relaxed));
            let mut threads = state.threads.lock().await;
            let (cwd, name, turns) = threads
                .get(&src_id)
                .map(|t| (t.cwd.clone(), t.name.clone(), t.turns.clone()))
                .unwrap_or_else(|| ("/".into(), None, vec![]));
            threads.insert(
                new_id.clone(),
                ThreadData {
                    id: new_id.clone(),
                    cwd: cwd.clone(),
                    name: name.clone(),
                    goal: None,
                    turns,
                },
            );
            drop(threads);
            if let Some(id) = id {
                state
                    .respond(
                        id,
                        json!({
                            "thread": {
                                "id": new_id,
                                "sessionId": new_id,
                                "cwd": cwd,
                                "name": name,
                                "forkedFromId": src_id
                            }
                        }),
                    )
                    .await;
            }
        }
        "thread/list" => {
            let threads = state.threads.lock().await;
            let data: Vec<Value> = threads
                .values()
                .map(|t| {
                    json!({
                        "id": t.id,
                        "cwd": t.cwd,
                        "name": t.name,
                        "preview": t.name.clone().unwrap_or_else(|| "mock thread".into()),
                        "updatedAt": 1730910000
                    })
                })
                .collect();
            drop(threads);
            if let Some(id) = id {
                state
                    .respond(id, json!({ "data": data, "nextCursor": null }))
                    .await;
            }
        }
        "thread/read" => {
            let tid = params
                .get("threadId")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let threads = state.threads.lock().await;
            let resp = if let Some(t) = threads.get(&tid) {
                json!({
                    "thread": {
                        "id": t.id,
                        "cwd": t.cwd,
                        "name": t.name,
                        "turns": t.turns
                    }
                })
            } else {
                json!({
                    "thread": {
                        "id": tid,
                        "cwd": "/",
                        "turns": []
                    }
                })
            };
            drop(threads);
            if let Some(id) = id {
                state.respond(id, resp).await;
            }
        }
        "thread/unsubscribe" | "thread/archive" => {
            if let Some(id) = id {
                state.respond(id, json!({ "status": "unsubscribed" })).await;
            }
        }
        "thread/name/set" => {
            let tid = params
                .get("threadId")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let name = params
                .get("name")
                .and_then(Value::as_str)
                .map(ToString::to_string);
            if let Some(t) = state.threads.lock().await.get_mut(&tid) {
                t.name = name.clone();
            }
            state
                .notify(
                    "thread/name/updated",
                    json!({ "threadId": tid, "threadName": name }),
                )
                .await;
            if let Some(id) = id {
                state.respond(id, json!({})).await;
            }
        }
        "thread/goal/set" => {
            let tid = params
                .get("threadId")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let mut threads = state.threads.lock().await;
            let td = threads.entry(tid.clone()).or_insert_with(|| ThreadData {
                id: tid.clone(),
                cwd: "/".into(),
                name: None,
                goal: None,
                turns: vec![],
            });
            let objective = params
                .get("objective")
                .and_then(Value::as_str)
                .map(ToString::to_string)
                .or_else(|| {
                    td.goal
                        .as_ref()
                        .and_then(|g| g.get("objective"))
                        .and_then(Value::as_str)
                        .map(ToString::to_string)
                })
                .unwrap_or_default();
            let status = params
                .get("status")
                .and_then(Value::as_str)
                .unwrap_or("active")
                .to_string();
            let goal = json!({
                "threadId": tid,
                "objective": objective,
                "status": status,
                "tokenBudget": params.get("tokenBudget").cloned().unwrap_or(Value::Null),
                "tokensUsed": 120,
                "timeUsedSeconds": 3
            });
            td.goal = Some(goal.clone());
            drop(threads);
            state
                .notify(
                    "thread/goal/updated",
                    json!({ "threadId": tid, "goal": goal.clone() }),
                )
                .await;
            if let Some(id) = id {
                state.respond(id, json!({ "goal": goal })).await;
            }
        }
        "thread/goal/get" => {
            let tid = params.get("threadId").and_then(Value::as_str).unwrap_or("");
            let goal = state
                .threads
                .lock()
                .await
                .get(tid)
                .and_then(|t| t.goal.clone());
            if let Some(id) = id {
                state.respond(id, json!({ "goal": goal })).await;
            }
        }
        "thread/goal/clear" => {
            let tid = params
                .get("threadId")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            if let Some(t) = state.threads.lock().await.get_mut(&tid) {
                t.goal = None;
            }
            state
                .notify("thread/goal/cleared", json!({ "threadId": tid }))
                .await;
            if let Some(id) = id {
                state.respond(id, json!({})).await;
            }
        }
        "turn/start" => {
            let prompt = extract_prompt_text(&params);
            if prompt.contains("overload")
                && !state.overload_once.swap(true, Ordering::AcqRel)
                && let Some(id) = id
            {
                state
                    .respond_error(id, -32001, "Server overloaded; retry later.")
                    .await;
                return;
            }
            let tid = params
                .get("threadId")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let turn_id = format!("turn_{}", state.next_id.fetch_add(1, Ordering::Relaxed));
            let turn_obj = json!({
                "id": turn_id,
                "status": "inProgress",
                "items": [],
                "error": null
            });
            if let Some(id) = id {
                state.respond(id, json!({ "turn": turn_obj.clone() })).await;
            }
            state
                .notify("turn/started", json!({ "threadId": tid, "turn": turn_obj }))
                .await;

            let (steer_tx, steer_rx) = mpsc::channel::<String>(8);
            let (int_tx, int_rx) = oneshot::channel::<()>();
            state.active_turns.lock().await.insert(
                tid.clone(),
                ActiveTurn {
                    turn_id: turn_id.clone(),
                    steered_tx: steer_tx,
                    interrupt_tx: int_tx,
                },
            );
            run_mock_turn(state, tid, turn_id, prompt, steer_rx, int_rx).await;
        }
        "turn/steer" => {
            let tid = params
                .get("threadId")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let text = extract_prompt_text(&params);
            let active = state.active_turns.lock().await;
            if let Some(at) = active.get(&tid) {
                let turn_id = at.turn_id.clone();
                let _ = at.steered_tx.send(text).await;
                drop(active);
                if let Some(id) = id {
                    state.respond(id, json!({ "turnId": turn_id })).await;
                }
            } else {
                drop(active);
                if let Some(id) = id {
                    state
                        .respond_error(id, -32000, "no active turn to steer")
                        .await;
                }
            }
        }
        "turn/interrupt" => {
            let tid = params
                .get("threadId")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            if let Some(at) = state.active_turns.lock().await.remove(&tid) {
                let _ = at.interrupt_tx.send(());
            }
            if let Some(id) = id {
                state.respond(id, json!({})).await;
            }
        }
        other => {
            if let Some(id) = id {
                state
                    .respond_error(id, -32601, &format!("method not found: {other}"))
                    .await;
            }
        }
    }
}

fn extract_prompt_text(params: &Value) -> String {
    params
        .get("input")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|i| i.get("text").and_then(Value::as_str))
                .collect::<Vec<_>>()
                .join("\n")
        })
        .unwrap_or_default()
}

async fn run_mock_turn(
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

    if prompt.contains("cmd") {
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

    if prompt.contains("bad_model") {
        // Like codex rejecting an account-unsupported model: an `error` notification, then a
        // failed turn whose own `error` is null.
        let err = json!({ "message": "The 'x' model is not supported." });
        let params =
            json!({ "threadId": tid, "turnId": turn_id, "willRetry": false, "error": err });
        state.notify("error", params).await;
        status = "failed";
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

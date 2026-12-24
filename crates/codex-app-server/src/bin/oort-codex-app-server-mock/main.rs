//! Deterministic mock `codex app-server` binary for unit and integration testing (#176).
//!
//! Speaks the official newline-delimited JSON-RPC protocol (with `"jsonrpc": "2.0"` omitted)
//! over stdio, supporting `initialize`, `model/list`, `account/*`, `thread/*`, `thread/goal/*`,
//! `turn/start`, `turn/steer`, `turn/interrupt`, server-initiated approvals, elicitations,
//! `review/start`, `thread/compact/start`, `skills/list`, `-32001` overload simulation, and
//! unknown notification/item resilience testing.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::sync::{Mutex, mpsc, oneshot};

mod goal;
mod notices;
mod subagent;
mod turn;
use turn::{extract_prompt_text, run_mock_turn, run_quick_turn};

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
    /// `developerInstructions` of `thread/start` / `thread/resume`, by thread id (`echo_dev`).
    developer: Mutex<BTreeMap<String, String>>,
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
        developer: Mutex::new(BTreeMap::new()),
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

async fn remember_developer(state: &ServerState, tid: &str, params: &Value) {
    if let Some(text) = params.get("developerInstructions").and_then(Value::as_str) {
        state
            .developer
            .lock()
            .await
            .insert(tid.to_string(), text.to_string());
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
        "account/rateLimits/read" => {
            let limits = json!({
                "primary": { "usedPercent": 10, "windowDurationMins": 300, "resetsAt": 1_900_000_000 },
                "secondary": { "usedPercent": 4, "windowDurationMins": 10080 },
                "planType": "plus",
            });
            if let Some(id) = id {
                state.respond(id, json!({ "rateLimits": limits })).await;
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
            remember_developer(&state, &tid, &params).await;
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
            remember_developer(&state, &tid, &params).await;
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
            let resumes = status == "active"
                && objective == goal::RESUME_OBJECTIVE
                && td.goal.as_ref().and_then(|g| g.get("status")) == Some(&json!("paused"));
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
            // A resumed goal's turn starts right away, ahead of everything else (#185).
            let resumed_turn = match resumes {
                true => Some(goal::begin_turn(&state, &tid).await),
                false => None,
            };
            state
                .notify(
                    "thread/goal/updated",
                    json!({ "threadId": tid, "goal": goal.clone() }),
                )
                .await;
            if let Some(id) = id {
                state.respond(id, json!({ "goal": goal })).await;
            }
            if let Some(turn_id) = resumed_turn {
                goal::resumed_turn(&state, &tid, &turn_id).await;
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
        // A structured-output turn (Oort's title job, #181): answers `{"title": …}`.
        "turn/start" if params.get("outputSchema").is_some_and(|v| !v.is_null()) => {
            let prompt = extract_prompt_text(&params);
            let message = prompt
                .split("<message>")
                .nth(1)
                .and_then(|m| m.split("</message>").next())
                .unwrap_or("")
                .trim();
            let words: Vec<&str> = message.split_whitespace().take(3).collect();
            let title = format!("Title: {}", words.join(" "));
            let answer = json!({ "title": title }).to_string();
            let tid = params
                .get("threadId")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let turn_id = format!("turn_{}", state.next_id.fetch_add(1, Ordering::Relaxed));
            let turn = |status: &str| json!({ "id": turn_id, "status": status, "items": [] });
            if let Some(id) = id {
                state
                    .respond(id, json!({ "turn": turn("inProgress") }))
                    .await;
            }
            state
                .notify(
                    "turn/started",
                    json!({ "threadId": tid, "turn": turn("inProgress") }),
                )
                .await;
            let ids = json!({ "threadId": tid, "turnId": turn_id });
            let mut delta = ids.clone();
            delta["itemId"] = json!("title_msg");
            delta["delta"] = json!(answer);
            state.notify("item/agentMessage/delta", delta).await;
            let mut done = ids;
            done["item"] = json!({ "type": "agentMessage", "id": "title_msg", "text": answer });
            state.notify("item/completed", done).await;
            state
                .notify(
                    "turn/completed",
                    json!({ "threadId": tid, "turn": turn("completed") }),
                )
                .await;
        }
        "turn/start" => {
            let mut prompt = extract_prompt_text(&params);
            if params
                .pointer("/collaborationMode/mode")
                .and_then(Value::as_str)
                == Some("plan")
            {
                prompt = format!("[plan] {prompt}");
            }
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
            let goal_run = prompt.contains("goal_run");
            if goal_run {
                goal::start(&state, &tid).await;
            }
            run_mock_turn(
                Arc::clone(&state),
                tid.clone(),
                turn_id,
                prompt,
                steer_rx,
                int_rx,
            )
            .await;
            if goal_run {
                goal::continue_turns(&state, &tid).await;
            }
        }
        "skills/list" => {
            let skill = json!({
                "name": "lint", "description": "Lint the code", "path": "/skills/lint/SKILL.md",
                "enabled": true, "scope": "user",
            });
            let cwd = params.pointer("/cwds/0").cloned().unwrap_or(Value::Null);
            let data = json!([{ "cwd": cwd, "errors": [], "skills": [skill] }]);
            if let Some(id) = id {
                state.respond(id, json!({ "data": data })).await;
            }
        }
        // Fails for as long as the file named by this variable exists.
        "thread/compact/start"
            if std::env::var_os("OORT_CODEX_MOCK_FAIL_COMPACT")
                .is_some_and(|f| std::path::Path::new(&f).exists()) =>
        {
            if let Some(id) = id {
                state.respond_error(id, -32603, "compaction failed").await;
            }
        }
        "review/start" | "thread/compact/start" => {
            let tid = params.get("threadId").and_then(Value::as_str).unwrap_or("");
            let item = match params.get("target") {
                Some(target) => {
                    let review = format!("Review of {target}: no issues found.");
                    json!({ "type": "exitedReviewMode", "id": "rv_1", "review": review })
                }
                None => json!({ "type": "contextCompaction", "id": "cc_1" }),
            };
            run_quick_turn(&state, id, tid, item).await;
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

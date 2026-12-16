//! A scripted ACP agent over stdio, for tests and for trying Oort's ACP integration offline.
//!
//! Every prompt streams a thought and echoes the prompt. Keywords in the prompt add behavior:
//! `plan` (a plan update), `rethink` (a half answer, a thought, then the answer), `tool` (a read tool call with streamed output), `permission` (an
//! execute call that asks `session/request_permission`), `slow` (a long, cancellable answer),
//! `widget` (an `oort` MCP `render_widget` call that asks permission first, then calls the
//! HTTP `oort` server it was given), `codexui` (`render_widget` and `render_canvas` calls
//! reported like `codex-acp` does, arguments wrapped in `{ server, tool, arguments }`), `fail`
//! (a JSON-RPC error).
//!
//! It advertises config options (`model`, `thought_level` and a boolean `fast`), and every
//! answer names the current model and thought level.
//!
//! `relay` starts the stdio `oort` MCP server it was given (the `mcp-relay` of #124), lists its
//! tools and saves a memory through it, and answers with what it found.
//!
//! `usage` (a `usage_update` with a USD cost), `tokens` (token usage on the `session/prompt`
//! response, as the End-Turn Token Usage RFD reports it: input including cache reads, output
//! including thoughts), `title` (a `session_info_update` title), `image` (an image in
//! the message and in a tool result), `elicit` (an `elicitation/create` form) and `blocks` (lists
//! the prompt's content block types); `parallel` (two `session/request_permission` requests
//! sent at once).
//!
//! `OORT_ACP_MOCK_NO_LOAD=1` hides `loadSession`; `OORT_ACP_MOCK_NO_HTTP_MCP=1` reports no
//! HTTP MCP support; `OORT_ACP_MOCK_NO_EMBED=1` reports no `embeddedContext`;
//! `OORT_ACP_MOCK_RESUME=1` advertises `session/resume` and `session/close`;
//! `auto` makes the agent work on by itself after the prompt is answered (a goal auto-turn:
//! message chunks with no `session/prompt`); `autoask` also asks `session/request_permission`
//! in that unprompted turn.
//!
//! `OORT_ACP_MOCK_STEERING=1` advertises `_meta.steering.supported` and accepts
//! `_session/steering`: input that arrives while a prompt runs is `injected` (a `slow` answer
//! says `Steered: <text>`), otherwise the answer is `promptRequired`.
//!
//! `OORT_ACP_MOCK_AUTH=<file>` advertises an `authMethods` entry (`mock_login`) and `logout`,
//! and fails `session/new` with `-32000` until `authenticate` succeeds. Like a real agent's
//! credential store, being signed in is kept in `<file>` (`logout` removes it). The mock
//! always advertises `sessionCapabilities.list` and `fork`: `session/list` reports the sessions
//! it opened plus `mock_ext_1` (an "external" session), and `session/fork` opens a new one.
//! `fsread` reads `README.md` through `fs/read_text_file` and says what it got; `fswrite`
//! writes `mock-written.txt` through `fs/write_text_file` and says whether it worked.
//!
//! `OORT_ACP_MOCK_LOG=<file>` appends the name of every method received to that file, and makes
//! `crash` exit the process the first time it is seen.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::sync::{Mutex, mpsc, oneshot};

pub(crate) type Pending = Arc<Mutex<BTreeMap<u64, oneshot::Sender<Value>>>>;

/// A 1×1 transparent PNG.
pub(crate) const PIXEL_PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg==";

#[derive(Clone)]
pub(crate) struct Agent {
    pub(crate) out: mpsc::Sender<String>,
    pub(crate) pending: Pending,
    pub(crate) next_id: Arc<AtomicU64>,
    pub(crate) cancelled: Arc<Mutex<BTreeMap<String, Arc<AtomicBool>>>>,
    /// Session → config option id → current value.
    pub(crate) config: Arc<Mutex<BTreeMap<String, BTreeMap<String, Value>>>>,
    /// Session → the `mcpServers` it was opened with.
    pub(crate) mcp: Arc<Mutex<BTreeMap<String, Value>>>,
    /// Session → input steered into its running prompt, not yet said.
    pub(crate) steered: Arc<Mutex<BTreeMap<String, Vec<String>>>>,
    /// Sessions with a prompt running.
    pub(crate) running: Arc<Mutex<std::collections::BTreeSet<String>>>,
    /// Sessions opened in this process (session id, cwd), for `session/list`.
    pub(crate) opened: Arc<Mutex<Vec<(String, String)>>>,
}

impl Agent {
    pub(crate) async fn send(&self, v: Value) {
        let _ = self.out.send(v.to_string()).await;
    }

    pub(crate) async fn reply(&self, id: &Value, result: Value) {
        self.send(json!({"jsonrpc": "2.0", "id": id, "result": result}))
            .await;
    }

    pub(crate) async fn update(&self, session: &str, update: Value) {
        self.send(json!({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {"sessionId": session, "update": update}
        }))
        .await;
    }

    pub(crate) async fn text(&self, session: &str, kind: &str, text: &str) {
        self.update(
            session,
            json!({"sessionUpdate": kind, "content": {"type": "text", "text": text}}),
        )
        .await;
    }

    pub(crate) async fn ask(&self, method: &str, params: Value) -> Value {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        self.pending.lock().await.insert(id, tx);
        self.send(json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}))
            .await;
        rx.await.unwrap_or(Value::Null)
    }

    pub(crate) fn modes(current: &str) -> Value {
        json!({
            "currentModeId": current,
            "availableModes": [
                {"id": "default", "name": "Default"},
                {"id": "acceptEdits", "name": "Accept Edits"},
                {"id": "plan", "name": "Plan Mode"}
            ]
        })
    }

    pub(crate) async fn config_of(&self, session: &str) -> BTreeMap<String, Value> {
        self.config
            .lock()
            .await
            .entry(session.to_string())
            .or_insert_with(|| {
                BTreeMap::from([
                    ("model".to_string(), json!("mock-fast")),
                    ("thought_level".to_string(), json!("medium")),
                    ("fast".to_string(), json!(false)),
                ])
            })
            .clone()
    }

    pub(crate) async fn config_options(&self, session: &str) -> Value {
        let c = self.config_of(session).await;
        json!([
            {"id": "model", "name": "Model", "category": "model", "type": "select",
             "currentValue": c["model"],
             "options": [
                {"group": "mock", "name": "Mock models", "options": [
                    {"value": "mock-fast", "name": "Mock Fast", "description": "Quick answers"},
                    {"value": "mock-smart", "name": "Mock Smart", "description": "Careful answers"}
                ]}
             ]},
            {"id": "thought_level", "name": "Thinking", "category": "thought_level", "type": "select",
             "currentValue": c["thought_level"],
             "options": [
                {"value": "low", "name": "Low"},
                {"value": "medium", "name": "Medium"},
                {"value": "high", "name": "High"}
             ]},
            {"id": "fast", "name": "Fast mode", "description": "Shorter answers", "type": "boolean",
             "currentValue": c["fast"]}
        ])
    }

    pub(crate) async fn flag(&self, session: &str) -> Arc<AtomicBool> {
        self.cancelled
            .lock()
            .await
            .entry(session.to_string())
            .or_default()
            .clone()
    }
}

mod prompt;

impl Agent {
    /// A turn the agent starts by itself: updates (and a permission request) with no prompt.
    /// Calls a tool of the HTTP `oort` MCP server the session was opened with. Returns whether
    /// it succeeded and its text.
    pub(crate) async fn call_oort(&self, session: &str, tool: &str, args: Value) -> (bool, String) {
        let server = self.mcp.lock().await.get(session).and_then(|servers| {
            let s = servers.as_array()?.iter().find(|s| s["name"] == "oort")?;
            let url = s["url"].as_str()?.to_string();
            let headers: Vec<(String, String)> = s["headers"]
                .as_array()
                .map(|arr| {
                    arr.iter()
                        .filter_map(|h| {
                            Some((
                                h["name"].as_str()?.to_string(),
                                h["value"].as_str()?.to_string(),
                            ))
                        })
                        .collect()
                })
                .unwrap_or_default();
            Some((url, headers))
        });
        let Some((url, headers)) = server else {
            return (false, "no HTTP `oort` MCP server".to_string());
        };
        let body = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
                          "params": {"name": tool, "arguments": args}});
        let reply: Result<Value, _> = async {
            let mut req = reqwest::Client::new().post(&url);
            for (k, v) in &headers {
                req = req.header(k, v);
            }
            req.json(&body).send().await?.json().await
        }
        .await;
        match reply {
            Ok(v) => (
                v.pointer("/result/isError") == Some(&json!(false)),
                v.pointer("/result/content/0/text")
                    .and_then(Value::as_str)
                    .map_or_else(|| v.to_string(), str::to_string),
            ),
            Err(e) => (false, format!("MCP call failed: {e}")),
        }
    }

    /// Reports a tool call done (or failed) with `text` as its content.
    pub(crate) async fn finish_tool(&self, session: &str, call: &str, ok: bool, text: &str) {
        self.update(
            session,
            json!({
                "sessionUpdate": "tool_call_update", "toolCallId": call,
                "status": if ok { "completed" } else { "failed" },
                "content": [{"type": "content", "content": {"type": "text", "text": text}}]
            }),
        )
        .await;
    }

    pub(crate) async fn auto_turn(&self, session: &str, ask: bool) {
        tokio::time::sleep(Duration::from_millis(300)).await;
        self.text(session, "agent_thought_chunk", "Continuing the goal.")
            .await;
        for part in ["Auto: ", "working ", "on the goal. "] {
            self.text(session, "agent_message_chunk", part).await;
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        if ask {
            self.update(
                session,
                json!({
                    "sessionUpdate": "tool_call", "toolCallId": "call_auto",
                    "title": "Run goal step", "kind": "execute", "status": "pending",
                    "rawInput": {"command": "echo goal"}
                }),
            )
            .await;
            let answer = self
                .ask(
                    "session/request_permission",
                    json!({
                        "sessionId": session,
                        "toolCall": {"toolCallId": "call_auto"},
                        "options": [
                            {"optionId": "allow", "name": "Allow", "kind": "allow_once"},
                            {"optionId": "deny", "name": "Deny", "kind": "reject_once"}
                        ]
                    }),
                )
                .await;
            let outcome = answer
                .pointer("/outcome/optionId")
                .and_then(Value::as_str)
                .unwrap_or("cancelled")
                .to_string();
            self.update(
                session,
                json!({
                    "sessionUpdate": "tool_call_update", "toolCallId": "call_auto",
                    "status": if outcome == "allow" { "completed" } else { "failed" },
                    "content": [{"type": "content", "content": {"type": "text", "text": "goal"}}]
                }),
            )
            .await;
            self.text(
                session,
                "agent_message_chunk",
                &format!("Auto permission: {outcome}. "),
            )
            .await;
        }
        self.text(session, "agent_message_chunk", "Auto done.")
            .await;
    }

    pub(crate) async fn handle(&self, msg: Value) {
        let id = msg.get("id").cloned().filter(|v| !v.is_null());
        let Some(method) = msg.get("method").and_then(Value::as_str) else {
            // A response to one of our requests.
            if let Some(n) = id.as_ref().and_then(Value::as_u64)
                && let Some(tx) = self.pending.lock().await.remove(&n)
            {
                let _ = tx.send(
                    msg.get("result")
                        .cloned()
                        .unwrap_or_else(|| msg.get("error").cloned().unwrap_or(Value::Null)),
                );
            }
            return;
        };
        if let Ok(path) = std::env::var("OORT_ACP_MOCK_LOG") {
            use std::io::Write;
            if let Ok(mut f) = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(path)
            {
                let _ = writeln!(f, "{method}");
            }
        }
        let params = msg.get("params").cloned().unwrap_or(Value::Null);
        match (method, id) {
            ("initialize", Some(id)) => {
                let load = std::env::var("OORT_ACP_MOCK_NO_LOAD").is_err();
                let http_mcp = std::env::var("OORT_ACP_MOCK_NO_HTTP_MCP").is_err();
                let embed = std::env::var("OORT_ACP_MOCK_NO_EMBED").is_err();
                let resume = std::env::var("OORT_ACP_MOCK_RESUME").is_ok();
                let steering = std::env::var("OORT_ACP_MOCK_STEERING").is_ok();
                let auth = std::env::var("OORT_ACP_MOCK_AUTH").is_ok();
                let mut sessions = if resume {
                    json!({"resume": {}, "close": {}})
                } else {
                    json!({})
                };
                sessions["list"] = json!({});
                sessions["fork"] = json!({});
                self.reply(&id, json!({
                    "_meta": {"steering": {"supported": steering}},
                    "protocolVersion": 1,
                    "agentCapabilities": {
                        "loadSession": load,
                        "promptCapabilities": {"image": true, "audio": false, "embeddedContext": embed},
                        "mcpCapabilities": {"http": http_mcp, "sse": false},
                        "sessionCapabilities": sessions,
                        "auth": if auth { json!({"logout": {}}) } else { json!({}) }
                    },
                    "authMethods": if auth {
                        json!([{"id": "mock_login", "name": "Mock login", "description": "Signs the mock in"}])
                    } else {
                        json!([])
                    },
                    "agentInfo": {"name": "oort-acp-mock", "title": "Mock ACP agent", "version": "1.0.0"}
                }))
                .await;
            }
            ("authenticate", Some(id)) => {
                if params["methodId"] == "mock_login" {
                    if let Ok(f) = std::env::var("OORT_ACP_MOCK_AUTH") {
                        let _ = std::fs::write(f, "signed in");
                    }
                    self.reply(&id, json!({})).await;
                } else {
                    self.send(json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32602, "message": "unknown auth method"}}))
                        .await;
                }
            }
            ("logout", Some(id)) => {
                if let Ok(f) = std::env::var("OORT_ACP_MOCK_AUTH") {
                    let _ = std::fs::remove_file(f);
                }
                self.reply(&id, json!({})).await;
            }
            ("session/list", Some(id)) => {
                let cwd = params["cwd"].as_str().map(str::to_string);
                let mut sessions: Vec<Value> = self
                    .opened
                    .lock()
                    .await
                    .iter()
                    .filter(|(_, c)| cwd.as_ref().is_none_or(|w| w == c))
                    .map(|(s, c)| json!({"sessionId": s, "cwd": c, "title": format!("Mock session {s}")}))
                    .collect();
                sessions.push(json!({
                    "sessionId": "mock_ext_1",
                    "cwd": cwd.clone().unwrap_or_else(|| "/".into()),
                    "title": "External mock session",
                    "updatedAt": "2026-01-01T00:00:00Z"
                }));
                self.reply(&id, json!({"sessions": sessions})).await;
            }
            ("session/fork", Some(id)) => {
                let sid = format!("mock_fork_{}", self.next_id.fetch_add(1, Ordering::Relaxed));
                let cwd = params["cwd"].as_str().unwrap_or("/").to_string();
                self.opened.lock().await.push((sid.clone(), cwd));
                let config = self.config_options(&sid).await;
                self.reply(
                    &id,
                    json!({"sessionId": sid, "modes": Self::modes("default"), "configOptions": config}),
                )
                .await;
            }
            ("session/new", Some(id))
                if std::env::var("OORT_ACP_MOCK_AUTH")
                    .is_ok_and(|f| !std::path::Path::new(&f).exists()) =>
            {
                self.send(json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32000, "message": "Authentication required"}}))
                    .await;
            }
            ("session/new", Some(id)) => {
                let sid = format!("mock_{}", self.next_id.fetch_add(1, Ordering::Relaxed));
                let cwd = params["cwd"].as_str().unwrap_or("/").to_string();
                self.opened.lock().await.push((sid.clone(), cwd));
                let servers = params["mcpServers"].as_array().map_or(0, Vec::len);
                self.mcp
                    .lock()
                    .await
                    .insert(sid.clone(), params["mcpServers"].clone());
                let config = self.config_options(&sid).await;
                self.reply(
                    &id,
                    json!({"sessionId": sid, "modes": Self::modes("default"), "configOptions": config}),
                )
                .await;
                // Like real agents, the commands follow a moment after the answer.
                tokio::time::sleep(Duration::from_millis(150)).await;
                self.update(&sid, json!({
                    "sessionUpdate": "available_commands_update",
                    "availableCommands": [
                        {"name": "review", "description": "Review the current changes"},
                        {"name": "mcp-count", "description": format!("{servers} MCP server(s) forwarded")}
                    ]
                }))
                .await;
            }
            ("session/load", Some(id)) => {
                let sid = params["sessionId"].as_str().unwrap_or_default().to_string();
                // Replays history, as the spec asks; a client already showing it ignores this.
                self.text(&sid, "user_message_chunk", "earlier question")
                    .await;
                self.text(&sid, "agent_message_chunk", "earlier answer")
                    .await;
                let config = self.config_options(&sid).await;
                self.reply(
                    &id,
                    json!({"modes": Self::modes("default"), "configOptions": config}),
                )
                .await;
            }
            ("session/resume", Some(id)) => {
                // No replay: the client already has the history.
                let sid = params["sessionId"].as_str().unwrap_or_default().to_string();
                let config = self.config_options(&sid).await;
                self.reply(
                    &id,
                    json!({"modes": Self::modes("default"), "configOptions": config}),
                )
                .await;
            }
            ("session/close", Some(id)) => self.reply(&id, json!({})).await,
            ("session/set_mode", Some(id)) => {
                let sid = params["sessionId"].as_str().unwrap_or_default().to_string();
                let mode = params["modeId"].as_str().unwrap_or("default").to_string();
                self.reply(&id, json!({})).await;
                self.update(
                    &sid,
                    json!({"sessionUpdate": "current_mode_update", "currentModeId": mode}),
                )
                .await;
            }
            ("session/set_config_option", Some(id)) => {
                let sid = params["sessionId"].as_str().unwrap_or_default().to_string();
                let key = params["configId"].as_str().unwrap_or_default().to_string();
                let value = params["value"].clone();
                let ok = match key.as_str() {
                    "model" => ["mock-fast", "mock-smart"].contains(&value.as_str().unwrap_or("")),
                    "thought_level" => {
                        ["low", "medium", "high"].contains(&value.as_str().unwrap_or(""))
                    }
                    "fast" => value.is_boolean() && params["type"] == "boolean",
                    _ => false,
                };
                if !ok {
                    self.send(json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32602, "message": "invalid config option"}}))
                        .await;
                    return;
                }
                self.config_of(&sid).await;
                if let Some(c) = self.config.lock().await.get_mut(&sid) {
                    c.insert(key, value);
                }
                let config = self.config_options(&sid).await;
                self.reply(&id, json!({"configOptions": config})).await;
            }
            ("session/prompt", Some(id)) => {
                let me = self.clone();
                tokio::spawn(async move { me.prompt(id, params).await });
            }
            ("_session/steering", Some(id)) if std::env::var("OORT_ACP_MOCK_STEERING").is_ok() => {
                let sid = params["sessionId"].as_str().unwrap_or_default().to_string();
                let text: Vec<String> = params["prompt"]
                    .as_array()
                    .map(|b| {
                        b.iter()
                            .filter_map(|b| b.get("text").and_then(Value::as_str))
                            .map(str::to_string)
                            .collect()
                    })
                    .unwrap_or_default();
                if self.running.lock().await.contains(&sid) {
                    self.steered
                        .lock()
                        .await
                        .entry(sid)
                        .or_default()
                        .push(text.join("\n"));
                    self.reply(&id, json!({"outcome": "injected"})).await;
                } else {
                    self.reply(
                        &id,
                        json!({"outcome": "promptRequired", "reason": "noRunningTurn"}),
                    )
                    .await;
                }
            }
            ("session/cancel", None) => {
                let sid = params["sessionId"].as_str().unwrap_or_default();
                self.flag(sid).await.store(true, Ordering::Relaxed);
            }
            (_, Some(id)) => {
                self.send(json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32601, "message": "method not found"}}))
                    .await;
            }
            _ => {}
        }
    }
}

#[tokio::main]
async fn main() {
    let (tx, mut rx) = mpsc::channel::<String>(256);
    tokio::spawn(async move {
        let mut stdout = tokio::io::stdout();
        while let Some(line) = rx.recv().await {
            let _ = stdout.write_all(line.as_bytes()).await;
            let _ = stdout.write_all(b"\n").await;
            let _ = stdout.flush().await;
        }
    });
    eprintln!("oort-acp-mock ready");
    let agent = Agent {
        out: tx,
        pending: Pending::default(),
        next_id: Arc::new(AtomicU64::new(1000)),
        cancelled: Arc::default(),
        config: Arc::default(),
        mcp: Arc::default(),
        steered: Arc::default(),
        running: Arc::default(),
        opened: Arc::default(),
    };
    let mut lines = BufReader::new(tokio::io::stdin()).lines();
    while let Ok(Some(line)) = lines.next_line().await {
        if let Ok(msg) = serde_json::from_str::<Value>(&line) {
            agent.handle(msg).await;
        }
    }
}

/// Starts the stdio MCP server named `oort` from `servers`, lists its tools and calls
/// `memory_save`. Returns a one-line report (`tools: a,b · saved: ok`) or what went wrong.
async fn use_stdio_oort(servers: &Value) -> String {
    use tokio::process::Command;
    let Some(server) = servers.as_array().and_then(|list| {
        list.iter()
            .find(|s| s["name"] == "oort" && s.get("command").is_some())
    }) else {
        return "no stdio `oort` server".to_string();
    };
    let mut cmd = Command::new(server["command"].as_str().unwrap_or_default());
    for a in server["args"].as_array().into_iter().flatten() {
        cmd.arg(a.as_str().unwrap_or_default());
    }
    for e in server["env"].as_array().into_iter().flatten() {
        cmd.env(
            e["name"].as_str().unwrap_or_default(),
            e["value"].as_str().unwrap_or_default(),
        );
    }
    cmd.stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .kill_on_drop(true);
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => return format!("could not start the server: {e}"),
    };
    let mut stdin = child.stdin.take().unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    let mut call = async |msg: Value| -> Option<Value> {
        stdin.write_all(format!("{msg}\n").as_bytes()).await.ok()?;
        msg.get("id")?;
        let line = tokio::time::timeout(Duration::from_secs(10), lines.next_line())
            .await
            .ok()?
            .ok()??;
        serde_json::from_str(&line).ok()
    };
    let init = call(json!({"jsonrpc": "2.0", "id": 1, "method": "initialize",
        "params": {"protocolVersion": "2025-06-18", "capabilities": {},
                   "clientInfo": {"name": "oort-acp-mock", "version": "1.0.0"}}}))
    .await;
    if init
        .as_ref()
        .and_then(|v| v.pointer("/result/serverInfo"))
        .is_none()
    {
        return format!("initialize failed: {init:?}");
    }
    call(json!({"jsonrpc": "2.0", "method": "notifications/initialized"})).await;
    let tools: Vec<String> = call(json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}))
        .await
        .and_then(|v| v.pointer("/result/tools").cloned())
        .and_then(|t| t.as_array().cloned())
        .unwrap_or_default()
        .iter()
        .filter_map(|t| t["name"].as_str().map(str::to_string))
        .collect();
    let saved = call(json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call",
        "params": {"name": "memory_save",
                   "arguments": {"title": "relayed", "content": "saved through mcp-relay"}}}))
    .await;
    let saved = match saved {
        Some(v) if v.pointer("/result/isError") == Some(&json!(false)) => "ok".to_string(),
        other => format!("{other:?}"),
    };
    drop(stdin);
    let _ = tokio::time::timeout(Duration::from_secs(5), child.wait()).await;
    format!("tools: {} · saved: {saved}", tools.join(","))
}

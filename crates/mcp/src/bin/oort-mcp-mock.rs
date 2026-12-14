//! Minimal stdio MCP server for tests and demos.
//!
//! Tools (listed 2 per page to exercise pagination, deliberately unsorted):
//! `zeta_write` (side effects), `alpha_read` (readOnlyHint), `echo` (readOnlyHint),
//! `fail` (returns `isError: true`), `slow` (sleeps 30s), `crash` (exits the process).
//!
//! Prompts (paginated): `review_pr`, `summarize_issue`, `greeting`.
//! Resources (paginated): `mock://docs/readme.md`, `mock://data/config.json`, `mock://assets/pixel.png`.
//! Resource Templates: `mock://docs/{path}`.
//! Roots verification: records responses to `roots/list` (after `notifications/initialized` and
//! `notifications/roots/list_changed`) readable via `mock://state/roots`.
//!
//! Newer features: `ask` (asks the client with `elicitation/create`), `progress` (three
//! `notifications/progress`), `grow` (adds the tool `extra` and sends
//! `notifications/tools/list_changed`), `long_task` (`taskSupport: required`: runs as a task
//! that completes after a moment), and the skills extension with one skill,
//! `skill://mock/greet/SKILL.md`.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

use sha2::{Digest, Sha256};
use tokio::sync::oneshot;

use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::sync::Mutex;

fn tools() -> Vec<Value> {
    // Keys intentionally out of order: clients must not depend on server key order.
    let raw = r#"[
      {"name":"zeta_write","description":"Write a note (side effects)",
       "inputSchema":{"type":"object","required":["text"],"properties":{"text":{"type":"string"}}},
       "annotations":{"destructiveHint":true}},
      {"name":"alpha_read","description":"Read a path",
       "inputSchema":{"properties":{"path":{"type":"string"},"limit":{"type":"integer"}},"type":"object"},
       "annotations":{"readOnlyHint":true}},
      {"name":"echo","title":"Echo","inputSchema":{"type":"object","properties":{"text":{"type":"string"}}},
       "annotations":{"readOnlyHint":true}},
      {"name":"fail","description":"Always fails","inputSchema":{"type":"object"}},
      {"name":"slow","description":"Sleeps for 30 seconds","inputSchema":{"type":"object"},
       "annotations":{"readOnlyHint":true}},
      {"name":"crash","description":"Exits the server","inputSchema":{}},
      {"name":"ask","description":"Asks the user for a name","inputSchema":{"type":"object"}},
      {"name":"progress","description":"Reports progress","inputSchema":{"type":"object"}},
      {"name":"grow","description":"Adds a tool","inputSchema":{"type":"object"}},
      {"name":"long_task","description":"Runs as a task","inputSchema":{"type":"object"},
       "execution":{"taskSupport":"required"}}
    ]"#;
    let mut all: Vec<Value> = serde_json::from_str(raw).unwrap();
    if GROWN.load(Ordering::Relaxed) {
        all.push(
            json!({"name":"extra","description":"Added later","inputSchema":{"type":"object"}}),
        );
    }
    all
}

static GROWN: AtomicBool = AtomicBool::new(false);

const SKILL_URI: &str = "skill://mock/greet/SKILL.md";
const SKILL_MD: &str =
    "---\nname: greet\ndescription: Greets people warmly\n---\n\nSay hello by name.\n";

fn skill_entry() -> Value {
    let digest = Sha256::digest(SKILL_MD.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>();
    json!({
        "uri": SKILL_URI,
        "frontmatter": { "name": "greet", "description": "Greets people warmly" },
        "resources": [{ "uri": SKILL_URI, "digest": format!("sha256:{digest}"), "size": SKILL_MD.len() }]
    })
}

fn prompts() -> Vec<Value> {
    json!([
        {
            "name": "review_pr",
            "title": "Review Pull Request",
            "description": "Review a pull request diff with inline security and style checks",
            "arguments": [
                { "name": "repo", "description": "owner/repo", "required": true },
                { "name": "pr_number", "description": "PR number", "required": true },
                { "name": "focus", "description": "Optional focus area", "required": false }
            ]
        },
        {
            "name": "summarize_issue",
            "title": "Summarize Issue",
            "description": "Summarize issue thread, linked PRs, and acceptance criteria",
            "arguments": [
                { "name": "issue_number", "description": "Issue number", "required": true }
            ]
        },
        {
            "name": "greeting",
            "description": "Simple prompt with optional name",
            "arguments": [
                { "name": "name", "required": false }
            ]
        }
    ])
    .as_array()
    .unwrap()
    .clone()
}

fn resources() -> Vec<Value> {
    json!([
        {
            "uri": "mock://docs/readme.md",
            "name": "README.md",
            "description": "Mock repository overview and setup instructions",
            "mimeType": "text/markdown"
        },
        {
            "uri": "mock://data/config.json",
            "name": "config.json",
            "description": "Mock JSON configuration",
            "mimeType": "application/json"
        },
        {
            "uri": "mock://assets/pixel.png",
            "name": "pixel.png",
            "description": "1x1 transparent PNG",
            "mimeType": "image/png"
        }
    ])
    .as_array()
    .unwrap()
    .clone()
}

fn resource_templates() -> Vec<Value> {
    json!([
        {
            "uriTemplate": "mock://docs/{path}",
            "name": "docs",
            "description": "Read any mock documentation file by relative path",
            "mimeType": "text/plain"
        }
    ])
    .as_array()
    .unwrap()
    .clone()
}

// 1x1 transparent PNG in base64.
const PIXEL_PNG_B64: &str =
    "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNkYAAAAAYAAjCB0C8AAAAASUVORK5CYII=";

type Out = Arc<Mutex<tokio::io::Stdout>>;

#[derive(Default)]
struct RootsState {
    roots: Vec<Value>,
    list_changed_count: u64,
    list_responses: u64,
}

type SharedState = Arc<Mutex<RootsState>>;

/// Requests this server sent and the client has not answered yet.
type Waiting = Arc<Mutex<BTreeMap<String, oneshot::Sender<Value>>>>;

#[derive(Clone)]
struct Ctx {
    out: Out,
    state: SharedState,
    waiting: Waiting,
    tasks: Arc<Mutex<BTreeMap<String, Option<Value>>>>,
    next: Arc<AtomicU64>,
}

impl Ctx {
    /// Sends a request to the client and waits for its result.
    async fn ask(&self, method: &str, params: Value) -> Value {
        let rid = format!("srv-{}", self.next.fetch_add(1, Ordering::Relaxed));
        let (tx, rx) = oneshot::channel();
        self.waiting.lock().await.insert(rid.clone(), tx);
        send(
            &self.out,
            json!({ "jsonrpc": "2.0", "id": rid, "method": method, "params": params }),
        )
        .await;
        rx.await.unwrap_or(Value::Null)
    }
}

async fn send(out: &Out, v: Value) {
    let mut line = serde_json::to_vec(&v).unwrap();
    line.push(b'\n');
    let mut o = out.lock().await;
    let _ = o.write_all(&line).await;
    let _ = o.flush().await;
}

fn text(t: impl Into<String>, is_error: bool) -> Value {
    json!({ "content": [{ "type": "text", "text": t.into() }], "isError": is_error })
}

async fn handle(cx: Ctx, id: Value, method: String, params: Value) {
    let (out, state) = (cx.out.clone(), cx.state.clone());
    let result = match method.as_str() {
        "initialize" => json!({
            "protocolVersion": params["protocolVersion"],
            "capabilities": {
                "tools": { "listChanged": true },
                "prompts": { "listChanged": true },
                "resources": { "listChanged": true },
                "tasks": { "cancel": {}, "requests": { "tools": { "call": {} } } },
                "extensions": { "io.modelcontextprotocol/skills": {} }
            },
            "serverInfo": { "name": "oort-mcp-mock", "version": "0.1.0" }
        }),
        "tools/list" => {
            let all = tools();
            let start: usize = params["cursor"]
                .as_str()
                .and_then(|c| c.parse().ok())
                .unwrap_or(0);
            let page: Vec<Value> = all.iter().skip(start).take(2).cloned().collect();
            let mut r = json!({ "tools": page });
            if start + 2 < all.len() {
                r["nextCursor"] = json!((start + 2).to_string());
            }
            r
        }
        "tools/call" => {
            let args = &params["arguments"];
            match params["name"].as_str().unwrap_or_default() {
                "echo" => text(args["text"].as_str().unwrap_or_default(), false),
                "alpha_read" => text(
                    format!("contents of {}", args["path"].as_str().unwrap_or("?")),
                    false,
                ),
                "zeta_write" => text(
                    format!("wrote: {}", args["text"].as_str().unwrap_or_default()),
                    false,
                ),
                "fail" => text("boom: the tool failed", true),
                "slow" => {
                    tokio::time::sleep(Duration::from_secs(30)).await;
                    text("finally", false)
                }
                "crash" => std::process::exit(3),
                "ask" => {
                    let answer = cx
                        .ask(
                            "elicitation/create",
                            json!({ "message": "Your name?", "requestedSchema": {
                                "type": "object", "properties": { "name": { "type": "string" } },
                                "required": ["name"] } }),
                        )
                        .await;
                    text(format!("answer: {answer}"), false)
                }
                "progress" => {
                    let token = params.pointer("/_meta/progressToken").cloned();
                    for i in 1..=3 {
                        send(
                            &out,
                            json!({ "jsonrpc": "2.0", "method": "notifications/progress",
                            "params": { "progressToken": token, "progress": i, "total": 3, "message": "step" } }),
                        )
                        .await;
                    }
                    text("done", false)
                }
                "grow" => {
                    GROWN.store(true, Ordering::Relaxed);
                    send(
                        &out,
                        json!({ "jsonrpc": "2.0", "method": "notifications/tools/list_changed" }),
                    )
                    .await;
                    text("grown", false)
                }
                "long_task" => {
                    if params.get("task").is_none() {
                        send(
                            &out,
                            json!({ "jsonrpc": "2.0", "id": id,
                            "error": { "code": -32600, "message": "Task augmentation required for tools/call requests" } }),
                        )
                        .await;
                        return;
                    }
                    let task_id = format!("task-{}", cx.next.fetch_add(1, Ordering::Relaxed));
                    cx.tasks.lock().await.insert(task_id.clone(), None);
                    let tasks = cx.tasks.clone();
                    let tid = task_id.clone();
                    tokio::spawn(async move {
                        tokio::time::sleep(Duration::from_millis(300)).await;
                        tasks
                            .lock()
                            .await
                            .insert(tid, Some(text("task finished", false)));
                    });
                    json!({ "task": { "taskId": task_id, "status": "working",
                        "createdAt": "2025-11-25T10:30:00Z", "lastUpdatedAt": "2025-11-25T10:30:00Z",
                        "ttl": 60000, "pollInterval": 100 } })
                }
                other => {
                    send(
                        &out,
                        json!({ "jsonrpc": "2.0", "id": id,
                        "error": { "code": -32602, "message": format!("unknown tool: {other}") } }),
                    )
                    .await;
                    return;
                }
            }
        }
        "prompts/list" => {
            let all = prompts();
            let start: usize = params["cursor"]
                .as_str()
                .and_then(|c| c.parse().ok())
                .unwrap_or(0);
            let page: Vec<Value> = all.iter().skip(start).take(2).cloned().collect();
            let mut r = json!({ "prompts": page });
            if start + 2 < all.len() {
                r["nextCursor"] = json!((start + 2).to_string());
            }
            r
        }
        "prompts/get" => {
            let args = &params["arguments"];
            match params["name"].as_str().unwrap_or_default() {
                "review_pr" => {
                    let repo = args["repo"].as_str().unwrap_or("");
                    let pr = args["pr_number"].as_str().unwrap_or("");
                    if repo.is_empty() || pr.is_empty() {
                        send(
                            &out,
                            json!({ "jsonrpc": "2.0", "id": id,
                            "error": { "code": -32602, "message": "repo and pr_number are required" } }),
                        )
                        .await;
                        return;
                    }
                    let focus = args["focus"]
                        .as_str()
                        .filter(|s| !s.is_empty())
                        .map(|f| format!(" Focus on: {f}."))
                        .unwrap_or_default();
                    json!({
                        "description": "Review pull request",
                        "messages": [
                            {
                                "role": "user",
                                "content": {
                                    "type": "text",
                                    "text": format!("Review PR #{pr} in {repo}.{focus}")
                                }
                            }
                        ]
                    })
                }
                "summarize_issue" => {
                    let issue = args["issue_number"].as_str().unwrap_or("");
                    if issue.is_empty() {
                        send(
                            &out,
                            json!({ "jsonrpc": "2.0", "id": id,
                            "error": { "code": -32602, "message": "issue_number is required" } }),
                        )
                        .await;
                        return;
                    }
                    json!({
                        "description": "Summarize issue",
                        "messages": [
                            {
                                "role": "user",
                                "content": {
                                    "type": "text",
                                    "text": format!("Summarize issue #{issue} and its acceptance criteria.")
                                }
                            }
                        ]
                    })
                }
                "greeting" => {
                    let who = args["name"]
                        .as_str()
                        .filter(|s| !s.is_empty())
                        .unwrap_or("world");
                    json!({
                        "description": "Greeting",
                        "messages": [
                            {
                                "role": "user",
                                "content": { "type": "text", "text": format!("Hello, {who}!") }
                            }
                        ]
                    })
                }
                other => {
                    send(
                        &out,
                        json!({ "jsonrpc": "2.0", "id": id,
                        "error": { "code": -32602, "message": format!("unknown prompt: {other}") } }),
                    )
                    .await;
                    return;
                }
            }
        }
        "resources/list" => {
            let all = resources();
            let start: usize = params["cursor"]
                .as_str()
                .and_then(|c| c.parse().ok())
                .unwrap_or(0);
            let page: Vec<Value> = all.iter().skip(start).take(2).cloned().collect();
            let mut r = json!({ "resources": page });
            if start + 2 < all.len() {
                r["nextCursor"] = json!((start + 2).to_string());
            }
            r
        }
        "resources/templates/list" => json!({
            "resourceTemplates": resource_templates()
        }),
        "resources/read" => {
            let uri = params["uri"].as_str().unwrap_or_default();
            match uri {
                "mock://docs/readme.md" => json!({
                    "contents": [{
                        "uri": uri,
                        "mimeType": "text/markdown",
                        "text": "# Mock Project\n\nWelcome to oort-mcp-mock."
                    }]
                }),
                "mock://data/config.json" => json!({
                    "contents": [{
                        "uri": uri,
                        "mimeType": "application/json",
                        "text": "{\"env\":\"test\",\"version\":1}"
                    }]
                }),
                "mock://assets/pixel.png" => json!({
                    "contents": [{
                        "uri": uri,
                        "mimeType": "image/png",
                        "blob": PIXEL_PNG_B64
                    }]
                }),
                SKILL_URI => json!({
                    "contents": [{ "uri": uri, "mimeType": "text/markdown", "text": SKILL_MD }]
                }),
                "mock://state/roots" => {
                    let s = state.lock().await;
                    let payload = json!({
                        "roots": s.roots,
                        "listChangedCount": s.list_changed_count,
                        "listResponses": s.list_responses
                    });
                    json!({
                        "contents": [{
                            "uri": uri,
                            "mimeType": "application/json",
                            "text": payload.to_string()
                        }]
                    })
                }
                other if other.starts_with("mock://docs/") => {
                    let rel = &other["mock://docs/".len()..];
                    json!({
                        "contents": [{
                            "uri": other,
                            "mimeType": "text/plain",
                            "text": format!("Doc content for {rel}")
                        }]
                    })
                }
                other => {
                    send(
                        &out,
                        json!({ "jsonrpc": "2.0", "id": id,
                        "error": { "code": -32602, "message": format!("unknown resource: {other}") } }),
                    )
                    .await;
                    return;
                }
            }
        }
        "tasks/get" | "tasks/result" | "tasks/cancel" => {
            let task_id = params["taskId"].as_str().unwrap_or_default().to_string();
            loop {
                let done = cx.tasks.lock().await.get(&task_id).cloned();
                match (method.as_str(), done) {
                    (_, None) => {
                        send(
                            &out,
                            json!({ "jsonrpc": "2.0", "id": id,
                            "error": { "code": -32602, "message": "unknown task" } }),
                        )
                        .await;
                        return;
                    }
                    ("tasks/result", Some(Some(r))) => break r,
                    ("tasks/result", Some(None)) => {
                        tokio::time::sleep(Duration::from_millis(20)).await;
                    }
                    ("tasks/cancel", _) => {
                        cx.tasks.lock().await.remove(&task_id);
                        break json!({ "taskId": task_id, "status": "cancelled" });
                    }
                    (_, Some(r)) => {
                        break json!({ "taskId": task_id,
                            "status": if r.is_some() { "completed" } else { "working" },
                            "statusMessage": "crunching", "pollInterval": 100 });
                    }
                }
            }
        }
        "skills/list" => json!({ "resultType": "complete", "skills": [skill_entry()],
            "ttlMs": 300000, "cacheScope": "public" }),
        "skills/get" if params["uri"] == SKILL_URI => json!({ "resultType": "complete",
            "skill": skill_entry(), "ttlMs": 300000, "cacheScope": "public" }),
        "ping" => json!({}),
        other => {
            send(
                &out,
                json!({ "jsonrpc": "2.0", "id": id,
                "error": { "code": -32601, "message": format!("method not found: {other}") } }),
            )
            .await;
            return;
        }
    };
    send(
        &out,
        json!({ "jsonrpc": "2.0", "id": id, "result": result }),
    )
    .await;
}

#[tokio::main(flavor = "current_thread")]
async fn main() {
    let out: Out = Arc::new(Mutex::new(tokio::io::stdout()));
    let state: SharedState = Arc::new(Mutex::new(RootsState::default()));
    let next_srv_id = Arc::new(AtomicU64::new(1));
    let cx = Ctx {
        out: out.clone(),
        state: state.clone(),
        waiting: Waiting::default(),
        tasks: Arc::default(),
        next: next_srv_id.clone(),
    };
    let mut lines = BufReader::new(tokio::io::stdin()).lines();
    eprintln!("oort-mcp-mock ready");
    while let Ok(Some(line)) = lines.next_line().await {
        let Ok(msg) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        let method = msg["method"].as_str().map(str::to_string);
        match (msg.get("id").cloned(), method) {
            (Some(id), Some(method)) => {
                let params = msg.get("params").cloned().unwrap_or(Value::Null);
                tokio::spawn(handle(cx.clone(), id, method, params));
            }
            (None, Some(m)) if m == "notifications/initialized" => {
                // Exercise the client's handling of server→client traffic.
                send(
                    &out,
                    json!({ "jsonrpc": "2.0", "method": "notifications/message",
                    "params": { "level": "info", "data": "hello" } }),
                )
                .await;
                let rid = format!("srv-{}", next_srv_id.fetch_add(1, Ordering::Relaxed));
                send(
                    &out,
                    json!({ "jsonrpc": "2.0", "id": rid, "method": "roots/list" }),
                )
                .await;
            }
            (None, Some(m)) if m == "notifications/roots/list_changed" => {
                {
                    let mut s = state.lock().await;
                    s.list_changed_count += 1;
                }
                let rid = format!("srv-{}", next_srv_id.fetch_add(1, Ordering::Relaxed));
                send(
                    &out,
                    json!({ "jsonrpc": "2.0", "id": rid, "method": "roots/list" }),
                )
                .await;
            }
            (Some(id), None)
                if cx
                    .waiting
                    .lock()
                    .await
                    .contains_key(id.as_str().unwrap_or_default()) =>
            {
                let tx = cx
                    .waiting
                    .lock()
                    .await
                    .remove(id.as_str().unwrap_or_default());
                if let Some(tx) = tx {
                    let _ = tx.send(msg.get("result").cloned().unwrap_or(Value::Null));
                }
            }
            (Some(_id), None) => {
                // Response to a server-initiated request (e.g. `roots/list`).
                if let Some(roots) = msg
                    .pointer("/result/roots")
                    .and_then(Value::as_array)
                    .cloned()
                {
                    let mut s = state.lock().await;
                    s.roots = roots;
                    s.list_responses += 1;
                }
            }
            _ => {} // cancellations, other notifications
        }
    }
}

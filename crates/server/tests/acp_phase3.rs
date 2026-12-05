//! ACP Phase 3 (#126) against the scripted `oort-acp-mock` agent: client-side `fs/*`, tool
//! call locations, `authenticate` / `logout`, `session/list` import, `session/fork`, and ACP
//! cost in the usage ledger.

mod common;

use std::path::PathBuf;
use std::sync::Arc;

use common::*;
use oort_storage::SqliteSessionStore;
use serde_json::{Value, json};

fn mock_bin() -> PathBuf {
    let find = || {
        let exe = std::env::current_exe().unwrap();
        exe.ancestors()
            .map(|d| d.join("oort-acp-mock"))
            .find(|p| p.is_file())
    };
    if let Some(bin) = find() {
        return bin;
    }
    let status = std::process::Command::new(env!("CARGO"))
        .args(["build", "-p", "oort-acp", "--bin", "oort-acp-mock"])
        .status()
        .unwrap();
    assert!(status.success(), "building oort-acp-mock failed");
    find().expect("oort-acp-mock next to the test binary")
}

async fn add_agent(s: &Server, name: &str, env: Value) -> String {
    s.ok(
        "POST",
        "/acp/agents",
        Some(json!({
            "name": name,
            "transport": { "type": "stdio", "command": mock_bin().display().to_string(), "env": env },
            "options": { "expose_oort_internal_mcp": false },
        })),
    )
    .await["id"]
        .as_str()
        .unwrap()
        .to_string()
}

fn assistant_text(d: &Value) -> String {
    d["raw"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|m| m["role"] == "assistant")
        .flat_map(|m| m["content"].as_array().unwrap().clone())
        .filter_map(|p| p["text"].as_str().map(str::to_string))
        .collect::<Vec<_>>()
        .join("")
}

fn user_text(d: &Value) -> String {
    d["raw"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|m| m["role"] == "user")
        .flat_map(|m| m["content"].as_array().unwrap().clone())
        .filter_map(|p| p["text"].as_str().map(str::to_string))
        .collect::<Vec<_>>()
        .join("")
}

async fn run(s: &Server, agent: &str, ws: &std::path::Path, message: &str) -> (String, Value) {
    let id = s
        .create(json!({
            "acp_agent_id": agent,
            "message": message,
            "workspace_root": ws.display().to_string(),
            "approval_policy": "auto_readonly",
        }))
        .await;
    let d = s
        .wait_for(&id, |d| {
            status(d) == "idle" && assistant_text(d).contains("Echo:")
        })
        .await;
    (id, d)
}

/// Reads go through at once, scoped to the workspace; a write asks with a diff card first.
#[tokio::test]
async fn fs_reads_and_approved_writes_stay_in_the_workspace() {
    let ws = temp_dir("acp-fs");
    std::fs::write(ws.join("README.md"), "# Hello\nworld\n").unwrap();
    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let s = Server::start(store, &ws, vec![]).await;
    let agent = add_agent(&s, "Mock fs", json!({})).await;
    let id = s
        .create(json!({
            "acp_agent_id": agent,
            "message": "fsread fswrite",
            "workspace_root": ws.display().to_string(),
            "approval_policy": "auto_readonly",
        }))
        .await;
    let d = s.wait_for(&id, |d| status(d) == "needs_approval").await;
    let pending = &d["pending_approvals"][0];
    assert_eq!(pending["call"]["name"], "fs/write_text_file");
    assert_eq!(pending["preview"]["kind"], "diff", "{pending}");
    assert_eq!(pending["preview"]["created"], true);
    assert!(!ws.join("mock-written.txt").exists());
    s.ok(
        "POST",
        &format!("/sessions/{id}/input"),
        Some(json!({ "type": "approval", "call_id": pending["call"]["id"], "decision": "answer", "content": "allow_once" })),
    )
    .await;
    let d = s
        .wait_for(&id, |d| {
            status(d) == "idle" && assistant_text(d).contains("Echo:")
        })
        .await;
    let text = assistant_text(&d);
    assert!(text.contains("[fsread: # Hello]"), "{text}");
    assert!(text.contains("[fswrite: ok]"), "{text}");
    assert_eq!(
        std::fs::read_to_string(ws.join("mock-written.txt")).unwrap(),
        "written by mock\n"
    );
    s.stop().await;
}

#[tokio::test]
async fn tool_call_locations_are_kept_with_the_call() {
    let ws = temp_dir("acp-locations");
    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let s = Server::start(store, &ws, vec![]).await;
    let agent = add_agent(&s, "Mock loc", json!({})).await;
    let (_, d) = run(&s, &agent, &ws, "tool").await;
    let call = d["raw"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|m| m["content"].as_array().unwrap().clone())
        .find(|p| p["kind"] == "tool_call")
        .expect("a tool call");
    assert_eq!(
        call["arguments"]["acp_locations"],
        json!([{ "path": "README.md" }]),
        "{call}"
    );
    s.stop().await;
}

/// `-32000` from `session/new` is reported as `auth_required`; `authenticate` fixes it.
#[tokio::test]
async fn authenticate_and_logout() {
    let ws = temp_dir("acp-auth");
    let marker = ws.join(".mock-auth");
    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let s = Server::start(store, &ws, vec![]).await;
    let agent = add_agent(
        &s,
        "Mock auth",
        json!({ "OORT_ACP_MOCK_AUTH": marker.display().to_string() }),
    )
    .await;
    let report = s
        .ok("POST", &format!("/acp/agents/{agent}/test"), None)
        .await;
    assert_eq!(report["auth_required"], true, "{report}");
    assert_eq!(report["auth_methods"][0]["id"], "mock_login");

    let id = s
        .create(json!({ "acp_agent_id": agent, "message": "hi", "workspace_root": ws.display().to_string() }))
        .await;
    let d = s.wait_for(&id, |d| !d["last_error"].is_null()).await;
    assert!(
        d["last_error"]["message"]
            .as_str()
            .unwrap()
            .contains("auth_required"),
        "{}",
        d["last_error"]
    );

    let bad = s
        .ok(
            "POST",
            &format!("/acp/agents/{agent}/authenticate"),
            Some(json!({ "method_id": "nope" })),
        )
        .await;
    assert_eq!(bad["ok"], false);
    let done = s
        .ok(
            "POST",
            &format!("/acp/agents/{agent}/authenticate"),
            Some(json!({ "method_id": "mock_login" })),
        )
        .await;
    assert_eq!(done["ok"], true, "{done}");
    assert_eq!(done["probe"]["auth_required"], false, "{done}");
    assert_eq!(done["probe"]["capabilities"]["logout"], true);

    let out = s
        .ok("POST", &format!("/acp/agents/{agent}/logout"), None)
        .await;
    assert_eq!(out["ok"], true, "{out}");
    assert!(!marker.exists());
    s.stop().await;
}

/// `session/list` shows the agent's sessions; importing one replays its history, and
/// `session/fork` (on import or on an Oort chat) binds the copy to a new agent session.
#[tokio::test]
async fn list_import_and_fork_agent_sessions() {
    let ws = temp_dir("acp-list");
    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let s = Server::start(store, &ws, vec![]).await;
    let agent = add_agent(&s, "Mock list", json!({})).await;

    let listed = s.get(&format!("/acp/agents/{agent}/sessions")).await;
    assert_eq!(listed["can_fork"], true);
    let ext = listed["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|x| x["session_id"] == "mock_ext_1")
        .expect("the external session")
        .clone();
    assert!(ext["oort_session_id"].is_null());

    let imported = s
        .ok(
            "POST",
            &format!("/acp/agents/{agent}/sessions/import"),
            Some(json!({ "acp_session_id": "mock_ext_1", "cwd": ws.display().to_string(), "title": "Adopted" })),
        )
        .await;
    assert_eq!(imported["acp"]["acp_session_id"], "mock_ext_1");
    assert!(
        user_text(&imported).contains("earlier question"),
        "{imported}"
    );
    assert!(assistant_text(&imported).contains("earlier answer"));
    let listed = s.get(&format!("/acp/agents/{agent}/sessions")).await;
    assert!(
        listed["sessions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|x| x["session_id"] == "mock_ext_1" && x["oort_session_id"] == imported["id"])
    );

    let forked = s
        .ok(
            "POST",
            &format!("/acp/agents/{agent}/sessions/import"),
            Some(json!({ "acp_session_id": "mock_ext_1", "cwd": ws.display().to_string(), "fork": true })),
        )
        .await;
    assert!(
        forked["acp"]["acp_session_id"]
            .as_str()
            .unwrap()
            .starts_with("mock_fork_"),
        "{}",
        forked["acp"]
    );

    // An Oort chat on the agent forks through `session/fork` too.
    let (id, _) = run(&s, &agent, &ws, "hello").await;
    let copy = s
        .ok("POST", &format!("/sessions/{id}/fork"), Some(json!({})))
        .await;
    assert!(
        copy["acp"]["acp_session_id"]
            .as_str()
            .unwrap()
            .starts_with("mock_fork_"),
        "{}",
        copy["acp"]
    );
    assert!(assistant_text(&copy).contains("Echo:"));
    let partial = s
        .send(
            "POST",
            &format!("/sessions/{id}/fork"),
            Some(json!({ "up_to_seq": 0 })),
        )
        .await;
    assert_eq!(partial.status(), 409);
    s.stop().await;
}

/// The usage-table row of the ACP agent named `name`, after one turn that said `message`.
async fn acp_usage_row(name: &str, message: &str) -> Value {
    let ws = temp_dir("acp-usage");
    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let s = Server::start(store, &ws, vec![]).await;
    let agent = add_agent(&s, name, json!({})).await;
    run(&s, &agent, &ws, message).await;
    let report = s
        .get("/analytics/usage?range=30d&tz_offset_minutes=0")
        .await;
    let row = report["by_model"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["model"] == name)
        .unwrap_or_else(|| panic!("{}", report["by_model"]))
        .clone();
    s.stop().await;
    assert_eq!(row["vendor"], "acp");
    assert_eq!(row["has_pricing"], true, "{row}");
    assert_eq!(row["sessions"], 1, "{row}");
    row
}

fn approx(v: &Value, want: f64) -> bool {
    (v.as_f64().unwrap() - want).abs() < 1e-9
}

/// A cost-only agent (`usage_update.cost`, no `PromptResponse.usage`): its cost lands in Usage
/// next to Oort's own calls.
#[tokio::test]
async fn acp_cost_is_booked_in_usage() {
    let row = acp_usage_row("Mock usage", "usage").await;
    assert!(approx(&row["cost_usd"], 0.42), "{row}");
    assert_eq!(row["calls"], 1, "{row}");
    assert_eq!(row["output_tokens"], 0, "{row}");
}

/// A token-only agent (the `codex-acp` pattern): the turn's tokens are booked at `$0`, with
/// cache reads and thoughts taken out of input and output.
#[tokio::test]
async fn acp_turn_tokens_without_cost_are_booked_at_zero() {
    let row = acp_usage_row("Mock tokens", "tokens").await;
    assert!(approx(&row["cost_usd"], 0.0), "{row}");
    assert_eq!(row["calls"], 1, "{row}");
    assert_eq!(row["input_tokens"], 400, "{row}");
    assert_eq!(row["cached_tokens"], 800, "{row}");
    assert_eq!(row["output_tokens"], 400, "{row}");
    assert_eq!(row["thinking_tokens"], 100, "{row}");
}

/// An agent that reports both (the `claude-agent-acp` pattern): the turn is one row with its
/// tokens and the cost it grew by.
#[tokio::test]
async fn acp_turn_tokens_and_cost_are_one_row() {
    let row = acp_usage_row("Mock both", "usage tokens").await;
    assert!(approx(&row["cost_usd"], 0.42), "{row}");
    assert_eq!(row["calls"], 1, "{row}");
    assert_eq!(row["output_tokens"], 400, "{row}");
    assert_eq!(row["cached_tokens"], 800, "{row}");
}

/// The result of the tool call whose JSON mentions `call_title`.
fn result_for(d: &Value, call_title: &str) -> Value {
    let calls: Vec<Value> = d["raw"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|m| m["content"].as_array().unwrap().clone())
        .filter(|p| p["kind"] == "tool_call")
        .collect();
    let call = calls
        .iter()
        .find(|c| c.to_string().contains(call_title))
        .unwrap_or_else(|| panic!("no call `{call_title}` in {calls:?}"));
    results(d)
        .into_iter()
        .find(|r| r["tool_call_id"] == call["id"])
        .unwrap_or_else(|| panic!("no result for {call}"))
}

/// #133: an agent-owned terminal (codex-acp style) streams `_meta` chunks live, and the
/// accumulated output — not `[terminal exec-…]` — becomes the result.
#[tokio::test]
async fn agent_owned_terminal_output_is_streamed_and_kept() {
    let ws = temp_dir("acp-exec-meta");
    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let s = Server::start(store, &ws, vec![]).await;
    let agent = add_agent(&s, "Mock exec", json!({})).await;
    let (id, _) = run(&s, &agent, &ws, "hello").await;
    let events = reqwest::get(format!("{}/sessions/{id}/events", s.base))
        .await
        .unwrap();
    s.steer(&id, "execmeta").await;
    let ev = read_sse(events, |ev| {
        ev.iter().any(|e| e["event"]["event"] == "tool_finished")
    })
    .await;
    let deltas: String = ev
        .iter()
        .filter(|e| e["event"]["event"] == "tool_output_delta")
        .filter_map(|e| e["event"]["delta"].as_str())
        .collect();
    assert!(deltas.contains("line one\nline two\n"), "{ev:?}");
    let d = s
        .wait_for(&id, |d| {
            status(d) == "idle"
                && results(d)
                    .iter()
                    .any(|r| r.to_string().contains("line two"))
        })
        .await;
    let r = result_for(&d, "Run ls");
    let content = r["content"].as_str().unwrap();
    assert!(content.contains("line one\nline two"), "{r}");
    assert!(content.contains("[exit code 3]"), "{r}");
    assert!(!content.contains("[terminal"), "{r}");
    assert_eq!(r["is_error"], true);
    s.stop().await;
}

/// #133: a terminal mark no longer hides `raw_output`.
#[tokio::test]
async fn terminal_mark_falls_back_to_raw_output() {
    let ws = temp_dir("acp-exec-raw");
    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let s = Server::start(store, &ws, vec![]).await;
    let agent = add_agent(&s, "Mock raw", json!({})).await;
    let (_, d) = run(&s, &agent, &ws, "execraw").await;
    let r = result_for(&d, "Run pwd");
    assert_eq!(r["content"], "raw pwd output", "{r}");
    s.stop().await;
}

/// #133: a call that shows only an Oort-run terminal takes its output from the terminal, and
/// the terminal is bound to the call for "Open in Terminal".
#[tokio::test]
async fn managed_terminal_output_fills_the_result() {
    let ws = temp_dir("acp-term-only");
    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let s = Server::start(store, &ws, vec![]).await;
    let agent = add_agent(&s, "Mock managed", json!({})).await;
    let (id, d) = run(&s, &agent, &ws, "termonly").await;
    let r = result_for(&d, "Run echo");
    let content = r["content"].as_str().unwrap();
    assert!(content.contains("managed-out"), "{r}");
    assert!(!content.contains("[terminal"), "{r}");
    let list = s
        .ok("GET", &format!("/terminal/sessions?session_id={id}"), None)
        .await;
    assert!(
        list.as_array()
            .unwrap()
            .iter()
            .any(|t| t["tool_call_id"] == r["tool_call_id"]),
        "{list}"
    );
    s.stop().await;
}

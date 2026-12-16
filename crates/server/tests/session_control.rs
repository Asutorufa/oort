//! Integration tests for internal MCP bridge auth hardening & session-control tools (#230).

#[path = "common/mod.rs"]
mod common;

use std::sync::Arc;
use std::time::Duration;

use common::*;
use oort_agent::SessionStore;
use oort_server::external_agent::{
    BridgeGrant, BridgeScopes, MAX_SESSION_SPAWN_DEPTH, TargetScope,
};
use oort_storage::SqliteSessionStore;
use oort_storage::acp::{ExternalSessionControl, SessionControlTargetScope};
use serde_json::{Value, json};

async fn add_mock_provider(s: &Server) -> String {
    let rec = s
        .ok(
            "POST",
            "/providers",
            Some(json!({
                "name": "Mock",
                "kind": "mock",
                "default_model": "mock-model"
            })),
        )
        .await;
    rec["id"].as_str().unwrap().to_string()
}

async fn add_project(s: &Server, name: &str) -> String {
    let rec = s
        .ok("POST", "/projects", Some(json!({ "name": name })))
        .await;
    rec["id"].as_str().unwrap().to_string()
}

async fn rpc_bearer(s: &Server, token: &str, body: Value) -> reqwest::Response {
    reqwest::Client::new()
        .post(format!("{}/acp/mcp", s.base))
        .bearer_auth(token)
        .json(&body)
        .send()
        .await
        .unwrap()
}

async fn rpc_call_ok(
    s: &Server,
    token: &str,
    id: i64,
    name: &str,
    arguments: Value,
) -> (Value, bool) {
    let r = rpc_bearer(
        s,
        token,
        json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "tools/call",
            "params": { "name": name, "arguments": arguments }
        }),
    )
    .await;
    assert_eq!(r.status(), 200);
    let body: Value = r.json().await.unwrap();
    let result = &body["result"];
    let text = result["content"][0]["text"].as_str().unwrap();
    let is_error = result["isError"].as_bool().unwrap();
    let parsed = serde_json::from_str(text).unwrap_or_else(|_| Value::String(text.to_string()));
    (parsed, is_error)
}

#[tokio::test]
async fn bearer_endpoint_enforces_auth_origin_and_legacy_scope_strip() {
    let ws = temp_dir("sc-auth");
    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let s = Server::start(store, &ws, vec![]).await;
    let client = reqwest::Client::new();

    // Missing Authorization header → 401.
    let r = client
        .post(format!("{}/acp/mcp", s.base))
        .json(&json!({ "jsonrpc": "2.0", "id": 1, "method": "ping" }))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 401);

    // Invalid Bearer token → 401.
    let r = rpc_bearer(
        &s,
        "invalid-token",
        json!({ "jsonrpc": "2.0", "id": 1, "method": "ping" }),
    )
    .await;
    assert_eq!(r.status(), 401);

    let token = s.manager.acp().mint_bridge_token(BridgeGrant::from_options(
        "caller-s",
        None,
        0,
        ExternalSessionControl::Control,
        SessionControlTargetScope::SameProject,
    ));

    // Non-loopback Origin header → 403.
    let r = client
        .post(format!("{}/acp/mcp", s.base))
        .bearer_auth(&token)
        .header("Origin", "https://evil.example.com")
        .json(&json!({ "jsonrpc": "2.0", "id": 1, "method": "ping" }))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 403);

    // Loopback Origin header → 200.
    let r = client
        .post(format!("{}/acp/mcp", s.base))
        .bearer_auth(&token)
        .header("Origin", "http://localhost:3000")
        .json(&json!({ "jsonrpc": "2.0", "id": 1, "method": "ping" }))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);

    // Legacy URL-token endpoint strips session-control scopes even when grant has Control.
    let r = client
        .post(format!("{}/acp/mcp/{token}", s.base))
        .json(&json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" }))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    let body: Value = r.json().await.unwrap();
    let names: Vec<&str> = body["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert!(names.contains(&"memory_search"));
    assert!(!names.contains(&"list_sessions"));
    assert!(!names.contains(&"create_session"));

    // Legacy endpoint also rejects non-loopback Origin.
    let r = client
        .post(format!("{}/acp/mcp/{token}", s.base))
        .header("Origin", "https://evil.example.com")
        .json(&json!({ "jsonrpc": "2.0", "id": 3, "method": "ping" }))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 403);

    s.stop().await;
}

#[tokio::test]
async fn bridge_session_control_lifecycle_isolation_and_recursion_limit() {
    let ws = temp_dir("sc-lifecycle");
    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let s = Server::start(store, &ws, vec![]).await;
    let provider_id = add_mock_provider(&s).await;
    let proj_a = add_project(&s, "Project A").await;
    let proj_b = add_project(&s, "Project B").await;

    // Create caller session in Project A and a foreign session in Project B.
    let caller_id = s
        .create(json!({
            "provider_id": provider_id,
            "project_id": proj_a,
            "title": "Caller A",
        }))
        .await;
    let foreign_id = s
        .create(json!({
            "provider_id": provider_id,
            "project_id": proj_b,
            "title": "Foreign B",
            "message": "hello from project B",
        }))
        .await;
    s.wait_for(&foreign_id, |d| status(d) == "idle").await;

    // 1. ReadOnly grant: exposes list/read/wait, hides create/send/stop.
    let ro_token = s.manager.acp().mint_bridge_token(BridgeGrant::from_options(
        &caller_id,
        Some(proj_a.clone()),
        0,
        ExternalSessionControl::ReadOnly,
        SessionControlTargetScope::SameProject,
    ));
    let list_res: Value = rpc_bearer(
        &s,
        &ro_token,
        json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" }),
    )
    .await
    .json()
    .await
    .unwrap();
    let ro_names: Vec<&str> = list_res["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert!(ro_names.contains(&"list_sessions"));
    assert!(ro_names.contains(&"read_session_messages"));
    assert!(ro_names.contains(&"wait_session"));
    assert!(!ro_names.contains(&"create_session"));
    assert!(!ro_names.contains(&"send_message"));
    assert!(!ro_names.contains(&"stop_session"));

    // Calling create_session under ReadOnly returns JSON-RPC error -32602.
    let denied: Value = rpc_bearer(
        &s,
        &ro_token,
        json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": { "name": "create_session", "arguments": {} }
        }),
    )
    .await
    .json()
    .await
    .unwrap();
    assert_eq!(denied["error"]["code"], -32602);

    // 2. Full Control grant (SameProject, depth 0).
    let token = s.manager.acp().mint_bridge_token(BridgeGrant::from_options(
        &caller_id,
        Some(proj_a.clone()),
        0,
        ExternalSessionControl::Control,
        SessionControlTargetScope::SameProject,
    ));

    // list_sessions only shows Project A (excludes Foreign B).
    let (listed, is_err) = rpc_call_ok(&s, &token, 3, "list_sessions", json!({})).await;
    assert!(!is_err, "{listed}");
    let ids: Vec<&str> = listed["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x["id"].as_str().unwrap())
        .collect();
    assert!(ids.contains(&caller_id.as_str()));
    assert!(!ids.contains(&foreign_id.as_str()));

    // Cross-project read_session_messages / send_message / stop_session are denied.
    let (res, is_err) = rpc_call_ok(
        &s,
        &token,
        4,
        "read_session_messages",
        json!({ "session_id": foreign_id, "from_seq": 0, "to_seq": 5 }),
    )
    .await;
    assert!(is_err, "expected SameProject denial, got: {res}");

    let (res, is_err) = rpc_call_ok(
        &s,
        &token,
        5,
        "send_message",
        json!({ "session_id": foreign_id, "message": "hi" }),
    )
    .await;
    assert!(is_err, "expected SameProject denial, got: {res}");

    // Self-targeting send_message and stop_session are rejected.
    let (res, is_err) = rpc_call_ok(
        &s,
        &token,
        6,
        "send_message",
        json!({ "session_id": caller_id, "message": "loop" }),
    )
    .await;
    assert!(is_err, "expected self-send rejection, got: {res}");

    let (res, is_err) = rpc_call_ok(
        &s,
        &token,
        7,
        "stop_session",
        json!({ "session_id": caller_id }),
    )
    .await;
    assert!(is_err, "expected self-stop rejection, got: {res}");

    // create_session inherits caller's provider & project, kicks off initial turn, sets spawn_depth=1.
    let (created, is_err) = rpc_call_ok(
        &s,
        &token,
        8,
        "create_session",
        json!({ "title": "Child Worker", "message": "say hello" }),
    )
    .await;
    assert!(!is_err, "{created}");
    let child_id = created["session_id"].as_str().unwrap().to_string();
    assert_eq!(created["spawn_depth"], 1);

    // wait_session waits for the child to become idle.
    let (waited, is_err) = rpc_call_ok(
        &s,
        &token,
        9,
        "wait_session",
        json!({ "session_id": child_id, "timeout_sec": 10 }),
    )
    .await;
    assert!(!is_err, "{waited}");
    assert_eq!(waited["status"], "idle");
    assert_eq!(waited["timed_out"], false);

    // read_session_messages reads the child's messages.
    let (msgs, is_err) = rpc_call_ok(
        &s,
        &token,
        10,
        "read_session_messages",
        json!({ "session_id": child_id, "from_seq": 0, "to_seq": 10 }),
    )
    .await;
    assert!(!is_err, "{msgs}");
    assert!(msgs["count"].as_u64().unwrap() >= 2);

    // send_message steers a follow-up turn on the child, then stop_session cancels it.
    let (sent, is_err) = rpc_call_ok(
        &s,
        &token,
        11,
        "send_message",
        json!({ "session_id": child_id, "message": "second turn", "mode": "steer" }),
    )
    .await;
    assert!(!is_err, "{sent}");
    assert_eq!(sent["accepted"], true);

    let (stopped, is_err) = rpc_call_ok(
        &s,
        &token,
        12,
        "stop_session",
        json!({ "session_id": child_id }),
    )
    .await;
    assert!(!is_err, "{stopped}");

    // 3. Recursion limit: child session has spawn_depth == 1 persisted, so even if Control is
    // requested, BridgeGrant strips session_control.
    let child_stored = s.store.load_state(&child_id).await.unwrap();
    let child_cfg: oort_server::SessionConfig =
        serde_json::from_value(child_stored.meta.config).unwrap();
    assert_eq!(child_cfg.spawn_depth, MAX_SESSION_SPAWN_DEPTH);

    let child_token = s.manager.acp().mint_bridge_token(BridgeGrant::from_options(
        &child_id,
        Some(proj_a.clone()),
        child_cfg.spawn_depth,
        ExternalSessionControl::Control,
        SessionControlTargetScope::SameProject,
    ));
    let child_list: Value = rpc_bearer(
        &s,
        &child_token,
        json!({ "jsonrpc": "2.0", "id": 13, "method": "tools/list" }),
    )
    .await
    .json()
    .await
    .unwrap();
    let child_names: Vec<&str> = child_list["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert!(child_names.contains(&"list_sessions"));
    assert!(!child_names.contains(&"create_session"));
    assert!(!child_names.contains(&"send_message"));
    assert!(!child_names.contains(&"stop_session"));

    s.stop().await;
}

#[tokio::test]
async fn notifications_cancelled_aborts_inflight_wait_session() {
    let ws = temp_dir("sc-cancel");
    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    // Slow mock word delay so the target session stays running while wait_session blocks.
    let s = Server::start_with(store, &ws, vec![], |r| {
        r.with_mock_word_delay(Duration::from_millis(200))
    })
    .await;
    let provider_id = add_mock_provider(&s).await;

    let caller_id = s
        .create(json!({ "provider_id": provider_id, "title": "Caller" }))
        .await;
    let worker_id = s
        .create(json!({
            "provider_id": provider_id,
            "title": "Slow Worker",
            "message": "word1 word2 word3 word4 word5 word6 word7 word8 word9 word10 word11 word12",
        }))
        .await;

    let token = s.manager.acp().mint_bridge_token(BridgeGrant {
        session_id: caller_id.clone(),
        project_id: None,
        scopes: BridgeScopes {
            session_read: true,
            session_control: true,
        },
        target_scope: TargetScope::All,
        spawn_depth: 0,
    });

    let base = s.base.clone();
    let token_wait = token.clone();
    let worker_clone = worker_id.clone();
    let wait_handle = tokio::spawn(async move {
        let r = reqwest::Client::new()
            .post(format!("{base}/acp/mcp"))
            .bearer_auth(&token_wait)
            .json(&json!({
                "jsonrpc": "2.0",
                "id": 77,
                "method": "tools/call",
                "params": {
                    "name": "wait_session",
                    "arguments": { "session_id": worker_clone, "timeout_sec": 30 }
                }
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 200);
        r.json::<Value>().await.unwrap()
    });

    // Give wait_session a moment to register in-flight, then send notifications/cancelled.
    tokio::time::sleep(Duration::from_millis(120)).await;
    let cancel_resp = rpc_bearer(
        &s,
        &token,
        json!({
            "jsonrpc": "2.0",
            "method": "notifications/cancelled",
            "params": { "requestId": 77, "reason": "user aborted" }
        }),
    )
    .await;
    assert_eq!(cancel_resp.status(), 202);

    let body = tokio::time::timeout(Duration::from_secs(3), wait_handle)
        .await
        .expect("wait_session should abort promptly upon notifications/cancelled")
        .unwrap();
    assert_eq!(body["result"]["isError"], true);
    let err_text = body["result"]["content"][0]["text"].as_str().unwrap();
    assert!(
        err_text.to_lowercase().contains("cancel"),
        "expected cancellation error, got: {err_text}"
    );

    s.stop().await;
}

#[tokio::test]
async fn native_session_control_group_freezes_tools_and_enforces_opt_in() {
    let ws = temp_dir("sc-native");
    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let s = Server::start(store, &ws, vec![]).await;
    let provider_id = add_mock_provider(&s).await;

    // Default session without `session_control` group does not get session-control tools.
    let default_id = s
        .create(json!({
            "provider_id": provider_id,
            "builtin_groups": ["core_ux", "memory"],
        }))
        .await;
    let default_detail = s.get(&format!("/sessions/{default_id}")).await;
    let default_tools = tool_names(&default_detail);
    assert!(!default_tools.iter().any(|i| i == "list_sessions"));
    assert!(!default_tools.iter().any(|i| i == "create_session"));

    // Opt-in session with `session_control` group gets all session-control tools.
    let sc_id = s
        .create(json!({
            "provider_id": provider_id,
            "builtin_groups": ["session_control"],
        }))
        .await;
    let sc_detail = s.get(&format!("/sessions/{sc_id}")).await;
    let sc_tools = tool_names(&sc_detail);
    for expected in [
        "list_sessions",
        "read_session_messages",
        "wait_session",
        "create_session",
        "send_message",
        "stop_session",
    ] {
        assert!(
            sc_tools.iter().any(|i| i == expected),
            "missing `{expected}` in native session tools: {sc_tools:?}"
        );
    }

    s.stop().await;
}

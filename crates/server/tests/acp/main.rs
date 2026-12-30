//! ACP sessions (#118) end to end against the scripted `oort-acp-mock` agent: configuration
//! and masking, `Test`, a turn with tool calls and a plan, permission requests through the
//! approval card, mode switching, reconnecting with `session/load`, and the internal MCP bridge.

#[path = "../common/mod.rs"]
mod common;

use std::path::PathBuf;
use std::sync::Arc;

use common::*;
use oort_storage::SqliteSessionStore;
use serde_json::{Value, json};

/// The mock agent binary (another package's binary: built on demand next to this test).
pub(crate) fn mock_bin() -> PathBuf {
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

pub(crate) async fn add_agent(s: &Server, extra_env: Value) -> String {
    let rec = s
        .ok(
            "POST",
            "/acp/agents",
            Some(json!({
                "name": "Mock",
                "transport": {
                    "type": "stdio",
                    "command": mock_bin().display().to_string(),
                    "env": extra_env,
                },
                "options": { "default_mode": "acceptEdits", "expose_oort_internal_mcp": true }
            })),
        )
        .await;
    rec["id"].as_str().unwrap().to_string()
}

pub(crate) fn assistant_text(d: &Value) -> String {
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

#[tokio::test]
pub(crate) async fn configure_mask_and_test_an_agent() {
    let ws = temp_dir("acp-cfg");
    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let s = Server::start(store, &ws, vec![]).await;
    let id = add_agent(
        &s,
        json!({ "ANTHROPIC_API_KEY": "sk-ant-secret-value-123456", "OPENAI_API_KEY": "${OPENAI_API_KEY}" }),
    )
    .await;

    let list = s.get("/acp/agents").await;
    let env = &list[0]["transport"]["env"];
    assert_ne!(env["ANTHROPIC_API_KEY"], "sk-ant-secret-value-123456");
    assert_eq!(env["OPENAI_API_KEY"], "${OPENAI_API_KEY}");

    // Echoing the masked list back keeps the secret.
    let mut input = list[0].clone();
    input["name"] = json!("Mock 2");
    s.ok("PATCH", &format!("/acp/agents/{id}"), Some(input))
        .await;
    let rec = s
        .manager
        .registry()
        .acp_agents
        .get_acp_agent(&id)
        .await
        .unwrap();
    match rec.transport {
        oort_storage::acp::AcpTransport::Stdio { env, .. } => {
            assert_eq!(env["ANTHROPIC_API_KEY"], "sk-ant-secret-value-123456")
        }
        other => panic!("{other:?}"),
    }

    let report = s.ok("POST", &format!("/acp/agents/{id}/test"), None).await;
    assert_eq!(report["ok"], true, "{report}");
    assert_eq!(report["protocol_version"], 1);
    assert_eq!(report["capabilities"]["load_session"], true);
    assert_eq!(report["modes"].as_array().unwrap().len(), 3);
    assert_eq!(report["config_options"].as_array().unwrap().len(), 3);
    assert_eq!(report["agent_info"]["name"], "oort-acp-mock");
    assert!(s.get(&format!("/acp/agents/{id}")).await["probe"]["ok"] == true);

    let bad = s
        .ok(
            "POST",
            "/acp/agents/test",
            Some(json!({ "name": "x", "transport": { "type": "stdio", "command": "/nonexistent/acp-agent" } })),
        )
        .await;
    assert_eq!(bad["ok"], false);
    assert!(bad["error"].as_str().is_some());

    let imported = s
        .ok(
            "POST",
            "/acp/agents/import",
            Some(json!({
                "lan": { "name": "LAN", "transport": { "type": "ws", "url": "ws://127.0.0.1:9/acp" }, "idle_ttl_secs": 60 },
                "again": { "name": "Mock 2", "transport": { "type": "stdio", "command": "x" } }
            })),
        )
        .await;
    assert_eq!(imported["created"].as_array().unwrap().len(), 1);
    assert_eq!(imported["updated"].as_array().unwrap().len(), 1);
    assert_eq!(s.get("/acp/presets").await.as_array().unwrap().len(), 7);
    s.stop().await;
}

/// A chat that has not connected yet still shows the model / thinking pickers when the agent was
/// never tested: the options are probed in the background and stored with the agent.
#[tokio::test]
pub(crate) async fn config_options_show_before_the_first_prompt() {
    let ws = temp_dir("acp-offline-config");
    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let s = Server::start(store.clone(), &ws, vec![]).await;
    let agent = add_agent(&s, json!({})).await;
    let id = s
        .create(json!({
            "acp_agent_id": agent,
            "workspace_root": ws.display().to_string(),
        }))
        .await;
    let d = s
        .wait_for(&id, |d| {
            d["acp"]["config_options"]
                .as_array()
                .is_some_and(|o| !o.is_empty())
                && d["acp"]["commands"]
                    .as_array()
                    .is_some_and(|c| !c.is_empty())
        })
        .await;
    assert_eq!(d["acp"]["connected"], false);
    // The slash commands come late (after `session/new` answered) and are kept too.
    let names: Vec<&str> = d["acp"]["commands"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|c| c["name"].as_str())
        .collect();
    assert!(names.contains(&"review"), "{names:?}");
    let ids: Vec<&str> = d["acp"]["config_options"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|o| o["id"].as_str())
        .collect();
    assert!(
        ids.contains(&"model") && ids.contains(&"thought_level"),
        "{ids:?}"
    );
    // The probe is kept with the agent for the next chats.
    let rec = s.get(&format!("/acp/agents/{agent}")).await;
    assert!(
        !rec["probe"]["config_options"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert!(!rec["probe"]["commands"].as_array().unwrap().is_empty());
    s.stop().await;
}

#[tokio::test]
pub(crate) async fn a_session_runs_on_the_agent() {
    let ws = temp_dir("acp-run");
    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let s = Server::start(store.clone(), &ws, vec![]).await;
    let agent = add_agent(&s, json!({})).await;
    let id = s
        .create(json!({
            "acp_agent_id": agent,
            "message": "hello plan tool widget",
            "workspace_root": ws.display().to_string(),
            "approval_policy": "auto_readonly",
        }))
        .await;
    let d = s
        .wait_for(&id, |d| {
            status(d) == "idle" && assistant_text(d).contains("Echo:")
        })
        .await;
    assert_eq!(d["provider"], "acp");
    assert_eq!(d["acp"]["agent_name"], "Mock");
    // `default_mode` was applied.
    assert_eq!(d["acp"]["mode"], "acceptEdits", "{}", d["acp"]);
    assert_eq!(d["acp"]["modes"].as_array().unwrap().len(), 3);
    assert!(!d["acp"]["commands"].as_array().unwrap().is_empty());
    let res = results(&d);
    assert!(
        res.iter()
            .any(|r| r["content"].as_str().unwrap_or("").contains("# README")),
        "{res:?}"
    );
    // The agent asked permission for the widget; Oort allowed it without a card, and the
    // bridge's validated arguments came back with the result.
    let widget = res
        .iter()
        .find(|r| {
            r["content"]
                .as_str()
                .unwrap_or("")
                .contains("Displayed inline_html widget oort_mcp_")
        })
        .unwrap_or_else(|| panic!("{res:?}"));
    assert_eq!(widget["ui_call"]["name"], "render_widget", "{widget}");
    assert_eq!(
        widget["ui_call"]["arguments"]["id"], "mock-widget",
        "{widget}"
    );
    assert_eq!(s.manager.acp().pending_ui_calls(&id), 0);
    // The widget call keeps Oort's name, so the UI renders it.
    let calls: Vec<String> = d["raw"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|m| m["content"].as_array().unwrap().clone())
        .filter_map(|p| p["name"].as_str().map(str::to_string))
        .collect();
    assert!(calls.iter().any(|i| i == "render_widget"), "{calls:?}");
    assert!(calls.iter().any(|i| i == "update_plan"), "{calls:?}");

    // A permission request becomes an approval card; "Allow always" answers with its kind.
    s.steer(&id, "run permission").await;
    let d = s.wait_for(&id, |d| status(d) == "needs_approval").await;
    let call_id = d["pending_approvals"][0]["call"]["id"].clone();
    let preview = &d["pending_approvals"][0]["preview"];
    assert_eq!(preview["kind"], "command", "{preview}");
    assert_eq!(
        preview["acp_options"].as_array().unwrap().len(),
        3,
        "{preview}"
    );
    s.ok(
        "POST",
        &format!("/sessions/{id}/input"),
        Some(json!({ "type": "approval", "call_id": call_id, "decision": "answer", "content": "allow_always" })),
    )
    .await;
    let d = s
        .wait_for(&id, |d| {
            status(d) == "idle" && assistant_text(d).contains("Permission outcome: always")
        })
        .await;
    assert!(results(&d).iter().any(|r| {
        r["content"]
            .as_str()
            .unwrap_or("")
            .contains("test result: ok")
    }));

    // Mode switching goes through `session/set_mode`.
    s.ok(
        "PATCH",
        &format!("/sessions/{id}"),
        Some(json!({ "acp_mode": "plan" })),
    )
    .await;
    let d = s.get(&format!("/sessions/{id}")).await;
    assert_eq!(d["acp"]["mode"], "plan");

    // Config options (model, thought level, a toggle) go through `session/set_config_option`.
    let opt = |d: &Value, id: &str| {
        d["acp"]["config_options"]
            .as_array()
            .unwrap()
            .iter()
            .find(|o| o["id"] == id)
            .cloned()
            .unwrap_or(Value::Null)
    };
    assert_eq!(opt(&d, "model")["category"], "model");
    assert_eq!(opt(&d, "model")["current_value"], "mock-fast");
    assert_eq!(opt(&d, "model")["options"][1]["group"], "Mock models");
    assert_eq!(opt(&d, "fast")["type"], "boolean");
    s.ok(
        "PATCH",
        &format!("/sessions/{id}"),
        Some(json!({ "acp_config": { "model": "mock-smart", "fast": true } })),
    )
    .await;
    let d = s.get(&format!("/sessions/{id}")).await;
    assert_eq!(opt(&d, "model")["current_value"], "mock-smart");
    assert_eq!(opt(&d, "fast")["current_value"], true);
    for bad in [
        json!({ "model": "gpt-9" }),
        json!({ "nope": "x" }),
        json!({ "fast": 1 }),
    ] {
        let r = s
            .send(
                "PATCH",
                &format!("/sessions/{id}"),
                Some(json!({ "acp_config": bad })),
            )
            .await;
        assert_eq!(r.status(), 400, "{bad}");
    }

    // Forking goes through `session/fork` (#126); only whole sessions can be forked.
    let r = s
        .send(
            "POST",
            &format!("/sessions/{id}/fork"),
            Some(json!({ "up_to_seq": 0 })),
        )
        .await;
    assert!(r.status().is_client_error());

    // The agent process goes away; the next prompt reconnects with `session/load` and the
    // replayed history is not appended again.
    let before = raw_len(&s.get(&format!("/sessions/{id}")).await);
    s.manager.acp().evict(&id).await;
    s.steer(&id, "again").await;
    let d = s
        .wait_for(&id, |d| {
            status(d) == "idle" && assistant_text(d).contains("Echo: again")
        })
        .await;
    assert_eq!(raw_len(&d), before + 2, "{}", d["raw"]);
    assert!(!assistant_text(&d).contains("earlier answer"));
    // The new agent process got this chat's choices again.
    assert!(
        d["raw"].to_string().contains("mock-smart · medium · fast"),
        "{}",
        d["raw"]
    );
    assert_eq!(opt(&d, "model")["current_value"], "mock-smart");
    s.stop().await;
}

/// An agent without HTTP MCP support gets the internal bridge as a stdio server (#124): the
/// mock starts it (`oort-server mcp-relay`), lists the tools and saves a memory through it.
#[tokio::test]
pub(crate) async fn an_agent_without_http_mcp_reaches_the_bridge_over_stdio() {
    let ws = temp_dir("acp-relay");
    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let s = Server::start(store.clone(), &ws, vec![]).await;
    let agent = add_agent(&s, json!({ "OORT_ACP_MOCK_NO_HTTP_MCP": "1" })).await;
    let id = s
        .create(json!({
            "acp_agent_id": agent,
            "message": "use the relay",
            "workspace_root": ws.display().to_string(),
            "approval_policy": "auto_readonly",
        }))
        .await;
    let d = s
        .wait_for(&id, |d| {
            status(d) == "idle" && assistant_text(d).contains("Echo:")
        })
        .await;
    let text = assistant_text(&d);
    assert!(
        text.contains(
            "Relay: tools: memory_search,memory_save,render_widget,render_canvas,read_canvas,list_library_notebooks,search_library,read_library_item,save_library_item,list_plugins,read_plugin,save_plugin,list_bots,get_bot,save_bot,save_attachment,channel_react · saved: ok"
        ),
        "{text}"
    );
    s.stop().await;
}

#[tokio::test]
pub(crate) async fn the_internal_mcp_bridge_answers_with_a_session_token() {
    let ws = temp_dir("acp-bridge");
    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let s = Server::start(store, &ws, vec![]).await;
    let token = s.manager.acp().bridge_token("some-session");
    let post = |body: Value| {
        let url = format!("{}/acp/mcp/{token}", s.base);
        async move {
            reqwest::Client::new()
                .post(url)
                .json(&body)
                .send()
                .await
                .unwrap()
        }
    };
    let init: Value = post(json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": { "protocolVersion": "2025-06-18" } }))
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(init["result"]["serverInfo"]["name"], "oort");
    assert_eq!(
        post(json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }))
            .await
            .status(),
        202
    );
    let list: Value = post(json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" }))
        .await
        .json()
        .await
        .unwrap();
    let names: Vec<&str> = list["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        names,
        [
            "memory_search",
            "memory_save",
            "render_widget",
            "render_canvas",
            "read_canvas",
            "list_library_notebooks",
            "search_library",
            "read_library_item",
            "save_library_item",
            "list_plugins",
            "read_plugin",
            "save_plugin",
            "list_bots",
            "get_bot",
            "save_bot",
            "channel_react"
        ]
    );
    let saved: Value = post(json!({ "jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": { "name": "memory_save", "arguments": { "title": "acp bridge", "content": "remember me" } } }))
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(saved["result"]["isError"], false, "{saved}");
    let found: Value = post(json!({ "jsonrpc": "2.0", "id": 4, "method": "tools/call", "params": { "name": "memory_search", "arguments": { "query": "remember" } } }))
        .await
        .json()
        .await
        .unwrap();
    assert!(
        found["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("remember me")
    );
    let lib_saved: Value = post(json!({
        "jsonrpc": "2.0",
        "id": 5,
        "method": "tools/call",
        "params": {
            "name": "save_library_item",
            "arguments": { "title": "ACP Note", "kind": "markdown", "content": "# Hello from ACP" }
        }
    }))
    .await
    .json()
    .await
    .unwrap();
    assert_eq!(lib_saved["result"]["isError"], false, "{lib_saved}");
    assert!(
        lib_saved["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("Created Library item \"ACP Note\""),
        "{lib_saved}"
    );
    let lib_found: Value = post(json!({
        "jsonrpc": "2.0",
        "id": 6,
        "method": "tools/call",
        "params": { "name": "search_library", "arguments": { "query": "ACP Note" } }
    }))
    .await
    .json()
    .await
    .unwrap();
    assert_eq!(lib_found["result"]["isError"], false, "{lib_found}");
    assert!(
        lib_found["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("ACP Note"),
        "{lib_found}"
    );
    let bad = reqwest::Client::new()
        .post(format!("{}/acp/mcp/not-a-token", s.base))
        .json(&json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" }))
        .send()
        .await
        .unwrap();
    assert_eq!(bad.status(), 404);
    s.stop().await;
}

#[tokio::test]
pub(crate) async fn the_internal_mcp_bridge_exposes_stickers_when_enabled() {
    let ws = temp_dir("acp-bridge-stickers");
    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let s = Server::start(store, &ws, vec![]).await;
    let agent = add_agent(&s, json!({})).await;

    let call = |token: &str, body: Value| {
        let url = format!("{}/acp/mcp/{token}", s.base);
        async move {
            reqwest::Client::new()
                .post(url)
                .json(&body)
                .send()
                .await
                .unwrap()
                .json::<Value>()
                .await
                .unwrap()
        }
    };

    // Enable AI stickers on the built-in pack.
    s.ok(
        "PATCH",
        "/stickers/packs/oort-basic",
        Some(json!({ "ai_enabled": true })),
    )
    .await;

    let enabled_session = s
        .create(json!({
            "acp_agent_id": agent,
            "workspace_root": ws.display().to_string(),
        }))
        .await;
    let token = s.manager.acp().bridge_token(&enabled_session);

    let init = call(
        &token,
        json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": { "protocolVersion": "2025-06-18" } }),
    )
    .await;
    let instructions = init["result"]["instructions"].as_str().unwrap_or("");
    assert!(instructions.contains("<stickers>"), "{instructions}");
    assert!(
        instructions.contains("[sticker:oort-basic/"),
        "{instructions}"
    );
    assert!(instructions.contains("search_stickers"), "{instructions}");

    let list = call(
        &token,
        json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" }),
    )
    .await;
    let names: Vec<&str> = list["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        names,
        [
            "memory_search",
            "memory_save",
            "render_widget",
            "render_canvas",
            "read_canvas",
            "list_library_notebooks",
            "search_library",
            "read_library_item",
            "save_library_item",
            "search_stickers",
            "list_plugins",
            "read_plugin",
            "save_plugin",
            "list_bots",
            "get_bot",
            "save_bot",
            "save_attachment",
            "channel_react"
        ]
    );

    let found = call(
        &token,
        json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "tools/call",
            "params": { "name": "search_stickers", "arguments": { "query": "hello" } }
        }),
    )
    .await;
    assert_eq!(found["result"]["isError"], false, "{found}");
    assert!(
        found["result"]["content"][0]["text"]
            .as_str()
            .unwrap_or("")
            .contains("[sticker:oort-basic/"),
        "{found}"
    );

    // Explicitly opting out (`sticker_packs: []`) hides both instructions and tool.
    let disabled_session = s
        .create(json!({
            "acp_agent_id": agent,
            "workspace_root": ws.display().to_string(),
            "sticker_packs": [],
        }))
        .await;
    let disabled_token = s.manager.acp().bridge_token(&disabled_session);
    let init_off = call(
        &disabled_token,
        json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": { "protocolVersion": "2025-06-18" } }),
    )
    .await;
    let instructions_off = init_off["result"]["instructions"].as_str().unwrap_or("");
    assert!(
        !instructions_off.contains("<stickers>"),
        "{instructions_off}"
    );
    let list_off = call(
        &disabled_token,
        json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" }),
    )
    .await;
    let names_off: Vec<&str> = list_off["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        names_off,
        [
            "memory_search",
            "memory_save",
            "render_widget",
            "render_canvas",
            "read_canvas",
            "list_library_notebooks",
            "search_library",
            "read_library_item",
            "save_library_item",
            "list_plugins",
            "read_plugin",
            "save_plugin",
            "list_bots",
            "get_bot",
            "save_bot",
            "save_attachment",
            "channel_react"
        ]
    );
    let denied = call(
        &disabled_token,
        json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "tools/call",
            "params": { "name": "search_stickers", "arguments": { "query": "hello" } }
        }),
    )
    .await;
    assert_eq!(denied["error"]["code"], -32602, "{denied}");

    // The bridge carries `<stickers>`: the first prompt does not repeat it (#245).
    let (_, d1) = ask(&s, &agent, &ws, "hi there", vec![]).await;
    let t1 = assistant_text(&d1);
    assert!(!t1.contains("<stickers>"), "{t1}");

    s.stop().await;
}

/// `codex-acp` reports MCP calls as `{ server, tool, arguments }`: the canonical arguments of
/// Oort's widgets and canvases still reach the chat, through `ToolResult.ui_call` (#142).
#[tokio::test]
pub(crate) async fn wrapped_display_calls_carry_their_canonical_arguments() {
    let ws = temp_dir("acp-codexui");
    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let s = Server::start(store, &ws, vec![]).await;
    let agent = add_agent(&s, json!({})).await;
    let (id, d) = ask(&s, &agent, &ws, "show codexui", vec![]).await;
    let res = results(&d);
    let ui: Vec<&Value> = res.iter().map(|r| &r["ui_call"]).collect();
    assert_eq!(ui.len(), 3, "{res:?}");
    assert_eq!(ui[0]["name"], "render_widget");
    assert_eq!(ui[0]["arguments"]["widget_type"], "inline_html");
    assert_eq!(ui[0]["arguments"]["data"]["html"], "<i>codex widget</i>");
    assert_eq!(ui[1]["name"], "render_canvas");
    assert_eq!(ui[1]["arguments"]["content"], "<p>v1</p>");
    assert_eq!(ui[2]["name"], "render_canvas");
    assert_eq!(ui[2]["arguments"]["patches"][0]["replace"], "v2");
    // The calls keep Oort's names and the agent's raw input; nothing is left in memory.
    let calls: Vec<Value> = d["raw"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|m| m["content"].as_array().unwrap().clone())
        .filter(|p| p["arguments"]["server"] == "oort")
        .collect();
    let names: Vec<&str> = calls.iter().map(|c| c["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["render_widget", "render_canvas", "render_canvas"]);
    assert_eq!(s.manager.acp().pending_ui_calls(&id), 0);
    s.stop().await;
}

/// Under `always_ask` the widget waits for the card, then renders once, with its arguments.
#[tokio::test]
pub(crate) async fn always_ask_widget_is_approved_once_and_rendered() {
    let ws = temp_dir("acp-askwidget");
    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let s = Server::start(store, &ws, vec![]).await;
    let agent = add_agent(&s, json!({})).await;
    let id = s
        .create(json!({
            "acp_agent_id": agent,
            "message": "widget",
            "workspace_root": ws.display().to_string(),
            "approval_policy": "always_ask",
        }))
        .await;
    let d = s.wait_for(&id, |d| status(d) == "needs_approval").await;
    let pending = d["pending_approvals"].as_array().unwrap();
    assert_eq!(pending.len(), 1, "{pending:?}");
    assert_eq!(pending[0]["call"]["name"], "render_widget");
    let call_id = pending[0]["call"]["id"].clone();
    s.ok(
        "POST",
        &format!("/sessions/{id}/input"),
        Some(json!({ "type": "approval", "call_id": call_id, "decision": "answer", "content": "allow" })),
    )
    .await;
    let d = s
        .wait_for(&id, |d| {
            status(d) == "idle" && assistant_text(d).contains("Echo:")
        })
        .await;
    let res: Vec<Value> = results(&d)
        .into_iter()
        .filter(|r| r["name"] == "render_widget")
        .collect();
    assert_eq!(res.len(), 1, "{res:?}");
    assert_eq!(res[0]["tool_call_id"], call_id);
    assert_eq!(res[0]["is_error"], false, "{res:?}");
    assert_eq!(res[0]["ui_call"]["arguments"]["id"], "mock-widget");
    assert!(d["pending_approvals"].as_array().is_none_or(Vec::is_empty));
    s.stop().await;
}

#[tokio::test]
pub(crate) async fn a_native_session_delegates_to_an_acp_subagent() {
    let ws = temp_dir("acp-sub");
    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let s = Server::start(store, &ws, vec![]).await;
    add_agent(&s, json!({})).await;
    let id = s
        .create(json!({
            "provider_id": "mock", "builtin_tools": false, "widgets": false,
            "builtin_groups": ["subagent"], "workspace_root": ws.display().to_string(),
            "approval_policy": "auto_all",
        }))
        .await;
    let d = s.get(&format!("/sessions/{id}")).await;
    assert!(tool_names(&d).iter().any(|i| i == "spawn_acp_subagent"));
    let call = json!({ "agent": "Mock", "task": "hello from the parent" });
    s.steer(&id, &format!("@spawn_acp_subagent {call}")).await;
    let d = s
        .wait_for(&id, |d| status(d) == "idle" && !results(d).is_empty())
        .await;
    let out = results(&d)[0]["content"].as_str().unwrap().to_string();
    assert!(out.contains("Echo: hello from the parent"), "{out}");
    assert!(out.contains("[subagent: acp:Mock · session "), "{out}");
    // The child is a stored ACP session linked to the parent.
    let children = s.get(&format!("/sessions/{id}/children")).await;
    assert_eq!(children.as_array().map(Vec::len), Some(1), "{children}");
    s.stop().await;
}

// ----- ACP v1 additions --------------------------------------------------------------------------

pub(crate) async fn add_agent_with(s: &Server, env: Value, options: Value) -> String {
    let mut opts = json!({ "expose_oort_internal_mcp": false });
    for (k, v) in options.as_object().unwrap() {
        opts[k] = v.clone();
    }
    let rec = s
        .ok(
            "POST",
            "/acp/agents",
            Some(json!({
                "name": format!("Mock {}", uuid_like()),
                "transport": { "type": "stdio", "command": mock_bin().display().to_string(), "env": env },
                "options": opts,
            })),
        )
        .await;
    rec["id"].as_str().unwrap().to_string()
}

pub(crate) fn uuid_like() -> String {
    use std::sync::atomic::{AtomicU32, Ordering};
    static N: AtomicU32 = AtomicU32::new(0);
    format!(
        "{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    )
}

pub(crate) async fn upload_text(s: &Server, name: &str, text: &str) -> String {
    let part =
        reqwest::multipart::Part::bytes(text.as_bytes().to_vec()).file_name(name.to_string());
    let form = reqwest::multipart::Form::new().part("files", part);
    let body: Value = reqwest::Client::new()
        .post(format!("{}/attachments", s.base))
        .multipart(form)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    body["attachments"][0]["id"].as_str().unwrap().to_string()
}

pub(crate) async fn ask(
    s: &Server,
    agent: &str,
    ws: &std::path::Path,
    message: &str,
    attachments: Vec<String>,
) -> (String, Value) {
    let id = s
        .create(json!({
            "acp_agent_id": agent,
            "message": message,
            "attachment_ids": attachments,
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

#[tokio::test]
pub(crate) async fn the_internal_mcp_bridge_exposes_plugin_tools_without_auto_approving() {
    let ws = temp_dir("acp-bridge-plugins");
    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let s = Server::start_with(store, &ws, vec![], |r| {
        r.with_plugin_dir(ws.join("plugins"))
    })
    .await;
    let token = s.manager.acp().bridge_token("plugin-session");
    let call = |body: Value| {
        let url = format!("{}/acp/mcp/{token}", s.base);
        async move {
            reqwest::Client::new()
                .post(url)
                .json(&body)
                .send()
                .await
                .unwrap()
                .json::<Value>()
                .await
                .unwrap()
        }
    };

    let manifest = "[plugin]\nid = \"kit\"\nname = \"Kit\"\nversion = \"0.1.0\"\n";
    let saved = call(json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/call",
        "params": {
            "name": "save_plugin",
            "arguments": {
                "plugin_id": "kit",
                "files": {
                    "oort-plugin.toml": manifest,
                    "README.md": "hello plugin\n"
                }
            }
        }
    }))
    .await;
    assert_eq!(saved["result"]["isError"], false, "{saved}");
    let saved_body: Value =
        serde_json::from_str(saved["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(saved_body["saved"], "kit", "{saved_body}");
    assert_eq!(saved_body["active"], false, "{saved_body}");
    assert_eq!(saved_body["needs_review"], true, "{saved_body}");

    let listed = call(json!({
        "jsonrpc": "2.0",
        "id": 2,
        "method": "tools/call",
        "params": { "name": "list_plugins", "arguments": {} }
    }))
    .await;
    assert_eq!(listed["result"]["isError"], false, "{listed}");
    let listed_body: Value =
        serde_json::from_str(listed["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(listed_body["plugins"][0]["id"], "kit", "{listed_body}");
    assert_eq!(listed_body["plugins"][0]["active"], false, "{listed_body}");
    assert_eq!(
        listed_body["plugins"][0]["needs_review"], true,
        "{listed_body}"
    );

    let read = call(json!({
        "jsonrpc": "2.0",
        "id": 3,
        "method": "tools/call",
        "params": { "name": "read_plugin", "arguments": { "plugin_id": "kit" } }
    }))
    .await;
    assert_eq!(read["result"]["isError"], false, "{read}");
    let read_text = read["result"]["content"][0]["text"].as_str().unwrap();
    assert!(read_text.contains("name = \"Kit\""), "{read_text}");
    assert!(read_text.contains("README.md"), "{read_text}");

    let file = call(json!({
        "jsonrpc": "2.0",
        "id": 4,
        "method": "tools/call",
        "params": {
            "name": "read_plugin",
            "arguments": { "plugin_id": "kit", "path": "README.md" }
        }
    }))
    .await;
    assert_eq!(file["result"]["isError"], false, "{file}");
    assert_eq!(file["result"]["content"][0]["text"], "hello plugin\n");
    s.stop().await;
}

mod archives;
mod instructions;
mod local_files;
/// Text files go as embedded resources, or as plain text to an agent without `embeddedContext`.
mod more;

//! ACP sessions (#118) end to end against the scripted `oort-acp-mock` agent: configuration
//! and masking, `Test`, a turn with tool calls and a plan, permission requests through the
//! approval card, mode switching, reconnecting with `session/load`, and the internal MCP bridge.

mod common;

use std::path::PathBuf;
use std::sync::Arc;

use common::*;
use oort_storage::SqliteSessionStore;
use serde_json::{Value, json};

/// The mock agent binary (another package's binary: built on demand next to this test).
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

async fn add_agent(s: &Server, extra_env: Value) -> String {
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

#[tokio::test]
async fn configure_mask_and_test_an_agent() {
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
    assert_eq!(s.get("/acp/presets").await.as_array().unwrap().len(), 6);
    s.stop().await;
}

/// A chat that has not connected yet still shows the model / thinking pickers when the agent was
/// never tested: the options are probed in the background and stored with the agent.
#[tokio::test]
async fn config_options_show_before_the_first_prompt() {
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
async fn a_session_runs_on_the_agent() {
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
async fn an_agent_without_http_mcp_reaches_the_bridge_over_stdio() {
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
            "Relay: tools: memory_search,memory_save,render_widget,render_canvas · saved: ok"
        ),
        "{text}"
    );
    s.stop().await;
}

#[tokio::test]
async fn the_internal_mcp_bridge_answers_with_a_session_token() {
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
            "render_canvas"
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
    let bad = reqwest::Client::new()
        .post(format!("{}/acp/mcp/not-a-token", s.base))
        .json(&json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" }))
        .send()
        .await
        .unwrap();
    assert_eq!(bad.status(), 404);
    s.stop().await;
}

/// `codex-acp` reports MCP calls as `{ server, tool, arguments }`: the canonical arguments of
/// Oort's widgets and canvases still reach the chat, through `ToolResult.ui_call` (#142).
#[tokio::test]
async fn wrapped_display_calls_carry_their_canonical_arguments() {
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
async fn always_ask_widget_is_approved_once_and_rendered() {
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
async fn a_native_session_delegates_to_an_acp_subagent() {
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

async fn add_agent_with(s: &Server, env: Value, options: Value) -> String {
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

fn uuid_like() -> String {
    use std::sync::atomic::{AtomicU32, Ordering};
    static N: AtomicU32 = AtomicU32::new(0);
    format!(
        "{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    )
}

async fn upload_text(s: &Server, name: &str, text: &str) -> String {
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

async fn ask(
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

/// Text files go as embedded resources, or as plain text to an agent without `embeddedContext`.
#[tokio::test]
async fn text_files_fall_back_to_plain_text_without_embedded_context() {
    let ws = temp_dir("acp-embed");
    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let s = Server::start(store.clone(), &ws, vec![]).await;
    let embeds = add_agent_with(&s, json!({}), json!({})).await;
    let plain = add_agent_with(&s, json!({ "OORT_ACP_MOCK_NO_EMBED": "1" }), json!({})).await;
    let file = upload_text(&s, "notes.txt", "remember the milk").await;
    let (_, d) = ask(&s, &embeds, &ws, "list blocks", vec![file]).await;
    assert!(
        assistant_text(&d).contains("[blocks: resource,text]"),
        "{}",
        assistant_text(&d)
    );
    let file = upload_text(&s, "notes.txt", "remember the milk").await;
    let (_, d) = ask(&s, &plain, &ws, "list blocks", vec![file]).await;
    let text = assistant_text(&d);
    assert!(text.contains("[blocks: text,text]"), "{text}");
    assert!(text.contains("<file name=\"notes.txt\">"), "{text}");
    s.stop().await;
}

/// `usage_update` feeds the context bar, `session_info_update` the title, and images the agent
/// sends (in its message and in tool results) are kept as attachments.
#[tokio::test]
async fn usage_title_and_images_reach_the_chat() {
    let ws = temp_dir("acp-info");
    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let s = Server::start(store.clone(), &ws, vec![]).await;
    let agent = add_agent_with(&s, json!({}), json!({})).await;
    let (id, _) = ask(&s, &agent, &ws, "usage title image", vec![]).await;
    let d = s.get(&format!("/sessions/{id}")).await;
    assert_eq!(d["context"]["tokens"], 53000, "{}", d["context"]);
    assert_eq!(d["context"]["max_tokens"], 200000);
    assert_eq!(d["acp"]["usage"]["cost"]["currency"], "USD");
    assert_eq!(d["title"], "Mock agent title");
    let images: Vec<&Value> = d["raw"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|m| m["role"] == "assistant")
        .flat_map(|m| m["content"].as_array().unwrap())
        .filter(|p| p["kind"] == "image")
        .collect();
    assert_eq!(images.len(), 1, "{images:?}");
    assert_eq!(images[0]["source"]["type"], "attachment");
    assert_eq!(images[0]["source"]["media_type"], "image/png");
    let res = results(&d);
    assert!(
        res.iter().any(|r| r["content"]
            .as_str()
            .unwrap_or("")
            .contains("<oort_attachment>")),
        "{res:?}"
    );
    // A title the user chose is never replaced.
    s.ok(
        "PATCH",
        &format!("/sessions/{id}"),
        Some(json!({ "title": "Mine" })),
    )
    .await;
    s.steer(&id, "title again").await;
    s.wait_for(&id, |d| {
        status(d) == "idle" && assistant_text(d).contains("title again")
    })
    .await;
    assert_eq!(s.get(&format!("/sessions/{id}")).await["title"], "Mine");
    s.stop().await;
}

#[tokio::test]
async fn local_image_paths_in_the_answer_become_attachments() {
    use base64::Engine;
    let ws = temp_dir("acp-localimg");
    let png = base64::engine::general_purpose::STANDARD
        .decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg==")
        .unwrap();
    let file = ws.join("pixel.png");
    std::fs::write(&file, png).unwrap();
    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let s = Server::start(store.clone(), &ws, vec![]).await;
    let agent = add_agent_with(&s, json!({}), json!({})).await;
    // The mock echoes the prompt, so its answer points at the file by absolute path.
    let prompt = format!(
        "![p]({0}) saved: [pixel.png](file://{0}) missing: ![m](/nowhere/x.png)",
        file.display()
    );
    let (id, _) = ask(&s, &agent, &ws, &prompt, vec![]).await;
    let d = s.get(&format!("/sessions/{id}")).await;
    let text = assistant_text(&d);
    assert!(!text.contains(&file.display().to_string()), "{text}");
    assert!(text.contains("![m](/nowhere/x.png)"), "{text}");
    let ids: Vec<&str> = text
        .match_indices("/api/attachments/")
        .map(|(i, m)| text[i + m.len()..].split(')').next().unwrap())
        .collect();
    assert_eq!(ids.len(), 2, "{text}");
    assert_eq!(ids[0], ids[1], "one copy per file");
    let r = s
        .send("GET", &format!("/attachments/{}", ids[0]), None)
        .await;
    assert_eq!(r.status(), 200);
    assert_eq!(r.headers()["content-type"], "image/png");
    s.stop().await;
}

/// `elicitation/create` shows as an `ask_user` card; its JSON answer goes back to the agent.
#[tokio::test]
async fn elicitations_are_answered_through_the_ask_card() {
    let ws = temp_dir("acp-elicit");
    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let s = Server::start(store.clone(), &ws, vec![]).await;
    let agent = add_agent_with(&s, json!({}), json!({})).await;
    let id = s
        .create(json!({
            "acp_agent_id": agent,
            "message": "elicit please",
            "workspace_root": ws.display().to_string(),
            "approval_policy": "auto_readonly",
        }))
        .await;
    let d = s
        .wait_for(&id, |d| {
            !d["pending_approvals"].as_array().unwrap().is_empty()
        })
        .await;
    let p = &d["pending_approvals"][0];
    assert_eq!(p["kind"], "input");
    assert_eq!(p["call"]["name"], "ask_user");
    assert_eq!(p["call"]["arguments"]["question"], "Which color?");
    assert_eq!(p["call"]["arguments"]["elicitation"]["mode"], "form");
    assert_eq!(
        p["call"]["arguments"]["elicitation"]["schema"]["properties"]["color"]["enum"][1],
        "blue"
    );
    let call_id = p["call"]["id"].as_str().unwrap().to_string();
    s.ok(
        "POST",
        &format!("/sessions/{id}/input"),
        Some(
            json!({ "type": "approval", "call_id": call_id, "decision": "answer",
                     "content": r#"{"action":"accept","content":{"color":"blue","name":"Ann"}}"# }),
        ),
    )
    .await;
    let d = s
        .wait_for(&id, |d| {
            status(d) == "idle" && assistant_text(d).contains("Echo:")
        })
        .await;
    let text = assistant_text(&d);
    assert!(
        text.contains(r#"Elicitation: accept {"color":"blue","name":"Ann"}"#),
        "{text}"
    );
    assert!(
        results(&d)
            .iter()
            .any(|r| r["content"] == "color: blue\nname: Ann")
    );

    // Declining.
    s.steer(&id, "elicit again").await;
    let d = s
        .wait_for(&id, |d| {
            !d["pending_approvals"].as_array().unwrap().is_empty()
        })
        .await;
    let call_id = d["pending_approvals"][0]["call"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    s.ok(
        "POST",
        &format!("/sessions/{id}/input"),
        Some(
            json!({ "type": "approval", "call_id": call_id, "decision": "answer",
                     "content": r#"{"action":"decline"}"# }),
        ),
    )
    .await;
    let d = s
        .wait_for(&id, |d| {
            status(d) == "idle" && assistant_text(d).contains("elicit again")
        })
        .await;
    assert!(
        assistant_text(&d).contains("Elicitation: decline null"),
        "{}",
        assistant_text(&d)
    );
    s.stop().await;
}

/// An async `elicitation/create` (like `codex-acp`'s `request_user_input_async`, which finishes
/// `session/prompt` without waiting for an answer) stays open and answerable after the turn ends.
#[tokio::test]
async fn async_elicitations_stay_open_across_turn_end() {
    let ws = temp_dir("acp-async-elicit");
    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let s = Server::start(store.clone(), &ws, vec![]).await;
    let agent = add_agent_with(&s, json!({}), json!({})).await;
    let id = s
        .create(json!({
            "acp_agent_id": agent,
            "message": "asyncelicit please",
            "workspace_root": ws.display().to_string(),
            "approval_policy": "auto_readonly",
        }))
        .await;
    // The prompt finishes (`Echo: asyncelicit please`), yet the elicitation card remains pending
    // rather than being cancelled with `INTERRUPTED_TOOL_RESULT`.
    let d = s
        .wait_for(&id, |d| {
            status(d) == "needs_approval"
                && !d["pending_approvals"].as_array().unwrap().is_empty()
                && assistant_text(d).contains("Echo: asyncelicit please")
        })
        .await;
    let p = &d["pending_approvals"][0];
    assert_eq!(p["kind"], "input");
    assert_eq!(p["call"]["name"], "ask_user");
    assert!(
        results(&d).is_empty(),
        "elicitation must not be closed as interrupted: {:?}",
        results(&d)
    );
    let call_id = p["call"]["id"].as_str().unwrap().to_string();

    // Answering after the turn ended delivers the reply and streams the agent's follow-up turn.
    s.ok(
        "POST",
        &format!("/sessions/{id}/input"),
        Some(json!({
            "type": "approval",
            "call_id": call_id,
            "decision": "answer",
            "content": r#"{"action":"accept","content":{"question_0":"Blue"}}"#
        })),
    )
    .await;
    let d = s
        .wait_for(&id, |d| {
            status(d) == "idle"
                && assistant_text(d).contains(r#"Async elicitation: accept {"question_0":"Blue"}."#)
        })
        .await;
    assert!(
        results(&d).iter().any(|r| {
            r["tool_call_id"] == call_id
                && r["content"] == "question_0: Blue"
                && r["is_error"] == false
        }),
        "expected answered result: {:?}",
        results(&d)
    );

    // Sending a new message instead of answering cancels the pending async elicitation cleanly.
    s.steer(&id, "asyncelicit second").await;
    let d = s
        .wait_for(&id, |d| {
            status(d) == "needs_approval"
                && !d["pending_approvals"].as_array().unwrap().is_empty()
                && assistant_text(d).contains("Echo: asyncelicit second")
        })
        .await;
    let second_call_id = d["pending_approvals"][0]["call"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    s.steer(&id, "never mind").await;
    let d = s
        .wait_for(&id, |d| {
            status(d) == "idle" && assistant_text(d).contains("Echo: never mind")
        })
        .await;
    assert!(
        results(&d).iter().any(|r| {
            r["tool_call_id"] == second_call_id
                && r["content"] == "cancelled"
                && r["is_error"] == true
        }),
        "expected cancelled result for superseded elicitation: {:?}",
        results(&d)
    );
    s.stop().await;
}

/// Idle eviction must not close an ACP agent while a turn runs longer than `idle_ttl_secs`.
#[tokio::test]
async fn idle_eviction_does_not_kill_active_long_turn() {
    let ws = temp_dir("acp-idle-busy");
    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let s = Server::start(store.clone(), &ws, vec![]).await;
    let agent = add_agent_with(&s, json!({}), json!({ "idle_ttl_secs": 1 })).await;
    // Turn 1 schedules the 1s idle eviction task.
    let (id, _) = ask(&s, &agent, &ws, "first", vec![]).await;
    // Turn 2 (`slow`) runs ~5s (> 1s `idle_ttl_secs`) and must finish without being evicted.
    s.steer(&id, "slow").await;
    let d = s
        .wait_for(&id, |d| {
            status(d) == "idle" && assistant_text(d).contains("Echo: slow")
        })
        .await;
    assert!(
        d["last_error"].is_null(),
        "long turn should not fail due to idle eviction: {}",
        d["last_error"]
    );
    s.stop().await;
}

/// An agent with `session/resume` is reattached without a replay, and `session/close` is sent
/// before its connection is closed; a new agent session gets `default_model`.
#[tokio::test]
async fn resume_close_and_default_model() {
    let ws = temp_dir("acp-resume");
    let log = ws.join("methods.log");
    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let s = Server::start(store.clone(), &ws, vec![]).await;
    let agent = add_agent_with(
        &s,
        json!({ "OORT_ACP_MOCK_RESUME": "1", "OORT_ACP_MOCK_LOG": log.display().to_string() }),
        json!({ "default_model": "mock-smart" }),
    )
    .await;
    let (id, d) = ask(&s, &agent, &ws, "hello", vec![]).await;
    let model = d["acp"]["config_options"]
        .as_array()
        .unwrap()
        .iter()
        .find(|o| o["id"] == "model")
        .cloned()
        .unwrap();
    assert_eq!(model["current_value"], "mock-smart");
    s.manager.acp().evict(&id).await;
    let methods = std::fs::read_to_string(&log).unwrap();
    assert!(methods.lines().any(|m| m == "session/close"), "{methods}");
    s.steer(&id, "again").await;
    let d = s
        .wait_for(&id, |d| {
            status(d) == "idle" && assistant_text(d).contains("Echo: again")
        })
        .await;
    let methods = std::fs::read_to_string(&log).unwrap();
    assert!(methods.lines().any(|m| m == "session/resume"), "{methods}");
    assert!(!methods.lines().any(|m| m == "session/load"), "{methods}");
    assert!(!assistant_text(&d).contains("earlier answer"));
    // The chat's own choices win over `default_model` on later sessions (it was resumed here).
    s.stop().await;
}

/// With `auto_restart` off, an agent that exited is started again only on Retry.
#[tokio::test]
async fn an_exited_agent_waits_for_retry_without_auto_restart() {
    let ws = temp_dir("acp-restart");
    let log = ws.join("methods.log");
    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let s = Server::start(store.clone(), &ws, vec![]).await;
    let agent = add_agent_with(
        &s,
        json!({ "OORT_ACP_MOCK_LOG": log.display().to_string() }),
        json!({ "auto_restart": false }),
    )
    .await;
    let (id, _) = ask(&s, &agent, &ws, "hello", vec![]).await;
    s.steer(&id, "crash now").await;
    s.wait_for(&id, |d| !d["last_error"].is_null()).await;
    s.steer(&id, "still there?").await;
    let d = s
        .wait_for(&id, |d| {
            d["last_error"]["message"]
                .as_str()
                .is_some_and(|m| m.contains("automatic restart is off"))
        })
        .await;
    assert!(!assistant_text(&d).contains("Echo: crash now"));
    s.ok("POST", &format!("/sessions/{id}/retry"), None).await;
    let d = s
        .wait_for(&id, |d| {
            status(d) == "idle" && assistant_text(d).contains("still there?")
        })
        .await;
    assert!(d["last_error"].is_null(), "{}", d["last_error"]);
    s.stop().await;
}

/// Two permission requests sent at once are shown one after the other, and both answers reach
/// the agent (the second is not cancelled while the first card is up).
#[tokio::test]
async fn parallel_permission_requests_are_answered_in_turn() {
    let ws = temp_dir("acp-parallel");
    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let s = Server::start(store.clone(), &ws, vec![]).await;
    let agent = add_agent_with(&s, json!({}), json!({})).await;
    let id = s
        .create(json!({
            "acp_agent_id": agent,
            "message": "run parallel",
            "workspace_root": ws.display().to_string(),
            "approval_policy": "auto_readonly",
        }))
        .await;
    let mut seen = Vec::new();
    for _ in 0..2 {
        let d = s
            .wait_for(&id, |d| {
                status(d) == "needs_approval"
                    && d["pending_approvals"]
                        .as_array()
                        .is_some_and(|a| a.len() == 1 && !seen.contains(&a[0]["call"]["id"]))
            })
            .await;
        let call_id = d["pending_approvals"][0]["call"]["id"].clone();
        seen.push(call_id.clone());
        s.ok(
            "POST",
            &format!("/sessions/{id}/input"),
            Some(json!({ "type": "approval", "call_id": call_id, "decision": "answer", "content": "allow_once" })),
        )
        .await;
    }
    let d = s
        .wait_for(&id, |d| {
            status(d) == "idle" && assistant_text(d).contains("Parallel outcomes:")
        })
        .await;
    assert!(
        assistant_text(&d).contains("Parallel outcomes: allow,allow."),
        "{}",
        assistant_text(&d)
    );
    assert_ne!(seen[0], seen[1]);
    s.stop().await;
}

#[tokio::test]
async fn acp_terminal_delegation_round_trip() {
    if !cfg!(unix) {
        return;
    }
    let ws = temp_dir("acp-terminal");
    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let s = Server::start(store.clone(), &ws, vec![]).await;
    let agent = add_agent(&s, json!({})).await;
    let id = s
        .create(json!({
            "acp_agent_id": agent,
            "workspace_root": ws.display().to_string(),
            "message": "terminal",
            "approval_policy": "auto_all",
        }))
        .await;
    let d = s
        .wait_for(&id, |d| {
            status(d) == "idle" && assistant_text(d).contains("terminal_id=")
        })
        .await;
    let text = assistant_text(&d);
    assert!(text.contains("exit=Some(0)"), "{text}");
    assert!(text.contains("hello-pty"), "{text}");
    assert!(text.contains("step 2"), "{text}");
    assert!(!text.contains("\x1b["), "ANSI not stripped: {text}");

    // The exited ACP terminal tab stays inspectable in the session's terminal list.
    let list = s
        .ok("GET", &format!("/terminal/sessions?session_id={id}"), None)
        .await;
    let arr = list.as_array().expect("terminal list array");
    assert!(
        arr.iter()
            .any(|t| t["origin"] == "acp" && t["status"] == "exited" && t["exit_code"] == 0),
        "expected retained acp terminal tab, got: {list}"
    );
    s.stop().await;
}
/// Slash commands sent to an ACP session (such as agent-provided `/goal` or `/compact`) are
/// forwarded to the agent verbatim rather than parsed as native Oort skills or `/compact`.
#[tokio::test]
async fn slash_commands_pass_through_to_acp_agent() {
    let ws = temp_dir("acp-slash");
    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let s = Server::start(store, &ws, vec![]).await;
    let agent = add_agent(&s, json!({})).await;
    let (id, _) = ask(&s, &agent, &ws, "hello", vec![]).await;

    s.steer(&id, "/goal analyze the options").await;
    let d = s
        .wait_for(&id, |d| {
            status(d) == "idle" && assistant_text(d).contains("Echo: /goal analyze the options")
        })
        .await;
    assert!(
        assistant_text(&d).contains("Echo: /goal analyze the options"),
        "{}",
        assistant_text(&d)
    );

    s.steer(&id, "/compact keep summary").await;
    let d = s
        .wait_for(&id, |d| {
            status(d) == "idle" && assistant_text(d).contains("Echo: /compact keep summary")
        })
        .await;
    assert!(
        assistant_text(&d).contains("Echo: /compact keep summary"),
        "{}",
        assistant_text(&d)
    );
    s.stop().await;
}

/// Input sent while an ACP turn runs is queued and prompted after that turn, in order.
#[tokio::test]
async fn input_during_a_turn_is_queued_for_the_next_prompt() {
    let ws = temp_dir("acp-queue");
    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let s = Server::start(store, &ws, vec![]).await;
    let agent = add_agent(&s, json!({})).await;
    let (id, _) = ask(&s, &agent, &ws, "hello", vec![]).await;

    s.steer(&id, "slow first").await;
    s.wait_for(&id, |d| status(d) == "running").await;
    s.steer(&id, "queued second").await;
    let d = s
        .wait_for(&id, |d| {
            status(d) == "idle" && assistant_text(d).contains("Echo: queued second")
        })
        .await;
    let text = assistant_text(&d);
    let first = text
        .find("Echo: slow first")
        .expect("first prompt answered");
    let second = text
        .find("Echo: queued second")
        .expect("queued prompt answered");
    assert!(first < second, "{text}");
    s.stop().await;
}

fn user_texts(d: &Value) -> Vec<String> {
    d["raw"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|m| m["role"] == "user")
        .flat_map(|m| m["content"].as_array().unwrap().clone())
        .filter_map(|p| p["text"].as_str().map(str::to_string))
        .collect()
}

/// Work an agent starts by itself after a prompt (a goal auto-turn) is streamed and stored as
/// its own turn, with no `session/prompt` from Oort.
#[tokio::test]
async fn unprompted_agent_turns_are_recorded() {
    let ws = temp_dir("acp-auto");
    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let s = Server::start(store, &ws, vec![]).await;
    let agent = add_agent(&s, json!({})).await;
    let (id, _) = ask(&s, &agent, &ws, "hello auto", vec![]).await;

    s.wait_for(&id, |d| assistant_text(d).contains("Auto: working"))
        .await;
    let d = s
        .wait_for(&id, |d| {
            status(d) == "idle" && assistant_text(d).contains("Auto done.")
        })
        .await;
    let text = assistant_text(&d);
    assert!(
        text.find("Echo: hello auto").unwrap() < text.find("Auto: working").unwrap(),
        "{text}"
    );
    assert_eq!(user_texts(&d), vec!["hello auto"], "no prompt was added");

    // The session takes prompts as usual afterwards.
    s.steer(&id, "and again").await;
    s.wait_for(&id, |d| {
        status(d) == "idle" && assistant_text(d).contains("Echo: and again")
    })
    .await;
    s.stop().await;
}

/// A permission request in an unprompted turn becomes an approval card like any other.
#[tokio::test]
async fn unprompted_permission_requests_are_asked() {
    let ws = temp_dir("acp-auto-ask");
    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let s = Server::start(store, &ws, vec![]).await;
    let agent = add_agent(&s, json!({})).await;
    let (id, _) = ask(&s, &agent, &ws, "hello autoask", vec![]).await;

    let d = s.wait_for(&id, |d| status(d) == "needs_approval").await;
    let call_id = d["pending_approvals"][0]["call"]["id"].clone();
    s.ok(
        "POST",
        &format!("/sessions/{id}/input"),
        Some(json!({ "type": "approval", "call_id": call_id, "decision": "approve" })),
    )
    .await;
    let d = s
        .wait_for(&id, |d| {
            status(d) == "idle" && assistant_text(d).contains("Auto done.")
        })
        .await;
    assert!(
        assistant_text(&d).contains("Auto permission: allow"),
        "{}",
        assistant_text(&d)
    );
    s.stop().await;
}

/// With an agent that supports `_session/steering`, input sent mid-turn joins the running turn
/// (it is not prompted again afterwards) and is stored where it landed.
#[tokio::test]
async fn mid_turn_input_is_steered_into_the_running_turn() {
    let ws = temp_dir("acp-steer");
    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let s = Server::start(store, &ws, vec![]).await;
    let agent = add_agent(&s, json!({ "OORT_ACP_MOCK_STEERING": "1" })).await;
    let (id, _) = ask(&s, &agent, &ws, "hello", vec![]).await;

    s.steer(&id, "slow first").await;
    s.wait_for(&id, |d| status(d) == "running").await;
    s.steer(&id, "look at tests").await;
    let d = s
        .wait_for(&id, |d| {
            status(d) == "idle" && assistant_text(d).contains("Echo: slow first")
        })
        .await;
    let text = assistant_text(&d);
    assert!(text.contains("Steered: look at tests"), "{text}");
    assert!(
        !text.contains("Echo: look at tests"),
        "not prompted again: {text}"
    );
    assert_eq!(
        user_texts(&d),
        vec!["hello", "slow first", "look at tests"],
        "the steered message is in the history"
    );
    assert_eq!(d["queued"], json!([]));
    s.stop().await;
}

/// Without steering support, mid-turn input is queued, and the queue is visible in the detail.
#[tokio::test]
async fn queued_input_is_listed_in_the_detail() {
    let ws = temp_dir("acp-queued");
    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let s = Server::start(store, &ws, vec![]).await;
    let agent = add_agent(&s, json!({})).await;
    let (id, _) = ask(&s, &agent, &ws, "hello", vec![]).await;

    s.steer(&id, "slow first").await;
    s.wait_for(&id, |d| status(d) == "running").await;
    s.steer(&id, "queued second").await;
    s.wait_for(&id, |d| d["queued"] == json!(["queued second"]))
        .await;
    let d = s
        .wait_for(&id, |d| {
            status(d) == "idle" && assistant_text(d).contains("Echo: queued second")
        })
        .await;
    assert_eq!(d["queued"], json!([]));
    s.stop().await;
}

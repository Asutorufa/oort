//! Where an ACP agent gets the session's sticker and Project instructions (#245): the internal
//! MCP bridge's `initialize.result.instructions` when it has the bridge, else the first prompt.

use super::*;

pub(crate) const PROJECT_RULE: &str = "Never modify the vendored tree.";

/// Enables AI stickers on the built-in pack and creates a Project whose override instructions
/// are [`PROJECT_RULE`], rooted at `ws`.
pub(crate) async fn project_with_stickers(s: &Server, ws: &std::path::Path) -> String {
    s.ok(
        "PATCH",
        "/stickers/packs/oort-basic",
        Some(json!({ "ai_enabled": true })),
    )
    .await;
    s.ok(
        "POST",
        "/projects",
        Some(json!({
            "name": format!("Instructions {}", uuid_like()),
            "instructions": PROJECT_RULE,
            "roots": [{ "alias": "main", "path": ws.display().to_string(), "is_primary": true }]
        })),
    )
    .await["id"]
        .as_str()
        .unwrap()
        .to_string()
}

/// The bridge's `initialize.result.instructions` for `session`.
pub(crate) async fn bridge_instructions(s: &Server, session: &str) -> String {
    let token = s.manager.acp().bridge_token(session);
    let init: Value = reqwest::Client::new()
        .post(format!("{}/acp/mcp/{token}", s.base))
        .json(&json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": { "protocolVersion": "2025-06-18" } }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    init["result"]["instructions"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

async fn ask_in_project(s: &Server, agent: &str, project: &str, message: &str) -> (String, Value) {
    let id = s
        .create(json!({
            "acp_agent_id": agent,
            "project_id": project,
            "message": message,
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
pub(crate) async fn an_agent_with_the_bridge_gets_instructions_only_through_mcp() {
    let ws = temp_dir("acp-instructions-mcp");
    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let s = Server::start(store, &ws, vec![]).await;
    let project = project_with_stickers(&s, &ws).await;
    let agent = add_agent(&s, json!({})).await;

    let (id, d) = ask_in_project(&s, &agent, &project, "hi there").await;
    let text = assistant_text(&d);
    assert!(!text.contains("<stickers>"), "{text}");
    assert!(!text.contains(PROJECT_RULE), "{text}");

    let instructions = bridge_instructions(&s, &id).await;
    assert!(instructions.contains("<stickers>"), "{instructions}");
    assert!(instructions.contains("search_stickers"), "{instructions}");
    assert!(instructions.contains(PROJECT_RULE), "{instructions}");
    s.stop().await;
}

#[tokio::test]
pub(crate) async fn an_agent_without_the_bridge_gets_instructions_in_its_first_prompt() {
    let ws = temp_dir("acp-instructions-first");
    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let s = Server::start(store, &ws, vec![]).await;
    let project = project_with_stickers(&s, &ws).await;
    let agent = add_agent_with(&s, json!({}), json!({})).await;

    let (id, d1) = ask_in_project(&s, &agent, &project, "hi there").await;
    let t1 = assistant_text(&d1);
    assert!(t1.contains("<stickers>"), "{t1}");
    assert!(t1.contains("[sticker:oort-basic/"), "{t1}");
    // No bridge: its search tool is not advertised.
    assert!(!t1.contains("search_stickers"), "{t1}");
    assert!(t1.contains(PROJECT_RULE), "{t1}");

    s.steer(&id, "second turn").await;
    let d2 = s
        .wait_for(&id, |d| {
            status(d) == "idle" && assistant_text(d).contains("Echo: second turn")
        })
        .await;
    let t2 = assistant_text(&d2);
    assert_eq!(t2.matches("<stickers>").count(), 1, "{t2}");
    assert_eq!(t2.matches(PROJECT_RULE).count(), 1, "{t2}");
    s.stop().await;
}

/// `expose_oort_internal_mcp` is a guarantee: an agent the bridge cannot reach (no HTTP MCP,
/// no SSH reverse tunnel, no stdio relay) is refused instead of running without it.
#[tokio::test]
pub(crate) async fn an_agent_that_cannot_reach_the_bridge_is_refused() {
    let ws = temp_dir("acp-instructions-no-bridge");
    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let s = Server::start_with(store, &ws, vec![], |r| r.with_mcp_relay(None)).await;
    let agent = add_agent(&s, json!({ "OORT_ACP_MOCK_NO_HTTP_MCP": "1" })).await;
    let id = s
        .create(json!({
            "acp_agent_id": agent,
            "message": "hello",
            "workspace_root": ws.display().to_string(),
            "approval_policy": "auto_readonly",
        }))
        .await;
    let d = s.wait_for(&id, |d| !d["last_error"].is_null()).await;
    let message = d["last_error"]["message"].as_str().unwrap_or_default();
    assert!(
        message.contains("cannot reach Oort's internal MCP"),
        "{}",
        d["last_error"]
    );
    s.stop().await;
}

//! A `codex app-server` thread gets the session's sticker and Project instructions as
//! `developerInstructions` (#245), never in its first prompt nor in the internal MCP bridge's
//! `initialize.result.instructions`.

use super::*;

const PROJECT_RULE: &str = "Never modify the vendored tree.";

async fn project_with_stickers(s: &Server, ws: &std::path::Path) -> String {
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
            "name": "Codex instructions",
            "instructions": PROJECT_RULE,
            "roots": [{ "alias": "main", "path": ws.display().to_string(), "is_primary": true }]
        })),
    )
    .await["id"]
        .as_str()
        .unwrap()
        .to_string()
}

async fn bridge_instructions(s: &Server, session: &str) -> String {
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

/// The text the mock reports for `echo_dev`: `dev=<developerInstructions> prompt=<prompt>`.
fn split_echo(text: &str) -> (&str, &str) {
    let rest = text.split_once("dev=").expect(text).1;
    rest.split_once(" prompt=").expect(text)
}

#[tokio::test]
async fn sticker_and_project_instructions_go_to_developer_instructions() {
    let ws = temp_dir("codex-instructions");
    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let s = Server::start(store, &ws, vec![]).await;
    let project = project_with_stickers(&s, &ws).await;
    let agent = add_codex_agent(&s, "Codex instructions", true).await;

    let id = s
        .create(json!({
            "acp_agent_id": agent,
            "project_id": project,
            "message": "echo_dev",
            "approval_policy": "auto_all",
        }))
        .await;
    let d = s.wait_for(&id, |d| status(d) == "idle").await;
    let text = assistant_text(&d);
    let (dev, prompt) = split_echo(&text);
    assert!(dev.contains("<stickers>"), "{dev}");
    // The bridge is attached, so its sticker search is advertised.
    assert!(dev.contains("search_stickers"), "{dev}");
    assert!(dev.contains(PROJECT_RULE), "{dev}");
    assert!(!prompt.contains("<stickers>"), "{prompt}");
    assert!(!prompt.contains(PROJECT_RULE), "{prompt}");

    // Not repeated through the bridge.
    let instructions = bridge_instructions(&s, &id).await;
    assert!(instructions.contains("Oort's own tools"), "{instructions}");
    assert!(!instructions.contains("<stickers>"), "{instructions}");
    assert!(!instructions.contains(PROJECT_RULE), "{instructions}");
    s.stop().await;
}

#[tokio::test]
async fn without_the_bridge_stickers_do_not_advertise_search() {
    let ws = temp_dir("codex-instructions-no-mcp");
    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let s = Server::start(store, &ws, vec![]).await;
    let project = project_with_stickers(&s, &ws).await;
    let agent = add_codex_agent(&s, "Codex no MCP", false).await;

    let id = s
        .create(json!({
            "acp_agent_id": agent,
            "project_id": project,
            "message": "echo_dev",
            "approval_policy": "auto_all",
        }))
        .await;
    let d = s.wait_for(&id, |d| status(d) == "idle").await;
    let text = assistant_text(&d);
    let (dev, prompt) = split_echo(&text);
    assert!(dev.contains("<stickers>"), "{dev}");
    assert!(!dev.contains("search_stickers"), "{dev}");
    assert!(dev.contains(PROJECT_RULE), "{dev}");
    assert!(!prompt.contains(PROJECT_RULE), "{prompt}");
    s.stop().await;
}

//! A Codex agent's `default_model` / `default_thought_level` reach sessions created without
//! config choices, and survive `thread/resume` (#235).

use std::sync::Arc;

use oort_storage::SqliteSessionStore;
use serde_json::{Value, json};

use super::*;

fn current(d: &Value, id: &str) -> Value {
    d["acp"]["config_options"]
        .as_array()
        .unwrap()
        .iter()
        .find(|o| o["id"] == id)
        .map(|o| o["current_value"].clone())
        .unwrap_or(Value::Null)
}

#[tokio::test]
async fn defaults_are_recorded_and_kept_across_thread_resume() {
    let ws = temp_dir("codex-defaults");
    let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
    let s = Server::start(store, &ws, vec![]).await;
    let agent_id = add_codex_agent(&s, "Codex defaults", false).await;
    s.ok(
        "PATCH",
        &format!("/acp/agents/{agent_id}"),
        Some(json!({
            "name": "Codex defaults",
            "transport": {
                "type": "stdio",
                "command": codex_mock_bin().display().to_string(),
                "args": ["app-server", "--listen", "stdio://"],
                "env": {}
            },
            "options": {
                "protocol": "codex_app_server",
                "expose_oort_internal_mcp": false,
                "default_model": "gpt-5.3-codex",
                "default_thought_level": "high",
                "default_mode": "read-only"
            }
        })),
    )
    .await;
    // What a trigger or schedule sends: the agent and a prompt, no config.
    let id = s
        .create(json!({
            "acp_agent_id": agent_id,
            "message": "hello",
            "workspace_root": ws.display().to_string(),
        }))
        .await;
    let binding = s.manager.acp_binding(&id).await;
    assert_eq!(binding.acp_config["model"], json!("gpt-5.3-codex"));
    assert_eq!(binding.acp_config["reasoning_effort"], json!("high"));
    assert_eq!(binding.acp_mode.as_deref(), Some("read-only"));
    let d = s
        .wait_for(&id, |d| {
            status(d) == "idle" && d["acp"]["connected"] == true
        })
        .await;
    assert_eq!(current(&d, "reasoning_effort"), json!("high"));

    // A chat from before the defaults were recorded, resumed after idle eviction: the mock's
    // `thread/resume` reports `medium`, but the agent's default wins and is recorded.
    s.manager
        .registry()
        .acp_agents
        .set_acp_config(&id, "reasoning_effort", None)
        .await
        .unwrap();
    s.manager.acp().evict(&id).await;
    s.steer(&id, "again").await;
    let d = s
        .wait_for(&id, |d| {
            status(d) == "idle"
                && d["acp"]["connected"] == true
                && current(d, "reasoning_effort") != Value::Null
        })
        .await;
    assert_eq!(current(&d, "reasoning_effort"), json!("high"));
    let binding = s.manager.acp_binding(&id).await;
    assert_eq!(binding.acp_config["reasoning_effort"], json!("high"));
    s.stop().await;
}

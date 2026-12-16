//! External-agent sessions created without config choices (triggers, schedules, channels,
//! session control, …) start from and keep the agent's defaults (#235).

use std::sync::Arc;

use oort_agent::LocalToolExecutor;
use oort_storage::acp::{AcpAgentInput, AcpOptions, AcpTransport, ExternalAgentProtocol};
use serde_json::json;

use super::SessionManager;
use crate::api::CreateSessionRequest;

async fn manager() -> Arc<SessionManager> {
    let store = Arc::new(oort_storage::SqliteSessionStore::in_memory().await.unwrap());
    let reg = Arc::new(crate::registry::Registry::new(
        store.clone(),
        Arc::new(LocalToolExecutor::new()),
    ));
    SessionManager::new(store, reg)
}

async fn agent(m: &SessionManager, protocol: ExternalAgentProtocol) -> String {
    let rec = m
        .registry()
        .acp_agents
        .create_acp_agent(AcpAgentInput {
            name: "agent".into(),
            enabled: true,
            transport: AcpTransport::Stdio {
                command: "oort-test-missing-agent".into(),
                args: vec![],
                env: Default::default(),
                inherit_env: true,
                env_remove: vec![],
                cwd_override: None,
            },
            options: AcpOptions {
                protocol,
                default_mode: Some("plan".into()),
                default_model: Some("big".into()),
                default_thought_level: Some("high".into()),
                ..Default::default()
            },
        })
        .await
        .unwrap();
    rec.id
}

fn select(id: &str, category: &str, values: &[&str]) -> serde_json::Value {
    json!({
        "id": id,
        "name": id,
        "category": category,
        "type": "select",
        "current_value": values[0],
        "options": values.iter().map(|v| json!({ "value": v, "name": v })).collect::<Vec<_>>(),
    })
}

/// A request like the one a trigger or schedule builds: an agent and nothing else.
fn headless(agent_id: &str) -> CreateSessionRequest {
    CreateSessionRequest {
        acp_agent_id: Some(agent_id.into()),
        title: Some("issue 1".into()),
        kind: Some("issue".into()),
        ..Default::default()
    }
}

#[tokio::test]
async fn headless_codex_session_records_the_agent_defaults() {
    let m = manager().await;
    let agent_id = agent(&m, ExternalAgentProtocol::CodexAppServer).await;
    let id = m.create(headless(&agent_id)).await.unwrap();
    let binding = m.acp_binding(&id).await;
    assert_eq!(binding.acp_mode.as_deref(), Some("plan"));
    assert_eq!(binding.acp_config["model"], json!("big"));
    assert_eq!(binding.acp_config["reasoning_effort"], json!("high"));
}

#[tokio::test]
async fn creator_choices_win_over_the_agent_defaults() {
    let m = manager().await;
    let agent_id = agent(&m, ExternalAgentProtocol::CodexAppServer).await;
    let mut req = headless(&agent_id);
    req.acp_mode = Some("default".into());
    req.acp_config = Some([("model".to_string(), json!("small"))].into());
    let id = m.create(req).await.unwrap();
    let binding = m.acp_binding(&id).await;
    assert_eq!(binding.acp_mode.as_deref(), Some("default"));
    assert_eq!(binding.acp_config["model"], json!("small"));
    assert_eq!(binding.acp_config["reasoning_effort"], json!("high"));
}

#[tokio::test]
async fn probed_acp_agent_defaults_show_offline() {
    let m = manager().await;
    let agent_id = agent(&m, ExternalAgentProtocol::Acp).await;
    let probe = json!({
        "config_options": [
            select("llm", "model", &["small", "big"]),
            select("effort", "thought_level", &["low", "high"]),
        ],
        "commands": [{ "name": "help", "description": "" }],
    });
    m.registry()
        .acp_agents
        .set_acp_probe(&agent_id, &probe)
        .await
        .unwrap();
    let id = m.create(headless(&agent_id)).await.unwrap();
    let binding = m.acp_binding(&id).await;
    assert_eq!(binding.acp_config["llm"], json!("big"));
    assert_eq!(binding.acp_config["effort"], json!("high"));

    let view = m.acp_view(&id).await.unwrap();
    assert_eq!(view["mode"], json!("plan"));
    let current = |opt: &str| {
        view["config_options"]
            .as_array()
            .unwrap()
            .iter()
            .find(|o| o["id"] == opt)
            .map(|o| o["current_value"].clone())
    };
    assert_eq!(current("llm"), Some(json!("big")));
    assert_eq!(current("effort"), Some(json!("high")));
}

#[tokio::test]
async fn legacy_session_without_recorded_defaults_shows_them_offline() {
    let m = manager().await;
    let agent_id = agent(&m, ExternalAgentProtocol::Acp).await;
    // Created before the agent was probed: nothing could be recorded yet.
    let id = m.create(headless(&agent_id)).await.unwrap();
    assert!(m.acp_binding(&id).await.acp_config.is_empty());
    let probe = json!({
        "config_options": [select("llm", "model", &["small", "big"])],
        "commands": [{ "name": "help", "description": "" }],
    });
    m.registry()
        .acp_agents
        .set_acp_probe(&agent_id, &probe)
        .await
        .unwrap();
    let view = m.acp_view(&id).await.unwrap();
    assert_eq!(view["config_options"][0]["current_value"], json!("big"));
}

#[tokio::test]
async fn new_command_keeps_the_external_agent() {
    let m = manager().await;
    let agent_id = agent(&m, ExternalAgentProtocol::CodexAppServer).await;
    let mut req = headless(&agent_id);
    req.acp_config = Some([("model".to_string(), json!("small"))].into());
    let src = m.create(req).await.unwrap();
    let out = crate::commands::run(
        &m,
        crate::commands::RunCommand {
            session_id: Some(src.clone()),
            name: "new".into(),
            arguments: None,
            prompt_arguments: None,
            mode: None,
        },
    )
    .await
    .unwrap();
    let new_id = out.effect.navigate_session.unwrap();
    let binding = m.acp_binding(&new_id).await;
    assert_eq!(binding.acp_agent_id.as_deref(), Some(agent_id.as_str()));
    assert_eq!(binding.acp_mode.as_deref(), Some("plan"));
    assert_eq!(binding.acp_config["model"], json!("small"));
}

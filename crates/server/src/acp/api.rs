//! `Settings → ACP agents` (#118): external coding agents spoken to over the Agent Client
//! Protocol.
//!
//! - `GET    /api/acp/agents`           — configured agents (secrets masked)
//! - `POST   /api/acp/agents`           — add an agent
//! - `GET    /api/acp/agents/{id}`      — one agent (secrets masked)
//! - `PATCH  /api/acp/agents/{id}`      — replace an agent's settings (masked values keep theirs)
//! - `DELETE /api/acp/agents/{id}`      — remove an agent (its sessions stay, read-only)
//! - `POST   /api/acp/agents/test`      — probe unsaved settings (`initialize` + `session/new`)
//! - `POST   /api/acp/agents/{id}/test` — probe a saved agent and remember what it reported
//! - `POST   /api/acp/agents/import`    — add or replace agents from a `{ key: agent }` JSON map
//! - `POST   /api/acp/agents/{id}/authenticate` — `authenticate` with an advertised method, then
//!   probe again (#126)
//! - `POST   /api/acp/agents/{id}/logout`       — `logout` (#126)
//! - `GET    /api/acp/agents/{id}/sessions`     — the agent's own sessions (`session/list`, #126)
//! - `POST   /api/acp/agents/{id}/sessions/import` — adopt one as an Oort chat (optionally
//!   `session/fork`ed first)
//! - `GET    /api/acp/presets`          — one-click templates (Claude Code, Codex, Antigravity…)
//! - `POST   /api/acp/mcp`              — the internal Oort MCP server (Bearer auth, [`super::bridge`])
//! - `POST   /api/acp/mcp/{token}`      — legacy path-token internal MCP server (non-control tools only)

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::extract::{Json, Path, State};
use axum::http::StatusCode;
use axum::routing::{get, post};
use oort_storage::acp::{
    AcpAgentInput, AcpAgentRecord, AcpOptions, AcpTransport, ExternalAgentProtocol,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::api::ApiError;
use crate::manager::SessionManager;

use super::config;

type AppState = Arc<SessionManager>;
type ApiResult<T> = Result<Json<T>, ApiError>;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/acp/agents", get(list_agents).post(create_agent))
        .route("/acp/agents/test", post(test_draft))
        .route("/acp/agents/import", post(import_agents))
        .route(
            "/acp/agents/{id}",
            get(get_agent).patch(update_agent).delete(delete_agent),
        )
        .route("/acp/agents/{id}/test", post(test_agent))
        .merge(super::discovery::routes())
        .route("/acp/presets", get(presets))
        .route("/acp/mcp", post(super::bridge::handle_bearer))
        .route("/acp/mcp/{token}", post(super::bridge::handle))
}

async fn list_agents(State(m): State<AppState>) -> ApiResult<Vec<AcpAgentRecord>> {
    let agents = m.registry().acp_agents.list_acp_agents().await?;
    Ok(Json(agents.into_iter().map(config::masked).collect()))
}

async fn get_agent(State(m): State<AppState>, Path(id): Path<String>) -> ApiResult<AcpAgentRecord> {
    Ok(Json(config::masked(
        m.registry().acp_agents.get_acp_agent(&id).await?,
    )))
}

async fn create_agent(
    State(m): State<AppState>,
    Json(input): Json<AcpAgentInput>,
) -> Result<(StatusCode, Json<AcpAgentRecord>), ApiError> {
    let input = resolve_host(&m, config::clean(input)?).await?;
    let rec = m.registry().acp_agents.create_acp_agent(input).await?;
    Ok((StatusCode::CREATED, Json(config::masked(rec))))
}

async fn update_agent(
    State(m): State<AppState>,
    Path(id): Path<String>,
    Json(input): Json<AcpAgentInput>,
) -> ApiResult<AcpAgentRecord> {
    let current = m.registry().acp_agents.get_acp_agent(&id).await?;
    let input = config::merge_secrets(&current, input);
    let input = resolve_host(&m, config::clean(input)?).await?;
    let rec = m.registry().acp_agents.update_acp_agent(&id, input).await?;
    Ok(Json(config::masked(rec)))
}

async fn delete_agent(
    State(m): State<AppState>,
    Path(id): Path<String>,
) -> Result<StatusCode, ApiError> {
    m.registry().acp_agents.delete_acp_agent(&id).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `ssh_host_id` and `remote_node_id` may be a name instead of an id (as imported configs tend
/// to have).
async fn resolve_host(
    m: &SessionManager,
    mut input: AcpAgentInput,
) -> Result<AcpAgentInput, ApiError> {
    if let AcpTransport::Ssh { ssh_host_id, .. } = &mut input.transport {
        let hosts = m.registry().ssh_hosts.list_ssh_hosts().await?;
        if !hosts.iter().any(|h| h.id == *ssh_host_id) {
            let host = hosts
                .iter()
                .find(|h| h.name == *ssh_host_id)
                .ok_or_else(|| ApiError::BadRequest(format!("unknown SSH host `{ssh_host_id}`")))?;
            *ssh_host_id = host.id.clone();
        }
    }
    if let AcpTransport::Node { remote_node_id, .. } = &mut input.transport {
        *remote_node_id = m
            .registry()
            .nodes
            .find(remote_node_id.trim())
            .await?
            .id
            .clone();
    }
    Ok(input)
}

/// What `Test` reports.
#[derive(Debug, Clone, Default, Serialize)]
pub struct ProbeReport {
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// The agent's stderr tail when something failed.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub stderr: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent_info: Option<Value>,
    pub protocol_version: u16,
    pub latency_ms: u64,
    pub capabilities: Value,
    /// From a throwaway `session/new`, when the agent advertises modes.
    pub modes: Vec<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub current_mode: Option<String>,
    /// Session config options (model, thought level, …) the throwaway session advertised.
    pub config_options: Vec<oort_acp::protocol::ConfigOption>,
    /// Slash commands the throwaway session advertised (`available_commands_update`).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub commands: Vec<oort_acp::protocol::AvailableCommand>,
    pub auth_methods: Vec<Value>,
    /// `session/new` failed because the agent wants `authenticate` first (`-32000`).
    #[serde(default)]
    pub auth_required: bool,
    pub transport: String,
    pub tested_at: String,
}

/// The report to store as the agent's probe. Config options and commands a live session
/// remembered are kept when this probe saw none (an agent that announces them late).
pub fn stored_probe(report: &ProbeReport, previous: Option<&Value>) -> Value {
    let mut stored = serde_json::to_value(report).unwrap_or(Value::Null);
    for key in ["config_options", "commands"] {
        let empty = stored
            .get(key)
            .is_none_or(|v| v.as_array().is_some_and(|a| a.is_empty()));
        if empty && let Some(old) = previous.and_then(|p| p.get(key)) {
            stored[key] = old.clone();
        }
    }
    stored
}

/// How long `Test` waits after `session/new` for the agent's `available_commands_update`.
const COMMANDS_WAIT: Duration = Duration::from_millis(1500);

/// Connects, runs `initialize` and a throwaway `session/new`, and disconnects.
pub async fn probe(m: &SessionManager, rec: &AcpAgentRecord) -> ProbeReport {
    if rec.options.protocol == ExternalAgentProtocol::CodexAppServer {
        return crate::codex_app_server::discovery::probe(m, rec).await;
    }
    let mut report = ProbeReport {
        transport: rec.transport.kind().to_string(),
        tested_at: chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
        capabilities: json!({}),
        ..Default::default()
    };
    let cwd = config::start_dir(m.registry(), rec, None).await;
    let spec = match config::transport_spec(m.registry(), rec, Some(&cwd)).await {
        Ok(s) => s,
        Err(e) => {
            report.error = Some(e.to_string());
            return report;
        }
    };
    let timeout = Duration::from_secs(rec.options.startup_timeout_secs);
    let connected = match oort_acp::connect_with(&spec, timeout, config::offer(rec)).await {
        Ok(c) => c,
        Err(e) => {
            if let oort_acp::AcpError::Agent { stderr, .. } = &e {
                report.stderr = stderr.lines().map(str::to_string).collect();
            }
            report.error = Some(e.to_string());
            return report;
        }
    };
    let init = &connected.init;
    let caps = &init.agent_capabilities;
    report.ok = true;
    report.protocol_version = init.protocol_version.as_u16();
    report.latency_ms = connected.latency.as_millis() as u64;
    report.agent_info = init
        .agent_info
        .as_ref()
        .and_then(|i| serde_json::to_value(i).ok());
    report.auth_methods = init
        .auth_methods
        .iter()
        .filter_map(|m| serde_json::to_value(m).ok())
        .collect();
    let sc = &caps.session_capabilities;
    report.capabilities = json!({
        "load_session": caps.load_session,
        "image": caps.prompt_capabilities.image,
        "audio": caps.prompt_capabilities.audio,
        "embedded_context": caps.prompt_capabilities.embedded_context,
        "mcp_http": caps.mcp_capabilities.http,
        "mcp_sse": caps.mcp_capabilities.sse,
        "list": sc.list.is_some(),
        "fork": sc.fork.is_some(),
        "resume": sc.resume.is_some(),
        "close": sc.close.is_some(),
        "logout": caps.auth.logout.is_some(),
        "client_terminal": rec.options.delegate_terminal,
        "client_fs": rec.options.delegate_fs,
    });
    let client = connected.client.clone();
    let mut events = connected.events;
    match tokio::time::timeout(timeout, client.new_session(&cwd, vec![])).await {
        Ok(Ok(r)) => {
            if let Some(c) = &r.config_options {
                report.config_options = oort_acp::protocol::config_view(c);
            }
            // Agents announce their commands (and some their options) with updates sent after
            // `session/new` answered, often a moment later: wait a little for them.
            let mut until = tokio::time::Instant::now() + COMMANDS_WAIT;
            let mut saw_commands = false;
            let mut saw_config_update = false;
            while let Ok(Some(ev)) = tokio::time::timeout_at(until, events.recv()).await {
                let oort_acp::AcpEvent::Update(n) = ev else {
                    continue;
                };
                match n.update {
                    oort_acp::protocol::SessionUpdate::ConfigOptionUpdate(u) => {
                        report.config_options = oort_acp::protocol::config_view(&u.config_options);
                        saw_config_update = true;
                        if saw_commands {
                            break;
                        }
                    }
                    oort_acp::protocol::SessionUpdate::AvailableCommandsUpdate(c) => {
                        report.commands = c.available_commands;
                        saw_commands = true;
                        if saw_config_update {
                            break;
                        }
                        // Allow a brief window for a trailing `config_option_update` sent
                        // right after `available_commands_update`.
                        until = until.min(tokio::time::Instant::now() + Duration::from_millis(300));
                    }
                    _ => {}
                }
            }
            // Apply the agent's configured `default_model` on the throwaway session so
            // model-dependent options (such as `reasoning_effort`) are captured in the probe.
            if let Some(model) = rec.options.default_model.as_deref() {
                let value = oort_acp::protocol::ConfigValue::Id(model.to_string());
                let opt_id = report
                    .config_options
                    .iter()
                    .find(|o| o.category.as_deref() == Some("model") || o.id == "model")
                    .filter(|o| o.accepts(&value) && o.current() != value)
                    .map(|o| o.id.clone());
                if let Some(opt_id) = opt_id
                    && let Ok(Ok(updated)) = tokio::time::timeout(
                        timeout,
                        client.set_config_option(&r.session_id.0, &opt_id, value),
                    )
                    .await
                    && !updated.is_empty()
                {
                    report.config_options = updated;
                }
            }
            if let Some(modes) = r.modes {
                report.current_mode = Some(modes.current_mode_id.0.to_string());
                report.modes = modes
                    .available_modes
                    .iter()
                    .map(|md| json!({ "id": md.id, "name": md.name }))
                    .collect();
            }
        }
        // `initialize` worked: the agent is reachable but may need `authenticate` or setup.
        Ok(Err(e)) => {
            report.auth_required = oort_acp::is_auth_required(&e);
            report.error = Some(format!("session/new: {e}"));
        }
        Err(_) => report.error = Some(format!("session/new: no answer after {timeout:?}")),
    }
    if report.error.is_some() {
        report.stderr = client.stderr_tail(20);
    }
    client.shutdown().await;
    report
}

fn draft_record(input: AcpAgentInput) -> AcpAgentRecord {
    AcpAgentRecord {
        id: String::new(),
        name: input.name,
        enabled: input.enabled,
        transport: input.transport,
        options: input.options,
        probe: None,
        created_at: String::new(),
        updated_at: String::new(),
    }
}

#[derive(Debug, Deserialize)]
struct DraftTest {
    /// The saved agent whose masked secrets the draft may echo back.
    #[serde(default)]
    id: Option<String>,
    #[serde(flatten)]
    input: AcpAgentInput,
}

async fn test_draft(
    State(m): State<AppState>,
    Json(req): Json<DraftTest>,
) -> ApiResult<ProbeReport> {
    let mut input = req.input;
    if let Some(id) = req.id.as_deref().filter(|s| !s.is_empty()) {
        let current = m.registry().acp_agents.get_acp_agent(id).await?;
        input = config::merge_secrets(&current, input);
    }
    let input = resolve_host(&m, config::clean(input)?).await?;
    Ok(Json(probe(&m, &draft_record(input)).await))
}

async fn test_agent(State(m): State<AppState>, Path(id): Path<String>) -> ApiResult<ProbeReport> {
    let rec = m.registry().acp_agents.get_acp_agent(&id).await?;
    let report = probe(&m, &rec).await;
    if report.ok {
        let stored = stored_probe(&report, rec.probe.as_ref());
        m.registry().acp_agents.set_acp_probe(&id, &stored).await?;
    }
    Ok(Json(report))
}

#[derive(Debug, Serialize)]
struct ImportResult {
    created: Vec<String>,
    updated: Vec<String>,
}

/// One entry of an imported map: `name`, `enabled`, `transport`, and the options either
/// nested under `options` or inline (`default_mode`, `idle_ttl_secs`, …).
fn import_entry(key: &str, mut v: Value) -> Result<AcpAgentInput, ApiError> {
    let bad = |e: String| ApiError::BadRequest(format!("`{key}`: {e}"));
    let obj = v
        .as_object_mut()
        .ok_or_else(|| bad("must be an object".into()))?;
    let name = obj
        .remove("name")
        .and_then(|n| n.as_str().map(str::to_string))
        .unwrap_or_else(|| key.to_string());
    let enabled = obj
        .remove("enabled")
        .map(|e| e.as_bool().unwrap_or(true))
        .unwrap_or(true);
    let transport = obj
        .remove("transport")
        .ok_or_else(|| bad("`transport` is required".into()))?;
    let transport: AcpTransport =
        serde_json::from_value(transport).map_err(|e| bad(e.to_string()))?;
    let options = match obj.remove("options") {
        Some(o) => o,
        None => Value::Object(std::mem::take(obj)),
    };
    let options: AcpOptions = serde_json::from_value(options).map_err(|e| bad(e.to_string()))?;
    Ok(AcpAgentInput {
        name,
        enabled,
        transport,
        options,
    })
}

/// Agents keyed by any label; an agent whose name already exists is replaced.
async fn import_agents(
    State(m): State<AppState>,
    Json(map): Json<BTreeMap<String, Value>>,
) -> ApiResult<ImportResult> {
    let mut inputs = Vec::with_capacity(map.len());
    for (key, v) in map {
        let input = config::clean(import_entry(&key, v)?)?;
        inputs.push(resolve_host(&m, input).await?);
    }
    let existing = m.registry().acp_agents.list_acp_agents().await?;
    let mut result = ImportResult {
        created: vec![],
        updated: vec![],
    };
    for input in inputs {
        match existing.iter().find(|a| a.name == input.name) {
            Some(current) => {
                let input = config::merge_secrets(current, input);
                let rec = m
                    .registry()
                    .acp_agents
                    .update_acp_agent(&current.id, input)
                    .await?;
                result.updated.push(rec.id);
            }
            None => {
                let rec = m.registry().acp_agents.create_acp_agent(input).await?;
                result.created.push(rec.id);
            }
        }
    }
    Ok(Json(result))
}

#[derive(Debug, Serialize)]
struct Preset {
    id: &'static str,
    name: &'static str,
    description: &'static str,
    /// Where to read about installing and signing in.
    docs: &'static str,
    agent: Value,
}

fn stdio(command: &str, args: &[&str], env: Value) -> Value {
    json!({ "type": "stdio", "command": command, "args": args, "env": env, "inherit_env": true })
}

async fn presets() -> Json<Vec<Preset>> {
    Json(vec![
        Preset {
            id: "claude-code",
            name: "Claude Code",
            description: "Anthropic's Claude Code through the claude-agent-acp adapter.",
            docs: "https://github.com/agentclientprotocol/claude-agent-acp",
            agent: json!({
                "name": "Claude Code",
                "transport": stdio("npx", &["-y", "@agentclientprotocol/claude-agent-acp"], json!({ "ANTHROPIC_API_KEY": "${ANTHROPIC_API_KEY}" })),
                "options": { "default_mode": "default" },
            }),
        },
        Preset {
            id: "codex",
            name: "OpenAI Codex",
            description: "OpenAI Codex CLI through codex-acp.",
            docs: "https://github.com/zed-industries/codex-acp",
            agent: json!({
                "name": "Codex",
                "transport": stdio("codex-acp", &[], json!({ "OPENAI_API_KEY": "${OPENAI_API_KEY}" })),
            }),
        },
        Preset {
            id: "codex-app-server",
            name: "OpenAI Codex (App Server)",
            description: "OpenAI Codex CLI directly via `codex app-server` (native goals, mid-turn steering, approvals).",
            docs: "https://developers.openai.com/codex/app-server",
            agent: json!({
                "name": "Codex (App Server)",
                "transport": stdio("codex", &["app-server", "--listen", "stdio://"], json!({ "OPENAI_API_KEY": "${OPENAI_API_KEY}" })),
                "options": { "protocol": "codex_app_server" },
            }),
        },
        Preset {
            id: "antigravity",
            name: "Google Antigravity",
            description: "Google Antigravity's agent (`agy acp`).",
            docs: "https://agentclientprotocol.com/overview/agents",
            agent: json!({
                "name": "Antigravity",
                "transport": stdio("agy", &["acp"], json!({ "GEMINI_API_KEY": "${GEMINI_API_KEY}" })),
            }),
        },
        Preset {
            id: "custom-stdio",
            name: "Custom stdio",
            description: "Any ACP agent started as a local process.",
            docs: "https://agentclientprotocol.com/overview/agents",
            agent: json!({ "name": "Custom agent", "transport": stdio("", &[], json!({})) }),
        },
        Preset {
            id: "custom-ssh",
            name: "Custom SSH",
            description: "An ACP agent run over SSH on a saved host, next to remote repositories.",
            docs: "https://agentclientprotocol.com/overview/agents",
            agent: json!({
                "name": "Remote agent",
                "transport": { "type": "ssh", "ssh_host_id": "", "command": "", "args": [], "env": {} },
            }),
        },
        Preset {
            id: "custom-http",
            name: "Custom HTTP / WS",
            description: "A remote ACP server over Streamable HTTP or WebSocket.",
            docs: "https://agentclientprotocol.com/overview/agents",
            agent: json!({
                "name": "Remote ACP server",
                "transport": { "type": "http", "url": "https://", "headers": {} },
            }),
        },
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn import_accepts_inline_and_nested_options() {
        let inline = import_entry(
            "codex",
            json!({
                "name": "Codex (Local)",
                "transport": { "type": "stdio", "command": "codex-acp", "env": { "OPENAI_API_KEY": "${OPENAI_API_KEY}" } },
                "default_mode": "default",
                "forward_mcp": "selected",
                "idle_ttl_secs": 900
            }),
        )
        .unwrap();
        assert_eq!(inline.name, "Codex (Local)");
        assert_eq!(inline.options.default_mode.as_deref(), Some("default"));
        assert_eq!(inline.options.idle_ttl_secs, 900);
        let nested = import_entry(
            "lan",
            json!({
                "transport": { "type": "http", "url": "https://acp.lan.local:8787/rpc" },
                "options": { "startup_timeout_secs": 5 }
            }),
        )
        .unwrap();
        assert_eq!(nested.name, "lan");
        assert_eq!(nested.options.startup_timeout_secs, 5);
        assert!(import_entry("x", json!({ "name": "x" })).is_err());
    }
}

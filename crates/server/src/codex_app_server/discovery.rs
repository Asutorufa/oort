//! Probe, thread listing, history import, forking, logout, and local binary discovery for
//! `codex app-server` agents (#176).

use std::time::Duration;

use oort_codex_app_server::protocol::{
    ModelListParams, ThreadForkParams, ThreadItem, ThreadListParams, ThreadReadParams,
};
use oort_llm::{ContentPart, Message};
use oort_storage::acp::AcpAgentRecord;
use serde_json::{Value, json};

use super::config::{build_config_options, default_mode_state};
use super::runtime::process_spec;
use crate::acp::api::ProbeReport;
use crate::api::ApiError;
use crate::manager::SessionManager;
use crate::registry::Registry;

const LIST_PAGES: usize = 10;

/// One thread returned by `thread/list` for `GET /api/acp/agents/{id}/sessions`.
#[derive(Debug, Clone)]
pub struct CodexListedThread {
    pub thread_id: String,
    pub cwd: String,
    pub title: Option<String>,
    pub updated_at: Option<String>,
}

fn probe_cwd(rec: &AcpAgentRecord) -> String {
    crate::acp::config::working_dir(rec, None).unwrap_or_else(|| {
        std::env::current_dir()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|_| "/".into())
    })
}

/// Connects to a `codex app-server` agent, runs `initialize` + `model/list` + `account/read`,
/// and returns a standard [`ProbeReport`] compatible with Oort's existing Settings UI.
pub async fn probe(m: &SessionManager, rec: &AcpAgentRecord) -> ProbeReport {
    let mut report = ProbeReport {
        transport: rec.transport.kind().to_string(),
        tested_at: chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
        capabilities: json!({}),
        ..Default::default()
    };
    let cwd = probe_cwd(rec);
    let spec = match process_spec(m.registry(), rec, Some(&cwd), vec![]).await {
        Ok(s) => s,
        Err(e) => {
            report.error = Some(e.to_string());
            return report;
        }
    };
    let timeout = Duration::from_secs(rec.options.startup_timeout_secs);
    let connected = match oort_codex_app_server::connect(&spec, timeout).await {
        Ok(c) => c,
        Err(e) => {
            if let oort_codex_app_server::CodexError::Agent { stderr, .. } = &e {
                report.stderr = stderr.lines().map(str::to_string).collect();
            }
            report.error = Some(e.to_string());
            return report;
        }
    };

    report.ok = true;
    report.protocol_version = 1;
    report.latency_ms = connected.latency.as_millis() as u64;
    report.agent_info = Some(json!({
        "name": "codex-app-server",
        "title": "OpenAI Codex (App Server)",
        "version": connected.init.user_agent.clone().unwrap_or_else(|| "unknown".into()),
    }));

    let models = connected
        .client
        .list_models(ModelListParams::default())
        .await
        .map(|r| r.data)
        .unwrap_or_default();
    let supports_image = models
        .iter()
        .any(|m| m.input_modalities.iter().any(|x| x == "image"));

    if let Ok(acct) = connected.client.account_read().await
        && acct.requires_openai_auth
        && acct.account.is_none()
    {
        report.auth_required = true;
    }

    let ext_opts = build_config_options(
        &models,
        rec.options.default_model.as_deref(),
        None,
        "on-request",
        "workspace-write",
        None,
    );
    // `ExternalConfigOption` shares the exact JSON wire shape as `oort_acp::protocol::ConfigOption`.
    if let Ok(val) = serde_json::to_value(&ext_opts)
        && let Ok(acp_opts) = serde_json::from_value::<Vec<oort_acp::protocol::ConfigOption>>(val)
    {
        report.config_options = acp_opts;
    }

    let modes = default_mode_state(rec.options.default_mode.as_deref().unwrap_or("default"));
    report.current_mode = Some(modes.current_mode_id);
    report.modes = modes
        .available_modes
        .into_iter()
        .map(|md| json!({ "id": md.id, "name": md.name }))
        .collect();

    report.capabilities = json!({
        "protocol": "codex_app_server",
        "load_session": true,
        "image": supports_image,
        "audio": false,
        "embedded_context": true,
        "mcp_http": true,
        "mcp_sse": false,
        "list": true,
        "fork": true,
        "resume": true,
        "close": true,
        "logout": true,
        "steering": true,
        "goal": true,
    });

    connected.client.shutdown().await;
    report
}

/// Lists threads via `thread/list` (paginated).
pub async fn list_threads(
    registry: &Registry,
    rec: &AcpAgentRecord,
    cwd_filter: Option<&str>,
) -> Result<Vec<CodexListedThread>, ApiError> {
    let cwd = cwd_filter
        .map(ToString::to_string)
        .unwrap_or_else(|| probe_cwd(rec));
    let spec = process_spec(registry, rec, Some(&cwd), vec![]).await?;
    let timeout = Duration::from_secs(rec.options.startup_timeout_secs);
    let connected = oort_codex_app_server::connect(&spec, timeout)
        .await
        .map_err(|e| ApiError::BadGateway(format!("Codex agent `{}`: {e}", rec.name)))?;

    let mut out = Vec::new();
    let mut cursor = None;
    let res: Result<(), ApiError> = async {
        for _ in 0..LIST_PAGES {
            let page = connected
                .client
                .thread_list(ThreadListParams {
                    cursor: cursor.take(),
                    limit: Some(50),
                    sort_key: Some("updated_at".into()),
                    cwd: cwd_filter.map(ToString::to_string),
                    archived: Some(false),
                })
                .await
                .map_err(|e| ApiError::BadGateway(format!("thread/list: {e}")))?;
            for t in page.data {
                let title = t.name.or(t.preview).filter(|s| !s.trim().is_empty());
                let updated_at = t.updated_at.map(|v| match v {
                    Value::String(s) => s,
                    Value::Number(n) => n.to_string(),
                    other => other.to_string(),
                });
                out.push(CodexListedThread {
                    thread_id: t.id,
                    cwd: t.cwd.unwrap_or_else(|| cwd.clone()),
                    title,
                    updated_at,
                });
            }
            match page.next_cursor {
                Some(c) if !c.is_empty() => cursor = Some(c),
                _ => break,
            }
        }
        Ok(())
    }
    .await;
    connected.client.shutdown().await;
    res?;
    Ok(out)
}

/// Forks an offline Codex thread via `thread/fork`, returning the new thread id.
pub async fn fork_thread(
    registry: &Registry,
    rec: &AcpAgentRecord,
    thread_id: &str,
    cwd: &str,
) -> Result<String, ApiError> {
    let spec = process_spec(registry, rec, Some(cwd), vec![]).await?;
    let timeout = Duration::from_secs(rec.options.startup_timeout_secs);
    let connected = oort_codex_app_server::connect(&spec, timeout)
        .await
        .map_err(|e| ApiError::BadGateway(format!("Codex agent `{}`: {e}", rec.name)))?;
    let res = connected
        .client
        .thread_fork(ThreadForkParams {
            thread_id: thread_id.to_string(),
            last_turn_id: None,
            ephemeral: None,
            exclude_turns: Some(true),
        })
        .await
        .map_err(|e| ApiError::BadGateway(format!("thread/fork: {e}")));
    connected.client.shutdown().await;
    Ok(res?.thread.id)
}

/// Imports a Codex thread (optionally forking first) and reconstructs its Oort message history
/// via `thread/read { includeTurns: true }`.
pub async fn import_thread(
    registry: &Registry,
    rec: &AcpAgentRecord,
    source_thread_id: &str,
    cwd: &str,
    fork: bool,
) -> Result<(String, Vec<Message>), ApiError> {
    let spec = process_spec(registry, rec, Some(cwd), vec![]).await?;
    let timeout = Duration::from_secs(rec.options.startup_timeout_secs);
    let connected = oort_codex_app_server::connect(&spec, timeout)
        .await
        .map_err(|e| ApiError::BadGateway(format!("Codex agent `{}`: {e}", rec.name)))?;

    let result: Result<(String, Vec<Message>), ApiError> = async {
        let target_id = if fork {
            connected
                .client
                .thread_fork(ThreadForkParams {
                    thread_id: source_thread_id.to_string(),
                    last_turn_id: None,
                    ephemeral: None,
                    exclude_turns: Some(true),
                })
                .await
                .map_err(|e| ApiError::BadGateway(format!("thread/fork: {e}")))?
                .thread
                .id
        } else {
            source_thread_id.to_string()
        };

        let mut messages = Vec::new();
        if let Ok(read) = connected
            .client
            .thread_read(ThreadReadParams {
                thread_id: target_id.clone(),
                include_turns: true,
            })
            .await
        {
            for turn in read.thread.turns {
                for item in turn.items {
                    match item {
                        ThreadItem::UserMessage { content, .. } => {
                            let text: String = content
                                .iter()
                                .filter_map(|c| c.get("text").and_then(Value::as_str))
                                .collect::<Vec<_>>()
                                .join("\n");
                            if !text.trim().is_empty() {
                                messages.push(Message::user(text));
                            }
                        }
                        ThreadItem::AgentMessage { text, .. } => {
                            if !text.trim().is_empty() {
                                messages
                                    .push(Message::assistant_parts(vec![ContentPart::text(text)]));
                            }
                        }
                        ThreadItem::CommandExecution { command, .. }
                            if !command.trim().is_empty() =>
                        {
                            messages.push(Message::assistant_parts(vec![ContentPart::text(
                                format!("`{}`", command.trim()),
                            )]));
                        }
                        _ => {}
                    }
                }
            }
        }
        if messages
            .last()
            .is_some_and(|m| m.role == oort_llm::Role::User)
        {
            messages.push(Message::assistant_parts(vec![ContentPart::text(
                "(imported from the agent's session history)",
            )]));
        }
        Ok((target_id, messages))
    }
    .await;

    connected.client.shutdown().await;
    result
}

/// Calls `account/logout` on a `codex app-server` agent.
pub async fn logout(registry: &Registry, rec: &AcpAgentRecord) -> Result<(), ApiError> {
    let cwd = probe_cwd(rec);
    let spec = process_spec(registry, rec, Some(&cwd), vec![]).await?;
    let timeout = Duration::from_secs(rec.options.startup_timeout_secs);
    let connected = oort_codex_app_server::connect(&spec, timeout)
        .await
        .map_err(|e| ApiError::BadGateway(format!("Codex agent `{}`: {e}", rec.name)))?;
    let res = connected
        .client
        .account_logout()
        .await
        .map_err(|e| ApiError::BadGateway(format!("account/logout: {e}")));
    connected.client.shutdown().await;
    res?;
    Ok(())
}

/// Checks whether a local `codex` binary is available on `PATH`.
pub fn detect_local_codex() -> Option<String> {
    let paths = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&paths) {
        let candidate = dir.join("codex");
        if candidate.is_file() {
            return Some(candidate.display().to_string());
        }
    }
    None
}

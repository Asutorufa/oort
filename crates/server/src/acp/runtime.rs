//! ACP connector and runtime alias (#118, #176).
//!
//! Connection pooling, live state, preview/UI-call stashes, and idle eviction live in
//! [`crate::external_agent::runtime`]. This module supplies [`AcpConnector`], which spawns and
//! attaches ACP agents via `oort_acp` and wraps them in [`AcpDriverSession`] + the ACP event
//! bridge.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use oort_acp::AcpEvent;
use oort_acp::protocol::{
    HttpHeader, McpServer, McpServerHttp, RequestPermissionOutcome, config_view,
};
use oort_storage::acp::{AcpAgentRecord, AcpSessionBinding, ExternalAgentProtocol};

use super::driver::{
    AcpDriverSession, bridge_acp_events, config_options_from_acp, mode_state_from_acp,
    translate_acp_update,
};
use crate::api::ApiError;
use crate::external_agent::bridge_auth::{BridgeGrant, BridgeSessionContext};
use crate::external_agent::defaults::{self, is_model_option, is_thought_level_option};
use crate::external_agent::driver::{ExternalConfigValue, ExternalSession};
use crate::external_agent::runtime::{ExternalConnector, ExternalRuntime, LiveConn, LiveState};
use crate::registry::Registry;

pub use crate::external_agent::runtime::{
    BusyGuard, InfoChange, Opened, UI_CALL_CAP, UI_CALL_TTL, probed_commands, probed_config,
    record_info, remember_commands, remember_config,
};

/// Pool of live external-agent connections backed by [`AcpConnector`].
pub type AcpRuntime = ExternalRuntime;

/// Dispatches external-agent connections to the configured protocol backend
/// (`acp` or `codex_app_server`, #176).
pub struct MultiProtocolConnector;

#[async_trait]
impl ExternalConnector for MultiProtocolConnector {
    async fn open(
        &self,
        runtime: &ExternalRuntime,
        registry: &Registry,
        session_id: &str,
        rec: &AcpAgentRecord,
        binding: &AcpSessionBinding,
        cwd: Option<&str>,
        has_history: bool,
        bridge_ctx: BridgeSessionContext,
    ) -> Result<(LiveConn, bool), ApiError> {
        match rec.options.protocol {
            ExternalAgentProtocol::Acp => {
                AcpConnector
                    .open(
                        runtime,
                        registry,
                        session_id,
                        rec,
                        binding,
                        cwd,
                        has_history,
                        bridge_ctx,
                    )
                    .await
            }
            ExternalAgentProtocol::CodexAppServer => {
                crate::codex_app_server::runtime::CodexAppServerConnector
                    .open(
                        runtime,
                        registry,
                        session_id,
                        rec,
                        binding,
                        cwd,
                        has_history,
                        bridge_ctx,
                    )
                    .await
            }
        }
    }
}

/// Creates an [`ExternalRuntime`] wired to [`MultiProtocolConnector`].
pub fn new_runtime() -> AcpRuntime {
    ExternalRuntime::new(Arc::new(MultiProtocolConnector))
}

/// [`ExternalConnector`] implementation for Agent Client Protocol (ACP) agents.
pub struct AcpConnector;

#[async_trait]
impl ExternalConnector for AcpConnector {
    async fn open(
        &self,
        runtime: &ExternalRuntime,
        registry: &Registry,
        session_id: &str,
        rec: &AcpAgentRecord,
        binding: &AcpSessionBinding,
        cwd: Option<&str>,
        has_history: bool,
        bridge_ctx: BridgeSessionContext,
    ) -> Result<(LiveConn, bool), ApiError> {
        let cwd = super::config::working_dir(rec, cwd).unwrap_or_else(|| {
            std::env::current_dir()
                .map(|p| p.display().to_string())
                .unwrap_or_else(|_| "/".into())
        });
        let spec = super::config::transport_spec(registry, rec, Some(&cwd)).await?;
        let mut connected = oort_acp::connect_with(
            &spec,
            Duration::from_secs(rec.options.startup_timeout_secs),
            super::config::offer(rec),
        )
        .await
        .map_err(|e| ApiError::BadGateway(format!("ACP agent `{}`: {e}", rec.name)))?;
        let caps = &connected.init.agent_capabilities;
        let mut mcp =
            super::config::forwarded_mcp(registry, rec, caps.mcp_capabilities.http).await?;
        if rec.options.expose_oort_internal_mcp {
            // An SSH agent with a reverse tunnel reaches Oort through its own loopback.
            let reverse = super::config::reverse_port(registry, rec);
            let base = match reverse {
                Some(port) => format!("http://127.0.0.1:{port}"),
                None => registry.loopback_url.clone(),
            };
            let grant = BridgeGrant::from_options(
                session_id,
                bridge_ctx.project_id.clone(),
                bridge_ctx.spawn_depth,
                rec.options.session_control,
                rec.options.session_control_scope,
            );
            let fixed_url = format!("{base}/api/acp/mcp");
            if caps.mcp_capabilities.http {
                let token = runtime.mint_bridge_token(grant);
                mcp.push(McpServer::Http(
                    McpServerHttp::new(super::bridge::SERVER_NAME, fixed_url).headers(vec![
                        HttpHeader::new("Authorization", format!("Bearer {token}")),
                    ]),
                ));
            } else if reverse.is_some() {
                // No HTTP MCP on the remote agent: `npx mcp-remote` passes URLs in argv, so
                // restrict to non-control scopes on the legacy path-token endpoint (#230).
                let token = runtime.mint_bridge_token(grant.without_session_scopes());
                let legacy_url = format!("{base}/api/acp/mcp/{token}");
                mcp.push(McpServer::Stdio(
                    oort_acp::protocol::McpServerStdio::new(super::bridge::SERVER_NAME, "npx")
                        .args(vec![
                            "-y".into(),
                            "mcp-remote".into(),
                            legacy_url,
                            "--allow-http".into(),
                        ]),
                ));
            } else if let Some(command) = super::config::relay_command(registry, rec) {
                // Every agent takes stdio MCP servers (#124); relay reads headers from env,
                // keeping the bearer token out of argv (#230).
                let token = runtime.mint_bridge_token(grant);
                let mut headers = BTreeMap::new();
                headers.insert("Authorization".into(), format!("Bearer {token}"));
                mcp.push(crate::mcp_relay::stdio_server(
                    command,
                    super::bridge::SERVER_NAME,
                    &fixed_url,
                    &headers,
                ));
            } else {
                // Without the bridge its tools and the instructions it carries (#245) would be
                // silently missing: refuse instead.
                connected.client.shutdown().await;
                return Err(ApiError::BadRequest(no_bridge_message(&rec.name)));
            }
        }
        let client = connected.client.clone();
        // `auth_required` in the message lets the chat offer the agent's sign-in methods.
        let fail = |e: oort_acp::AcpError| {
            if oort_acp::is_auth_required(&e) {
                ApiError::BadGateway(format!(
                    "ACP agent `{}` needs authentication (auth_required): {e}",
                    rec.name
                ))
            } else {
                ApiError::BadGateway(format!("ACP agent `{}`: {e}", rec.name))
            }
        };
        let mut modes = None;
        let mut config = vec![];
        let mut acp_sid = None;
        // `session/resume` reattaches without replaying the history; preferred over `load`.
        if let Some(sid) = &binding.acp_session_id
            && caps.session_capabilities.resume.is_some()
        {
            match client.resume_session(sid, &cwd, mcp.clone()).await {
                Ok(r) => {
                    modes = r.modes.map(mode_state_from_acp);
                    config = r
                        .config_options
                        .as_deref()
                        .map(|c| config_options_from_acp(config_view(c)))
                        .unwrap_or_default();
                    acp_sid = Some(sid.clone());
                }
                Err(e) => {
                    tracing::warn!(session = %session_id, error = %e, "session/resume failed; trying session/load")
                }
            }
        }
        if acp_sid.is_none()
            && let Some(sid) = &binding.acp_session_id
            && caps.load_session
        {
            match client.load_session(sid, &cwd, mcp.clone()).await {
                Ok(r) => {
                    modes = r.modes.map(mode_state_from_acp);
                    config = r
                        .config_options
                        .as_deref()
                        .map(|c| config_options_from_acp(config_view(c)))
                        .unwrap_or_default();
                    acp_sid = Some(sid.clone());
                }
                Err(e) => {
                    tracing::warn!(session = %session_id, error = %e, "session/load failed; starting a new ACP session")
                }
            }
        }
        let needs_handoff = acp_sid.is_none() && has_history;
        let acp_sid = match acp_sid {
            Some(s) => s,
            None => {
                let r = match client.new_session(&cwd, mcp).await {
                    Ok(r) => r,
                    Err(e) => {
                        client.shutdown().await;
                        return Err(fail(e));
                    }
                };
                modes = r.modes.map(mode_state_from_acp);
                config = r
                    .config_options
                    .as_deref()
                    .map(|c| config_options_from_acp(config_view(c)))
                    .unwrap_or_default();
                registry
                    .acp_agents
                    .set_acp_session_id(session_id, Some(&r.session_id.0))
                    .await?;
                r.session_id.0.to_string()
            }
        };
        let session: Arc<dyn ExternalSession> = Arc::new(AcpDriverSession::new(
            rec.id.clone(),
            rec.name.clone(),
            acp_sid.clone(),
            client,
            &connected.init,
        ));
        let goal_capability = session.capabilities().goal;
        // Drain any already-queued replay events from `session/load` before starting the
        // background event bridge so only live state updates are kept.
        let mut initial_updates = Vec::new();
        while let Ok(ev) = connected.events.try_recv() {
            match ev {
                AcpEvent::Update(n) => {
                    if let Some(u) = translate_acp_update(n.update) {
                        initial_updates.push(u);
                    }
                }
                AcpEvent::Permission(p) => p.respond(RequestPermissionOutcome::Cancelled),
                // Nobody to ask yet: dropping the request answers `cancel`.
                AcpEvent::Elicitation(_)
                | AcpEvent::ElicitationComplete(_)
                | AcpEvent::TerminalCreate(_)
                | AcpEvent::TerminalOutput(_)
                | AcpEvent::TerminalWaitForExit(_)
                | AcpEvent::TerminalKill(_)
                | AcpEvent::TerminalRelease(_)
                | AcpEvent::FsRead(_)
                | AcpEvent::FsWrite(_) => {}
            }
        }
        let events = bridge_acp_events(connected.events, acp_sid.clone());
        let conn = LiveConn::new(
            session,
            events,
            LiveState {
                modes,
                config,
                commands: vec![],
                goal: None,
                goal_capability,
                rate_limits: None,
            },
            Duration::from_secs(rec.options.idle_ttl_secs),
        );
        for u in &initial_updates {
            conn.apply_update(u);
            record_info(registry, session_id, u, None).await;
        }
        // The mode the user last chose, else the agent's configured default.
        let wanted = binding
            .acp_mode
            .clone()
            .or_else(|| rec.options.default_mode.clone());
        if let Some(mode) = wanted
            && conn.current_mode().as_deref() != Some(mode.as_str())
            && conn
                .snapshot()
                .modes
                .is_some_and(|m| m.available_modes.iter().any(|x| x.id == mode))
            && let Err(e) = conn.set_mode(&mode).await
        {
            tracing::warn!(error = %e, "session/set_mode failed");
        }
        // Apply model first (either the chat's choice or the agent's `default_model`) so
        // dependent options like `reasoning_effort` see the right model's available values.
        let model_opt = conn.snapshot().config.into_iter().find(is_model_option);
        let model_id = model_opt.as_ref().map(|o| o.id.clone());
        if let Some(opt) = model_opt {
            if let Some(v) = binding.acp_config.get(&opt.id) {
                if let Some(value) = ExternalConfigValue::from_json(v)
                    && opt.accepts(&value)
                    && opt.current() != value
                    && let Err(e) = conn.set_config_option(&opt.id, value).await
                {
                    tracing::warn!(error = %e, config = %opt.id, "session/set_config_option failed");
                }
            } else if let Some(model) = rec.options.default_model.as_deref() {
                // A chat without a model of its own (created before the agent was probed, or
                // before #235) gets the agent's default, recorded so it keeps it.
                let value = ExternalConfigValue::Id(model.to_string());
                if !opt.accepts(&value) {
                    tracing::warn!(agent = %rec.name, model, "default_model is not one of the agent's models");
                } else {
                    if opt.current() != value
                        && let Err(e) = conn.set_config_option(&opt.id, value.clone()).await
                    {
                        tracing::warn!(error = %e, "session/set_config_option (default_model) failed");
                    }
                    defaults::remember(registry, session_id, &opt.id, &value.to_json()).await;
                }
            }
        }
        // The agent's `default_thought_level` unless the chat chose one, recorded likewise.
        // Read the options again: they may have changed with the model.
        if let Some(level) = rec.options.default_thought_level.as_deref() {
            let thought = conn
                .snapshot()
                .config
                .into_iter()
                .find(is_thought_level_option);
            if let Some(opt) = thought
                && !binding.acp_config.contains_key(&opt.id)
            {
                let value = ExternalConfigValue::Id(level.to_string());
                if !opt.accepts(&value) {
                    tracing::warn!(agent = %rec.name, level, "default_thought_level is not accepted by the agent's model");
                } else {
                    if opt.current() != value
                        && let Err(e) = conn.set_config_option(&opt.id, value.clone()).await
                    {
                        tracing::warn!(error = %e, "session/set_config_option (default_thought_level) failed");
                    }
                    defaults::remember(registry, session_id, &opt.id, &value.to_json()).await;
                }
            }
        }
        // Remaining config options the user chose in this chat (thought level, toggles, …).
        for (id, v) in &binding.acp_config {
            if model_id.as_deref() == Some(id.as_str()) {
                continue;
            }
            let Some(value) = ExternalConfigValue::from_json(v) else {
                continue;
            };
            let Some(opt) = conn.snapshot().config.into_iter().find(|o| &o.id == id) else {
                continue;
            };
            if opt.accepts(&value)
                && opt.current() != value
                && let Err(e) = conn.set_config_option(id, value).await
            {
                tracing::warn!(error = %e, config = %id, "session/set_config_option failed");
            }
        }
        Ok((conn, needs_handoff))
    }
}

/// Why an agent with `expose_oort_internal_mcp` cannot be connected: it has no HTTP MCP, no
/// SSH reverse tunnel and no stdio relay to reach the internal MCP bridge through.
fn no_bridge_message(agent: &str) -> String {
    format!(
        "ACP agent `{agent}` cannot reach Oort's internal MCP: it does not support HTTP MCP \
         servers and has no SSH reverse tunnel or local relay; enable `ssh_reverse_mcp` or turn \
         off `expose_oort_internal_mcp`"
    )
}

//! [`ExternalConnector`] for OpenAI Codex `codex app-server` (#176).
//!
//! Spawns `codex app-server` (locally, optionally sandboxed, or over SSH), injects Oort's
//! forwarded MCP servers and internal MCP bridge via `-c mcp_servers.<name>.*` overrides without
//! mutating the user's global `~/.codex/config.toml`, runs `initialize` + `model/list` +
//! `thread/resume` or `thread/start`, and produces a [`LiveConn`].

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use oort_agent::{McpAuth, McpTransportKind};
use oort_codex_app_server::ProcessSpec;
use oort_codex_app_server::protocol::{
    ModelListParams, SkillMetadata, SkillsListParams, ThreadResumeParams, ThreadStartParams,
};
use oort_storage::acp::{AcpAgentRecord, AcpSessionBinding, AcpTransport};

use super::bridge::{bridge_codex_events, rate_limits_from_codex};
use super::commands::advertised;
use super::config::{default_mode_state, mode_to_codex_policies};
use super::driver::{CodexAppServerSession, TurnSync};
use crate::api::ApiError;
use crate::external_agent::bridge_auth::{BridgeGrant, BridgeSessionContext};
use crate::external_agent::defaults::{self, CODEX_EFFORT, CODEX_MODEL};
use crate::external_agent::driver::{ExternalConfigValue, ExternalSession};
use crate::external_agent::runtime::{ExternalConnector, ExternalRuntime, LiveConn, LiveState};
use crate::registry::Registry;

/// [`ExternalConnector`] implementation for `codex app-server`.
pub struct CodexAppServerConnector;

/// Sanitizes an MCP server name into a valid TOML key segment for `mcp_servers.<key>.*`.
fn toml_key(raw: &str) -> String {
    let mut out: String = raw
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect();
    if out.is_empty() {
        out.push_str("mcp");
    }
    out
}

/// Encodes a JSON value into a compact TOML literal string suitable for `codex -c key=value`.
fn toml_str(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_else(|_| "\"\"".into())
}

fn toml_str_array(items: &[String]) -> String {
    let inner: Vec<String> = items.iter().map(|s| toml_str(s)).collect();
    format!("[{}]", inner.join(", "))
}

fn toml_inline_table(map: &BTreeMap<String, String>) -> String {
    let pairs: Vec<String> = map
        .iter()
        .map(|(k, v)| format!("{} = {}", toml_str(k), toml_str(v)))
        .collect();
    format!("{{ {} }}", pairs.join(", "))
}

/// Environment variable used to pass Oort's internal MCP bridge bearer token to `codex app-server`.
pub(crate) const BRIDGE_TOKEN_ENV: &str = "OORT_MCP_BRIDGE_TOKEN";

/// Builds `-c mcp_servers.<name>.*` CLI overrides and extra process env vars for forwarded Oort
/// MCP servers and (optionally) Oort's internal MCP bridge.
pub(crate) async fn mcp_cli_overrides(
    runtime: Option<&ExternalRuntime>,
    registry: &Registry,
    rec: &AcpAgentRecord,
    session_id: Option<&str>,
    bridge_ctx: Option<&BridgeSessionContext>,
) -> Result<(Vec<String>, BTreeMap<String, String>), ApiError> {
    let mut flags = Vec::new();
    let mut extra_env = BTreeMap::new();
    let wanted = crate::acp::config::forwarded_ids(registry, rec);
    let should_forward = wanted.as_ref().is_none_or(|ids| !ids.is_empty());

    if should_forward {
        for s in registry.config.list_mcp_servers().await? {
            if !s.is_enabled || wanted.as_ref().is_some_and(|ids| !ids.contains(&s.id)) {
                continue;
            }
            let key = toml_key(&s.name);
            let resolve = |v: &String| oort_agent::secret::resolve(v).unwrap_or_default();
            match s.transport {
                McpTransportKind::Stdio => {
                    let Some(command) = s.command.clone() else {
                        continue;
                    };
                    flags.push("-c".into());
                    flags.push(format!("mcp_servers.{key}.command={}", toml_str(&command)));
                    if !s.args.is_empty() {
                        flags.push("-c".into());
                        flags.push(format!(
                            "mcp_servers.{key}.args={}",
                            toml_str_array(&s.args)
                        ));
                    }
                    if !s.env.is_empty() {
                        let env: BTreeMap<String, String> =
                            s.env.iter().map(|(k, v)| (k.clone(), resolve(v))).collect();
                        flags.push("-c".into());
                        flags.push(format!("mcp_servers.{key}.env={}", toml_inline_table(&env)));
                    }
                }
                McpTransportKind::StreamableHttp => {
                    let Some(url) = s.url.clone() else { continue };
                    let mut headers: BTreeMap<String, String> = s
                        .headers
                        .iter()
                        .map(|(k, v)| (k.clone(), resolve(v)))
                        .collect();
                    match &s.auth {
                        McpAuth::None => {}
                        McpAuth::Bearer { token } => {
                            headers.insert(
                                "Authorization".into(),
                                format!("Bearer {}", resolve(token)),
                            );
                        }
                        // Never hand Oort OAuth tokens to external processes.
                        McpAuth::OAuth { .. } => continue,
                    }
                    flags.push("-c".into());
                    flags.push(format!("mcp_servers.{key}.url={}", toml_str(&url)));
                    if !headers.is_empty() {
                        flags.push("-c".into());
                        flags.push(format!(
                            "mcp_servers.{key}.http_headers={}",
                            toml_inline_table(&headers)
                        ));
                    }
                }
            }
        }
    }

    if rec.options.expose_oort_internal_mcp
        && let (Some(rt), Some(sid)) = (runtime, session_id)
    {
        let reverse = crate::acp::config::reverse_port(registry, rec);
        let base = match reverse {
            Some(port) => format!("http://127.0.0.1:{port}"),
            None => registry.loopback_url.clone(),
        };
        let ctx = bridge_ctx.cloned().unwrap_or_default();
        let grant = BridgeGrant::from_options(
            sid,
            ctx.project_id,
            ctx.spawn_depth,
            rec.options.session_control,
            rec.options.session_control_scope,
        );
        let key = toml_key(crate::acp::bridge::SERVER_NAME);
        if matches!(rec.transport, AcpTransport::Ssh { .. }) {
            // Remote SSH processes do not receive local env vars without SendEnv; fall back to
            // the legacy non-control path-token endpoint with session scopes stripped (#230).
            let token = rt.mint_bridge_token(grant.without_session_scopes());
            let url = format!("{base}/api/acp/mcp/{token}");
            flags.push("-c".into());
            flags.push(format!("mcp_servers.{key}.url={}", toml_str(&url)));
        } else {
            let token = rt.mint_bridge_token(grant);
            let url = format!("{base}/api/acp/mcp");
            flags.push("-c".into());
            flags.push(format!("mcp_servers.{key}.url={}", toml_str(&url)));
            flags.push("-c".into());
            flags.push(format!(
                "mcp_servers.{key}.bearer_token_env_var={}",
                toml_str(BRIDGE_TOKEN_ENV)
            ));
            flags.push("-c".into());
            flags.push(format!(
                "shell_environment_policy.exclude={}",
                toml_str_array(&[BRIDGE_TOKEN_ENV.to_string()])
            ));
            extra_env.insert(BRIDGE_TOKEN_ENV.to_string(), token);
        }
    }

    Ok((flags, extra_env))
}

/// Converts an [`AcpAgentRecord`] into a [`ProcessSpec`] for spawning `codex app-server`,
/// injecting any extra `-c` overrides before the `app-server` subcommand when present.
pub(crate) async fn process_spec(
    registry: &Registry,
    rec: &AcpAgentRecord,
    cwd: Option<&str>,
    extra_cli_overrides: Vec<String>,
) -> Result<ProcessSpec, ApiError> {
    let base = crate::acp::config::transport_spec(registry, rec, cwd).await?;
    let mut spec = match base {
        oort_acp::TransportSpec::Process(p) => ProcessSpec {
            command: p.command,
            args: p.args,
            env: p.env,
            inherit_env: p.inherit_env,
            env_remove: p.env_remove,
            cwd: p.cwd,
        },
        _ => {
            return Err(ApiError::BadRequest(
                "codex_app_server protocol requires a stdio or ssh transport".into(),
            ));
        }
    };
    if !extra_cli_overrides.is_empty() {
        // Insert `-c ...` before `app-server` subcommand if present; otherwise append.
        if let Some(pos) = spec.args.iter().position(|a| a == "app-server") {
            spec.args.splice(pos..pos, extra_cli_overrides);
        } else {
            spec.args.extend(extra_cli_overrides);
        }
    }
    Ok(spec)
}

#[async_trait]
impl ExternalConnector for CodexAppServerConnector {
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
        let cwd = crate::acp::config::working_dir(rec, cwd).unwrap_or_else(|| {
            std::env::current_dir()
                .map(|p| p.display().to_string())
                .unwrap_or_else(|_| "/".into())
        });
        // Sticker and Project instructions live in the thread's developer layer (#245).
        let developer_instructions =
            crate::external_agent::instructions::native(registry, session_id, rec).await;
        let (overrides, extra_env) = mcp_cli_overrides(
            Some(runtime),
            registry,
            rec,
            Some(session_id),
            Some(&bridge_ctx),
        )
        .await?;
        let mut spec = process_spec(registry, rec, Some(&cwd), overrides).await?;
        spec.env.extend(extra_env);
        let timeout = Duration::from_secs(rec.options.startup_timeout_secs);
        let connected = oort_codex_app_server::connect(&spec, timeout)
            .await
            .map_err(|e| ApiError::BadGateway(format!("Codex agent `{}`: {e}", rec.name)))?;

        let client = connected.client.clone();
        let models = client
            .list_models(ModelListParams::default())
            .await
            .map(|r| r.data)
            .unwrap_or_default();

        let initial_mode = binding
            .acp_mode
            .clone()
            .or_else(|| rec.options.default_mode.clone())
            .unwrap_or_else(|| "default".into());
        let (approval_policy, sandbox) = mode_to_codex_policies(&initial_mode);
        let wanted_model = binding
            .acp_config
            .get(CODEX_MODEL)
            .and_then(|v| v.as_str().map(ToString::to_string))
            .or_else(|| rec.options.default_model.clone());

        let mut thread_id = None;
        // Codex names a thread only once asked to: a new or unnamed one gets a title (#181).
        let mut title_wanted = true;
        let mut active_model = wanted_model.clone();
        // The chat's effort, else the agent's `default_thought_level` (also on `thread/resume`,
        // for chats created before it was recorded with them, #235), else Codex's own.
        let mut active_effort = binding
            .acp_config
            .get(CODEX_EFFORT)
            .and_then(|v| v.as_str().map(ToString::to_string))
            .or_else(|| rec.options.default_thought_level.clone());

        if let Some(sid) = &binding.acp_session_id {
            match client
                .thread_resume(ThreadResumeParams {
                    thread_id: sid.clone(),
                    cwd: Some(cwd.clone()),
                    model: wanted_model.clone(),
                    approval_policy: Some(approval_policy.into()),
                    sandbox: Some(sandbox.into()),
                    exclude_turns: Some(true),
                    developer_instructions: developer_instructions.clone(),
                })
                .await
            {
                Ok(r) => {
                    if active_model.is_none() {
                        active_model = r.model;
                    }
                    if active_effort.is_none() {
                        active_effort = r.reasoning_effort;
                    }
                    title_wanted = r.thread.name.as_deref().is_none_or(str::is_empty);
                    thread_id = Some(r.thread.id);
                }
                Err(e) => {
                    tracing::warn!(session = %session_id, error = %e, "codex thread/resume failed; starting a new thread");
                }
            }
        }

        let needs_handoff = thread_id.is_none() && has_history;
        let thread_id = match thread_id {
            Some(id) => id,
            None => {
                let r = match client
                    .thread_start(ThreadStartParams {
                        model: wanted_model.clone(),
                        cwd: Some(cwd.clone()),
                        approval_policy: Some(approval_policy.into()),
                        sandbox: Some(sandbox.into()),
                        service_name: Some("oort".into()),
                        ephemeral: None,
                        developer_instructions,
                    })
                    .await
                {
                    Ok(r) => r,
                    Err(e) => {
                        client.shutdown().await;
                        let msg = if e.is_auth_required() {
                            format!(
                                "Codex agent `{}` needs authentication (auth_required): {e}",
                                rec.name
                            )
                        } else {
                            format!("Codex agent `{}`: {e}", rec.name)
                        };
                        return Err(ApiError::BadGateway(msg));
                    }
                };
                if active_model.is_none() {
                    active_model = r.model;
                }
                // An effort the model does not support falls back in `build_config_options`.
                if active_effort.is_none() {
                    active_effort = r.reasoning_effort;
                }
                registry
                    .acp_agents
                    .set_acp_session_id(session_id, Some(&r.thread.id))
                    .await?;
                r.thread.id
            }
        };

        // Skills become slash commands; a Codex without `skills/list` just has none.
        let skills: Vec<SkillMetadata> = match client
            .skills_list(SkillsListParams {
                cwds: vec![cwd.clone()],
            })
            .await
        {
            Ok(r) => r.data.into_iter().flat_map(|e| e.skills).collect(),
            Err(e) => {
                tracing::debug!(error = %e, "codex skills/list failed");
                Vec::new()
            }
        };
        let commands = advertised(&skills);
        // The quota as of now; `account/rateLimits/updated` keeps it current. API-key accounts
        // may have none.
        let rate_limits = match client.account_rate_limits_read().await {
            Ok(r) => r,
            Err(e) => {
                tracing::debug!(error = %e, "codex account/rateLimits/read failed");
                None
            }
        };
        let live_limits = rate_limits.as_ref().map(rate_limits_from_codex);
        let sync = Arc::new(Mutex::new(TurnSync {
            rate_limits,
            skills,
            ..TurnSync::default()
        }));
        let (events, notes) = bridge_codex_events(
            connected.events,
            thread_id.clone(),
            Arc::clone(&sync),
            Some(client.clone()),
            Some(cwd.clone()),
        );
        let driver = CodexAppServerSession::new(
            rec.id.clone(),
            rec.name.clone(),
            thread_id,
            cwd,
            client,
            models,
            active_model,
            active_effort,
            approval_policy.into(),
            sandbox.into(),
            sync,
            notes,
            title_wanted,
        );
        let initial_config = driver.initial_config();
        // Record the agent defaults this chat took, so it keeps them from now on.
        for (config_id, default) in [
            (CODEX_MODEL, &rec.options.default_model),
            (CODEX_EFFORT, &rec.options.default_thought_level),
        ] {
            let taken = initial_config
                .iter()
                .find(|o| o.id == config_id)
                .map(|o| o.current().to_json());
            if let Some(default) = default
                && !binding.acp_config.contains_key(config_id)
                && taken.as_ref().and_then(|v| v.as_str()) == Some(default.as_str())
            {
                defaults::remember(registry, session_id, config_id, &taken.unwrap_or_default())
                    .await;
            }
        }
        let goal_capability = driver.capabilities().goal;
        let session: Arc<dyn ExternalSession> = Arc::new(driver);

        let conn = LiveConn::new(
            session,
            events,
            LiveState {
                modes: Some(default_mode_state(&initial_mode)),
                config: initial_config,
                commands,
                goal: None,
                goal_capability,
                rate_limits: live_limits,
            },
            Duration::from_secs(rec.options.idle_ttl_secs),
        );

        // Apply any saved per-chat config overrides (`approval_policy`, `sandbox`, `reasoning_effort`).
        for (id, v) in &binding.acp_config {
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
                tracing::warn!(error = %e, config = %id, "codex set_config_option failed");
            }
        }

        Ok((conn, needs_handoff))
    }
}

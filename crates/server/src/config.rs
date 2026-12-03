//! Server and per-session configuration.

use std::net::SocketAddr;
use std::path::PathBuf;

use oort_agent::{
    CompactionPolicy, DefaultContextManager, LiveModel, LiveServerTools, LiveThinking,
    OutputLimits, ProviderDefaults, RequestParams, TitleRequest, UsageAccounting,
};
use oort_llm::PromptCacheConfig;
use serde::{Deserialize, Serialize};

use crate::deliverables::DeliveryOptions;
use crate::tls::{TlsMode, TlsSettings};

/// Process-level configuration, read from environment variables.
#[derive(Debug, Clone)]
pub struct ServerConfig {
    /// `OORT_ADDR` (default `127.0.0.1:3000`).
    pub addr: SocketAddr,
    /// `OORT_DB` (default `sqlite://oort.db`).
    pub db_url: String,
    /// `OORT_MCP_CONFIG`: `{"mcpServers": {...}}` file imported into the MCP server table at
    /// startup (servers whose name already exists are left alone).
    pub mcp_config: Option<PathBuf>,
    /// `OORT_WORKSPACE` (default `.`): root for the built-in file tools.
    pub workspace: PathBuf,
    /// `OORT_WEB_DIST`: serve the built frontend from this directory (takes precedence over
    /// the one embedded by the `embed-web` feature).
    pub web_dist: Option<PathBuf>,
    /// `OORT_PUBLIC_URL`: fixed base URL browsers use to reach the server; the OAuth redirect
    /// URI is `{public_url}/api/mcp/oauth/callback`. Unset, it follows each request.
    pub public_url: Option<String>,
    /// `OORT_TLS_MODE`, `OORT_TLS_CERT`, `OORT_TLS_KEY`, `OORT_TLS_HOSTS`.
    pub tls: TlsSettings,
    /// `OORT_TOOL_OUTPUT_MAX_BYTES` (per call), `OORT_TOOL_OUTPUT_TURN_BYTES` (per turn) and
    /// `OORT_TOOL_OUTPUT_CACHE_BYTES` (kept for `read_tool_output`).
    pub output_limits: OutputLimits,
    /// `OORT_SKILLS_DIRS` (`:`-separated; default `~/.oort/skills` and `{workspace}/skills`).
    pub skill_dirs: Vec<PathBuf>,
    /// `OORT_MCP_FOLD_THRESHOLD`: an MCP server with more tools than this is folded behind
    /// `search_mcp_tools` / `call_mcp_tool` in new sessions.
    pub mcp_fold_threshold: usize,
    /// `OORT_DELIVERABLE_MAX_BYTES` (largest file delivered into a chat) and
    /// `OORT_PRESENT_ALLOW_SENSITIVE=1` (let `present_file` deliver secret-looking files).
    pub deliveries: DeliveryOptions,
    /// `OORT_TERMINAL_ENABLED` (`true`/`false`): the interactive terminal drawer (#107).
    /// Defaults to on when bound to a loopback address and off otherwise.
    pub terminal_enabled: bool,
}

impl ServerConfig {
    pub fn from_env() -> Result<Self, String> {
        let var = |k: &str| std::env::var(k).ok().filter(|v| !v.is_empty());
        let addr: SocketAddr = var("OORT_ADDR")
            .unwrap_or_else(|| "127.0.0.1:3000".into())
            .parse()
            .map_err(|e| format!("OORT_ADDR: {e}"))?;
        let workspace: PathBuf = var("OORT_WORKSPACE")
            .map(PathBuf::from)
            .unwrap_or_else(|| ".".into());
        let skill_dirs = match var("OORT_SKILLS_DIRS") {
            Some(v) => std::env::split_paths(&v).collect(),
            None => var("HOME")
                .map(|h| PathBuf::from(h).join(".oort/skills"))
                .into_iter()
                .chain([workspace.join("skills")])
                .collect(),
        };
        let tls = TlsSettings {
            mode: match var("OORT_TLS_MODE") {
                Some(v) => v.parse().map_err(|e| format!("OORT_TLS_MODE: {e}"))?,
                None => TlsMode::default(),
            },
            cert: var("OORT_TLS_CERT").map(PathBuf::from),
            key: var("OORT_TLS_KEY").map(PathBuf::from),
            hosts: var("OORT_TLS_HOSTS")
                .iter()
                .flat_map(|v| v.split(','))
                .map(str::trim)
                .filter(|h| !h.is_empty())
                .map(String::from)
                .collect(),
            dir: var("HOME")
                .or_else(|| var("USERPROFILE"))
                .map(|h| PathBuf::from(h).join(".oort/tls")),
        };
        let mut output_limits = OutputLimits::default();
        for (name, slot) in [
            (
                "OORT_TOOL_OUTPUT_MAX_BYTES",
                &mut output_limits.per_call_bytes,
            ),
            (
                "OORT_TOOL_OUTPUT_TURN_BYTES",
                &mut output_limits.per_turn_bytes,
            ),
            (
                "OORT_TOOL_OUTPUT_CACHE_BYTES",
                &mut output_limits.max_cached_bytes,
            ),
        ] {
            if let Some(v) = var(name) {
                *slot = v.parse().map_err(|e| format!("{name}: {e}"))?;
            }
        }
        let mcp_fold_threshold = match var("OORT_MCP_FOLD_THRESHOLD") {
            Some(v) => v
                .parse()
                .map_err(|e| format!("OORT_MCP_FOLD_THRESHOLD: {e}"))?,
            None => crate::mcp_proxy::DEFAULT_FOLD_THRESHOLD,
        };
        let mut deliveries = DeliveryOptions {
            allow_sensitive: var("OORT_PRESENT_ALLOW_SENSITIVE").is_some_and(|v| v == "1"),
            ..Default::default()
        };
        if let Some(v) = var("OORT_DELIVERABLE_MAX_BYTES") {
            deliveries.max_bytes = v
                .parse()
                .map_err(|e| format!("OORT_DELIVERABLE_MAX_BYTES: {e}"))?;
        }
        let terminal_enabled = match var("OORT_TERMINAL_ENABLED") {
            Some(v) => parse_bool(&v).ok_or_else(|| format!("OORT_TERMINAL_ENABLED: `{v}`"))?,
            None => addr.ip().is_loopback(),
        };
        Ok(Self {
            terminal_enabled,
            deliveries,
            mcp_fold_threshold,
            output_limits,
            public_url: var("OORT_PUBLIC_URL"),
            tls,
            skill_dirs,
            addr,
            db_url: var("OORT_DB").unwrap_or_else(|| "sqlite://oort.db".into()),
            mcp_config: var("OORT_MCP_CONFIG").map(PathBuf::from),
            workspace,
            web_dist: var("OORT_WEB_DIST").map(PathBuf::from),
        })
    }
}

fn parse_bool(v: &str) -> Option<bool> {
    match v.trim().to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" | "on" => Some(true),
        "0" | "false" | "no" | "off" => Some(false),
        _ => None,
    }
}

/// An MCP server attached to a session, with the tool-name prefix it had when the session was
/// created (renaming the server later must not rename the session's frozen tools).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpBinding {
    pub id: String,
    pub prefix: String,
    /// Decided at creation: the server's tools are reached through the meta tools instead of
    /// being listed in the request.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub folded: bool,
}

/// A skill attached to a session: its id and the name it was indexed under.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillBinding {
    pub id: String,
    pub name: String,
}

fn yes() -> bool {
    true
}

/// Immutable per-session configuration (stored in `sessions.config_json`).
///
/// Sessions created before the workbench have no `provider_id`; their `provider` is one of the
/// legacy kinds (`anthropic`, `openai` = Chat Completions, `openai_responses`, `gemini`, `mock`)
/// and their keys come from the environment.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SessionConfig {
    /// Provider kind at creation time.
    pub provider: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_id: Option<String>,
    pub model: String,
    pub max_context_tokens: u64,
    #[serde(default)]
    pub max_tokens: Option<u32>,
    #[serde(default = "yes")]
    pub builtin_tools: bool,
    #[serde(default)]
    pub mcp_servers: Vec<McpBinding>,
    /// `render_widget` is available (sessions created before widgets have none).
    #[serde(default)]
    pub widgets: bool,
    /// Skills whose index is frozen into the system prompt (`load_skill` serves their bodies).
    #[serde(default)]
    pub skills: Vec<SkillBinding>,
    /// Legacy approval mode (`mutating` / `never`); superseded by `sessions.approval_policy`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approval: Option<String>,
}

impl SessionConfig {
    pub fn is_legacy(&self) -> bool {
        self.provider_id.is_none()
    }

    /// Anthropic reports `input_tokens` excluding cache reads/writes; the others include them.
    pub fn accounting(&self) -> UsageAccounting {
        if self.provider == "anthropic" {
            UsageAccounting::Exclusive
        } else {
            UsageAccounting::Inclusive
        }
    }

    pub fn policy(&self) -> CompactionPolicy {
        let mut p = CompactionPolicy::new(self.max_context_tokens);
        p.accounting = self.accounting();
        p
    }

    /// Request parameters: the session's own values, then the provider's defaults. The thinking
    /// level is read from `thinking` on every request (it may change between turns; it is not
    /// part of the cached prefix).
    pub fn context_manager(
        &self,
        session_id: &str,
        defaults: &ProviderDefaults,
        thinking: LiveThinking,
        model: Option<LiveModel>,
    ) -> DefaultContextManager {
        self.context_manager_with_tools(session_id, defaults, thinking, model, None, None, None)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn context_manager_with_tools(
        &self,
        session_id: &str,
        defaults: &ProviderDefaults,
        thinking: LiveThinking,
        model: Option<LiveModel>,
        server_tools: Option<LiveServerTools>,
        extra_body: Option<serde_json::Value>,
        title_request: Option<TitleRequest>,
    ) -> DefaultContextManager {
        DefaultContextManager::new(RequestParams {
            model: Some(self.model.clone()),
            max_tokens: self.max_tokens.or(defaults.max_output_tokens),
            temperature: defaults.temperature,
            prompt_cache: Some(PromptCacheConfig::enabled().with_key(session_id)),
            live_thinking: Some(thinking),
            live_model: model,
            live_server_tools: server_tools,
            extra_body,
            title_request,
            ..Default::default()
        })
        .with_compaction(self.policy())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_config_still_parses() {
        let raw = r#"{"approval":"never","max_context_tokens":200000,"max_tokens":null,"model":"m","provider":"gemini"}"#;
        let cfg: SessionConfig = serde_json::from_str(raw).unwrap();
        assert!(cfg.is_legacy());
        assert!(cfg.builtin_tools);
        assert!(cfg.mcp_servers.is_empty());
        assert_eq!(cfg.approval.as_deref(), Some("never"));
    }
}

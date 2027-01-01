//! Server and per-session configuration.

use crate::proactive::tools::Offer;
use std::net::SocketAddr;
use std::path::PathBuf;

use clap::{Args, Parser, Subcommand};
use oort_agent::{
    CompactionPolicy, DefaultContextManager, LiveModel, LiveServerTools, LiveThinking,
    OutputLimits, ProviderDefaults, RequestParams, TitleRequest, UsageAccounting,
};
use oort_llm::PromptCacheConfig;
use serde::{Deserialize, Serialize};

use crate::deliverables::DeliveryOptions;
use crate::tls::{TlsMode, TlsSettings};

/// Process-level configuration, built from the command line ([`Cli`]).
#[derive(Debug, Clone)]
pub struct ServerConfig {
    /// `--addr` (default `127.0.0.1:3000`).
    pub addr: SocketAddr,
    /// `--db` (default `sqlite://~/.oort/oort.db`, with `attachments/` and `stickers/` beside it).
    pub db_url: String,
    /// `--mcp-config`: `{"mcpServers": {...}}` file imported into the MCP server table at
    /// startup (servers whose name already exists are left alone).
    pub mcp_config: Option<PathBuf>,
    /// `--workspace` (default `.`): root for the built-in file tools.
    pub workspace: PathBuf,
    /// `--web-dist`: serve the built frontend from this directory (takes precedence over the
    /// one embedded by the `embed-web` feature).
    pub web_dist: Option<PathBuf>,
    /// `--public-url`: fixed base URL browsers use to reach the server; the OAuth redirect URI
    /// is `{public_url}/api/mcp/oauth/callback`. Unset, it follows each request.
    pub public_url: Option<String>,
    /// `--tls-mode`, `--tls-cert`, `--tls-key`, `--tls-hosts`.
    pub tls: TlsSettings,
    /// `--tool-output-max-bytes` (per call), `--tool-output-turn-bytes` (per turn) and
    /// `--tool-output-cache-bytes` (kept for `read_tool_output`).
    pub output_limits: OutputLimits,
    /// `--skills-dir` (repeatable; default `~/.oort/skills` and `{workspace}/skills`).
    pub skill_dirs: Vec<PathBuf>,
    /// `--mcp-fold-threshold`: an MCP server with more tools than this is folded behind
    /// `search_mcp_tools` / `call_mcp_tool` in new sessions.
    pub mcp_fold_threshold: usize,
    /// `--deliverable-max-bytes` (largest file delivered into a chat) and
    /// `--present-allow-sensitive` (let `present_file` deliver secret-looking files).
    pub deliveries: DeliveryOptions,
    /// `--tray [auto|on|off]` / `--no-tray`: per-launch override of the saved tray mode.
    pub tray_override: Option<oort_tray::TrayMode>,
    /// `--web-fetch-allow-private`: let `web_fetch` reach loopback / private addresses.
    pub web_fetch_allow_private: bool,
    /// `--worktree-dir` (default `~/.oort/worktrees`).
    pub worktree_dir: PathBuf,
    /// `--workspace-upload-max-bytes`: largest file the workspace workbench accepts for upload.
    pub workspace_upload_max_bytes: u64,
    /// `--plugin-dir` (default `~/.oort/plugins`).
    pub plugin_dir: PathBuf,
    /// `--reviewer-model-dir` (default `~/.oort/models/approval-guard-v1`).
    pub reviewer_model_dir: Option<PathBuf>,
    /// `--catalog-dir` (default `~/.oort/catalog`).
    pub catalog_dir: PathBuf,
    /// `--catalog-url`; empty: never fetched.
    pub catalog_url: String,
    /// `--share-browser` / `OORT_BROWSER_PATH` and `--no-share-browser`.
    pub share_browser: ShareBrowser,
}

/// The Chromium-based browser that draws the Mermaid diagrams of a shared page when the caller
/// sent no pictures of them (#324).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum ShareBrowser {
    /// The first one that is installed.
    #[default]
    Auto,
    /// This one, and no other when it is missing. A bare name is looked up on `PATH`.
    Path(PathBuf),
    /// Never start one.
    Off,
}

/// `oort-server [serve] [OPTIONS]`.
#[derive(Debug, Parser)]
#[command(
    name = "oort-server",
    version,
    about = "HTTP/SSE workbench backend for the oort agent engine",
    args_conflicts_with_subcommands = true
)]
pub struct Cli {
    #[command(subcommand)]
    command: Option<CliCommand>,
    #[command(flatten)]
    args: ServerArgs,
}

#[derive(Debug, Subcommand)]
enum CliCommand {
    /// Run the server (the default when no subcommand is given).
    Serve(ServerArgs),
}

impl Cli {
    /// Parses `args` (the program name first), ignoring the `-psn_…` process serial number
    /// some macOS versions pass to apps started from Finder.
    pub fn try_parse_args<I, T>(args: I) -> Result<Self, clap::Error>
    where
        I: IntoIterator<Item = T>,
        T: Into<std::ffi::OsString> + Clone,
    {
        Self::try_parse_from(
            args.into_iter()
                .map(Into::into)
                .filter(|a: &std::ffi::OsString| {
                    !a.to_str().is_some_and(|a| a.starts_with("-psn_"))
                }),
        )
    }

    /// The server options, whether or not they followed `serve`.
    pub fn server_args(self) -> ServerArgs {
        match self.command {
            Some(CliCommand::Serve(args)) => args,
            None => self.args,
        }
    }

    pub fn into_config(self) -> ServerConfig {
        self.server_args().into_config()
    }
}

/// Every server option, shared by `oort-server` and `oort-server serve`.
#[derive(Debug, Clone, Args)]
pub struct ServerArgs {
    /// Listen address (HTTP and HTTPS on the same port).
    #[arg(long, value_name = "SOCKET_ADDR", default_value = "127.0.0.1:3000")]
    pub addr: SocketAddr,
    /// SQLite database URL [default: sqlite://~/.oort/oort.db].
    #[arg(long, value_name = "URL")]
    pub db: Option<String>,
    /// Default workspace root for the built-in file tools.
    #[arg(long, value_name = "PATH", default_value = ".")]
    pub workspace: PathBuf,
    /// MCP configuration file (`{"mcpServers": {...}}`) imported at startup.
    #[arg(long, value_name = "PATH")]
    pub mcp_config: Option<PathBuf>,
    /// External base URL browsers use to reach the server (OAuth callbacks, terminal origin).
    #[arg(long, value_name = "URL")]
    pub public_url: Option<String>,
    /// Serve the web UI from this directory instead of the embedded copy.
    #[arg(long, value_name = "PATH")]
    pub web_dist: Option<PathBuf>,
    /// TLS mode: `auto` (HTTP and HTTPS), `required` (HTTPS only) or `off` (HTTP only).
    #[arg(long, value_name = "MODE", default_value = "auto")]
    pub tls_mode: TlsMode,
    /// PEM certificate chain (with --tls-key; otherwise a self-signed one is generated).
    #[arg(long, value_name = "PATH", requires = "tls_key")]
    pub tls_cert: Option<PathBuf>,
    /// PEM private key (with --tls-cert).
    #[arg(long, value_name = "PATH", requires = "tls_cert")]
    pub tls_key: Option<PathBuf>,
    /// Extra SAN hostnames or IP addresses for the self-signed certificate (repeatable or
    /// comma-separated).
    #[arg(long, value_name = "HOST", value_delimiter = ',')]
    pub tls_hosts: Vec<String>,
    /// Directory scanned for `<skill>/SKILL.md` (repeatable) [default: ~/.oort/skills and
    /// {workspace}/skills].
    #[arg(long = "skills-dir", value_name = "PATH")]
    pub skills_dirs: Vec<PathBuf>,
    /// Native system tray for this launch: `auto`, `on` or `off` (bare `--tray` = `on`)
    /// [default: the saved setting; `on` inside Oort.app].
    #[arg(
        long,
        value_name = "MODE",
        num_args = 0..=1,
        default_missing_value = "on",
        conflicts_with = "no_tray"
    )]
    pub tray: Option<oort_tray::TrayMode>,
    /// Same as `--tray off`.
    #[arg(long)]
    pub no_tray: bool,
    /// Allow `web_fetch` to reach loopback / private addresses.
    #[arg(long)]
    pub web_fetch_allow_private: bool,
    /// Base directory for Git worktree sessions [default: ~/.oort/worktrees].
    #[arg(long, value_name = "PATH")]
    pub worktree_dir: Option<PathBuf>,
    /// Directory plugins are installed in [default: ~/.oort/plugins].
    #[arg(long, value_name = "PATH")]
    pub plugin_dir: Option<PathBuf>,
    /// Directory containing local ONNX approval reviewer model bundle (`model.int8.onnx`,
    /// `tokenizer.json`, `manifest.json`) [default: ~/.oort/models/approval-guard-v1].
    #[arg(long, value_name = "PATH")]
    pub reviewer_model_dir: Option<PathBuf>,
    /// Directory the vendor, model and price catalog is saved in [default: ~/.oort/catalog].
    #[arg(long, value_name = "PATH")]
    pub catalog_dir: Option<PathBuf>,
    /// Where newer catalogs are fetched from, once a day. Empty: use the saved or built-in one.
    #[arg(long, value_name = "URL", default_value = crate::catalog::DEFAULT_URL)]
    pub catalog_url: String,
    /// Chromium-based browser that draws Mermaid diagrams for `POST /api/share/html` and
    /// `/api/shares` when the caller sent none. Empty: same as --no-share-browser [default: an
    /// installed Chrome, Chromium, Edge or Brave].
    // Not a `PathBuf`: clap refuses an empty one.
    #[arg(long, value_name = "PATH", env = "OORT_BROWSER_PATH")]
    pub share_browser: Option<std::ffi::OsString>,
    /// Never start a browser for shared pages; wins over --share-browser and OORT_BROWSER_PATH.
    #[arg(long)]
    pub no_share_browser: bool,
    /// Hard cap on one tool result, in bytes.
    #[arg(long, value_name = "BYTES", default_value_t = OutputLimits::default().per_call_bytes)]
    pub tool_output_max_bytes: usize,
    /// Cap on all tool results of one assistant message, in bytes.
    #[arg(long, value_name = "BYTES", default_value_t = OutputLimits::default().per_turn_bytes)]
    pub tool_output_turn_bytes: usize,
    /// Largest tool output kept for `read_tool_output`, in bytes.
    #[arg(long, value_name = "BYTES", default_value_t = OutputLimits::default().max_cached_bytes)]
    pub tool_output_cache_bytes: usize,
    /// MCP servers with more tools than this are folded behind `search_mcp_tools` /
    /// `call_mcp_tool` in new sessions.
    #[arg(long, value_name = "TOOLS", default_value_t = oort_mcp::proxy::DEFAULT_FOLD_THRESHOLD)]
    pub mcp_fold_threshold: usize,
    /// Largest file delivered into a chat, in bytes.
    #[arg(long, value_name = "BYTES", default_value_t = DeliveryOptions::default().max_bytes)]
    pub deliverable_max_bytes: u64,
    /// Let `present_file` deliver files that look like secrets.
    #[arg(long)]
    pub present_allow_sensitive: bool,
    /// Largest file the workspace file explorer accepts for upload, in bytes.
    #[arg(long, value_name = "BYTES", default_value_t = oort_workbench::DEFAULT_UPLOAD_MAX_BYTES)]
    pub workspace_upload_max_bytes: u64,
}

impl ServerArgs {
    pub fn into_config(self) -> ServerConfig {
        let home = std::env::var_os("HOME")
            .or_else(|| std::env::var_os("USERPROFILE"))
            .filter(|h| !h.is_empty())
            .map(PathBuf::from);
        let db_url = self.db.unwrap_or_else(|| match &home {
            Some(h) => format!("sqlite://{}", h.join(".oort/oort.db").display()),
            None => "sqlite://oort.db".to_string(),
        });
        let skill_dirs = if self.skills_dirs.is_empty() {
            home.iter()
                .map(|h| h.join(".oort/skills"))
                .chain([self.workspace.join("skills")])
                .collect()
        } else {
            self.skills_dirs
        };
        let tls = TlsSettings {
            mode: self.tls_mode,
            cert: self.tls_cert,
            key: self.tls_key,
            hosts: self
                .tls_hosts
                .iter()
                .map(|h| h.trim())
                .filter(|h| !h.is_empty())
                .map(String::from)
                .collect(),
            dir: home.as_ref().map(|h| h.join(".oort/tls")),
        };
        let output_limits = OutputLimits {
            per_call_bytes: self.tool_output_max_bytes,
            per_turn_bytes: self.tool_output_turn_bytes,
            max_cached_bytes: self.tool_output_cache_bytes,
            ..OutputLimits::default()
        };
        let tray_override = if self.no_tray {
            Some(oort_tray::TrayMode::Off)
        } else {
            self.tray
        };
        let share_browser = match self.share_browser {
            _ if self.no_share_browser => ShareBrowser::Off,
            Some(path) if path.is_empty() => ShareBrowser::Off,
            Some(path) => ShareBrowser::Path(path.into()),
            None => ShareBrowser::Auto,
        };
        ServerConfig {
            addr: self.addr,
            db_url,
            mcp_config: self.mcp_config,
            workspace: self.workspace,
            web_dist: self.web_dist,
            public_url: self.public_url.filter(|u| !u.is_empty()),
            tls,
            output_limits,
            skill_dirs,
            mcp_fold_threshold: self.mcp_fold_threshold,
            deliveries: DeliveryOptions {
                max_bytes: self.deliverable_max_bytes,
                allow_sensitive: self.present_allow_sensitive,
            },
            tray_override,
            web_fetch_allow_private: self.web_fetch_allow_private,
            workspace_upload_max_bytes: self.workspace_upload_max_bytes,
            worktree_dir: self
                .worktree_dir
                .unwrap_or_else(crate::worktree_api::default_worktree_dir),
            plugin_dir: self
                .plugin_dir
                .unwrap_or_else(crate::plugins::default_plugin_dir),
            reviewer_model_dir: self.reviewer_model_dir,
            catalog_dir: self.catalog_dir.unwrap_or_else(crate::catalog::default_dir),
            catalog_url: self.catalog_url,
            share_browser,
        }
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

fn is_zero_u32(v: &u32) -> bool {
    *v == 0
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
    /// Sticker packs the model may use (#45): its palette is frozen into the prompt and
    /// `search_stickers` searches these.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sticker_packs: Vec<String>,
    /// The preset's or request's sticker pack choice (`None`: every pack switched on for the
    /// AI), which `search_stickers` follows live.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sticker_choice: Option<Vec<String>>,
    /// Recursion depth for sessions created via `create_session` (#230).
    /// Top-level sessions have depth `0`; child sessions have `parent_depth + 1`.
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    pub spawn_depth: u32,
    /// The Named Bot the session was made from and which memories it may use (#256).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory: Option<crate::bots::MemoryPolicy>,
    /// What the session was asked for at creation, so "Refresh tools & prompt" can derive
    /// its prefix again from the latest bot, servers and skills (absent in older sessions).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prefix_source: Option<PrefixSource>,
}

/// The choices a session's prefix is derived from: the creation request's own values
/// (`None`: the bot's or preset's, then the default).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct PrefixSource {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preset_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub system_prompt: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mcp_server_ids: Option<Vec<String>>,
    /// Adds the active plugins' MCP servers (schedules and triggers).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub plugin_mcp: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub builtin_tools: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub builtin_groups: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skill_ids: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub visuals: Option<oort_agent::Visuals>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub widgets: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sticker_packs: Option<Vec<String>>,
    /// What a bot is alone with itself for here (#293), e.g. to decide whether to write to a
    /// chat first.
    #[serde(default, skip_serializing_if = "Offer::is_nothing")]
    pub outreach: Offer,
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
        let mut prompt_cache = PromptCacheConfig::enabled().with_key(session_id);
        if let Some(ttl) = defaults.prompt_cache_ttl {
            prompt_cache = prompt_cache.with_ttl(ttl.cache_ttl());
        }
        DefaultContextManager::new(RequestParams {
            model: Some(self.model.clone()),
            max_tokens: self.max_tokens.or(defaults.max_output_tokens),
            temperature: defaults.temperature,
            top_p: defaults.top_p,
            prompt_cache: Some(prompt_cache),
            live_thinking: Some(thinking),
            live_model: model,
            live_server_tools: server_tools,
            extra_body: with_service_tier(extra_body, defaults),
            title_request,
            ..Default::default()
        })
        .with_compaction(self.policy())
    }
}

/// The provider's `service_tier` as a top-level body field, unless its extra body sets one.
fn with_service_tier(
    extra_body: Option<serde_json::Value>,
    defaults: &ProviderDefaults,
) -> Option<serde_json::Value> {
    let Some(tier) = defaults.service_tier else {
        return extra_body;
    };
    let mut body = match extra_body {
        Some(serde_json::Value::Object(map)) => map,
        Some(other) => return Some(other),
        None => serde_json::Map::new(),
    };
    body.entry("service_tier")
        .or_insert_with(|| serde_json::Value::String(tier.as_str().into()));
    Some(serde_json::Value::Object(body))
}

#[cfg(test)]
mod tests {
    use super::*;
    use oort_tray::TrayMode;

    #[test]
    fn provider_tuning_reaches_requests() {
        let defaults = ProviderDefaults {
            top_p: Some(0.8),
            prompt_cache_ttl: Some(oort_agent::PromptCacheTtl::OneHour),
            service_tier: Some(oort_agent::ServiceTierChoice::Flex),
            ..ProviderDefaults::default()
        };
        let body = with_service_tier(None, &defaults).unwrap();
        assert_eq!(body, serde_json::json!({ "service_tier": "flex" }));
        // The provider's own extra body wins, and its other keys stay.
        let own = serde_json::json!({ "service_tier": "priority", "x": 1 });
        assert_eq!(with_service_tier(Some(own.clone()), &defaults), Some(own));
        assert_eq!(with_service_tier(None, &ProviderDefaults::default()), None);
        let cfg: SessionConfig = serde_json::from_value(
            serde_json::json!({ "provider": "mock", "model": "m", "max_context_tokens": 1000 }),
        )
        .unwrap();
        let p = &cfg
            .context_manager_with_tools("s1", &defaults, Default::default(), None, None, None, None)
            .params;
        assert_eq!(p.top_p, Some(0.8));
        let cache = p.prompt_cache.as_ref().unwrap();
        assert_eq!(cache.ttl, Some(oort_llm::CacheTtl::OneHour));
        assert_eq!(cache.key.as_deref(), Some("s1"));
        assert_eq!(
            p.extra_body,
            Some(serde_json::json!({ "service_tier": "flex" }))
        );
    }

    fn parse(args: &[&str]) -> Result<ServerConfig, clap::Error> {
        Cli::try_parse_args(std::iter::once("oort-server").chain(args.iter().copied()))
            .map(Cli::into_config)
    }

    #[test]
    fn defaults() {
        let cfg = parse(&[]).unwrap();
        assert_eq!(cfg.addr, "127.0.0.1:3000".parse().unwrap());
        assert!(
            cfg.db_url.ends_with(".oort/oort.db")
                || cfg.db_url.ends_with(r".oort\oort.db")
                || cfg.db_url == "sqlite://oort.db",
            "{}",
            cfg.db_url
        );
        assert_eq!(cfg.workspace, PathBuf::from("."));
        assert_eq!(cfg.tls.mode, TlsMode::Auto);
        assert_eq!(cfg.tray_override, None);
        assert_eq!(cfg.output_limits, OutputLimits::default());
        assert_eq!(
            cfg.mcp_fold_threshold,
            oort_mcp::proxy::DEFAULT_FOLD_THRESHOLD
        );
        assert!(!cfg.web_fetch_allow_private);
        assert!(!cfg.deliveries.allow_sensitive);
        assert!(cfg.skill_dirs.ends_with(&[PathBuf::from("./skills")]));
        assert!(cfg.worktree_dir.ends_with(".oort/worktrees"));
        assert_eq!(
            cfg.workspace_upload_max_bytes,
            oort_workbench::DEFAULT_UPLOAD_MAX_BYTES
        );
        assert!(cfg.plugin_dir.ends_with(".oort/plugins"));
        assert!(cfg.catalog_dir.ends_with(".oort/catalog"));
        assert_eq!(cfg.catalog_url, "https://models.dev/api.json");
    }

    #[test]
    fn flags_with_and_without_serve() {
        for prefix in [&[][..], &["serve"][..]] {
            let mut args = prefix.to_vec();
            args.extend([
                "--addr=0.0.0.0:8080",
                "--db",
                "sqlite://x.db",
                "--tls-mode",
                "required",
                "--tls-hosts",
                "a.lan, 10.0.0.2",
                "--tls-hosts=b.lan",
                "--skills-dir",
                "/s1",
                "--skills-dir",
                "/s2",
                "--worktree-dir",
                "/wt",
                "--web-fetch-allow-private",
                "--present-allow-sensitive",
                "--tool-output-max-bytes",
                "100",
                "--workspace-upload-max-bytes",
                "4096",
                "--no-tray",
            ]);
            let cfg = parse(&args).unwrap();
            assert_eq!(cfg.addr.port(), 8080);
            assert_eq!(cfg.db_url, "sqlite://x.db");
            assert_eq!(cfg.tls.mode, TlsMode::Required);
            assert_eq!(cfg.tls.hosts, ["a.lan", "10.0.0.2", "b.lan"]);
            assert_eq!(cfg.skill_dirs, [PathBuf::from("/s1"), PathBuf::from("/s2")]);
            assert_eq!(cfg.worktree_dir, PathBuf::from("/wt"));
            assert!(cfg.web_fetch_allow_private && cfg.deliveries.allow_sensitive);
            assert_eq!(cfg.output_limits.per_call_bytes, 100);
            assert_eq!(cfg.workspace_upload_max_bytes, 4096);
            assert_eq!(cfg.tray_override, Some(TrayMode::Off));
        }
    }

    #[test]
    fn tray_forms() {
        assert_eq!(
            parse(&["--tray"]).unwrap().tray_override,
            Some(TrayMode::On)
        );
        assert_eq!(
            parse(&["--tray=auto"]).unwrap().tray_override,
            Some(TrayMode::Auto)
        );
        assert_eq!(
            parse(&["--tray", "off"]).unwrap().tray_override,
            Some(TrayMode::Off)
        );
        assert_eq!(
            parse(&["serve", "--tray"]).unwrap().tray_override,
            Some(TrayMode::On)
        );
        assert!(parse(&["--tray", "--no-tray"]).is_err());
        assert!(parse(&["--tray=sometimes"]).is_err());
    }

    #[test]
    fn share_browser_forms() {
        let browser = |args: &[&str]| parse(args).unwrap().share_browser;
        if std::env::var_os("OORT_BROWSER_PATH").is_none() {
            assert_eq!(browser(&[]), ShareBrowser::Auto);
        }
        let path = ShareBrowser::Path("/opt/chrome".into());
        assert_eq!(browser(&["--share-browser", "/opt/chrome"]), path);
        assert_eq!(browser(&["serve", "--share-browser=/opt/chrome"]), path);
        assert_eq!(browser(&["--share-browser", ""]), ShareBrowser::Off);
        assert_eq!(
            browser(&["--share-browser=/opt/chrome", "--no-share-browser"]),
            ShareBrowser::Off
        );
    }

    #[test]
    fn rejects_bad_input_and_ignores_psn() {
        assert!(parse(&["-psn_0_12345"]).is_ok());
        assert!(parse(&["--bogus"]).is_err());
        assert!(parse(&["--addr", "nope"]).is_err());
        assert!(parse(&["--tls-mode", "maybe"]).is_err());
        assert!(
            parse(&["--tls-cert", "/c.pem"]).is_err(),
            "cert without key"
        );
        let help = Cli::try_parse_args(["oort-server", "--help"]).unwrap_err();
        assert_eq!(help.kind(), clap::error::ErrorKind::DisplayHelp);
        let text = help.to_string();
        for flag in [
            "--addr",
            "--db",
            "--worktree-dir",
            "--tray",
            "--skills-dir",
            "serve",
        ] {
            assert!(text.contains(flag), "{flag} missing from --help");
        }
        let version = Cli::try_parse_args(["oort-server", "--version"]).unwrap_err();
        assert_eq!(version.kind(), clap::error::ErrorKind::DisplayVersion);
    }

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

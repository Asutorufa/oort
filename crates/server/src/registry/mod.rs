//! Turns stored configuration into runtime objects: provider records → `ModelClient`,
//! MCP records + built-in tools → `ToolExecutor`, and assembles per-session agents.

use std::sync::Arc;
use std::time::Duration;

use oort_agent::secret::{self, SecretError};
use oort_agent::{
    AgentEvent, ConfigStore, OAuthTokenStore, OutputGuard, OutputLimits, ProviderKind,
    ProviderRecord, ReadToolOutput, SkillStore, ToolExecutor,
};
use oort_llm::{Provider, ToolDefinition, Vendor, WireProtocol};
use oort_mcp::{ClientOptions, McpError};
use oort_skills::SkillRegistry;
use oort_storage::analytics::AnalyticsStore;
use oort_storage::approval_rules::{ApprovalReviewerSettings, ApprovalRuleStore};
use oort_storage::attachments::AttachmentStore;
use oort_storage::audio::AudioStore;
use oort_storage::automation::{ScheduleStore, SessionAutomationStore, TriggerStore};
use oort_storage::desktop::DesktopSettingsStore;
use oort_storage::plugins::PluginStore;
use oort_storage::private::{PrivateStore, Routed};
use oort_storage::projects::ProjectStore;
use oort_storage::remote_nodes::RemoteNodeStore;
use oort_storage::sandbox::SandboxSettingsStore;
use oort_storage::ssh_hosts::SshHostStore;
use oort_storage::workspaces::WorkspaceStore;
use oort_storage::worktrees::WorktreeStore;
use serde::Serialize;
use tokio::sync::mpsc;

use crate::api::ApiError;
use crate::approval::DynamicApproval;
use crate::config::{McpBinding, SessionConfig};
use crate::deliverables::DeliveryOptions;
use crate::oauth::OAuthFlows;
use crate::subagent::{SubagentLimits, SubagentRuntime};
use oort_agent::MemoryStore;
use oort_mcp::pool::McpPool;
use oort_mcp::proxy as mcp_proxy;
use oort_tools::builtin::utilities::WebFetchOptions;
use oort_tools::{BuiltinContext, Group, PlanSink};

pub use roots::{
    Place, apply_worktree, effective_workspace_root, local_workspace_root, ssh_target,
    workspace_set_from,
};

/// Group names → groups (unknown names are an error).
pub fn parse_groups(names: &[String]) -> Result<Vec<Group>, ApiError> {
    let mut out = Vec::new();
    for n in names {
        let g = Group::parse(n)
            .ok_or_else(|| ApiError::BadRequest(format!("unknown builtin tool group `{n}`")))?;
        if !out.contains(&g) {
            out.push(g);
        }
    }
    out.sort();
    Ok(out)
}

/// A provider client: a real HTTP client or the offline mock.
pub(super) enum Built {
    Llm(Box<Provider>),
    Mock,
}

/// Connect timeout plus the provider's per-read timeout (a long stream is fine while bytes
/// keep arriving).
pub(crate) fn http_client(timeout_secs: u32) -> Result<reqwest::Client, ApiError> {
    reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(15))
        .read_timeout(Duration::from_secs(u64::from(timeout_secs.max(1))))
        .build()
        .map_err(|e| ApiError::Internal(format!("http client: {e}")))
}

/// The endpoint of a provider saved without a base URL. Vendors other than the protocol's own
/// must not fall back to the protocol's default host: their key would be sent there.
pub(super) fn vendor_base_url(rec: &ProviderRecord) -> Result<Option<&'static str>, ApiError> {
    let protocol = match rec.kind {
        ProviderKind::Openai => WireProtocol::OpenaiResponses,
        ProviderKind::OpenaiCompatible => WireProtocol::OpenaiChat,
        ProviderKind::Anthropic => WireProtocol::AnthropicMessages,
        ProviderKind::Gemini | ProviderKind::Mock => return Ok(None),
    };
    let url = rec.vendor.default_base_url(protocol);
    let needs_own_host = matches!(
        rec.vendor,
        Vendor::Zai
            | Vendor::Xai
            | Vendor::Minimax
            | Vendor::Kimi
            | Vendor::OpencodeZen
            | Vendor::OpencodeGo
            | Vendor::CommandCode
            | Vendor::Azure
            | Vendor::CloudflareWorkersAi
    );
    if url.is_none() && (needs_own_host || rec.catalog_id.is_some()) {
        return Err(ApiError::BadRequest(format!(
            "provider `{}` needs a base_url",
            rec.name
        )));
    }
    Ok(url)
}

pub(super) fn llm(p: impl Into<Provider>) -> Built {
    Built::Llm(Box::new(p.into()))
}

/// Result of `POST /api/providers/:id/test`.
#[derive(Debug, Clone, Serialize)]
pub struct ProviderTest {
    pub ok: bool,
    pub latency_ms: u64,
    pub model_checked: Option<String>,
    /// Whether `model_checked` is in the provider's model list (`None` if not listed).
    pub model_found: Option<bool>,
    pub models: Vec<String>,
    pub error: Option<String>,
}

pub struct Registry {
    /// Private chats (#278): their in-memory database.
    pub private: Arc<PrivateStore>,
    pub config: Arc<dyn ConfigStore>,
    pub pool: Arc<McpPool>,
    pub skills: Arc<SkillRegistry>,
    /// Open questions of running MCP tools (elicitation), answered from the chat.
    pub elicitations: Arc<crate::elicitation::Elicitations>,
    /// Skills of MCP servers (the skills extension) and their approvals.
    pub mcp_skills: Arc<crate::mcp_skills::McpSkills>,
    pub oauth: OAuthFlows,
    pub memories: Arc<dyn MemoryStore>,
    pub output_blobs: Arc<dyn oort_agent::ToolOutputBlobStore>,
    pub output_limits: OutputLimits,
    /// New sessions fold MCP servers with more tools than this (see [`oort_mcp::proxy`]).
    pub mcp_fold_threshold: usize,
    /// Uploads and delivered files.
    pub attachments: Arc<dyn AttachmentStore>,
    pub deliveries: DeliveryOptions,
    /// Usage ledgers, budget and custom prices.
    pub analytics: Arc<dyn AnalyticsStore>,
    /// Configuration backup and restore (#72).
    pub backup: Arc<dyn oort_storage::backup::ConfigBackupStore>,
    /// Snapshots shared by link (#305).
    pub shares: Arc<dyn oort_storage::shares::ShareStore>,
    /// Persistent Notes & Artifacts Library (#318).
    pub library: Arc<dyn oort_storage::library::LibraryStore>,
    /// Local SQLite storage & FTS5 indexing settings (#231).
    pub storage_settings: Arc<dyn oort_storage::storage_maintenance::StorageSettingsStore>,
    /// Persistent tool approval rules and optional reviewer settings.
    pub approval_rules: Arc<dyn ApprovalRuleStore>,
    /// Optional CLI `--reviewer-model-dir` override for `OnnxLocalReviewer`.
    pub reviewer_model_dir: Option<std::path::PathBuf>,
    /// Updates of the vendor and model catalog.
    pub catalog: Arc<crate::catalog::CatalogSync>,
    /// Cached `OnnxLocalReviewer` instance keyed by resolved model directory.
    pub local_reviewer_cache: std::sync::Mutex<
        Option<(
            std::path::PathBuf,
            Arc<oort_reviewer::local::OnnxLocalReviewer>,
        )>,
    >,
    /// Recently used and starred workspace folders.
    pub workspaces: Arc<dyn WorkspaceStore>,
    /// First-class Projects and their named multi-root workspaces (#62).
    pub projects: Arc<dyn ProjectStore>,
    /// Project-level persistent documents and their FTS5 knowledge base (#109).
    pub project_docs: Arc<dyn oort_storage::project_docs::ProjectDocStore>,
    /// Persistent voice input & TTS preferences.
    pub audio: Arc<dyn AudioStore>,
    /// The built-in `web_search` tool's backend (#262).
    pub web_search: Arc<dyn oort_storage::web_search::WebSearchStore>,
    /// Persistent command sandbox settings (#103).
    pub sandbox_settings: Arc<dyn SandboxSettingsStore>,
    /// Desktop & system tray preferences (#115).
    pub desktop_settings: Arc<dyn DesktopSettingsStore>,
    /// How the tray was resolved at startup (#115), shown in `Settings → Desktop & tray`.
    pub desktop_runtime: std::sync::RwLock<DesktopRuntimeState>,
    /// Saved SSH hosts for remote workspace roots (#100).
    pub ssh_hosts: Arc<dyn SshHostStore>,
    /// Reverse-connected remote nodes (#322) and their live connections.
    pub nodes: Arc<crate::nodes::NodeHub>,
    /// Git worktrees of isolated sessions (#106).
    pub worktrees: Arc<dyn WorktreeStore>,
    /// Base directory new worktrees go under (`--worktree-dir`, default `~/.oort/worktrees`).
    pub worktree_dir: std::path::PathBuf,
    /// Largest file accepted by the workspace workbench upload (`--workspace-upload-max-bytes`).
    pub workspace_upload_max_bytes: u64,
    /// External ACP agents and the sessions they drive (#118).
    pub acp_agents: Arc<dyn oort_storage::acp::AcpStore>,
    /// Live connections to ACP agents (#118), shared by sessions and `spawn_acp_subagent`.
    pub acp_runtime: Arc<crate::acp::runtime::AcpRuntime>,
    /// Base URL local processes (ACP agents) reach this server at, for the internal MCP bridge.
    pub loopback_url: String,
    /// The `oort-server` binary, started as `oort-server mcp-relay` to offer Streamable HTTP MCP
    /// servers over stdio to local ACP agents without HTTP MCP support (#124). `None` disables it.
    pub mcp_relay: Option<std::path::PathBuf>,
    /// The resolved command sandbox every session's `run_command` uses.
    pub sandbox: oort_sandbox::SandboxHandle,
    /// Sticker packs (#45): catalog, context expansion, palettes and search.
    pub stickers: Arc<oort_stickers::StickerService>,
    /// Animated avatar packs of bots (#328).
    pub bot_avatars: Arc<crate::bots::avatar::BotAvatars>,
    pub(super) bg_tasks: std::sync::Mutex<
        std::collections::BTreeMap<String, Arc<oort_tools::BackgroundTaskManager>>,
    >,
    pub(super) command_terminal:
        std::sync::Mutex<Option<Arc<dyn oort_tools::CommandTerminalBackend>>>,
    pub(super) session_manager:
        std::sync::OnceLock<std::sync::Weak<crate::manager::SessionManager>>,
    pub subagents: SubagentLimits,
    /// Installed plugins and their hooks (#43).
    pub plugins: Arc<crate::plugins::PluginService>,
    /// Scheduled sessions (#53).
    pub schedules: Arc<dyn ScheduleStore>,
    pub(crate) running_schedules: crate::automation::schedules::RunningSchedules,
    /// Event triggers (#205) and what they received.
    pub triggers: Arc<dyn TriggerStore>,
    pub(crate) trigger_queue: Arc<crate::automation::triggers::Queue>,
    /// The latest autonomous run of each session.
    pub automation: Arc<dyn SessionAutomationStore>,
    /// Web Notification Center and IM channels (#98).
    pub channels: Arc<crate::channels::ChannelHub>,
    /// Proactive outreach (#293): what bots sent by themselves.
    pub proactive: Arc<dyn oort_storage::proactive::ProactiveStore>,
    /// What they mean to come back to.
    pub followups: Arc<dyn oort_storage::proactive::FollowUpStore>,
    /// What each keeps from one look to the next.
    pub bot_state: Arc<dyn oort_storage::proactive::BotStateStore>,
    /// What they go over at night.
    pub dreams: Arc<dyn oort_storage::proactive::DreamStore>,
    /// Those deciding right now what to write.
    pub(crate) decisions: Arc<crate::proactive::Decisions>,
    /// When they may, and how it went.
    pub outreach: Arc<dyn oort_storage::proactive::OutreachStore>,
    /// Limits of the autonomous runs going on now.
    pub unattended: Arc<crate::automation::guard::Guards>,
    /// `--public-url`, when given.
    pub public_url: Option<String>,
    pub(super) builtin: Arc<dyn ToolExecutor>,
    pub(super) mock_word_delay: Duration,
    pub(super) web: WebFetchOptions,
    /// Draws what callers of the share API cannot (#324).
    pub(crate) diagrams: crate::share::render::DiagramRenderer,
}

/// How the system tray (#115) was resolved when the server started.
#[derive(Debug, Clone, Default, Serialize)]
pub struct DesktopRuntimeState {
    /// The tray icon is running.
    pub active: bool,
    pub effective_mode: oort_tray::TrayMode,
    /// `--tray` / `--no-tray`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cli_override: Option<oort_tray::TrayMode>,
    pub server_url: String,
    pub tray_feature_compiled: bool,
}

/// Everything the registry stores (one SQLite database in practice).
pub trait Stores:
    ConfigStore
    + OAuthTokenStore
    + SkillStore
    + MemoryStore
    + oort_agent::ToolOutputBlobStore
    + AnalyticsStore
    + ApprovalRuleStore
    + AttachmentStore
    + WorkspaceStore
    + ProjectStore
    + oort_storage::project_docs::ProjectDocStore
    + AudioStore
    + oort_storage::web_search::WebSearchStore
    + SandboxSettingsStore
    + DesktopSettingsStore
    + SshHostStore
    + RemoteNodeStore
    + WorktreeStore
    + PluginStore
    + ScheduleStore
    + TriggerStore
    + SessionAutomationStore
    + oort_storage::acp::AcpStore
    + oort_storage::backup::ConfigBackupStore
    + oort_storage::storage_maintenance::StorageSettingsStore
    + oort_storage::stickers::StickerStore
    + oort_storage::BotFilesStore
    + oort_storage::notifications::NotificationStore
    + oort_storage::notifications::ChannelStore
    + oort_storage::mcp_skills::McpSkillApprovalStore
    + oort_storage::proactive::ProactiveStore
    + oort_storage::proactive::OutreachStore
    + oort_storage::proactive::FollowUpStore
    + oort_storage::proactive::BotStateStore
    + oort_storage::proactive::DreamStore
    + oort_storage::shares::ShareStore
    + oort_storage::library::LibraryStore
    + 'static
{
}
impl<
    T: ConfigStore
        + OAuthTokenStore
        + SkillStore
        + MemoryStore
        + oort_agent::ToolOutputBlobStore
        + AnalyticsStore
        + ApprovalRuleStore
        + AttachmentStore
        + WorkspaceStore
        + ProjectStore
        + oort_storage::project_docs::ProjectDocStore
        + AudioStore
        + oort_storage::web_search::WebSearchStore
        + SandboxSettingsStore
        + DesktopSettingsStore
        + SshHostStore
        + RemoteNodeStore
        + WorktreeStore
        + PluginStore
        + ScheduleStore
        + TriggerStore
        + SessionAutomationStore
        + oort_storage::acp::AcpStore
        + oort_storage::backup::ConfigBackupStore
        + oort_storage::storage_maintenance::StorageSettingsStore
        + oort_storage::stickers::StickerStore
        + oort_storage::BotFilesStore
        + oort_storage::notifications::NotificationStore
        + oort_storage::notifications::ChannelStore
        + oort_storage::mcp_skills::McpSkillApprovalStore
        + oort_storage::proactive::ProactiveStore
        + oort_storage::proactive::OutreachStore
        + oort_storage::proactive::FollowUpStore
        + oort_storage::proactive::BotStateStore
        + oort_storage::proactive::DreamStore
        + oort_storage::shares::ShareStore
        + oort_storage::library::LibraryStore
        + 'static,
> Stores for T
{
}

/// Sends `update_plan` steps into the session's event stream.
pub(super) struct EventPlanSink(mpsc::Sender<AgentEvent>);

impl PlanSink for EventPlanSink {
    fn publish(&self, steps: Vec<oort_agent::PlanStep>) {
        let _ = self.0.try_send(AgentEvent::PlanUpdated { steps });
    }
}

/// What a session's tools are made of (fixed at creation, in its config).
pub struct ToolSelection<'a> {
    pub builtin: bool,
    pub widgets: bool,
    /// The user turned widgets off: no `render_widget`, even with the `core_ux` group.
    pub widgets_off: bool,
    /// The session was created with skills (their index is in its prompt).
    pub skills: bool,
    pub mcp: &'a [McpBinding],
    /// Builtin tool groups (see `oort_tools`).
    pub groups: Vec<Group>,
    pub workspace_root: Option<std::path::PathBuf>,
    /// Named multi-root workspace dispatcher (takes precedence over `workspace_root`).
    pub workspace: Option<Arc<oort_tools::WorkspaceSet>>,
    /// The running session (absent while only freezing a catalog).
    pub runtime: Option<SubagentRuntime>,
    /// Subagent depth of the session the tools are for.
    pub depth: u32,
    /// Recursion depth for `session_control` tools (#230).
    pub spawn_depth: u32,
    /// The session's frozen catalog, when it has one: its MCP servers then connect only when
    /// a tool of theirs is called (see [`LazyMcpExecutor`]).
    pub frozen: Option<&'a [ToolDefinition]>,
    /// Offer `search_stickers` over these packs (#45).
    pub stickers: Option<oort_stickers::StickerScope>,
    /// Per-session tracker for lazy nested-directory `AGENTS.md` / `CLAUDE.md` injection (#207).
    pub instructions: Option<Arc<oort_tools::NestedInstructionTracker>>,
    /// Offer `search_project_docs` / `read_project_doc` over this project's documents (#109).
    pub project_docs: Option<oort_project_docs::ProjectDocsScope>,
    /// The Named Bot memory policy (#256); `None` hides every bot's private notebook.
    pub memory: Option<crate::bots::MemoryPolicy>,
    /// A private chat (#278): memory is read-only, and tools that would carry the conversation
    /// into another, persistent session are left out.
    pub private: bool,
    /// The provider searches the web itself (its server-side `web_search` is on): the built-in
    /// `web_search` is not offered beside it (#262).
    pub native_web_search: bool,
    /// What a bot's session can do about writing to its chat first (#293).
    pub outreach: crate::proactive::tools::Offer,
}

pub(super) fn secret_err(e: SecretError) -> ApiError {
    ApiError::BadRequest(e.to_string())
}

pub(super) fn mcp_err(name: &str, e: McpError) -> ApiError {
    match e {
        McpError::Config(m) => ApiError::BadRequest(format!("MCP server `{name}`: {m}")),
        other => ApiError::BadGateway(format!("MCP server `{name}`: {other}")),
    }
}

impl Registry {
    /// No skill directories and `http://127.0.0.1:3000` as public URL until configured.
    pub fn new<S: Stores>(store: Arc<S>, builtin: Arc<dyn ToolExecutor>) -> Self {
        let tokens: Arc<dyn OAuthTokenStore> = store.clone();
        let private = Arc::new(PrivateStore::new(store.private_dir()));
        let blobs: Arc<dyn oort_agent::ToolOutputBlobStore> = store.clone();
        let files: Arc<dyn AttachmentStore> = store.clone();
        Self {
            memories: store.clone(),
            output_blobs: Arc::new(Routed::new(blobs, private.clone())),
            output_limits: OutputLimits::default(),
            mcp_fold_threshold: mcp_proxy::DEFAULT_FOLD_THRESHOLD,
            attachments: Arc::new(Routed::new(files, private.clone())),
            private,
            deliveries: DeliveryOptions::default(),
            analytics: store.clone(),
            backup: store.clone(),
            shares: store.clone(),
            library: store.clone(),
            storage_settings: store.clone(),
            approval_rules: store.clone(),
            reviewer_model_dir: None,
            catalog: Arc::default(),
            local_reviewer_cache: std::sync::Mutex::new(None),
            workspaces: store.clone(),
            projects: store.clone(),
            project_docs: store.clone(),
            audio: store.clone(),
            web_search: store.clone(),
            sandbox_settings: store.clone(),
            desktop_settings: store.clone(),
            desktop_runtime: std::sync::RwLock::default(),
            ssh_hosts: store.clone(),
            nodes: Arc::new(crate::nodes::NodeHub::new(store.clone())),
            stickers: Arc::new(oort_stickers::StickerService::new(store.clone())),
            bot_avatars: Arc::new(crate::bots::avatar::BotAvatars::new(
                store.bots_dir().to_owned(),
                store.clone(),
            )),
            worktrees: store.clone(),
            worktree_dir: crate::worktree_api::default_worktree_dir(),
            workspace_upload_max_bytes: oort_workbench::DEFAULT_UPLOAD_MAX_BYTES,
            acp_agents: store.clone(),
            acp_runtime: Arc::new(crate::acp::runtime::new_runtime()),
            loopback_url: "http://127.0.0.1:3000".into(),
            mcp_relay: None,
            sandbox: oort_sandbox::SandboxHandle::default(),
            bg_tasks: std::sync::Mutex::default(),
            command_terminal: std::sync::Mutex::default(),
            session_manager: std::sync::OnceLock::new(),
            subagents: SubagentLimits::default(),
            plugins: Arc::new(crate::plugins::PluginService::new(
                store.clone(),
                crate::plugins::default_plugin_dir(),
            )),
            schedules: store.clone(),
            running_schedules: Default::default(),
            triggers: store.clone(),
            trigger_queue: Default::default(),
            automation: store.clone(),
            proactive: store.clone(),
            outreach: store.clone(),
            followups: store.clone(),
            bot_state: store.clone(),
            dreams: store.clone(),
            decisions: Arc::default(),
            unattended: Arc::new(crate::automation::guard::Guards::new(store.clone())),
            channels: Arc::new(crate::channels::ChannelHub::new(
                store.clone(),
                store.clone(),
            )),
            public_url: None,
            web: WebFetchOptions::default(),
            diagrams: Default::default(),
            config: store.clone(),
            pool: Arc::new(McpPool::new(ClientOptions::default(), Some(tokens.clone()))),
            skills: Arc::new(SkillRegistry::new(vec![], store.clone())),
            elicitations: Arc::default(),
            mcp_skills: Arc::new(crate::mcp_skills::McpSkills::new(store.clone())),
            oauth: OAuthFlows::new(tokens, "http://127.0.0.1:3000").following_requests(),
            builtin,
            mock_word_delay: Duration::from_millis(30),
        }
    }

    /// Attaches the owning [`SessionManager`] so native `session_control` tools can invoke it
    /// without forming an `Arc` cycle (#230).
    pub fn attach_session_manager(&self, mgr: std::sync::Weak<crate::manager::SessionManager>) {
        let _ = self.session_manager.set(mgr);
    }

    pub(crate) fn session_manager(
        &self,
    ) -> Option<std::sync::Weak<crate::manager::SessionManager>> {
        self.session_manager.get().cloned()
    }

    /// `web_fetch` limits (tests allow private addresses to reach a local server).
    pub fn with_web_fetch(mut self, web: WebFetchOptions) -> Self {
        self.web = web;
        self
    }

    pub(crate) fn web_fetch(&self) -> &WebFetchOptions {
        &self.web
    }

    /// The browser that draws diagrams of shared pages, with the UI in `web_dist` or the embedded
    /// one. Without this call none is ever started.
    pub fn with_share_browser(
        mut self,
        browser: crate::config::ShareBrowser,
        web_dist: Option<std::path::PathBuf>,
    ) -> Self {
        self.diagrams = crate::share::render::DiagramRenderer::new(browser, web_dist);
        self
    }

    /// Base directory for Git worktree sessions.
    pub fn with_worktree_dir(mut self, dir: impl Into<std::path::PathBuf>) -> Self {
        self.worktree_dir = dir.into();
        self
    }

    /// Largest file accepted by the workspace workbench upload endpoint.
    pub fn with_workspace_upload_max_bytes(mut self, bytes: u64) -> Self {
        self.workspace_upload_max_bytes = bytes;
        self
    }

    pub fn with_output_limits(mut self, limits: OutputLimits) -> Self {
        self.output_limits = limits;
        self
    }

    pub fn with_deliveries(mut self, options: DeliveryOptions) -> Self {
        self.deliveries = options;
        self
    }

    pub fn with_mcp_fold_threshold(mut self, tools: usize) -> Self {
        self.mcp_fold_threshold = tools;
        self
    }

    pub fn with_catalog(mut self, sync: crate::catalog::CatalogSync) -> Self {
        self.catalog = Arc::new(sync);
        self
    }

    /// Optional directory for local ONNX approval reviewer (`--reviewer-model-dir`).
    pub fn with_reviewer_model_dir(mut self, dir: Option<std::path::PathBuf>) -> Self {
        self.reviewer_model_dir = dir;
        self
    }

    pub fn get_or_build_local_reviewer(
        &self,
        settings: &ApprovalReviewerSettings,
    ) -> Arc<oort_reviewer::local::OnnxLocalReviewer> {
        let dir = oort_reviewer::local::effective_model_dir(
            settings.endpoint_url.as_deref(),
            self.reviewer_model_dir.as_deref(),
        );
        let base = if let Ok(guard) = self.local_reviewer_cache.lock()
            && let Some((cached_dir, cached)) = guard.as_ref()
            && cached_dir == &dir
        {
            Arc::clone(cached)
        } else {
            let fresh = Arc::new(oort_reviewer::local::OnnxLocalReviewer::new(Some(
                dir.clone(),
            )));
            if let Ok(mut guard) = self.local_reviewer_cache.lock() {
                *guard = Some((dir, Arc::clone(&fresh)));
            }
            fresh
        };

        if settings.allow_threshold.is_none() && settings.deny_threshold.is_none() {
            base
        } else {
            Arc::new(base.clone_with_thresholds(settings.allow_threshold, settings.deny_threshold))
        }
    }

    pub async fn reload_local_reviewer(
        &self,
        model_dir: Option<std::path::PathBuf>,
    ) -> Result<std::path::PathBuf, String> {
        let settings = self
            .approval_rules
            .get_approval_reviewer_settings()
            .await
            .unwrap_or_default();
        let dir = model_dir.unwrap_or_else(|| {
            oort_reviewer::local::effective_model_dir(
                settings.endpoint_url.as_deref(),
                self.reviewer_model_dir.as_deref(),
            )
        });
        let cached = if let Ok(guard) = self.local_reviewer_cache.lock() {
            guard
                .as_ref()
                .filter(|(d, _)| d == &dir)
                .map(|(_, r)| Arc::clone(r))
        } else {
            None
        };
        if let Some(reviewer) = cached {
            reviewer.reload().await?;
        } else {
            let fresh = oort_reviewer::local::OnnxLocalReviewer::new(Some(dir.clone()));
            fresh.reload().await?;
            if let Ok(mut guard) = self.local_reviewer_cache.lock() {
                *guard = Some((dir.clone(), Arc::new(fresh)));
            }
        }
        Ok(dir)
    }

    /// The output guardrail of one session's agent.
    pub fn output_guard(&self, cfg: &SessionConfig, session_id: &str) -> OutputGuard {
        OutputGuard::new(self.output_limits)
            .with_cache(self.output_blobs.clone(), session_id)
            .with_context_window(cfg.max_context_tokens, cfg.accounting())
    }

    pub fn with_subagent_limits(mut self, limits: SubagentLimits) -> Self {
        self.subagents = limits;
        self
    }

    pub fn set_command_terminal(&self, backend: Arc<dyn oort_tools::CommandTerminalBackend>) {
        *self
            .command_terminal
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(backend);
    }

    /// Context for the builtin tools of one session.
    pub fn builtin_context(
        &self,
        workspace_root: Option<std::path::PathBuf>,
        events: Option<mpsc::Sender<AgentEvent>>,
    ) -> BuiltinContext {
        self.builtin_context_for_session(workspace_root, events, None)
    }

    /// Context for the builtin tools of a specific session (with its background tasks).
    pub fn builtin_context_for_session(
        &self,
        workspace_root: Option<std::path::PathBuf>,
        events: Option<mpsc::Sender<AgentEvent>>,
        session_id: Option<String>,
    ) -> BuiltinContext {
        self.builtin_context_with_workspace(workspace_root, None, events, session_id)
    }

    /// Context for the builtin tools with an optional multi-root [`oort_tools::WorkspaceSet`].
    pub fn builtin_context_with_workspace(
        &self,
        workspace_root: Option<std::path::PathBuf>,
        workspace: Option<Arc<oort_tools::WorkspaceSet>>,
        events: Option<mpsc::Sender<AgentEvent>>,
        session_id: Option<String>,
    ) -> BuiltinContext {
        let bg_tasks = match session_id.as_deref() {
            Some(sid) => self
                .bg_tasks
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .entry(sid.to_string())
                .or_insert_with(|| Arc::new(oort_tools::BackgroundTaskManager::new()))
                .clone(),
            None => Arc::new(oort_tools::BackgroundTaskManager::new()),
        };
        let command_terminal = self
            .command_terminal
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        BuiltinContext {
            config: Some(self.config.clone()),
            skills: Some(self.skills.store().clone()),
            // Agents only ever see enabled memories they may read (#257); the Memory Notebook
            // API uses `self.memories` directly.
            memories: Some(crate::bots::MemoryPolicy::wrap(None, self.memories.clone())),
            memory_read_only: false,
            plan: events.map(|e| Arc::new(EventPlanSink(e)) as Arc<dyn PlanSink>),
            workspace_root,
            workspace,
            web: self.web.clone(),
            web_search: None,
            commands: Default::default(),
            bg_tasks,
            sandbox: self.sandbox.clone(),
            session_id,
            bot_id: None,
            local_images: Some(crate::stickers::local_image_reader(
                self.stickers.clone(),
                self.bot_avatars.clone(),
            )),
            command_terminal,
            instructions: None,
        }
    }

    /// The saved sandbox settings (defaults for anything unset or unreadable).
    /// Saved desktop & tray preferences (defaults when unset or unreadable).
    pub async fn desktop_settings(&self) -> oort_tray::DesktopSettings {
        match self.desktop_settings.get_desktop_settings().await {
            Ok(v) => serde_json::from_value(v).unwrap_or_else(|e| {
                tracing::warn!(error = %e, "invalid desktop settings; using defaults");
                Default::default()
            }),
            Err(e) => {
                tracing::warn!(error = %e, "failed to load desktop settings; using defaults");
                Default::default()
            }
        }
    }

    pub async fn sandbox_settings(&self) -> oort_sandbox::SandboxSettings {
        match self.sandbox_settings.get_sandbox_settings().await {
            Ok(v) => serde_json::from_value(v).unwrap_or_else(|e| {
                tracing::warn!(error = %e, "invalid sandbox settings; using defaults");
                Default::default()
            }),
            Err(e) => {
                tracing::warn!(error = %e, "failed to load sandbox settings; using defaults");
                Default::default()
            }
        }
    }

    /// Re-reads the settings and re-probes the selected driver.
    pub async fn reload_sandbox(&self) {
        let settings = self.sandbox_settings().await;
        let active = oort_sandbox::ActiveSandbox::resolve(settings).await;
        tracing::info!(
            driver = active.selected.id(),
            enforcing = active.enforcing(),
            "command sandbox configured"
        );
        self.sandbox.set(active);
    }

    /// Returns the background task manager for a session, if any tasks have been created.
    pub fn session_bg_tasks(
        &self,
        session_id: &str,
    ) -> Option<Arc<oort_tools::BackgroundTaskManager>> {
        self.bg_tasks
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(session_id)
            .cloned()
    }

    /// Stops and removes any background shell tasks owned by a session.
    pub fn stop_session_bg_tasks(&self, session_id: &str) {
        if let Some(mgr) = self
            .bg_tasks
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(session_id)
        {
            mgr.stop_all();
        }
    }

    /// Directories scanned for `<skill>/SKILL.md`.
    pub fn with_skill_dirs(mut self, dirs: Vec<std::path::PathBuf>) -> Self {
        let store = self.skills.store().clone();
        self.skills = Arc::new(SkillRegistry::new(dirs, store));
        self
    }

    /// OAuth redirect URIs follow the address of each request; `url` is the fallback.
    pub fn with_fallback_url(mut self, url: &str) -> Self {
        self.oauth = OAuthFlows::new(self.oauth.store().clone(), url).following_requests();
        self
    }

    /// Fixed base URL browsers use to reach this server (OAuth redirect URI).
    pub fn with_public_url(mut self, url: &str) -> Self {
        self.public_url = Some(url.trim_end_matches('/').to_string());
        self.oauth = OAuthFlows::new(self.oauth.store().clone(), url);
        self
    }

    /// The base of links that leave the server: the public URL, else the local one.
    pub fn public_base_url(&self) -> &str {
        self.public_url.as_deref().unwrap_or(&self.loopback_url)
    }

    /// Where plugins are installed (read with [`Registry::reload_plugins`]).
    pub fn with_plugin_dir(mut self, dir: impl Into<std::path::PathBuf>) -> Self {
        let store = self.plugins.store.clone();
        self.plugins = Arc::new(crate::plugins::PluginService::new(store, dir.into()));
        self
    }

    /// Where local ACP agents reach this server (`http://127.0.0.1:<port>`).
    pub fn with_loopback_url(mut self, url: &str) -> Self {
        self.loopback_url = url.trim_end_matches('/').to_string();
        self
    }

    /// The binary that runs `mcp-relay` (normally `std::env::current_exe()`).
    pub fn with_mcp_relay(mut self, command: Option<std::path::PathBuf>) -> Self {
        self.mcp_relay = command;
        self
    }

    pub fn with_mock_word_delay(mut self, d: Duration) -> Self {
        self.mock_word_delay = d;
        self
    }

    pub fn builtin(&self) -> &Arc<dyn ToolExecutor> {
        &self.builtin
    }
}

mod mcp_agent;
mod models;
mod roots;
#[cfg(test)]
mod tests;

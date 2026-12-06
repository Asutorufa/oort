//! Turns stored configuration into runtime objects: provider records → `ModelClient`,
//! MCP records + built-in tools → `ToolExecutor`, and assembles per-session agents.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use oort_agent::secret::{self, SecretError};
use oort_agent::{
    Agent, AgentEvent, AgentState, CompositeToolExecutor, ConfigStore, LlmCompactor,
    LocalToolExecutor, McpServerRecord, ModelClient, Namespace, OAuthTokenStore, OutputGuard,
    OutputLimits, PersistenceHook, PinnedToolExecutor, ProviderKind, ProviderRecord,
    ReadToolOutput, RetryingModel, RuleBasedCompactor, SessionStore, SkillStore, ToolExecutor,
    TracingHook,
};
use oort_llm::{
    AnthropicClient, ChatRequest, GeminiClient, LlmClient, Message, OpenAIClient,
    OpenAIResponsesClient, Provider, RoutedClient, ToolDefinition, Vendor, WireProtocol,
};
use oort_mcp::{ClientOptions, McpConfig, McpError, ServerEntry};
use oort_skills::SkillRegistry;
use oort_storage::analytics::{AnalyticsStore, CallPurpose};
use oort_storage::approval_rules::{
    ApprovalReviewerKind, ApprovalReviewerSettings, ApprovalRuleStore,
};
use oort_storage::attachments::AttachmentStore;
use oort_storage::audio::AudioStore;
use oort_storage::desktop::DesktopSettingsStore;
use oort_storage::projects::ProjectStore;
use oort_storage::sandbox::SandboxSettingsStore;
use oort_storage::ssh_hosts::{SshHost, SshHostStore};
use oort_storage::workspaces::WorkspaceStore;
use oort_storage::worktrees::WorktreeStore;
use serde::Serialize;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::api::ApiError;
use crate::approval::{ApprovalHandle, DynamicApproval, ReviewerFactory};
use crate::approval_reviewer::{
    ChatModelReviewer, JudgementApiReviewer, NoopReviewer, ToolApprovalReviewer,
};
use crate::attachments::AttachmentModel;
use crate::config::{McpBinding, SessionConfig};
use crate::deliverables::{DeliveringExecutor, DeliveryOptions};
use crate::lazy_mcp::{LazyMcpExecutor, McpHandle};
use crate::mcp_proxy::{
    self, FoldedServer, LiveServers, McpProxy, McpResourceProxy, ResourceServer,
};
use crate::metering::{Meter, MeteredExecutor, MeteredModel};
use crate::mock_model::MockModel;
use crate::oauth::OAuthFlows;
use crate::pool::McpPool;
use crate::session_tools;
use crate::subagent::{SpawnSubagent, SubagentLimits, SubagentRuntime};
use crate::title::TitleHook;
use oort_agent::{Lineage, MemoryStore};
use oort_tools::builtin::utilities::WebFetchOptions;
use oort_tools::{BuiltinContext, Group, PlanSink};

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
enum Built {
    Llm(Box<Provider>),
    Mock,
}

/// Connect timeout plus the provider's per-read timeout (a long stream is fine while bytes
/// keep arriving).
fn http_client(timeout_secs: u32) -> Result<reqwest::Client, ApiError> {
    reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(15))
        .read_timeout(Duration::from_secs(u64::from(timeout_secs.max(1))))
        .build()
        .map_err(|e| ApiError::Internal(format!("http client: {e}")))
}

/// The endpoint of a provider saved without a base URL. Vendors other than the protocol's own
/// must not fall back to the protocol's default host: their key would be sent there.
fn vendor_base_url(rec: &ProviderRecord) -> Result<Option<&'static str>, ApiError> {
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
    if url.is_none() && needs_own_host {
        return Err(ApiError::BadRequest(format!(
            "provider `{}` needs a base_url",
            rec.name
        )));
    }
    Ok(url)
}

fn llm(p: impl Into<Provider>) -> Built {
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
    pub config: Arc<dyn ConfigStore>,
    pub pool: Arc<McpPool>,
    pub skills: Arc<SkillRegistry>,
    pub oauth: OAuthFlows,
    pub memories: Arc<dyn MemoryStore>,
    pub output_blobs: Arc<dyn oort_agent::ToolOutputBlobStore>,
    pub output_limits: OutputLimits,
    /// New sessions fold MCP servers with more tools than this (see [`crate::mcp_proxy`]).
    pub mcp_fold_threshold: usize,
    /// Uploads and delivered files.
    pub attachments: Arc<dyn AttachmentStore>,
    pub deliveries: DeliveryOptions,
    /// Usage ledgers, budget and custom prices.
    pub analytics: Arc<dyn AnalyticsStore>,
    /// Persistent tool approval rules and optional reviewer settings.
    pub approval_rules: Arc<dyn ApprovalRuleStore>,
    /// Optional CLI `--reviewer-model-dir` override for `OnnxLocalReviewer`.
    pub reviewer_model_dir: Option<std::path::PathBuf>,
    /// Cached `OnnxLocalReviewer` instance keyed by resolved model directory.
    pub local_reviewer_cache: std::sync::Mutex<
        Option<(
            std::path::PathBuf,
            Arc<crate::local_reviewer::OnnxLocalReviewer>,
        )>,
    >,
    /// Recently used and starred workspace folders.
    pub workspaces: Arc<dyn WorkspaceStore>,
    /// First-class Projects and their named multi-root workspaces (#62).
    pub projects: Arc<dyn ProjectStore>,
    /// Persistent voice input & TTS preferences.
    pub audio: Arc<dyn AudioStore>,
    /// Persistent command sandbox settings (#103).
    pub sandbox_settings: Arc<dyn SandboxSettingsStore>,
    /// Desktop & system tray preferences (#115).
    pub desktop_settings: Arc<dyn DesktopSettingsStore>,
    /// How the tray was resolved at startup (#115), shown in `Settings → Desktop & tray`.
    pub desktop_runtime: std::sync::RwLock<DesktopRuntimeState>,
    /// Saved SSH hosts for remote workspace roots (#100).
    pub ssh_hosts: Arc<dyn SshHostStore>,
    /// Git worktrees of isolated sessions (#106).
    pub worktrees: Arc<dyn WorktreeStore>,
    /// Base directory new worktrees go under (`--worktree-dir`, default `~/.oort/worktrees`).
    pub worktree_dir: std::path::PathBuf,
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
    pub stickers: Arc<crate::stickers::StickerService>,
    bg_tasks: std::sync::Mutex<
        std::collections::BTreeMap<String, Arc<oort_tools::BackgroundTaskManager>>,
    >,
    command_terminal: std::sync::Mutex<Option<Arc<dyn oort_tools::CommandTerminalBackend>>>,
    pub subagents: SubagentLimits,
    builtin: Arc<dyn ToolExecutor>,
    mock_word_delay: Duration,
    web: WebFetchOptions,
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
    + AudioStore
    + SandboxSettingsStore
    + DesktopSettingsStore
    + SshHostStore
    + WorktreeStore
    + oort_storage::acp::AcpStore
    + oort_storage::stickers::StickerStore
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
        + AudioStore
        + SandboxSettingsStore
        + DesktopSettingsStore
        + SshHostStore
        + WorktreeStore
        + oort_storage::acp::AcpStore
        + oort_storage::stickers::StickerStore
        + 'static,
> Stores for T
{
}

/// Sends `update_plan` steps into the session's event stream.
struct EventPlanSink(mpsc::Sender<AgentEvent>);

impl PlanSink for EventPlanSink {
    fn publish(&self, steps: Vec<oort_agent::PlanStep>) {
        let _ = self.0.try_send(AgentEvent::PlanUpdated { steps });
    }
}

/// The transport target of a saved SSH host.
pub fn ssh_target(h: &SshHost) -> oort_tools::SshTarget {
    oort_tools::SshTarget {
        id: h.id.clone(),
        name: h.name.clone(),
        host: h.host.clone(),
        port: h.port,
        username: h.username.clone(),
        identity_file: h.identity_file.clone(),
        proxy_jump: h.proxy_jump.clone(),
        strict_host_key: oort_tools::StrictHostKey::parse(&h.strict_host_key).unwrap_or_default(),
    }
}

/// A session's `workspace_root` when it is a local directory (not on an SSH host): its Git
/// worktree (#106) while it has one.
pub fn local_workspace_root(lineage: &Lineage) -> Option<std::path::PathBuf> {
    lineage
        .workspace_ssh_host_id
        .is_none()
        .then(|| effective_workspace_root(lineage).map(Into::into))
        .flatten()
}

/// The directory the session's tools use for `workspace_root`: the worktree (#106) that
/// isolates it, else `workspace_root` itself (which always keeps the source repository).
pub fn effective_workspace_root(lineage: &Lineage) -> Option<String> {
    match (&lineage.worktree, &lineage.workspace_root) {
        (Some(w), Some(root))
            if lineage.workspace_ssh_host_id.is_none() && *root == w.source_path =>
        {
            Some(w.path.clone())
        }
        _ => lineage.workspace_root.clone(),
    }
}

/// Serves the root the session's worktree (#106) isolates from the worktree directory.
pub fn apply_worktree(lineage: &Lineage, roots: &mut [crate::mentions::NamedLocalRoot]) {
    let Some(w) = &lineage.worktree else { return };
    if let Some(r) = roots.iter_mut().find(|r| {
        r.ssh.is_none() && r.alias == w.root_alias && r.path == std::path::Path::new(&w.source_path)
    }) {
        r.path = std::path::PathBuf::from(&w.path);
    }
}

/// The tool dispatcher over `roots` (`None` without roots).
pub fn workspace_set_from(
    roots: &[crate::mentions::NamedLocalRoot],
) -> Option<Arc<oort_tools::WorkspaceSet>> {
    if roots.is_empty() {
        return None;
    }
    Some(Arc::new(oort_tools::WorkspaceSet::from_roots(
        roots
            .iter()
            .map(|r| oort_tools::NamedRoot {
                alias: r.alias.clone(),
                is_primary: r.is_primary,
                read_only: r.read_only,
                backend: r.backend(),
            })
            .collect(),
    )))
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
    /// The session's frozen catalog, when it has one: its MCP servers then connect only when
    /// a tool of theirs is called (see [`LazyMcpExecutor`]).
    pub frozen: Option<&'a [ToolDefinition]>,
    /// Offer `search_stickers` over these packs (#45).
    pub stickers: Option<crate::stickers::StickerScope>,
}

fn secret_err(e: SecretError) -> ApiError {
    ApiError::BadRequest(e.to_string())
}

fn mcp_err(name: &str, e: McpError) -> ApiError {
    match e {
        McpError::Config(m) => ApiError::BadRequest(format!("MCP server `{name}`: {m}")),
        other => ApiError::BadGateway(format!("MCP server `{name}`: {other}")),
    }
}

impl Registry {
    /// No skill directories and `http://127.0.0.1:3000` as public URL until configured.
    pub fn new<S: Stores>(store: Arc<S>, builtin: Arc<dyn ToolExecutor>) -> Self {
        let tokens: Arc<dyn OAuthTokenStore> = store.clone();
        Self {
            memories: store.clone(),
            output_blobs: store.clone(),
            output_limits: OutputLimits::default(),
            mcp_fold_threshold: mcp_proxy::DEFAULT_FOLD_THRESHOLD,
            attachments: store.clone(),
            deliveries: DeliveryOptions::default(),
            analytics: store.clone(),
            approval_rules: store.clone(),
            reviewer_model_dir: None,
            local_reviewer_cache: std::sync::Mutex::new(None),
            workspaces: store.clone(),
            projects: store.clone(),
            audio: store.clone(),
            sandbox_settings: store.clone(),
            desktop_settings: store.clone(),
            desktop_runtime: std::sync::RwLock::default(),
            ssh_hosts: store.clone(),
            stickers: Arc::new(crate::stickers::StickerService::new(store.clone())),
            worktrees: store.clone(),
            worktree_dir: crate::worktree_api::default_worktree_dir(),
            acp_agents: store.clone(),
            acp_runtime: Arc::default(),
            loopback_url: "http://127.0.0.1:3000".into(),
            mcp_relay: None,
            sandbox: oort_sandbox::SandboxHandle::default(),
            bg_tasks: std::sync::Mutex::default(),
            command_terminal: std::sync::Mutex::default(),
            subagents: SubagentLimits::default(),
            web: WebFetchOptions::default(),
            config: store.clone(),
            pool: Arc::new(McpPool::new(ClientOptions::default(), Some(tokens.clone()))),
            skills: Arc::new(SkillRegistry::new(vec![], store)),
            oauth: OAuthFlows::new(tokens, "http://127.0.0.1:3000").following_requests(),
            builtin,
            mock_word_delay: Duration::from_millis(30),
        }
    }

    /// `web_fetch` limits (tests allow private addresses to reach a local server).
    pub fn with_web_fetch(mut self, web: WebFetchOptions) -> Self {
        self.web = web;
        self
    }

    /// Base directory for Git worktree sessions.
    pub fn with_worktree_dir(mut self, dir: impl Into<std::path::PathBuf>) -> Self {
        self.worktree_dir = dir.into();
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

    /// Optional directory for local ONNX approval reviewer (`--reviewer-model-dir`).
    pub fn with_reviewer_model_dir(mut self, dir: Option<std::path::PathBuf>) -> Self {
        self.reviewer_model_dir = dir;
        self
    }

    pub fn get_or_build_local_reviewer(
        &self,
        settings: &ApprovalReviewerSettings,
    ) -> Arc<crate::local_reviewer::OnnxLocalReviewer> {
        let dir = crate::local_reviewer::effective_model_dir(
            settings.endpoint_url.as_deref(),
            self.reviewer_model_dir.as_deref(),
        );
        // Only reuse cached instance when thresholds match defaults or re-wrap with thresholds.
        if settings.allow_threshold.is_none()
            && settings.deny_threshold.is_none()
            && let Ok(guard) = self.local_reviewer_cache.lock()
            && let Some((cached_dir, cached)) = guard.as_ref()
            && cached_dir == &dir
        {
            return Arc::clone(cached);
        }
        let reviewer = Arc::new(
            crate::local_reviewer::OnnxLocalReviewer::new(Some(dir.clone()))
                .with_thresholds(settings.allow_threshold, settings.deny_threshold),
        );
        if settings.allow_threshold.is_none()
            && settings.deny_threshold.is_none()
            && let Ok(mut guard) = self.local_reviewer_cache.lock()
        {
            *guard = Some((dir, Arc::clone(&reviewer)));
        }
        reviewer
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
            crate::local_reviewer::effective_model_dir(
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
            let fresh = crate::local_reviewer::OnnxLocalReviewer::new(Some(dir.clone()));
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
            memories: Some(self.memories.clone()),
            plan: events.map(|e| Arc::new(EventPlanSink(e)) as Arc<dyn PlanSink>),
            workspace_root,
            workspace,
            web: self.web.clone(),
            commands: Default::default(),
            bg_tasks,
            sandbox: self.sandbox.clone(),
            session_id,
            command_terminal,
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

    /// The transport target of a saved SSH host.
    pub async fn ssh_target(&self, id: &str) -> Result<Arc<oort_tools::SshTarget>, ApiError> {
        let host = self.ssh_hosts.get_ssh_host(id).await.map_err(|e| match e {
            oort_agent::StoreError::NotFound(_) => {
                ApiError::BadRequest(format!("unknown SSH host `{id}`"))
            }
            other => other.into(),
        })?;
        Ok(Arc::new(ssh_target(&host)))
    }

    /// Every named root of a Project: local roots and SSH roots (whose host still exists).
    pub async fn named_roots_for_project(
        &self,
        project: &oort_storage::projects::Project,
    ) -> Vec<crate::mentions::NamedLocalRoot> {
        let mut targets: std::collections::HashMap<String, Option<Arc<oort_tools::SshTarget>>> =
            Default::default();
        let mut out = Vec::with_capacity(project.roots.len());
        for r in &project.roots {
            let path = std::path::PathBuf::from(&r.path);
            let Some(host_id) = &r.ssh_host_id else {
                out.push(crate::mentions::NamedLocalRoot::local(
                    r.alias.clone(),
                    path,
                    r.is_primary,
                    r.read_only,
                ));
                continue;
            };
            if !targets.contains_key(host_id) {
                let t = match self.ssh_target(host_id).await {
                    Ok(t) => Some(t),
                    Err(e) => {
                        tracing::warn!(root = %r.alias, error = %e, "skipping SSH root");
                        None
                    }
                };
                targets.insert(host_id.clone(), t);
            }
            if let Some(Some(target)) = targets.get(host_id) {
                out.push(crate::mentions::NamedLocalRoot {
                    alias: r.alias.clone(),
                    path,
                    is_primary: r.is_primary,
                    read_only: r.read_only,
                    ssh: Some(Arc::new(oort_tools::SshWorkspaceBackend::new(
                        target.clone(),
                        r.path.clone(),
                        r.read_only,
                    ))),
                });
            }
        }
        out
    }

    /// The named roots of a session: its Project's roots, else its (local or SSH) `workspace_root`.
    pub async fn named_roots_for_lineage(
        &self,
        lineage: &Lineage,
    ) -> Vec<crate::mentions::NamedLocalRoot> {
        if let Some(pid) = lineage.project_id.as_deref()
            && let Ok(project) = self.projects.get_project(pid).await
        {
            let mut roots = self.named_roots_for_project(&project).await;
            if !roots.is_empty() {
                apply_worktree(lineage, &mut roots);
                return roots;
            }
        }
        let Some(root) = effective_workspace_root(lineage) else {
            return Vec::new();
        };
        let root = &root;
        match lineage.workspace_ssh_host_id.as_deref() {
            None => vec![crate::mentions::NamedLocalRoot::local(
                String::new(),
                root.into(),
                true,
                false,
            )],
            Some(host_id) => match self.ssh_target(host_id).await {
                Ok(target) => vec![crate::mentions::NamedLocalRoot {
                    alias: String::new(),
                    path: root.into(),
                    is_primary: true,
                    read_only: false,
                    ssh: Some(Arc::new(oort_tools::SshWorkspaceBackend::new(
                        target,
                        root.clone(),
                        false,
                    ))),
                }],
                Err(e) => {
                    tracing::warn!(error = %e, "SSH workspace host is gone");
                    Vec::new()
                }
            },
        }
    }

    /// Resolves a [`oort_tools::WorkspaceSet`] from a session's [`Lineage`] (Project roots or legacy `workspace_root`).
    pub async fn workspace_set_for_lineage(
        &self,
        lineage: &Lineage,
    ) -> Option<Arc<oort_tools::WorkspaceSet>> {
        workspace_set_from(&self.named_roots_for_lineage(lineage).await)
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
        self.oauth = OAuthFlows::new(self.oauth.store().clone(), url);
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

    // ----- providers -------------------------------------------------------------------

    /// Validates that a client can be built (keys resolve, headers are valid) without calling it.
    pub fn check_provider(rec: &ProviderRecord, model: &str) -> Result<(), ApiError> {
        Self::build(rec, model).map(|_| ())
    }

    fn build(rec: &ProviderRecord, model: &str) -> Result<Built, ApiError> {
        let key = rec
            .api_key
            .as_deref()
            .filter(|k| !k.is_empty())
            .map(secret::resolve)
            .transpose()
            .map_err(secret_err)?;
        let need_key = || {
            key.clone().ok_or_else(|| {
                ApiError::BadRequest(format!("provider `{}` has no API key", rec.name))
            })
        };
        let headers = secret::resolve_map(&rec.extra_headers).map_err(secret_err)?;
        let base = rec
            .base_url
            .as_deref()
            .map(str::trim)
            .filter(|b| !b.is_empty());
        let base = match base {
            Some(b) => Some(b),
            None => vendor_base_url(rec)?,
        };
        let header_err = |e: oort_llm::Error| ApiError::BadRequest(format!("extra header: {e}"));
        let http = http_client(rec.defaults.timeout_secs)?;
        macro_rules! configure {
            ($client:expr) => {{
                let mut c = $client
                    .with_http_client(http.clone())
                    .with_vendor(rec.vendor)
                    .with_extra_body(rec.extra_body.clone());
                if let Some(b) = base {
                    c = c.with_base_url(b);
                }
                for (k, v) in &headers {
                    c = c.with_header(k, v).map_err(header_err)?;
                }
                c
            }};
        }
        Ok(match rec.kind {
            ProviderKind::Mock => Built::Mock,
            ProviderKind::Openai => llm(configure!(OpenAIResponsesClient::new(need_key()?, model))),
            ProviderKind::OpenaiCompatible => {
                if base.is_none() {
                    return Err(ApiError::BadRequest(
                        "openai_compatible providers need a base_url".into(),
                    ));
                }
                let key = key.clone().unwrap_or_default();
                if matches!(
                    rec.vendor,
                    Vendor::OpencodeZen | Vendor::OpencodeGo | Vendor::CommandCode
                ) {
                    // These serve different models over different protocols.
                    let mut c = RoutedClient::new(rec.vendor, key, model)
                        .with_http_client(http.clone())
                        .with_extra_body(rec.extra_body.clone());
                    if let Some(b) = base {
                        c = c.with_base_url(b);
                    }
                    for (k, v) in &headers {
                        c = c.with_header(k, v).map_err(header_err)?;
                    }
                    llm(c)
                } else {
                    llm(configure!(OpenAIClient::new(key, model)))
                }
            }
            ProviderKind::Anthropic => llm(configure!(AnthropicClient::new(need_key()?, model))),
            ProviderKind::Gemini => llm(configure!(GeminiClient::new(need_key()?, model))),
        })
    }

    fn model_from(&self, built: Built) -> Arc<dyn ModelClient> {
        match built {
            Built::Mock => Arc::new(MockModel {
                word_delay: self.mock_word_delay,
            }),
            Built::Llm(p) => Arc::new(RetryingModel::new(
                Arc::new(*p),
                3,
                Duration::from_millis(500),
            )),
        }
    }

    /// Generation defaults of a session's provider (built-in defaults when unknown).
    pub async fn provider_defaults(&self, cfg: &SessionConfig) -> oort_agent::ProviderDefaults {
        self.provider_record(cfg)
            .await
            .map(|p| p.defaults)
            .unwrap_or_default()
    }

    /// Provider record of a session, if it references a configured provider.
    pub async fn provider_record(&self, cfg: &SessionConfig) -> Option<ProviderRecord> {
        match &cfg.provider_id {
            Some(id) => self.config.get_provider(id).await.ok(),
            None => None,
        }
    }

    /// Model ids the provider offers, sorted (`mock` for the offline provider).
    pub async fn list_models(&self, rec: &ProviderRecord) -> Result<Vec<String>, ApiError> {
        let model = rec.default_model.trim();
        match Self::build(rec, model)? {
            Built::Mock => Ok(vec!["mock".into()]),
            Built::Llm(p) => {
                let mut models: Vec<String> = p
                    .list_models()
                    .await
                    .map_err(|e| ApiError::BadGateway(format!("list models: {e}")))?
                    .into_iter()
                    .map(|m| m.strip_prefix("models/").map(str::to_string).unwrap_or(m))
                    .collect();
                models.sort();
                models.dedup();
                Ok(models)
            }
        }
    }

    /// The automatic retry setting of a session's provider (off when unknown).
    pub async fn auto_retry(&self, cfg: &SessionConfig) -> oort_agent::AutoRetry {
        match &cfg.provider_id {
            Some(id) => self
                .config
                .get_provider(id)
                .await
                .map(|p| p.auto_retry)
                .unwrap_or_default(),
            None => Default::default(),
        }
    }

    /// Who a session's model calls are booked on.
    async fn meter(&self, cfg: &SessionConfig, session_id: &str) -> Meter {
        let record = self.provider_record(cfg).await;
        let (vendor, kind) = match &record {
            Some(p) => (p.vendor.as_str().to_string(), p.kind),
            // Legacy sessions only know the protocol they were created with.
            None => (
                match cfg.provider.as_str() {
                    "anthropic" => "anthropic",
                    "openai" | "openai_responses" => "openai",
                    "gemini" => "gemini",
                    _ => "custom",
                }
                .to_string(),
                ProviderKind::parse(&cfg.provider).unwrap_or(ProviderKind::Openai),
            ),
        };
        Meter {
            store: self.analytics.clone(),
            session_id: Some(session_id.to_string()),
            provider_id: cfg.provider_id.clone(),
            vendor,
            kind,
            model: cfg.model.clone(),
        }
    }

    /// The model client of a session (current provider record, or env keys for legacy ones),
    /// recording what its calls cost.
    pub async fn session_model(
        &self,
        cfg: &SessionConfig,
        session_id: &str,
        purpose: CallPurpose,
    ) -> Result<Arc<dyn ModelClient>, ApiError> {
        let model = AttachmentModel::wrap(
            self.model_from(self.session_client(cfg).await?),
            self.attachments.clone(),
        );
        // The user's sticker markers gain emoji, label and text on the way out (#45).
        let model = crate::stickers::StickerModel::wrap(model, self.stickers.clone());
        Ok(MeteredModel::wrap(
            model,
            self.meter(cfg, session_id).await,
            purpose,
        ))
    }

    /// A metered client outside any session (sticker tagging): the given enabled provider, or
    /// the first enabled one. Returns the model id used and whether it is the offline mock.
    pub async fn standalone_model(
        &self,
        provider_id: Option<&str>,
        model: Option<&str>,
        purpose: CallPurpose,
    ) -> Result<(Arc<dyn ModelClient>, String, bool), ApiError> {
        let rec = match provider_id.map(str::trim).filter(|s| !s.is_empty()) {
            Some(id) => self.config.get_provider(id).await?,
            None => self
                .config
                .list_providers()
                .await?
                .into_iter()
                .find(|p| p.is_enabled)
                .ok_or_else(|| ApiError::BadRequest("no enabled provider".into()))?,
        };
        if !rec.is_enabled {
            return Err(ApiError::BadRequest(format!(
                "provider `{}` is disabled",
                rec.name
            )));
        }
        let model_id = model
            .map(str::trim)
            .filter(|m| !m.is_empty())
            .unwrap_or(rec.default_model.trim())
            .to_string();
        let built = Self::build(&rec, &model_id)?;
        let mock = matches!(built, Built::Mock);
        let raw: Arc<dyn ModelClient> = match built {
            Built::Llm(p) => Arc::new(*p),
            mock => self.model_from(mock),
        };
        let meter = Meter {
            store: self.analytics.clone(),
            session_id: None,
            provider_id: Some(rec.id.clone()),
            vendor: rec.vendor.as_str().to_string(),
            kind: rec.kind,
            model: model_id.clone(),
        };
        Ok((MeteredModel::wrap(raw, meter, purpose), model_id, mock))
    }

    /// The client of title requests: one attempt, no retries. `None` for the offline mock,
    /// whose scripted replies are not titles.
    pub async fn title_model(
        &self,
        cfg: &SessionConfig,
        session_id: &str,
    ) -> Result<Option<Arc<dyn ModelClient>>, ApiError> {
        Ok(match self.session_client(cfg).await? {
            Built::Mock => None,
            Built::Llm(p) => Some(MeteredModel::wrap(
                Arc::new(*p),
                self.meter(cfg, session_id).await,
                CallPurpose::Title,
            )),
        })
    }

    /// The client of side asks: one attempt, no retries (someone is watching, and can ask
    /// again). The offline mock answers too, so the feature can be tried without a key.
    pub async fn side_ask_model(
        &self,
        cfg: &SessionConfig,
        session_id: &str,
    ) -> Result<Arc<dyn ModelClient>, ApiError> {
        let model: Arc<dyn ModelClient> = match self.session_client(cfg).await? {
            Built::Llm(p) => Arc::new(*p),
            mock => self.model_from(mock),
        };
        Ok(MeteredModel::wrap(
            model,
            self.meter(cfg, session_id).await,
            CallPurpose::SideAsk,
        ))
    }

    async fn session_client(&self, cfg: &SessionConfig) -> Result<Built, ApiError> {
        let built = match &cfg.provider_id {
            Some(id) => {
                let rec = self.config.get_provider(id).await.map_err(|e| match e {
                    oort_agent::StoreError::NotFound(_) => {
                        ApiError::Conflict(format!("provider {id} of this session was deleted"))
                    }
                    other => other.into(),
                })?;
                if !rec.is_enabled {
                    return Err(ApiError::Conflict(format!(
                        "provider `{}` is disabled",
                        rec.name
                    )));
                }
                Self::build(&rec, &cfg.model)?
            }
            None => legacy_client(&cfg.provider, &cfg.model)?,
        };
        Ok(built)
    }

    /// Connectivity test: `list_models` (free), plus a 1-token chat when `ping` is set.
    pub async fn test_provider(&self, rec: &ProviderRecord, ping: bool) -> ProviderTest {
        let started = Instant::now();
        let model = Some(rec.default_model.trim().to_string()).filter(|m| !m.is_empty());
        let fail = |error: String, started: Instant| ProviderTest {
            ok: false,
            latency_ms: started.elapsed().as_millis() as u64,
            model_checked: model.clone(),
            model_found: None,
            models: vec![],
            error: Some(error),
        };
        let built = match Self::build(rec, model.as_deref().unwrap_or_default()) {
            Ok(b) => b,
            Err(e) => return fail(e.to_string(), started),
        };
        let client = match built {
            Built::Mock => {
                return ProviderTest {
                    ok: true,
                    latency_ms: started.elapsed().as_millis() as u64,
                    model_found: model.as_ref().map(|m| m == "mock"),
                    model_checked: model,
                    models: vec!["mock".into()],
                    error: None,
                };
            }
            Built::Llm(p) => *p,
        };
        let models = match client.list_models().await {
            Ok(mut m) => {
                m.sort();
                m
            }
            Err(e) => return fail(format!("list models: {e}"), started),
        };
        let model_found = model.as_ref().map(|m| {
            models
                .iter()
                .any(|x| x == m || x.strip_prefix("models/") == Some(m.as_str()))
        });
        if ping {
            let Some(m) = &model else {
                return fail("ping needs a default model".into(), started);
            };
            let mut req = ChatRequest::new(vec![Message::user("ping")]).with_model(m);
            req.max_tokens = Some(1);
            if let Err(e) = client.chat(req).await {
                return ProviderTest {
                    models,
                    model_found,
                    ..fail(format!("ping: {e}"), started)
                };
            }
        }
        ProviderTest {
            ok: true,
            latency_ms: started.elapsed().as_millis() as u64,
            model_checked: model,
            model_found,
            models,
            error: None,
        }
    }

    // ----- tools -----------------------------------------------------------------------

    /// Bindings (id + current name as prefix) for new sessions; every server must exist and
    /// be enabled.
    pub async fn bind_servers(&self, ids: &[String]) -> Result<Vec<McpBinding>, ApiError> {
        let mut out = Vec::new();
        for id in ids {
            if out.iter().any(|b: &McpBinding| &b.id == id) {
                continue;
            }
            let rec = self.config.get_mcp_server(id).await?;
            if !rec.is_enabled {
                return Err(ApiError::BadRequest(format!(
                    "MCP server `{}` is disabled",
                    rec.name
                )));
            }
            out.push(McpBinding {
                id: rec.id,
                prefix: rec.name,
                folded: false,
            });
        }
        Ok(out)
    }

    /// Marks the servers too large to list in every request. Unreachable servers stay
    /// unmarked: creation fails on them anyway.
    pub async fn fold_bindings(&self, bindings: &mut [McpBinding]) {
        let sizes = futures_util::future::join_all(bindings.iter().map(|binding| async {
            let rec = self.config.get_mcp_server(&binding.id).await.ok()?;
            let ex = self.pool.executor(&rec).await.ok()?;
            Some(ex.tools().len())
        }))
        .await;
        for (binding, size) in bindings.iter_mut().zip(sizes) {
            if let Some(n) = size {
                binding.folded = n > self.mcp_fold_threshold;
            }
        }
    }

    /// The system prompt section listing the folded servers (`None` if there are none).
    pub async fn folded_prompt(&self, bindings: &[McpBinding]) -> Option<String> {
        let mut servers = Vec::new();
        for binding in bindings.iter().filter(|b| b.folded) {
            let Ok(rec) = self.config.get_mcp_server(&binding.id).await else {
                continue;
            };
            if let Ok(ex) = self.pool.executor(&rec).await {
                let names = ex.tools().iter().map(|t| t.definition().name).collect();
                servers.push((binding.prefix.clone(), names));
            }
        }
        mcp_proxy::prompt_section(servers)
    }

    /// The live executor for a session's tools. `strict` (creation) fails on any unavailable
    /// server; otherwise (resume) such servers are skipped and their tools answer with errors.
    pub async fn live_executor(
        self: &Arc<Self>,
        sel: &ToolSelection<'_>,
        strict: bool,
    ) -> Result<Arc<dyn ToolExecutor>, ApiError> {
        let mut b = CompositeToolExecutor::builder();
        // The legacy local tools (read_file, …) predate the builtin groups and share names
        // with them: a session uses one or the other.
        if sel.builtin && sel.groups.is_empty() {
            b = b.add(Namespace::None, self.builtin.clone());
        }
        let widgets = !sel.widgets_off && (sel.widgets || sel.groups.contains(&Group::CoreUx));
        // File delivery comes with a workspace (set only with that tool group).
        let primary_local_root = sel
            .workspace
            .as_ref()
            .and_then(|ws| ws.primary())
            .and_then(|r| r.backend.local_path().map(std::path::Path::to_path_buf))
            .or_else(|| sel.workspace_root.clone());
        let sticker_root = primary_local_root.clone();
        let present_file = primary_local_root.map(|root| session_tools::PresentFile {
            root,
            target: sel.runtime.as_ref().map(|r| session_tools::DeliveryTarget {
                store: self.attachments.clone(),
                session_id: r.session_id.clone(),
                options: self.deliveries,
                depth: sel.depth,
            }),
        });
        let history = (sel.groups.contains(&Group::CoreUx) || sel.groups.contains(&Group::Memory))
            .then(|| session_tools::HistoryToolsConfig {
                target: sel.runtime.as_ref().map(|r| session_tools::HistoryTarget {
                    store: Arc::clone(&r.store),
                    session_id: r.session_id.clone(),
                }),
            });
        // Live discovery (#147): any session with tools can find and use skills and MCP servers
        // added after it started, through fixed tools that never change its frozen prefix.
        let discovery = sel.builtin || sel.skills || !sel.groups.is_empty() || !sel.mcp.is_empty();
        if widgets || discovery || present_file.is_some() || history.is_some() {
            b = b.add(
                Namespace::None,
                Arc::new(session_tools::executor(
                    widgets,
                    discovery.then(|| self.skills.clone()),
                    present_file,
                    history,
                )),
            );
        }
        if let Some(scope) = &sel.stickers {
            b = b.add(
                Namespace::None,
                Arc::new(LocalToolExecutor::new().with_tool(Arc::new(
                    crate::stickers::SearchStickers {
                        service: Some(self.stickers.clone()),
                        scope: scope.clone(),
                    },
                ))),
            );
        }
        // Making and editing stickers in chat (#45) belongs to `self_config`.
        if sel.groups.contains(&Group::SelfConfig) {
            b = b.add(
                Namespace::None,
                Arc::new(crate::stickers::tools::executor(
                    self.stickers.clone(),
                    sticker_root,
                )),
            );
        }
        if !sel.groups.is_empty() {
            let ctx = self.builtin_context_with_workspace(
                sel.workspace_root.clone(),
                sel.workspace.clone(),
                sel.runtime.as_ref().map(|r| r.events.clone()),
                sel.runtime.as_ref().map(|r| r.session_id.clone()),
            );
            let tools = oort_tools::executor(&sel.groups, &ctx).map_err(ApiError::BadRequest)?;
            b = b.add(Namespace::None, Arc::new(tools));
            if sel.groups.contains(&Group::Subagent) && sel.depth == 0 {
                let mut agents: Vec<String> = match self.acp_agents.list_acp_agents().await {
                    Ok(a) => a
                        .into_iter()
                        .filter(|a| a.enabled)
                        .map(|a| a.name)
                        .collect(),
                    Err(e) => {
                        tracing::warn!(error = %e, "listing ACP agents failed");
                        vec![]
                    }
                };
                agents.sort();
                if !agents.is_empty() {
                    b = b.add(
                        Namespace::None,
                        Arc::new(oort_agent::LocalToolExecutor::new().with_tool(Arc::new(
                            crate::acp::subagent::SpawnAcpSubagent {
                                registry: Arc::downgrade(self),
                                runtime: sel.runtime.clone(),
                                agents,
                            },
                        ))),
                    );
                }
            }
            if sel.groups.contains(&Group::Subagent) && sel.depth < self.subagents.max_depth {
                b = b.add(
                    Namespace::None,
                    Arc::new(oort_agent::LocalToolExecutor::new().with_tool(Arc::new(
                        SpawnSubagent {
                            registry: Arc::downgrade(self),
                            runtime: sel.runtime.clone(),
                        },
                    ))),
                );
            }
        }
        // Sync local roots only (`local_path().is_some()`) to MCP `roots/list` (#97, #100).
        if let Some(ws) = &sel.workspace {
            let mcp_roots: Vec<oort_mcp::McpRoot> = ws
                .roots()
                .iter()
                .filter_map(|r| {
                    let p = r.backend.local_path()?;
                    let mut mr = oort_mcp::McpRoot::from_path(p);
                    if !r.alias.is_empty() {
                        mr.name = Some(r.alias.clone());
                    }
                    Some(mr)
                })
                .collect();
            self.pool.set_roots(mcp_roots).await;
        } else if let Some(root) = &sel.workspace_root {
            self.pool.set_workspace_root(root.to_str()).await;
        }
        let mut folded = Vec::new();
        let mut resource_servers = Vec::new();
        let mut usable = Vec::new();
        for binding in sel.mcp {
            let rec = match self.config.get_mcp_server(&binding.id).await {
                Ok(rec) if rec.is_enabled || !strict => rec,
                Ok(rec) => {
                    return Err(ApiError::BadRequest(format!(
                        "MCP server `{}` is disabled",
                        rec.name
                    )));
                }
                Err(e) if strict => return Err(e.into()),
                Err(e) => {
                    tracing::warn!(server = %binding.prefix, error = %e, "MCP server of session is gone");
                    if binding.folded {
                        folded.push(FoldedServer::unavailable(&binding.prefix, &binding.id));
                    }
                    continue;
                }
            };
            // A disabled server is never reachable through the meta tools.
            if binding.folded && !rec.is_enabled {
                folded.push(FoldedServer::unavailable(&binding.prefix, &binding.id));
                continue;
            }
            usable.push((binding, rec));
        }
        match sel.frozen.filter(|_| !strict) {
            // A frozen catalog says what the model sees: servers connect when first used.
            Some(frozen) => {
                let events = sel.runtime.as_ref().map(|r| r.events.clone());
                for (binding, rec) in usable {
                    let handle = McpHandle::lazy(&self.pool, rec).with_events(events.clone());
                    resource_servers.push(ResourceServer {
                        name: binding.prefix.clone(),
                        id: binding.id.clone(),
                        handle: handle.clone(),
                    });
                    if binding.folded {
                        folded.push(FoldedServer::lazy(&binding.prefix, &binding.id, handle));
                    } else {
                        let ex = LazyMcpExecutor::new(handle, &binding.prefix, frozen);
                        if !ex.is_empty() {
                            b = b.add(Namespace::None, Arc::new(ex));
                        }
                    }
                }
            }
            // Building a catalog needs every server's tool list: connect them all at once.
            None => {
                let conns = futures_util::future::join_all(
                    usable.iter().map(|(_, rec)| self.pool.executor(rec)),
                )
                .await;
                for ((binding, rec), conn) in usable.into_iter().zip(conns) {
                    match conn {
                        Ok(ex) => {
                            if ex.client().server_info().supports_resources() {
                                resource_servers.push(ResourceServer {
                                    name: binding.prefix.clone(),
                                    id: binding.id.clone(),
                                    handle: McpHandle::Ready(ex.clone()),
                                });
                            }
                            if binding.folded {
                                folded.push(FoldedServer::new(&binding.prefix, &binding.id, ex));
                            } else {
                                b = b.add(Namespace::Prefix(binding.prefix.clone()), ex);
                            }
                        }
                        Err(e) if strict => return Err(mcp_err(&rec.name, e)),
                        Err(e) => {
                            tracing::warn!(server = %rec.name, error = %e, "MCP server unavailable; its tools will return errors");
                            if binding.folded {
                                folded
                                    .push(FoldedServer::unavailable(&binding.prefix, &binding.id));
                            }
                        }
                    }
                }
            }
        }
        if !folded.is_empty() || discovery {
            let live = discovery.then(|| LiveServers {
                pool: self.pool.clone(),
                events: sel.runtime.as_ref().map(|r| r.events.clone()),
                direct: sel
                    .mcp
                    .iter()
                    .filter(|b| !b.folded)
                    .map(|b| b.id.clone())
                    .collect(),
            });
            b = b.add(
                Namespace::None,
                Arc::new(McpProxy::new(folded, live, self.config.clone())),
            );
        }
        if !resource_servers.is_empty() {
            b = b.add(
                Namespace::None,
                Arc::new(McpResourceProxy::new(resource_servers, self.config.clone())),
            );
        }
        let tools = b.build().map_err(|e| ApiError::BadRequest(e.to_string()))?;
        // Widget results are one-line acknowledgements: nothing there to read back.
        if tools.tools().iter().all(|t| {
            matches!(
                t.definition().name.as_str(),
                session_tools::RENDER_WIDGET | session_tools::RENDER_CANVAS
            )
        }) {
            return Ok(Arc::new(tools));
        }
        // Any other tool's output can be truncated, so its catalog gets the reader.
        let reader = ReadToolOutput::new(
            self.output_blobs.clone(),
            sel.runtime.as_ref().map(|r| r.session_id.clone()),
            self.output_limits.per_call_bytes,
        );
        let tools = CompositeToolExecutor::builder()
            .add(Namespace::None, Arc::new(tools))
            .add(
                Namespace::None,
                Arc::new(LocalToolExecutor::new().with_tool(Arc::new(reader))),
            )
            .build()
            .map_err(|e| ApiError::BadRequest(e.to_string()))?;
        let tools: Arc<dyn ToolExecutor> = Arc::new(tools);
        // Binary results (MCP images, blobs) become attachments of the running session.
        Ok(match &sel.runtime {
            Some(r) => DeliveringExecutor::wrap(
                tools,
                self.attachments.clone(),
                r.session_id.clone(),
                self.deliveries,
            ),
            None => tools,
        })
    }

    /// Bindings of a pre-workbench session: the DB servers whose `{name}__` prefix appears in
    /// its frozen catalog (they came from `--mcp-config`).
    async fn legacy_bindings(&self, state: &AgentState) -> Vec<McpBinding> {
        let tools = state.tool_snapshot().unwrap_or_default();
        let servers = self.config.list_mcp_servers().await.unwrap_or_default();
        servers
            .into_iter()
            .filter(|s| {
                let p = format!("{}__", s.name);
                tools.iter().any(|t| t.name.starts_with(&p))
            })
            .map(|s| McpBinding {
                id: s.id,
                prefix: s.name,
                folded: false,
            })
            .collect()
    }

    /// One agent per session run. Tools are always the session's frozen catalog, served by
    /// what is live now ([`PinnedToolExecutor`]).
    #[allow(clippy::too_many_arguments)]
    pub async fn build_agent(
        self: &Arc<Self>,
        cfg: &SessionConfig,
        lineage: &Lineage,
        session_id: &str,
        state: &AgentState,
        store: Arc<dyn SessionStore>,
        approval: Arc<ApprovalHandle>,
        events: mpsc::Sender<AgentEvent>,
        cancel: CancellationToken,
        thinking: oort_agent::LiveThinking,
        model_id: Option<oort_agent::LiveModel>,
        server_tools: Option<oort_agent::LiveServerTools>,
        title: Option<TitleHook>,
    ) -> Result<Agent, ApiError> {
        let model = self
            .session_model(cfg, session_id, CallPurpose::Turn)
            .await?;
        let provider_rec = self.provider_record(cfg).await;
        let defaults = provider_rec
            .as_ref()
            .map(|p| p.defaults)
            .unwrap_or_default();
        let extra_body = provider_rec.and_then(|p| p.extra_body);
        let bindings = if cfg.is_legacy() {
            self.legacy_bindings(state).await
        } else {
            cfg.mcp_servers.clone()
        };
        let workspace = self.workspace_set_for_lineage(lineage).await;
        let live = self
            .live_executor(
                &ToolSelection {
                    builtin: cfg.builtin_tools,
                    widgets: cfg.widgets,
                    widgets_off: false,
                    skills: !cfg.skills.is_empty(),
                    mcp: &bindings,
                    groups: parse_groups(&lineage.builtin_groups)?,
                    workspace_root: local_workspace_root(lineage),
                    workspace: workspace.clone(),
                    runtime: Some(SubagentRuntime {
                        session_id: session_id.to_string(),
                        cfg: cfg.clone(),
                        lineage: lineage.clone(),
                        store: store.clone(),
                        events: events.clone(),
                    }),
                    depth: lineage.depth,
                    frozen: state.tool_snapshot(),
                    // Only sessions that froze it have it; the pinned catalog hides it otherwise.
                    stickers: state
                        .tool_snapshot()
                        .is_some_and(|t| {
                            t.iter().any(|d| d.name == crate::stickers::SEARCH_STICKERS)
                        })
                        .then(|| crate::stickers::StickerScope {
                            packs: cfg.sticker_packs.clone(),
                            choice: cfg.sticker_choice.clone(),
                        }),
                },
                false,
            )
            .await?;
        let pinned = Arc::new(PinnedToolExecutor::new(
            state.tool_snapshot().unwrap_or_default(),
            live,
        ));
        let missing = pinned.missing();
        if !missing.is_empty() {
            tracing::warn!(session = %session_id, ?missing, "frozen tools not offered by any live server");
        }
        let tools = MeteredExecutor::wrap(
            pinned,
            self.analytics.clone(),
            session_id,
            bindings.iter().map(|b| b.prefix.as_str()),
        );
        let mut b = Agent::builder(model, tools)
            // Widgets render progressively while the model is still writing them.
            .stream_tool_arguments([session_tools::RENDER_WIDGET, session_tools::RENDER_CANVAS])
            .context_manager(Arc::new(cfg.context_manager_with_tools(
                session_id,
                &defaults,
                thinking,
                model_id,
                server_tools,
                extra_body,
                title.as_ref().map(|t| t.wanted.clone()),
            )))
            .hook(Arc::new(TracingHook))
            .hook(Arc::new(
                DynamicApproval::new(
                    approval,
                    session_id.to_string(),
                    Some(cfg.clone()),
                    effective_workspace_root(lineage),
                    self.approval_rules.clone(),
                    self.clone(),
                    events.clone(),
                )
                .with_sandbox(self.sandbox.clone())
                .with_workspace(workspace),
            ))
            .output_guard(self.output_guard(cfg, session_id))
            .events(events)
            .session_cancel(cancel);
        if let Some(title) = title {
            b = b.hook(Arc::new(title));
        }
        b = if cfg.provider == "mock" {
            b.compactor(Arc::new(RuleBasedCompactor {
                max_chars_per_message: 120,
            }))
        } else {
            let model = self
                .session_model(cfg, session_id, CallPurpose::Compaction)
                .await?;
            b.compactor(Arc::new(LlmCompactor::new(model)))
        };
        // Persistence runs last so it records what the other hooks decided.
        b = b.hook(Arc::new(PersistenceHook::new(
            store,
            session_id.to_string(),
            state,
        )));
        b.build().map_err(|e| ApiError::Internal(e.to_string()))
    }

    // ----- startup -----------------------------------------------------------------------

    /// Imports `{"mcpServers": …}` entries whose names are not in the table yet.
    pub async fn import_mcp_config(&self, raw: &str) -> Result<Vec<String>, String> {
        let cfg = McpConfig::from_json(raw).map_err(|e| e.to_string())?;
        let existing: Vec<String> = self
            .config
            .list_mcp_servers()
            .await
            .map_err(|e| e.to_string())?
            .into_iter()
            .map(|s| s.name)
            .collect();
        let mut imported = Vec::new();
        for (name, entry) in cfg.servers {
            if existing.contains(&name) {
                continue;
            }
            let now = crate::now_ms();
            let mut rec = McpServerRecord {
                id: crate::new_id(),
                name: name.clone(),
                transport: oort_agent::McpTransportKind::Stdio,
                url: None,
                command: None,
                args: vec![],
                env: BTreeMap::new(),
                headers: BTreeMap::new(),
                auth: oort_agent::McpAuth::None,
                is_enabled: true,
                created_at: now,
                updated_at: now,
            };
            match entry {
                ServerEntry::Stdio(s) => {
                    rec.command = Some(s.command);
                    rec.args = s.args;
                    rec.env = s.env;
                }
                ServerEntry::Http {
                    url,
                    headers,
                    bearer_token,
                } => {
                    rec.transport = oort_agent::McpTransportKind::StreamableHttp;
                    rec.url = Some(url);
                    rec.headers = headers;
                    if let Some(token) = bearer_token {
                        rec.auth = oort_agent::McpAuth::Bearer { token };
                    }
                }
            }
            self.config
                .create_mcp_server(&rec)
                .await
                .map_err(|e| e.to_string())?;
            imported.push(name);
        }
        Ok(imported)
    }

    pub async fn close(&self) {
        let managers: Vec<_> =
            std::mem::take(&mut *self.bg_tasks.lock().unwrap_or_else(|e| e.into_inner()))
                .into_values()
                .collect();
        for mgr in managers {
            mgr.stop_all();
        }
        if tokio::time::timeout(Duration::from_secs(3), self.pool.close_all())
            .await
            .is_err()
        {
            tracing::warn!("timed out closing MCP connections during shutdown");
        }
    }
}

/// Pre-workbench sessions: kinds as they were then, keys from `*_API_KEY` / `*_BASE_URL`.
fn legacy_client(provider: &str, model: &str) -> Result<Built, ApiError> {
    let key = |name: &str| {
        std::env::var(name)
            .map_err(|_| ApiError::BadRequest(format!("{name} is not set on the server")))
    };
    let base = |name: &str| std::env::var(name).ok().filter(|v| !v.is_empty());
    macro_rules! with_base {
        ($c:expr, $var:literal) => {{
            let mut c = $c;
            if let Some(b) = base($var) {
                c = c.with_base_url(b);
            }
            c
        }};
    }
    Ok(match provider {
        "mock" => Built::Mock,
        "anthropic" => llm(with_base!(
            AnthropicClient::new(key("ANTHROPIC_API_KEY")?, model),
            "ANTHROPIC_BASE_URL"
        )),
        "openai" => llm(with_base!(
            OpenAIClient::new(key("OPENAI_API_KEY")?, model),
            "OPENAI_BASE_URL"
        )),
        "openai_responses" => llm(with_base!(
            OpenAIResponsesClient::new(key("OPENAI_API_KEY")?, model),
            "OPENAI_BASE_URL"
        )),
        "gemini" => llm(with_base!(
            GeminiClient::new(key("GEMINI_API_KEY")?, model),
            "GEMINI_BASE_URL"
        )),
        other => {
            return Err(ApiError::Internal(format!(
                "unknown legacy provider {other:?}"
            )));
        }
    })
}

#[async_trait]
impl ReviewerFactory for Registry {
    async fn build_reviewer(
        &self,
        settings: &ApprovalReviewerSettings,
        session_id: Option<&str>,
        session_cfg: Option<&SessionConfig>,
    ) -> Result<Arc<dyn ToolApprovalReviewer>, String> {
        if !settings.enabled || settings.kind == ApprovalReviewerKind::Disabled {
            return Ok(Arc::new(NoopReviewer));
        }
        match settings.kind {
            ApprovalReviewerKind::Disabled => Ok(Arc::new(NoopReviewer)),
            ApprovalReviewerKind::Systemone | ApprovalReviewerKind::Webhook => Ok(Arc::new(
                JudgementApiReviewer::new(settings.endpoint_url.clone(), settings.model.clone()),
            )),
            ApprovalReviewerKind::LocalOnnx => Ok(self.get_or_build_local_reviewer(settings)),
            ApprovalReviewerKind::ChatModel => {
                if let Some(provider_id) = settings.provider_id.as_deref().filter(|s| !s.is_empty())
                {
                    let rec = self.config.get_provider(provider_id).await.map_err(|e| {
                        format!("failed to load reviewer provider {provider_id}: {e}")
                    })?;
                    if !rec.is_enabled {
                        return Err(format!("reviewer provider `{}` is disabled", rec.name));
                    }
                    let model_id = settings
                        .model
                        .as_deref()
                        .filter(|s| !s.is_empty())
                        .unwrap_or(&rec.default_model)
                        .to_string();
                    let built = Self::build(&rec, &model_id).map_err(|e| e.to_string())?;
                    let raw_model: Arc<dyn ModelClient> = match built {
                        Built::Llm(p) => Arc::new(*p),
                        mock => self.model_from(mock),
                    };
                    let meter = Meter {
                        store: self.analytics.clone(),
                        session_id: session_id.map(Into::into),
                        provider_id: Some(rec.id.clone()),
                        vendor: rec.vendor.as_str().to_string(),
                        kind: rec.kind,
                        model: model_id.clone(),
                    };
                    let metered = MeteredModel::wrap(raw_model, meter, CallPurpose::ApprovalReview);
                    Ok(Arc::new(ChatModelReviewer::new(metered, model_id)))
                } else if let Some(cfg) = session_cfg {
                    // Default: reuse the current conversation's provider & model.
                    let model_id = settings
                        .model
                        .as_deref()
                        .filter(|s| !s.is_empty())
                        .unwrap_or(&cfg.model)
                        .to_string();
                    let built = self.session_client(cfg).await.map_err(|e| e.to_string())?;
                    let raw_model: Arc<dyn ModelClient> = match built {
                        Built::Llm(p) => Arc::new(*p),
                        mock => self.model_from(mock),
                    };
                    let mut meter = self.meter(cfg, session_id.unwrap_or_default()).await;
                    meter.model = model_id.clone();
                    let metered = MeteredModel::wrap(raw_model, meter, CallPurpose::ApprovalReview);
                    Ok(Arc::new(ChatModelReviewer::new(metered, model_id)))
                } else {
                    // Dry-run without an active session: pick the first enabled provider if any.
                    let providers = self
                        .config
                        .list_providers()
                        .await
                        .map_err(|e| format!("failed to list providers: {e}"))?;
                    let rec = providers
                        .into_iter()
                        .find(|p| p.is_enabled)
                        .ok_or_else(|| {
                            "no active session or enabled provider available for dry-run review"
                                .to_string()
                        })?;
                    let model_id = settings
                        .model
                        .as_deref()
                        .filter(|s| !s.is_empty())
                        .unwrap_or(&rec.default_model)
                        .to_string();
                    let built = Self::build(&rec, &model_id).map_err(|e| e.to_string())?;
                    let raw_model: Arc<dyn ModelClient> = match built {
                        Built::Llm(p) => Arc::new(*p),
                        mock => self.model_from(mock),
                    };
                    let meter = Meter {
                        store: self.analytics.clone(),
                        session_id: None,
                        provider_id: Some(rec.id.clone()),
                        vendor: rec.vendor.as_str().to_string(),
                        kind: rec.kind,
                        model: model_id.clone(),
                    };
                    let metered = MeteredModel::wrap(raw_model, meter, CallPurpose::ApprovalReview);
                    Ok(Arc::new(ChatModelReviewer::new(metered, model_id)))
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config_api::ProviderInput;

    #[test]
    fn a_missing_base_url_never_sends_a_vendor_key_to_another_host() {
        let record = |vendor, kind| {
            ProviderInput {
                name: Some("p".into()),
                kind: Some(kind),
                vendor: Some(vendor),
                api_key: Some("k".into()),
                ..Default::default()
            }
            .create()
            .unwrap()
        };
        for vendor in [Vendor::Azure, Vendor::Minimax, Vendor::CloudflareWorkersAi] {
            let rec = record(vendor, ProviderKind::Openai);
            assert!(Registry::check_provider(&rec, "m").is_err(), "{vendor:?}");
        }
        let zai = record(Vendor::Zai, ProviderKind::Openai);
        assert_eq!(
            vendor_base_url(&zai).unwrap(),
            Some("https://api.z.ai/api/v1")
        );
        let xai = record(Vendor::Xai, ProviderKind::Openai);
        assert_eq!(vendor_base_url(&xai).unwrap(), Some("https://api.x.ai/v1"));
        let openai = record(Vendor::Openai, ProviderKind::Openai);
        assert_eq!(vendor_base_url(&openai).unwrap(), None);
    }
}

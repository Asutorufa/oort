//! Runs one background `run_loop` per active session and fans its events out to SSE clients.
//!
//! ```text
//!  POST /input ──► inbox (mpsc) ──► run_loop ──► AgentEvent (mpsc) ──► forwarder ──► Hub ──► SSE
//!                                     │ after_step                                  (replay buffer,
//!                                     ▼                                              live turn)
//!                               SQLite (PersistenceHook) ◄── GET /sessions/:id (snapshot)
//! ```
//!
//! Sessions are activated lazily (on create, input, or when a `running` session is watched),
//! loaded from the store, and removed from the active map when their loop exits.

use std::collections::BTreeMap;
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Weak};
use std::time::Duration;

use oort_agent::composite::{Namespace, exposed_name};
use oort_agent::{
    AgentEvent, AgentState, BreakdownInput, ContextBreakdown, FrozenToolset, Inbox, LoopInput,
    McpPrefix, NewSession, SessionStatus, SessionStore, StoredSession, TitleSource, Visuals,
};
use oort_llm::{ContentPart, DocumentSource, Message, Vendor};
use oort_storage::attachments::Attachment;
use tokio::sync::{Mutex, broadcast, mpsc};
use tokio_util::sync::CancellationToken;

use crate::api::InvokedSkill;
use crate::api::{
    ApiError, BranchEntry, BranchPoint, CheckpointView, CreateSessionRequest, EditMessageRequest,
    Envelope, ForkSessionRequest, HistoryWindow, InputRequest, LoopError, MessagePage,
    PatchSessionRequest, ProviderSummary, RawMessage, RegenerateMessageRequest,
    SessionBranchesResponse, SessionDetail, SessionExport, SessionSearchResult, SessionSummary,
    call_usage, raw_messages,
};
use crate::approval::ApprovalHandle;
use crate::attachments::{check_ids, user_message};
use crate::config::{SessionConfig, SkillBinding};
use crate::hub::Hub;
use crate::registry::{Registry, ToolSelection, parse_groups};
use crate::session_tools::RENDER_WIDGET;
use crate::subagent::{ContextMode, EventFn, SubagentRuntime, SubagentTask, run_subagent};
use crate::title::{self, TitleHook};
use oort_agent::{Lineage, SkillExecutionMode};
use oort_tools::Group;

mod acp;
pub use acp::ACP_PROVIDER;

/// Handles to a running loop.
struct ActiveSession {
    inbox: mpsc::Sender<LoopInput>,
    cancel: CancellationToken,
    approval: Arc<ApprovalHandle>,
    /// Read by the context manager on every request.
    thinking: oort_agent::LiveThinking,
    model: oort_agent::LiveModel,
    server_tools: oort_agent::LiveServerTools,
    /// Set while the session still needs a title.
    title_wanted: oort_agent::TitleRequest,
    /// Cancelled when the loop task has fully exited.
    finished: CancellationToken,
    generation: u64,
}

/// Everything an SSE connection starts with.
pub struct EventStream {
    pub hello: Envelope,
    pub replay: Vec<Envelope>,
    pub rx: broadcast::Receiver<Envelope>,
}

pub struct SessionManager {
    store: Arc<dyn SessionStore>,
    registry: Arc<Registry>,
    active: Arc<Mutex<BTreeMap<String, ActiveSession>>>,
    hubs: Mutex<BTreeMap<String, Arc<Hub>>>,
    generation: AtomicU64,
    /// Identifies this process in SSE ids: sequence numbers restart with the process.
    boot: String,
    /// Cancelled by [`SessionManager::shutdown`]; ends open SSE streams so the HTTP server
    /// can finish its graceful shutdown.
    closing: CancellationToken,
    /// Skill subagents running for a session (cancelled by stop / delete / shutdown).
    skill_runs: Mutex<BTreeMap<String, Vec<CancellationToken>>>,
    /// The error the last loop of a session exited with (until the loop runs again).
    errors: Arc<Mutex<BTreeMap<String, LoopError>>>,
    /// Automatic retries made since the last success or user action, per session.
    retries: Arc<Mutex<BTreeMap<String, u32>>>,
    /// Sessions whose title is being generated.
    titling: title::InFlight,
    /// User-opened PTY terminals (#107).
    terminals: Arc<crate::terminal::TerminalManager>,
    /// Live connections of sessions driven by external ACP agents (#118).
    acp: Arc<crate::acp::runtime::AcpRuntime>,
    me: Weak<SessionManager>,
}

impl SessionManager {
    pub fn new(store: Arc<dyn SessionStore>, registry: Arc<Registry>) -> Arc<Self> {
        let acp = Arc::clone(&registry.acp_runtime);
        Arc::new_cyclic(|me| Self {
            store,
            registry,
            active: Arc::default(),
            hubs: Mutex::default(),
            generation: AtomicU64::new(0),
            boot: crate::new_id(),
            closing: CancellationToken::new(),
            skill_runs: Mutex::default(),
            errors: Arc::default(),
            retries: Arc::default(),
            titling: Default::default(),
            terminals: Arc::default(),
            acp,
            me: me.clone(),
        })
    }

    pub fn registry(&self) -> &Arc<Registry> {
        &self.registry
    }

    pub fn terminals(&self) -> &Arc<crate::terminal::TerminalManager> {
        &self.terminals
    }

    pub fn acp(&self) -> &Arc<crate::acp::runtime::AcpRuntime> {
        &self.acp
    }

    pub fn store(&self) -> &Arc<dyn SessionStore> {
        &self.store
    }

    pub fn boot(&self) -> &str {
        &self.boot
    }

    pub async fn create(&self, req: CreateSessionRequest) -> Result<String, ApiError> {
        let mut worktree = None;
        let acp_agent = req
            .acp_agent_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let res = match acp_agent {
            Some(agent) => self.create_acp_session(req, &agent, &mut worktree).await,
            None => self.create_session(req, &mut worktree).await,
        };
        // A worktree made for a session that could not be created goes again.
        if res.is_err()
            && let Some(rec) = worktree
        {
            crate::worktree_api::rollback(&self.registry, &rec).await;
        }
        res
    }

    async fn create_session(
        &self,
        req: CreateSessionRequest,
        created_worktree: &mut Option<oort_storage::worktrees::SessionWorktree>,
    ) -> Result<String, ApiError> {
        let cfgs = &self.registry.config;
        let project = match req
            .project_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            Some(pid) => Some(self.registry.projects.get_project(pid).await?),
            None => None,
        };
        let effective_preset_id = req
            .preset_id
            .clone()
            .or_else(|| project.as_ref().and_then(|p| p.default_preset_id.clone()));
        let preset = match &effective_preset_id {
            Some(id) => Some(cfgs.get_preset(id).await?),
            None => None,
        };
        let provider_id = req
            .provider_id
            .clone()
            .or_else(|| preset.as_ref().map(|p| p.provider_id.clone()))
            .or_else(|| project.as_ref().and_then(|p| p.default_provider_id.clone()))
            .ok_or_else(|| {
                ApiError::BadRequest("`provider_id` or `preset_id` is required".into())
            })?;
        let provider = cfgs.get_provider(&provider_id).await.map_err(|e| match e {
            oort_agent::StoreError::NotFound(_) => {
                ApiError::BadRequest(format!("unknown provider {provider_id}"))
            }
            other => other.into(),
        })?;
        if !provider.is_enabled {
            return Err(ApiError::BadRequest(format!(
                "provider `{}` is disabled",
                provider.name
            )));
        }
        let nonempty =
            |s: Option<String>| s.map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
        let model = nonempty(req.model.clone())
            .or_else(|| nonempty(preset.as_ref().map(|p| p.model.clone())))
            .or_else(|| nonempty(project.as_ref().and_then(|p| p.default_model.clone())))
            .or_else(|| nonempty(Some(provider.default_model.clone())))
            .ok_or_else(|| ApiError::BadRequest("model must not be empty".into()))?;
        let server_ids = req
            .mcp_server_ids
            .clone()
            .or_else(|| preset.as_ref().map(|p| p.mcp_server_ids.clone()))
            .unwrap_or_default();
        let builtin = req
            .builtin_tools
            .or(preset.as_ref().map(|p| p.builtin_tools))
            .unwrap_or(true);
        let system_prompt = req
            .system_prompt
            .clone()
            .or_else(|| preset.as_ref().map(|p| p.system_prompt.clone()))
            .unwrap_or_default();
        let approval_policy = req
            .approval_policy
            .or(preset.as_ref().map(|p| p.approval_policy))
            .unwrap_or_default();
        let reasoning_effort = req.reasoning_effort.unwrap_or_default().or(preset
            .as_ref()
            .map(|p| p.reasoning_effort)
            .unwrap_or_default());
        let enabled_server_tools = req
            .enabled_server_tools
            .clone()
            .or_else(|| preset.as_ref().and_then(|p| p.enabled_server_tools.clone()));

        // Fail fast on unusable keys and unreachable servers, before anything is stored.
        let visuals = req
            .visuals
            .or(preset.as_ref().map(|p| p.visuals))
            .unwrap_or_default();
        let widgets = visuals != Visuals::Off && req.widgets.unwrap_or(true);
        let skill_ids = req
            .skill_ids
            .clone()
            .or_else(|| preset.as_ref().map(|p| p.skill_ids.clone()))
            .unwrap_or_default();
        let skills = self
            .registry
            .skills
            .resolve(&skill_ids)
            .await
            .map_err(|e| match e {
                oort_agent::StoreError::NotFound(id) => {
                    ApiError::BadRequest(format!("unknown skill {id}"))
                }
                other => other.into(),
            })?;

        let group_names = req
            .builtin_groups
            .clone()
            .or_else(|| preset.as_ref().map(|p| p.builtin_groups.clone()))
            .unwrap_or_default();
        let mut groups = parse_groups(&group_names)?;
        let requested_root = req
            .workspace_root
            .clone()
            .or_else(|| preset.as_ref().and_then(|p| p.workspace_root.clone()))
            .filter(|r| !r.trim().is_empty());

        let requested_ssh = req
            .workspace_ssh_host_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);

        let project_roots = match &project {
            Some(proj) => self.registry.named_roots_for_project(proj).await,
            None => Vec::new(),
        };
        // `workspace_root` is the primary root's path; `workspace_ssh_host_id` says when it is
        // on a remote host (standalone sessions only: Project roots carry their own host).
        let (workspace_root, workspace_ssh_host_id, local_roots) = if !project_roots.is_empty() {
            if !groups.contains(&Group::Workspace) {
                groups.push(Group::Workspace);
                groups.sort();
            }
            // Only a local root may become the session's `workspace_root` (MCP roots, rules).
            let primary_local = project_roots
                .iter()
                .filter(|r| r.ssh.is_none())
                .find(|r| r.is_primary)
                .or_else(|| project_roots.iter().find(|r| r.ssh.is_none()))
                .map(|r| r.path.display().to_string());
            (primary_local, None, project_roots)
        } else {
            match (
                groups.contains(&Group::Workspace),
                &requested_root,
                &requested_ssh,
            ) {
                (true, Some(root), Some(host_id)) => {
                    let path = remote_workspace_path(root)?;
                    let target = self.registry.ssh_target(host_id).await?;
                    let backend = Arc::new(oort_tools::SshWorkspaceBackend::new(
                        target,
                        path.clone(),
                        false,
                    ));
                    let named = crate::mentions::NamedLocalRoot {
                        alias: String::new(),
                        path: path.clone().into(),
                        is_primary: true,
                        read_only: false,
                        ssh: Some(backend),
                    };
                    (Some(path), Some(host_id.clone()), vec![named])
                }
                (true, Some(root), None) => {
                    let root = canonical_workspace(root)?;
                    let named = crate::mentions::NamedLocalRoot::local(
                        String::new(),
                        root.clone().into(),
                        true,
                        false,
                    );
                    (Some(root), None, vec![named])
                }
                (true, None, _) => {
                    return Err(ApiError::BadRequest(
                        "the workspace tool group needs a workspace_root".into(),
                    ));
                }
                (false, _, _) => (None, None, Vec::new()),
            }
        };
        // Git worktree isolation (#106): which local root gets its own worktree.
        let worktree_plan = match req.isolation.as_deref().map(str::trim) {
            None | Some("" | "none") => None,
            Some("worktree") => {
                let target = match req
                    .worktree_root
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    Some(alias) => {
                        local_roots
                            .iter()
                            .find(|r| r.alias == alias)
                            .ok_or_else(|| {
                                ApiError::BadRequest(format!("unknown workspace root `{alias}`"))
                            })?
                    }
                    None => local_roots
                        .iter()
                        .filter(|r| r.ssh.is_none() && !r.read_only)
                        .find(|r| r.is_primary)
                        .or_else(|| local_roots.iter().find(|r| r.ssh.is_none() && !r.read_only))
                        .ok_or_else(|| {
                            ApiError::BadRequest(
                                "worktree isolation needs a local, writable workspace folder"
                                    .into(),
                            )
                        })?,
                };
                if target.ssh.is_some() {
                    return Err(ApiError::BadRequest(
                        "worktree isolation is not available for SSH workspaces yet".into(),
                    ));
                }
                if target.read_only {
                    return Err(ApiError::BadRequest(format!(
                        "root `{}` is read-only",
                        target.alias
                    )));
                }
                Some(crate::worktree_api::WorktreePlan {
                    root_alias: target.alias.clone(),
                    source_path: target.path.display().to_string(),
                    base_ref: req.worktree_base_ref.clone(),
                    title_hint: nonempty(req.title.clone())
                        .or_else(|| nonempty(req.message.clone()))
                        .map(|t| t.split_whitespace().take(6).collect::<Vec<_>>().join(" "))
                        .unwrap_or_default(),
                    project_id: project.as_ref().map(|p| p.id.clone()),
                })
            }
            Some(other) => {
                return Err(ApiError::BadRequest(format!(
                    "unknown isolation `{other}` (expected `worktree` or `none`)"
                )));
            }
        };
        let remote_note = local_roots
            .iter()
            .find_map(|r| r.ssh_host().filter(|_| project.is_none()).map(|h| (h, r)))
            .map(|(host, r)| {
                format!(
                    "<workspace>\nThe workspace root `{}` is on the remote SSH host `{host}`. \
                     File tools and run_command operate on that host.\n</workspace>",
                    r.path.display()
                )
            });

        Registry::check_provider(&provider, &model)?;
        let mut bindings = self.registry.bind_servers(&server_ids).await?;
        self.registry.fold_bindings(&mut bindings).await;

        let session_id = crate::new_id();
        let worktree = match worktree_plan {
            Some(plan) => {
                let rec =
                    crate::worktree_api::create_for_session(&self.registry, &session_id, plan)
                        .await?;
                *created_worktree = Some(rec.clone());
                Some(rec.binding())
            }
            None => None,
        };
        let wt_lineage = Lineage {
            workspace_root: workspace_root.clone(),
            workspace_ssh_host_id: workspace_ssh_host_id.clone(),
            worktree: worktree.clone(),
            ..Default::default()
        };
        let mut local_roots = local_roots;
        crate::registry::apply_worktree(&wt_lineage, &mut local_roots);
        let workspace_set = crate::registry::workspace_set_from(&local_roots);
        let local_workspace_root = crate::registry::local_workspace_root(&wt_lineage);
        let live = self
            .registry
            .live_executor(
                &ToolSelection {
                    builtin,
                    widgets,
                    widgets_off: visuals == Visuals::Off,
                    skills: skills.iter().map(|s| s.name.clone()).collect(),
                    mcp: &bindings,
                    groups: groups.clone(),
                    workspace_root: local_workspace_root,
                    workspace: workspace_set,
                    runtime: None,
                    depth: 0,
                    frozen: None,
                },
                true,
            )
            .await?;
        // The only time a catalog is frozen: sorted now, never derived again.
        let frozen = FrozenToolset::freeze(live.as_ref())
            .map_err(|e| ApiError::BadRequest(e.to_string()))?;

        let folded_prompt = self.registry.folded_prompt(&bindings).await;
        let cfg = SessionConfig {
            provider: provider.kind.as_str().into(),
            provider_id: Some(provider.id.clone()),
            model: model.clone(),
            max_context_tokens: req
                .max_context_tokens
                .or(provider.defaults.context_window)
                .unwrap_or(200_000),
            max_tokens: req.max_tokens,
            builtin_tools: builtin,
            mcp_servers: bindings,
            approval: None,
            widgets,
            skills: skills
                .iter()
                .map(|s| SkillBinding {
                    id: s.id.clone(),
                    name: s.name.clone(),
                })
                .collect(),
        };
        // Inject `<project>` context (named roots + instructions) when bound to a Project (#62).
        let system_prompt = match project.as_ref().map(format_project_prompt) {
            Some(section) if !section.is_empty() => {
                if system_prompt.trim().is_empty() {
                    section
                } else {
                    format!("{system_prompt}\n\n{section}")
                }
            }
            _ => system_prompt,
        };
        let system_prompt = match remote_note {
            Some(note) if system_prompt.trim().is_empty() => note,
            Some(note) => format!("{system_prompt}\n\n{note}"),
            None => system_prompt,
        };
        let system_prompt = match worktree.as_ref().map(crate::worktree_api::prompt_note) {
            Some(note) if system_prompt.trim().is_empty() => note,
            Some(note) => format!("{system_prompt}\n\n{note}"),
            None => system_prompt,
        };
        // The visual policy is part of the frozen prompt, only when the tool is in the catalog.
        let offers_widgets = frozen.definitions().iter().any(|d| d.name == RENDER_WIDGET);
        let system_prompt = match crate::widgets::policy(visuals).filter(|_| offers_widgets) {
            Some(policy) if system_prompt.trim().is_empty() => policy.to_string(),
            Some(policy) => format!("{system_prompt}\n\n{policy}"),
            None => system_prompt,
        };
        // Progressive disclosure: only the sorted name/description index is frozen into the
        // prefix; bodies come later through `load_skill` or `/name`.
        let system_prompt = if skills.is_empty() {
            system_prompt
        } else {
            let index = oort_skills::index_text(&skills);
            if system_prompt.trim().is_empty() {
                index
            } else {
                format!("{system_prompt}\n\n{index}")
            }
        };
        // Last, so that subagents can take it over from the end of the prompt.
        let system_prompt = match folded_prompt {
            Some(section) if system_prompt.trim().is_empty() => section,
            Some(section) => format!("{system_prompt}\n\n{section}"),
            None => system_prompt,
        };
        check_ids(&req.attachment_ids)?;
        let uploads = self.unsent_attachments(&req.attachment_ids).await?;
        let mention_blocks = crate::mentions::render_mentions_multi_root(
            &local_roots,
            &req.mentioned_files,
            Some(self.registry.as_ref()),
        )
        .await?;
        let mut text = req.message.filter(|m| !m.trim().is_empty());
        if !mention_blocks.is_empty() {
            let prefix = mention_blocks.join("\n\n");
            text = Some(match text {
                Some(t) => format!("{prefix}\n\n{t}"),
                None => prefix,
            });
        }
        let initial: Vec<Message> = (text.is_some() || !uploads.is_empty())
            .then(|| user_message(&uploads, text.unwrap_or_default()))
            .into_iter()
            .collect();
        let state = AgentState::with_tools(system_prompt, initial, &frozen);
        // A title given by the caller is theirs; otherwise one is generated (the preset's name
        // stands in until then).
        let (title, title_source) = match nonempty(req.title.clone()) {
            Some(title) => (title, TitleSource::Manual),
            None => (
                preset.as_ref().map(|p| p.name.clone()).unwrap_or_default(),
                TitleSource::Default,
            ),
        };
        let meta = NewSession {
            id: Some(session_id.clone()),
            title,
            title_source,
            provider: cfg.provider.clone(),
            model,
            config: serde_json::to_value(&cfg).map_err(|e| ApiError::Internal(e.to_string()))?,
            approval_policy,
            lineage: Lineage {
                workspace_root,
                workspace_ssh_host_id: workspace_ssh_host_id.clone(),
                builtin_groups: groups.iter().map(|g| g.as_str().to_string()).collect(),
                project_id: project.as_ref().map(|p| p.id.clone()),
                worktree,
                kind: req
                    .kind
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("chat")
                    .to_string(),
                trigger_mode: req
                    .trigger_mode
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("always")
                    .to_string(),
                ..Default::default()
            },
            reasoning_effort,
            enabled_server_tools,
        };
        let id = self.store.create_session(meta, &state).await?;
        if let Err(e) = self
            .registry
            .attachments
            .claim_attachments(&id, &req.attachment_ids)
            .await
        {
            self.store.delete_session(&id).await?;
            return Err(e.into());
        }
        // From here on the worktree belongs to the session.
        *created_worktree = None;
        // The path as the user wrote it (not the canonical one), so that picking a symlinked
        // folder and chatting in it stay one history entry.
        if let (true, Some(root), None) = (
            groups.contains(&Group::Workspace),
            &requested_root,
            &workspace_ssh_host_id,
        ) {
            crate::fs_api::remember(&self.registry.workspaces, root).await;
        }
        self.ensure_active(&id).await?;
        Ok(id)
    }

    pub async fn list(&self) -> Result<Vec<SessionSummary>, ApiError> {
        let active = self.active.lock().await;
        let errors = self.errors.lock().await;
        Ok(self
            .store
            .list_sessions()
            .await?
            .into_iter()
            .map(|meta| SessionSummary {
                active: active.contains_key(&meta.id),
                failed: errors.contains_key(&meta.id),
                meta,
            })
            .collect())
    }

    pub async fn search(
        &self,
        query: &str,
        limit: usize,
    ) -> Result<Vec<SessionSearchResult>, ApiError> {
        let active = self.active.lock().await;
        let errors = self.errors.lock().await;
        Ok(self
            .store
            .search_sessions(query, limit)
            .await?
            .into_iter()
            .map(|h| SessionSearchResult {
                summary: SessionSummary {
                    active: active.contains_key(&h.meta.id),
                    failed: errors.contains_key(&h.meta.id),
                    meta: h.meta,
                },
                snippet: h.snippet,
                matched_seq: h.matched_seq,
                score: h.score,
            })
            .collect())
    }

    /// Forks a session at `up_to_seq` (default: full history) into a new top-level session,
    /// optionally sending a new/edited user message right away.
    pub async fn fork(&self, id: &str, req: ForkSessionRequest) -> Result<String, ApiError> {
        self.reject_acp(id, "forking").await?;
        let src = self.store.load_state(id).await?;
        let all_msgs = src.state.messages();
        let cut = req.up_to_seq.unwrap_or(all_msgs.len());
        if cut > all_msgs.len() {
            return Err(ApiError::BadRequest(format!(
                "up_to_seq ({cut}) exceeds message count ({})",
                all_msgs.len()
            )));
        }
        if cut > 0 && cut < all_msgs.len() && !oort_agent::compact::is_turn_boundary(all_msgs, cut)
        {
            return Err(ApiError::BadRequest(
                "cannot fork in the middle of a tool call".into(),
            ));
        }

        let messages = all_msgs[..cut].to_vec();
        let checkpoints: Vec<_> = src
            .state
            .checkpoints()
            .iter()
            .filter(|cp| cp.up_to_index <= cut)
            .cloned()
            .collect();
        let turn = messages
            .iter()
            .filter(|m| m.role == oort_llm::Role::Assistant)
            .count() as u32;

        let forked_state = AgentState::from_parts(oort_agent::StateParts {
            system_prompt: src.state.system_prompt().to_string(),
            tool_snapshot: src.state.tool_snapshot().map(|t| t.to_vec()),
            messages,
            checkpoints,
            phase: oort_agent::Phase::Idle,
            pending_steers: std::collections::VecDeque::new(),
            compaction_requested: false,
            turn,
            usage: oort_agent::UsageLedger::default(),
            loaded_skills: std::collections::BTreeSet::new(),
        })
        .map_err(|e| ApiError::BadRequest(format!("invalid fork point: {e}")))?;

        let (title, title_source) = match req.title.as_deref().map(str::trim) {
            Some(t) if !t.is_empty() => (t.to_string(), TitleSource::Manual),
            _ if !src.meta.title.trim().is_empty() => (
                format!("{} (fork)", src.meta.title.trim()),
                TitleSource::Default,
            ),
            _ => (String::new(), TitleSource::Default),
        };

        let mut lineage = src.meta.lineage.clone();
        lineage.parent_session_id = None;
        lineage.parent_tool_call_id = None;
        lineage.depth = 0;
        lineage.forked_from = Some(id.to_string());
        lineage.branch_root_id = None;
        lineage.fork_point_seq = None;

        let new_meta = NewSession {
            id: None,
            title,
            title_source,
            provider: src.meta.provider.clone(),
            model: src.meta.model.clone(),
            config: src.meta.config.clone(),
            approval_policy: src.meta.approval_policy,
            lineage,
            reasoning_effort: src.meta.reasoning_effort,
            enabled_server_tools: src.meta.enabled_server_tools.clone(),
        };

        let new_id = self.store.create_session(new_meta, &forked_state).await?;

        let has_msg = req.message.as_deref().is_some_and(|m| !m.trim().is_empty());
        if has_msg || !req.attachment_ids.is_empty() || !req.invoked_skills.is_empty() {
            self.input(
                &new_id,
                InputRequest::Steer {
                    text: req.message.unwrap_or_default(),
                    attachment_ids: req.attachment_ids,
                    invoked_skills: req.invoked_skills,
                    mentioned_files: Vec::new(),
                },
            )
            .await?;
        }
        Ok(new_id)
    }

    /// Resolves optional provider & model overrides onto a cloned [`SessionConfig`] and metadata.
    async fn resolve_branch_overrides(
        &self,
        cfg: &mut SessionConfig,
        provider_override: Option<&str>,
        model_override: Option<&str>,
    ) -> Result<(String, String), ApiError> {
        if let Some(p) = provider_override.map(str::trim).filter(|s| !s.is_empty()) {
            // Try matching by provider ID first, then by name, then by legacy kind.
            let mut matched = self.registry.config.get_provider(p).await.ok();
            if matched.is_none()
                && let Ok(all) = self.registry.config.list_providers().await
            {
                matched = all
                    .into_iter()
                    .find(|rec| rec.name.eq_ignore_ascii_case(p) || rec.kind.as_str() == p);
            }
            if let Some(rec) = matched {
                cfg.provider_id = Some(rec.id.clone());
                cfg.provider = rec.kind.as_str().to_string();
                if model_override
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .is_none()
                    && !rec.default_model.trim().is_empty()
                {
                    cfg.model = rec.default_model.clone();
                }
            } else {
                cfg.provider_id = None;
                cfg.provider = p.to_string();
            }
        }
        if let Some(m) = model_override.map(str::trim).filter(|s| !s.is_empty()) {
            cfg.model = m.to_string();
        }
        Ok((cfg.provider.clone(), cfg.model.clone()))
    }

    /// Edits a user message at `seq` in place by creating a sibling branch from `messages[..seq]`,
    /// hiding the previous active branch, and immediately sending the edited user message.
    pub async fn edit_message(
        &self,
        id: &str,
        seq: usize,
        req: EditMessageRequest,
    ) -> Result<String, ApiError> {
        self.reject_acp(id, "editing a message").await?;
        let is_active = self.active.lock().await.contains_key(id);
        if is_active {
            if req.cancel_active.unwrap_or(true) {
                let _ = self.cancel(id).await;
            } else {
                return Err(ApiError::Conflict(
                    "session is currently running; cancel first or set cancel_active=true".into(),
                ));
            }
        }

        let src = self.store.load_state(id).await?;
        let all_msgs = src.state.messages();
        let Some(target_msg) = all_msgs.get(seq) else {
            return Err(ApiError::BadRequest(format!(
                "message seq {seq} out of range (count {})",
                all_msgs.len()
            )));
        };
        if target_msg.role != oort_llm::Role::User {
            return Err(ApiError::BadRequest(format!(
                "message seq {seq} is not a user message"
            )));
        }
        if seq > 0 && !oort_agent::compact::is_turn_boundary(all_msgs, seq) {
            return Err(ApiError::BadRequest(
                "cannot edit in the middle of a tool call".into(),
            ));
        }
        let has_content = !req.content.trim().is_empty()
            || !req.attachment_ids.is_empty()
            || !req.invoked_skills.is_empty()
            || !req.mentioned_files.is_empty();
        if !has_content {
            return Err(ApiError::BadRequest(
                "edited message content cannot be empty".into(),
            ));
        }

        let root_id = src
            .meta
            .lineage
            .branch_root_id
            .clone()
            .unwrap_or_else(|| id.to_string());
        if src.meta.lineage.branch_root_id.is_none() {
            self.store.set_branch_root(id, &root_id).await?;
        }

        let messages = all_msgs[..seq].to_vec();
        let checkpoints: Vec<_> = src
            .state
            .checkpoints()
            .iter()
            .filter(|cp| cp.up_to_index <= seq)
            .cloned()
            .collect();
        let turn = messages
            .iter()
            .filter(|m| m.role == oort_llm::Role::Assistant)
            .count() as u32;

        let forked_state = AgentState::from_parts(oort_agent::StateParts {
            system_prompt: src.state.system_prompt().to_string(),
            tool_snapshot: src.state.tool_snapshot().map(|t| t.to_vec()),
            messages,
            checkpoints,
            phase: oort_agent::Phase::Idle,
            pending_steers: std::collections::VecDeque::new(),
            compaction_requested: false,
            turn,
            usage: oort_agent::UsageLedger::default(),
            loaded_skills: std::collections::BTreeSet::new(),
        })
        .map_err(|e| ApiError::BadRequest(format!("invalid edit fork point: {e}")))?;

        let mut cfg = session_settings(&src.meta)?;
        let (provider, model) = self
            .resolve_branch_overrides(&mut cfg, req.provider.as_deref(), req.model.as_deref())
            .await?;

        let mut lineage = src.meta.lineage.clone();
        lineage.parent_session_id = None;
        lineage.parent_tool_call_id = None;
        lineage.depth = 0;
        lineage.forked_from = Some(id.to_string());
        lineage.branch_root_id = Some(root_id.clone());
        lineage.fork_point_seq = Some(seq as u64);

        let new_meta = NewSession {
            id: None,
            title: src.meta.title.clone(),
            title_source: src.meta.title_source,
            provider,
            model,
            config: serde_json::to_value(&cfg)
                .map_err(|e| ApiError::Internal(format!("serialize session config: {e}")))?,
            approval_policy: src.meta.approval_policy,
            lineage,
            reasoning_effort: src.meta.reasoning_effort,
            enabled_server_tools: src.meta.enabled_server_tools.clone(),
        };

        let new_id = self.store.create_session(new_meta, &forked_state).await?;
        self.store.switch_active_branch(&root_id, &new_id).await?;

        self.input(
            &new_id,
            InputRequest::Steer {
                text: req.content,
                attachment_ids: req.attachment_ids,
                invoked_skills: req.invoked_skills,
                mentioned_files: req.mentioned_files,
            },
        )
        .await?;
        Ok(new_id)
    }

    /// Regenerates an assistant turn at `seq` (optionally with a different provider/model/effort),
    /// creating a sibling branch from the preceding user message and starting a fresh response.
    pub async fn regenerate_message(
        &self,
        id: &str,
        seq: usize,
        req: RegenerateMessageRequest,
    ) -> Result<String, ApiError> {
        self.reject_acp(id, "regenerating a message").await?;
        let is_active = self.active.lock().await.contains_key(id);
        if is_active {
            if req.cancel_active.unwrap_or(true) {
                let _ = self.cancel(id).await;
            } else {
                return Err(ApiError::Conflict(
                    "session is currently running; cancel first or set cancel_active=true".into(),
                ));
            }
        }

        let src = self.store.load_state(id).await?;
        let all_msgs = src.state.messages();
        let Some(target_msg) = all_msgs.get(seq) else {
            return Err(ApiError::BadRequest(format!(
                "message seq {seq} out of range (count {})",
                all_msgs.len()
            )));
        };
        if target_msg.role == oort_llm::Role::User {
            return Err(ApiError::BadRequest(format!(
                "message seq {seq} is a user message; specify an assistant message to regenerate"
            )));
        }

        // Find the user message immediately preceding this assistant turn.
        let user_seq = (0..seq)
            .rev()
            .find(|&i| all_msgs[i].role == oort_llm::Role::User)
            .ok_or_else(|| {
                ApiError::BadRequest("no preceding user message found to regenerate from".into())
            })?;
        let cut = user_seq + 1;

        let root_id = src
            .meta
            .lineage
            .branch_root_id
            .clone()
            .unwrap_or_else(|| id.to_string());
        if src.meta.lineage.branch_root_id.is_none() {
            self.store.set_branch_root(id, &root_id).await?;
        }

        let messages = all_msgs[..cut].to_vec();
        let checkpoints: Vec<_> = src
            .state
            .checkpoints()
            .iter()
            .filter(|cp| cp.up_to_index <= cut)
            .cloned()
            .collect();
        let turn = messages
            .iter()
            .filter(|m| m.role == oort_llm::Role::Assistant)
            .count() as u32;

        // Phase::Ready causes the engine to immediately generate an assistant reply for messages[user_seq].
        let forked_state = AgentState::from_parts(oort_agent::StateParts {
            system_prompt: src.state.system_prompt().to_string(),
            tool_snapshot: src.state.tool_snapshot().map(|t| t.to_vec()),
            messages,
            checkpoints,
            phase: oort_agent::Phase::Ready,
            pending_steers: std::collections::VecDeque::new(),
            compaction_requested: false,
            turn,
            usage: oort_agent::UsageLedger::default(),
            loaded_skills: std::collections::BTreeSet::new(),
        })
        .map_err(|e| ApiError::BadRequest(format!("invalid regenerate point: {e}")))?;

        let mut cfg = session_settings(&src.meta)?;
        let (provider, model) = self
            .resolve_branch_overrides(&mut cfg, req.provider.as_deref(), req.model.as_deref())
            .await?;

        let mut lineage = src.meta.lineage.clone();
        lineage.parent_session_id = None;
        lineage.parent_tool_call_id = None;
        lineage.depth = 0;
        lineage.forked_from = Some(id.to_string());
        lineage.branch_root_id = Some(root_id.clone());
        lineage.fork_point_seq = Some(cut as u64);

        let new_meta = NewSession {
            id: None,
            title: src.meta.title.clone(),
            title_source: src.meta.title_source,
            provider,
            model,
            config: serde_json::to_value(&cfg)
                .map_err(|e| ApiError::Internal(format!("serialize session config: {e}")))?,
            approval_policy: src.meta.approval_policy,
            lineage,
            reasoning_effort: req.thinking_effort.unwrap_or(src.meta.reasoning_effort),
            enabled_server_tools: src.meta.enabled_server_tools.clone(),
        };

        let new_id = self.store.create_session(new_meta, &forked_state).await?;
        self.store.switch_active_branch(&root_id, &new_id).await?;
        self.ensure_active(&new_id).await?;
        Ok(new_id)
    }

    /// Returns all branch divergence points along `id`'s visible history (including nested branches).
    pub async fn branches(&self, id: &str) -> Result<SessionBranchesResponse, ApiError> {
        let stored = self.store.load_state(id).await?;
        let root_id = stored
            .meta
            .lineage
            .branch_root_id
            .clone()
            .unwrap_or_else(|| id.to_string());
        let group = self.store.list_branch_group(&root_id).await?;
        if group.len() <= 1 {
            return Ok(SessionBranchesResponse {
                branch_root_id: root_id,
                active_session_id: id.to_string(),
                total_branches: group.len().max(1),
                branch_points: Vec::new(),
            });
        }

        let by_id: std::collections::HashMap<&str, &oort_agent::SessionMeta> =
            group.iter().map(|m| (m.id.as_str(), m)).collect();

        // Build ancestor chain from root down to `id`.
        let mut chain: Vec<&str> = Vec::new();
        let mut cur = Some(id);
        let mut seen = std::collections::HashSet::new();
        while let Some(cid) = cur {
            if !seen.insert(cid) {
                break;
            }
            if let Some(meta) = by_id.get(cid) {
                chain.push(meta.id.as_str());
                cur = meta
                    .lineage
                    .forked_from
                    .as_deref()
                    .filter(|p| by_id.contains_key(p));
            } else {
                break;
            }
        }
        chain.reverse();

        // Map each forked session to its canonical parent at `fork_point_seq`:
        // walk `forked_from` until finding an ancestor whose `fork_point_seq < seq` (or None).
        let mut grouped: BTreeMap<(&str, usize), Vec<&oort_agent::SessionMeta>> = BTreeMap::new();
        for s in &group {
            let Some(seq_u64) = s.lineage.fork_point_seq else {
                continue;
            };
            let seq = seq_u64 as usize;
            let mut parent = s.lineage.forked_from.as_deref();
            let mut visited = std::collections::HashSet::new();
            let mut canonical: Option<&str> = None;
            while let Some(pid) = parent {
                if !visited.insert(pid) {
                    break;
                }
                let Some(pmeta) = by_id.get(pid) else {
                    break;
                };
                if pmeta
                    .lineage
                    .fork_point_seq
                    .is_none_or(|ps| (ps as usize) < seq)
                {
                    canonical = Some(pmeta.id.as_str());
                    break;
                }
                parent = pmeta.lineage.forked_from.as_deref();
            }
            if let Some(canon_id) = canonical {
                grouped.entry((canon_id, seq)).or_default().push(s);
            }
        }

        let chain_pos: std::collections::HashMap<&str, usize> = chain
            .iter()
            .enumerate()
            .map(|(idx, sid)| (*sid, idx))
            .collect();

        let mut branch_points = Vec::new();
        for (i, &node_id) in chain.iter().enumerate() {
            let next_fork_seq = chain
                .get(i + 1)
                .and_then(|nid| by_id.get(nid))
                .and_then(|m| m.lineage.fork_point_seq)
                .map(|s| s as usize);

            for (&(canon_id, seq), children) in &grouped {
                if canon_id != node_id {
                    continue;
                }
                if let Some(limit_seq) = next_fork_seq
                    && seq > limit_seq
                {
                    continue;
                }
                let Some(base_meta) = by_id.get(node_id) else {
                    continue;
                };
                let mut options: Vec<&oort_agent::SessionMeta> =
                    Vec::with_capacity(children.len() + 1);
                if (base_meta.message_count as usize) > seq {
                    options.push(base_meta);
                }
                let mut sorted_children = children.clone();
                sorted_children.sort_by(|a, b| {
                    a.created_at
                        .cmp(&b.created_at)
                        .then_with(|| a.id.cmp(&b.id))
                });
                options.extend(sorted_children);
                if options.len() < 2 {
                    continue;
                }

                // Active option is the deepest member of `chain` present in `options`.
                let active_index = options
                    .iter()
                    .enumerate()
                    .filter_map(|(idx, opt)| chain_pos.get(opt.id.as_str()).map(|&pos| (pos, idx)))
                    .max_by_key(|(pos, _)| *pos)
                    .map(|(_, idx)| idx)
                    .unwrap_or(0);

                branch_points.push(BranchPoint {
                    fork_point_seq: seq,
                    active_index,
                    branches: options
                        .into_iter()
                        .map(|m| BranchEntry {
                            session_id: m.id.clone(),
                            model: m.model.clone(),
                            provider: m.provider.clone(),
                            created_at: m.created_at,
                        })
                        .collect(),
                });
            }
        }
        branch_points.sort_by_key(|bp| bp.fork_point_seq);

        Ok(SessionBranchesResponse {
            branch_root_id: root_id,
            active_session_id: id.to_string(),
            total_branches: group.len(),
            branch_points,
        })
    }

    /// Switches the active visible branch within `id`'s branch group to `target_session_id`.
    pub async fn switch_branch(
        &self,
        id: &str,
        target_session_id: &str,
    ) -> Result<SessionDetail, ApiError> {
        let src = self.store.load_state(id).await?;
        let root_id = src
            .meta
            .lineage
            .branch_root_id
            .clone()
            .unwrap_or_else(|| id.to_string());
        self.store
            .switch_active_branch(&root_id, target_session_id)
            .await?;
        self.detail(target_session_id).await
    }

    /// Snapshot from the store (committed after every step, so it is always consistent).
    pub async fn detail(&self, id: &str) -> Result<SessionDetail, ApiError> {
        self.detail_window(id, None, None).await
    }

    /// `tail`: only the latest messages (at least that many, from a turn boundary). `since`
    /// widens the window so that it also covers everything from that seq on.
    pub async fn detail_window(
        &self,
        id: &str,
        tail: Option<usize>,
        since: Option<usize>,
    ) -> Result<SessionDetail, ApiError> {
        let stored = self.store.load_state(id).await?;
        let calls = self.store.list_llm_calls(id).await?;
        let cfg = session_settings(&stored.meta)?;
        let active = self.active.lock().await.contains_key(id);
        let root = stored.meta.lineage.workspace_root.clone();
        let workspace = self
            .registry
            .workspace_set_for_lineage(&stored.meta.lineage)
            .await;
        let provider_rec = self.registry.provider_record(&cfg).await;
        let effective = stored.meta.reasoning_effort.or(provider_rec
            .as_ref()
            .map(|p| p.defaults.reasoning_effort)
            .unwrap_or_default());
        let provider_vendor = provider_rec.as_ref().map(|p| p.vendor).unwrap_or_default();
        let effective_server_tools = stored
            .meta
            .enabled_server_tools
            .clone()
            .or_else(|| provider_rec.map(|p| p.default_server_tools))
            .unwrap_or_default();
        let breakdown = self.context_breakdown(&stored, &cfg).await?;
        let window_from = tail.map(|tail| {
            let messages = stored.state.messages();
            let start = messages.len().saturating_sub(page_size(tail));
            oort_agent::compact::boundary_at_or_before(
                messages,
                since.map_or(start, |s| start.min(s)),
            )
        });
        let mut detail = SessionDetail::build(
            stored.meta,
            active,
            cfg,
            &stored.state,
            &stored.message_usage,
            &calls,
            window_from,
        );
        detail.context_breakdown = Some(breakdown);
        detail.last_error = self.errors.lock().await.get(id).cloned();
        detail.effective_reasoning_effort = effective;
        detail.provider_vendor = provider_vendor;
        detail.effective_server_tools = effective_server_tools;
        // What each approval card shows: a diff, the command, the settings, …
        let ctx = self.registry.builtin_context_with_workspace(
            root.map(Into::into),
            workspace,
            None,
            None,
        );
        for p in &mut detail.pending_approvals {
            p.preview = oort_tools::preview(&p.call.name, &p.call.arguments, &ctx).await;
        }
        detail.acp = self.acp_view(id).await;
        // The context bar of an ACP chat shows what the agent reports (`usage_update`).
        if let Some(u) = detail.acp.as_ref().and_then(|a| a.get("usage"))
            && let (Some(used), Some(size)) = (
                u.get("used").and_then(serde_json::Value::as_u64),
                u.get("size").and_then(serde_json::Value::as_u64),
            )
            && size > 0
        {
            detail.context.tokens = Some(used);
            detail.context.max_tokens = size;
            // The agent manages its own context; Oort never compacts it.
            detail.context.compaction_threshold = size;
        }
        if detail.acp.is_some() {
            for p in &mut detail.pending_approvals {
                p.preview = self.acp.preview(id, &p.call.id);
            }
        }
        Ok(detail)
    }

    /// Up to about `limit` messages ending before `before_seq`, starting at a turn boundary so
    /// that a tool call and its result are always in the same page.
    pub async fn messages(
        &self,
        id: &str,
        before_seq: Option<usize>,
        limit: usize,
    ) -> Result<MessagePage, ApiError> {
        let stored = self.store.load_state(id).await?;
        let calls = self.store.list_llm_calls(id).await?;
        let policy = session_settings(&stored.meta)?.policy();
        let messages = stored.state.messages();
        let end = before_seq.map_or(messages.len(), |b| b.min(messages.len()));
        let start = oort_agent::compact::boundary_at_or_before(
            messages,
            end.saturating_sub(page_size(limit)),
        );
        let (per_turn, _) =
            call_usage(&policy, messages, &stored.message_usage, &calls, start..end);
        Ok(MessagePage {
            messages: raw_messages(messages, &stored.message_usage, &calls, start, end),
            per_turn,
            window: HistoryWindow::new(start, messages.len()),
        })
    }

    /// The request of the latest billed call, or (before one, and right after compaction) the
    /// request the next call would start from.
    async fn context_breakdown(
        &self,
        stored: &StoredSession,
        cfg: &SessionConfig,
    ) -> Result<ContextBreakdown, ApiError> {
        let state = &stored.state;
        let policy = cfg.policy();
        let checkpoint = state.latest_checkpoint();
        let from = checkpoint.map_or(0, |c| c.up_to_index);
        // A call with provider-executed server tools bills cumulative input tokens across its
        // internal tool loop rather than one context window, so skip it as a calibration point.
        let billed: Vec<_> = stored
            .message_usage
            .iter()
            .enumerate()
            .filter(|(seq, _)| {
                !state
                    .messages()
                    .get(*seq)
                    .is_some_and(oort_agent::state::has_server_tool_use)
            })
            .filter_map(|(seq, u)| Some((seq, policy.context_tokens(u.as_ref()?))))
            .collect();
        // `last_context_usage()` is `None` right after compaction or when the latest assistant
        // turn executed server tools; in both cases estimate the next request instead of scaling
        // against an older or cumulative count.
        let latest = state
            .last_context_usage()
            .and(billed.last().copied())
            .filter(|(seq, _)| (from..=state.messages().len()).contains(seq));
        let previous = match latest {
            Some(_) => billed.iter().rev().nth(1),
            None => billed.last(),
        };
        let end = latest.map_or(state.messages().len(), |(seq, _)| seq);
        let messages: Vec<Message> = checkpoint
            .map(|c| c.summary_message.clone())
            .into_iter()
            .chain(state.messages()[from..end].iter().cloned())
            .collect();

        let mut attachment_bytes = BTreeMap::new();
        for part in messages.iter().flat_map(|m| &m.content) {
            let ContentPart::Document {
                source: DocumentSource::FileId { file_id, .. },
                ..
            } = part
            else {
                continue;
            };
            if let Some(id) = file_id.strip_prefix("oort-attachment:")
                && let Some(a) = self.registry.attachments.get_attachment(id).await?
            {
                attachment_bytes.insert(file_id.clone(), a.size_bytes);
            }
        }
        let mcp: Vec<McpPrefix> = cfg
            .mcp_servers
            .iter()
            .map(|b| McpPrefix {
                name: b.prefix.clone(),
                tool_prefix: exposed_name(&Namespace::Prefix(b.prefix.clone()), ""),
            })
            .collect();
        Ok(ContextBreakdown::compute(BreakdownInput {
            system_prompt: state.system_prompt(),
            tools: state.tool_snapshot().unwrap_or_default(),
            messages: &messages,
            mcp: &mcp,
            attachment_bytes: &attachment_bytes,
            context_window: policy.max_context_tokens,
            compaction_threshold: (policy.max_context_tokens as f64 * policy.trigger_ratio) as u64,
            actual_tokens: latest.map(|(_, tokens)| tokens),
            previous_tokens: previous.map(|&(_, tokens)| tokens),
            updated_at: stored.meta.updated_at,
        }))
    }

    /// A cached tool output, if session `id` may read it.
    pub async fn tool_output(
        &self,
        id: &str,
        output_id: &str,
    ) -> Result<crate::api::ToolOutputView, ApiError> {
        let store = &self.registry.output_blobs;
        let missing = || ApiError::NotFound(format!("tool output {output_id}"));
        let blob = store
            .get_tool_output_blob(output_id)
            .await?
            .ok_or_else(missing)?;
        if !store.can_access_blob(id, &blob.session_id).await? {
            return Err(missing());
        }
        Ok(crate::api::ToolOutputView {
            id: blob.id,
            tool_name: blob.tool_name,
            content: blob.content,
            total_chars: blob.total_chars,
            total_lines: blob.total_lines,
        })
    }

    /// Returns the session's `workspace_root` (validating that the session exists).
    pub async fn workspace_root(&self, id: &str) -> Result<Option<String>, ApiError> {
        let stored = self.store.load_state(id).await?;
        Ok(stored.meta.lineage.workspace_root)
    }

    /// Resolves the named roots (local and SSH) of a session's [`Lineage`].
    pub async fn local_roots_for_lineage(
        &self,
        lineage: &Lineage,
    ) -> Vec<crate::mentions::NamedLocalRoot> {
        self.registry.named_roots_for_lineage(lineage).await
    }

    /// Returns the session's local named workspace roots (validating that the session exists).
    pub async fn session_local_roots(
        &self,
        id: &str,
    ) -> Result<Vec<crate::mentions::NamedLocalRoot>, ApiError> {
        let stored = self.store.load_state(id).await?;
        Ok(self.local_roots_for_lineage(&stored.meta.lineage).await)
    }

    /// Lists files inside the session's workspace roots and cached MCP resources for `@` autocomplete.
    pub async fn list_workspace_files(
        &self,
        id: &str,
        query: &str,
        limit: usize,
    ) -> Result<Vec<crate::mentions::WorkspaceFileEntry>, ApiError> {
        let stored = self.store.load_state(id).await?;
        let mut roots = self.local_roots_for_lineage(&stored.meta.lineage).await;
        // A single root keeps unprefixed paths.
        if roots.len() == 1 {
            roots[0].alias.clear();
        }
        let (remote, local): (Vec<_>, Vec<_>) = roots.into_iter().partition(|r| r.ssh.is_some());
        let mut out = if !local.is_empty() {
            let q = query.to_string();
            tokio::task::spawn_blocking(move || {
                crate::mentions::list_multi_root_files(&local, &q, limit)
            })
            .await
            .map_err(|e| ApiError::Internal(e.to_string()))??
        } else {
            Vec::new()
        };
        if !remote.is_empty() {
            let lists = futures_util::future::join_all(
                remote
                    .iter()
                    .map(|r| crate::mentions::list_remote_root_files(r, query, limit)),
            )
            .await;
            out.extend(lists.into_iter().flatten());
            crate::mentions::sort_matches(&mut out, query);
            out.truncate(limit.clamp(1, 100));
        }
        let cfg = session_settings(&stored.meta).ok();
        let bound_ids: Vec<String> = cfg
            .as_ref()
            .map(|c| c.mcp_servers.iter().map(|b| b.id.clone()).collect())
            .unwrap_or_default();
        let mcp_entries = crate::mentions::list_mcp_resource_entries(
            &self.registry,
            if bound_ids.is_empty() {
                None
            } else {
                Some(&bound_ids)
            },
            query,
            limit,
        )
        .await;
        out.extend(mcp_entries);
        Ok(out)
    }

    /// Subagent sessions spawned by `id`.
    pub async fn children(&self, id: &str) -> Result<Vec<SessionSummary>, ApiError> {
        self.store.load_state(id).await?;
        let active = self.active.lock().await;
        let errors = self.errors.lock().await;
        Ok(self
            .store
            .list_children(id)
            .await?
            .into_iter()
            .map(|meta| SessionSummary {
                active: active.contains_key(&meta.id),
                failed: errors.contains_key(&meta.id),
                meta,
            })
            .collect())
    }

    pub async fn input(&self, id: &str, input: InputRequest) -> Result<(), ApiError> {
        self.retries.lock().await.remove(id);
        let input = match input {
            InputRequest::Steer {
                text,
                attachment_ids,
                invoked_skills,
                mentioned_files,
            } => match self
                .user_input(id, text, attachment_ids, invoked_skills, mentioned_files)
                .await?
            {
                Prepared::Compact => LoopInput::Compact,
                Prepared::Message(m) => LoopInput::Steer(m),
                Prepared::Deferred => return Ok(()),
            },
            InputRequest::Interrupt {
                text,
                attachment_ids,
                invoked_skills,
                mentioned_files,
            } => match self
                .user_input(id, text, attachment_ids, invoked_skills, mentioned_files)
                .await?
            {
                Prepared::Compact => LoopInput::Compact,
                Prepared::Message(m) => LoopInput::Interrupt(m),
                Prepared::Deferred => return Ok(()),
            },
            InputRequest::Approval { call_id, decision } => {
                LoopInput::Approval { call_id, decision }
            }
            InputRequest::Compact => LoopInput::Compact,
        };
        let inbox = self.ensure_active(id).await?;
        inbox
            .send(input)
            .await
            .map_err(|_| ApiError::Conflict("session loop is not running".into()))
    }

    /// Renames and/or switches the approval policy (applies to a running loop immediately).
    pub async fn patch(&self, id: &str, req: PatchSessionRequest) -> Result<(), ApiError> {
        if let Some(title) = &req.title {
            self.store.set_title(id, title.trim()).await?;
            if let Some(a) = self.active.lock().await.get(id) {
                a.title_wanted.store(false, Ordering::Relaxed);
            }
        }
        if let Some(mode) = &req.acp_mode {
            self.set_acp_mode(id, mode).await?;
        }
        if let Some(config) = &req.acp_config {
            for (config_id, value) in config {
                self.set_acp_config(id, config_id, value).await?;
            }
        }
        if let Some(policy) = req.approval_policy {
            self.store.set_approval_policy(id, policy).await?;
            if let Some(a) = self.active.lock().await.get(id) {
                a.approval.set(policy);
            }
        }
        if let Some(model) = &req.model {
            let model = model.trim();
            if model.is_empty() || model.len() > 200 || model.chars().any(char::is_control) {
                return Err(ApiError::BadRequest("`model` must be a model id".into()));
            }
            let meta = self.store.load_state(id).await?.meta;
            if meta.lineage.parent_session_id.is_some() {
                return Err(ApiError::Conflict(
                    "subagent sessions keep their model".into(),
                ));
            }
            self.store.set_model(id, model).await?;
            if let Some(a) = self.active.lock().await.get(id) {
                *a.model.write().unwrap_or_else(|e| e.into_inner()) = model.to_string();
            }
        }
        if let Some(effort) = req.reasoning_effort {
            self.store.set_reasoning_effort(id, effort).await?;
            let cfg = session_settings(&self.store.load_state(id).await?.meta)?;
            let fallback = self.registry.provider_defaults(&cfg).await.reasoning_effort;
            if let Some(a) = self.active.lock().await.get(id) {
                *a.thinking.write().unwrap_or_else(|e| e.into_inner()) =
                    effort.or(fallback).thinking();
            }
        }
        if let Some(server_tools) = &req.enabled_server_tools {
            self.store.set_server_tools(id, Some(server_tools)).await?;
            if let Some(a) = self.active.lock().await.get(id) {
                *a.server_tools.write().unwrap_or_else(|e| e.into_inner()) =
                    Some(server_tools.clone());
            }
        }
        if req.pinned.is_some() || req.archived.is_some() {
            self.store
                .set_organization(id, req.pinned, req.archived)
                .await?;
        }
        if req.workspace_root.is_some() || req.workspace_ssh_host_id.is_some() {
            let lineage = self.store.load_state(id).await?.meta.lineage;
            let host = match &req.workspace_ssh_host_id {
                Some(h) => Some(h.trim().to_string()).filter(|h| !h.is_empty()),
                None => lineage.workspace_ssh_host_id.clone(),
            };
            let root = req
                .workspace_root
                .clone()
                .or_else(|| lineage.workspace_root.clone())
                .unwrap_or_default();
            let trimmed = root.trim();
            let normalized = match (&host, trimmed.is_empty()) {
                (_, true) => None,
                (Some(h), false) => {
                    self.registry.ssh_target(h).await?;
                    Some(remote_workspace_path(trimmed)?)
                }
                (None, false) => Some(canonical_workspace(trimmed)?),
            };
            self.store
                .set_workspace_root(id, normalized.as_deref())
                .await?;
            self.registry
                .ssh_hosts
                .set_session_ssh_host(id, normalized.as_ref().and(host.as_deref()))
                .await?;
            // MCP `roots/list` only ever carries local directories.
            self.registry
                .pool
                .set_workspace_root(normalized.as_deref().filter(|_| host.is_none()))
                .await;
        }
        let meta = self.store.load_state(id).await?.meta;
        self.hub(id).await.publish(|seq| Envelope::SessionUpdated {
            seq,
            title: meta.title,
            approval_policy: meta.approval_policy,
            reasoning_effort: meta.reasoning_effort,
            model: meta.model,
        });
        Ok(())
    }

    /// The client and model of a side ask: the session's current model, without touching the
    /// session.
    pub async fn side_ask_model(
        &self,
        id: &str,
    ) -> Result<(Arc<dyn oort_agent::ModelClient>, String), ApiError> {
        self.reject_acp(id, "a side question").await?;
        let stored = self.store.load_state(id).await?;
        let cfg = session_settings(&stored.meta)?;
        let model = self.registry.side_ask_model(&cfg, id).await?;
        Ok((model, cfg.model))
    }

    /// Names the session again on request. A rename made while the model is working wins.
    pub async fn regenerate_title(&self, id: &str) -> Result<(), ApiError> {
        self.reject_acp(id, "title generation").await?;
        let stored = self.store.load_state(id).await?;
        if stored.meta.lineage.parent_session_id.is_some() {
            return Err(ApiError::Conflict(
                "subagent sessions are not renamed".into(),
            ));
        }
        let (user, assistant) = title::opening(&stored.state)
            .ok_or_else(|| ApiError::BadRequest("the conversation is still empty".into()))?;
        let cfg = session_settings(&stored.meta)?;
        let new = match self.registry.title_model(&cfg, id).await? {
            Some(model) => title::generate(model.as_ref(), &cfg.model, &user, &assistant).await,
            None => title::fallback(&user),
        }
        .ok_or_else(|| ApiError::BadGateway("no title could be generated".into()))?;
        let meta = stored.meta;
        if self
            .store
            .replace_title(id, &new, &meta.title, meta.title_source)
            .await?
        {
            if let Some(a) = self.active.lock().await.get(id) {
                a.title_wanted.store(false, Ordering::Relaxed);
            }
            title::publish(&*self.hub(id).await, id, &new);
        }
        Ok(())
    }

    /// Stops the loops of `ids` (none may be mid-turn) and waits for them to exit, so that
    /// their tools are rebuilt with the session's current roots on the next message (#106).
    pub async fn stop_idle_loops(&self, ids: &[String]) -> Result<(), ApiError> {
        for id in ids {
            let meta = self.store.load_state(id).await?.meta;
            if matches!(
                meta.status,
                SessionStatus::Running | SessionStatus::NeedsApproval
            ) && self.active.lock().await.contains_key(id)
            {
                return Err(ApiError::Conflict(
                    "a session using this worktree is still working; stop it first".into(),
                ));
            }
        }
        for id in ids {
            let finished = self.active.lock().await.get(id).map(|a| {
                a.cancel.cancel();
                a.finished.clone()
            });
            if let Some(f) = finished
                && tokio::time::timeout(Duration::from_secs(5), f.cancelled())
                    .await
                    .is_err()
            {
                return Err(ApiError::Conflict(
                    "session loop did not stop in time; try again".into(),
                ));
            }
            self.registry.stop_session_bg_tasks(id);
            self.terminals.close_session(id);
        }
        Ok(())
    }

    /// The session's lineage (validating that it exists).
    pub async fn lineage(&self, id: &str) -> Result<Lineage, ApiError> {
        Ok(self.store.load_state(id).await?.meta.lineage)
    }

    /// The session's title, if it still exists.
    pub async fn lineage_title(&self, id: &str) -> Option<String> {
        self.store.load_state(id).await.ok().map(|s| s.meta.title)
    }

    /// Tells the session's clients that its metadata (here: its worktree) changed.
    pub async fn notify_updated(&self, id: &str) {
        if let Ok(stored) = self.store.load_state(id).await {
            let meta = stored.meta;
            self.hub(id).await.publish(|seq| Envelope::SessionUpdated {
                seq,
                title: meta.title,
                approval_policy: meta.approval_policy,
                reasoning_effort: meta.reasoning_effort,
                model: meta.model,
            });
        }
    }

    /// Cancels the loop (waiting for it to exit), then deletes the session and its history.
    /// Its Git worktree (#106) stays on disk, as `orphaned` once no session uses it.
    pub async fn delete(&self, id: &str) -> Result<(), ApiError> {
        let worktree = self.store.load_state(id).await?.meta.lineage.worktree;
        let finished = self.active.lock().await.get(id).map(|a| {
            a.cancel.cancel();
            a.finished.clone()
        });
        if let Some(f) = finished
            && tokio::time::timeout(Duration::from_secs(5), f.cancelled())
                .await
                .is_err()
        {
            return Err(ApiError::Conflict(
                "session loop did not stop in time; try again".into(),
            ));
        }
        self.registry.stop_session_bg_tasks(id);
        self.terminals.close_session(id);
        self.acp.evict(id).await;
        self.store.delete_session(id).await?;
        if let Some(w) = worktree
            && self
                .registry
                .worktrees
                .worktree_sessions(&w.id)
                .await
                .is_ok_and(|ids| ids.is_empty())
        {
            let _ = self
                .registry
                .worktrees
                .set_worktree_status(&w.id, "orphaned")
                .await;
        }
        self.errors.lock().await.remove(id);
        if let Some(hub) = self.hubs.lock().await.remove(id) {
            hub.publish(|seq| Envelope::Deleted { seq });
        }
        Ok(())
    }

    pub async fn export(&self, id: &str) -> Result<SessionExport, ApiError> {
        let stored = self.store.load_state(id).await?;
        let calls = self.store.list_llm_calls(id).await?;
        let cfg = session_settings(&stored.meta)?;
        let provider = match &cfg.provider_id {
            Some(pid) => {
                self.registry
                    .config
                    .get_provider(pid)
                    .await
                    .ok()
                    .map(|p| ProviderSummary {
                        id: p.id,
                        name: p.name,
                        kind: p.kind,
                        base_url: p.base_url,
                    })
            }
            None => None,
        };
        let state = &stored.state;
        Ok(SessionExport {
            format: "oort.session.v1",
            exported_at: crate::now_ms(),
            provider,
            system_prompt: state.system_prompt().to_string(),
            frozen_tools: state.tool_snapshot().map(<[_]>::to_vec).unwrap_or_default(),
            messages: state
                .messages()
                .iter()
                .enumerate()
                .map(|(seq, m)| RawMessage {
                    seq,
                    role: m.role,
                    content: m.content.clone(),
                    usage: stored.message_usage.get(seq).cloned().flatten(),
                    thinking_ms: calls
                        .iter()
                        .find(|c| c.seq == seq)
                        .and_then(|c| c.thinking_ms),
                })
                .collect(),
            compactions: state
                .checkpoints()
                .iter()
                .enumerate()
                .map(|(i, c)| CheckpointView {
                    epoch: i + 1,
                    up_to_seq: c.up_to_index,
                    summary: c.summary_message.clone(),
                })
                .collect(),
            llm_calls: calls,
            phase: state.phase.clone(),
            pending_steers: state.pending_steers.iter().cloned().collect(),
            settings: cfg,
            meta: stored.meta,
        })
    }

    /// Starts the loop again after it exited with an error (e.g. once a rate limit has passed).
    pub async fn retry(&self, id: &str) -> Result<(), ApiError> {
        self.store.load_state(id).await?;
        // An explicit retry also restarts an ACP agent that exited with `auto_restart` off.
        self.acp.allow_restart(id);
        self.retries.lock().await.remove(id);
        self.errors.lock().await.remove(id);
        self.ensure_active(id).await.map(|_| ())
    }

    /// Called by the retry timer: resumes only if the same failure is still waiting for it.
    ///
    /// The boxed `Send` return type is required: `ensure_active` spawns the task that calls this,
    /// which calls `ensure_active` again, and some compilers (stable 1.98 and 1.100 among them)
    /// cannot infer `Send` through that cycle.
    fn auto_retry<'a>(
        &'a self,
        id: &'a str,
        at: i64,
    ) -> Pin<Box<dyn Future<Output = ()> + Send + 'a>> {
        Box::pin(async move {
            {
                let mut errors = self.errors.lock().await;
                match errors.get(id) {
                    Some(e) if e.at == at && e.retry_at.is_some() => {
                        errors.remove(id);
                    }
                    _ => return,
                }
            }
            *self.retries.lock().await.entry(id.to_string()).or_default() += 1;
            if let Err(e) = self.ensure_active(id).await {
                tracing::warn!(session = %id, error = %e, "automatic retry could not start");
            }
        })
    }

    pub async fn cancel(&self, id: &str) -> Result<bool, ApiError> {
        if let Some(e) = self.errors.lock().await.get_mut(id) {
            e.retry_at = None;
        }
        for t in self.skill_runs.lock().await.remove(id).unwrap_or_default() {
            t.cancel();
        }
        Ok(match self.active.lock().await.get(id) {
            Some(a) => {
                a.cancel.cancel();
                true
            }
            None => false,
        })
    }

    /// Subscribes to a session's events (resuming after `last_event_id` = `{boot}:{seq}` when
    /// possible) and resumes the loop if the session has pending work.
    pub async fn subscribe(
        &self,
        id: &str,
        last_event_id: Option<&str>,
    ) -> Result<EventStream, ApiError> {
        let stored = self.store.load_state(id).await?;
        let after = last_event_id
            .and_then(|v| v.split_once(':'))
            .filter(|(boot, _)| *boot == self.boot)
            .and_then(|(_, seq)| seq.parse::<u64>().ok());
        let sub = self.hub(id).await.subscribe(after);
        // A loop that failed (quota, network, …) waits for an explicit retry or new input instead
        // of being resumed by every reconnect.
        if stored.meta.status == SessionStatus::Running {
            self.activate(id, true).await?;
        }
        let active = self.active.lock().await.contains_key(id);
        Ok(EventStream {
            hello: Envelope::Hello {
                seq: sub.seq,
                boot: self.boot.clone(),
                resumed: sub.replay.is_some(),
                status: stored.meta.status,
                active,
                live: sub.live,
            },
            replay: sub.replay.unwrap_or_default(),
            rx: sub.rx,
        })
    }

    /// Cancels every loop (their state is already persisted) and closes MCP connections.
    pub async fn shutdown(&self) {
        self.closing.cancel();
        self.terminals.close_all();
        for t in std::mem::take(&mut *self.skill_runs.lock().await)
            .into_values()
            .flatten()
        {
            t.cancel();
        }
        for a in self.active.lock().await.values() {
            a.cancel.cancel();
        }
        self.acp.close_all().await;
        self.registry.close().await;
    }

    /// Resolves once [`SessionManager::shutdown`] has started.
    pub fn closing(&self) -> CancellationToken {
        self.closing.clone()
    }

    async fn hub(&self, id: &str) -> Arc<Hub> {
        self.hubs
            .lock()
            .await
            .entry(id.to_string())
            .or_insert_with(|| Arc::new(Hub::new()))
            .clone()
    }

    /// Returns the inbox of the session's loop, loading and spawning it if needed.
    async fn ensure_active(&self, id: &str) -> Result<mpsc::Sender<LoopInput>, ApiError> {
        self.activate(id, false)
            .await
            .map(|inbox| inbox.expect("activation without resume always yields an inbox"))
    }

    /// [`Self::ensure_active`]; with `resume`, a session whose loop failed is left alone (it
    /// waits for an explicit retry or new input) and `None` comes back. The failure is checked
    /// under the active-map lock, which the finishing loop also holds while recording it.
    async fn activate(
        &self,
        id: &str,
        resume: bool,
    ) -> Result<Option<mpsc::Sender<LoopInput>>, ApiError> {
        let mut active = self.active.lock().await;
        if let Some(a) = active.get(id) {
            return Ok(Some(a.inbox.clone()));
        }
        if resume && self.errors.lock().await.contains_key(id) {
            return Ok(None);
        }
        let stored = self.store.load_state(id).await?;
        if stored.meta.status == SessionStatus::Halted {
            return Err(ApiError::Conflict("session is halted".into()));
        }
        if self.acp_binding(id).await.is_acp() {
            return self.spawn_acp(id, stored, &mut active).await.map(Some);
        }
        let cfg = session_settings(&stored.meta)?;
        let hub = self.hub(id).await;
        let cancel = CancellationToken::new();
        let approval = ApprovalHandle::new(stored.meta.approval_policy);
        let provider_rec = self.registry.provider_record(&cfg).await;
        let effort = stored.meta.reasoning_effort.or(provider_rec
            .as_ref()
            .map(|p| p.defaults.reasoning_effort)
            .unwrap_or_default());
        let thinking: oort_agent::LiveThinking =
            Arc::new(std::sync::RwLock::new(effort.thinking()));
        let live_model: oort_agent::LiveModel = Arc::new(std::sync::RwLock::new(cfg.model.clone()));
        let native_title = provider_rec
            .as_ref()
            .is_some_and(|p| p.vendor == Vendor::Deepseek);
        let effective_st = stored
            .meta
            .enabled_server_tools
            .clone()
            .or_else(|| provider_rec.map(|p| p.default_server_tools));
        let live_server_tools: oort_agent::LiveServerTools =
            Arc::new(std::sync::RwLock::new(effective_st));
        // Subagent sessions keep the title their parent gave them.
        let title_wanted = TitleHook::wanted_flag(
            stored.meta.title_source == TitleSource::Default
                && stored.meta.lineage.parent_session_id.is_none(),
        );
        let title_hook = if title_wanted.load(Ordering::Relaxed) {
            Some(TitleHook {
                store: Arc::clone(&self.store),
                hub: Arc::clone(&hub),
                session_id: id.to_string(),
                native: native_title,
                wanted: Arc::clone(&title_wanted),
                model: self.registry.title_model(&cfg, id).await?,
                model_id: Arc::clone(&live_model),
                in_flight: Arc::clone(&self.titling),
            })
        } else {
            None
        };
        let (ev_tx, mut ev_rx) = mpsc::channel(1024);
        let agent = self
            .registry
            .build_agent(
                &cfg,
                &stored.meta.lineage,
                id,
                &stored.state,
                Arc::clone(&self.store),
                approval.clone(),
                ev_tx,
                cancel.clone(),
                Arc::clone(&thinking),
                Some(Arc::clone(&live_model)),
                Some(Arc::clone(&live_server_tools)),
                title_hook,
            )
            .await?;
        let (in_tx, in_rx) = mpsc::channel(64);
        let generation = self.generation.fetch_add(1, Ordering::Relaxed);
        let finished = CancellationToken::new();

        let fwd_hub = Arc::clone(&hub);
        let forwarder = tokio::spawn(async move {
            while let Some(event) = ev_rx.recv().await {
                // Widgets are announced as soon as the assistant message declaring them is
                // committed (the history keeps them; this is a convenience for live clients).
                let widgets: Vec<(String, serde_json::Value)> = match &event {
                    AgentEvent::AssistantMessage { message } => message
                        .content
                        .iter()
                        .filter_map(|p| match p {
                            ContentPart::ToolCall(c) if c.name == RENDER_WIDGET => {
                                Some((c.id.clone(), c.arguments.clone()))
                            }
                            _ => None,
                        })
                        .collect(),
                    _ => vec![],
                };
                fwd_hub.publish(|seq| Envelope::Agent { seq, event });
                for (call_id, widget) in widgets {
                    fwd_hub.publish(|seq| Envelope::Widget {
                        seq,
                        call_id,
                        widget,
                    });
                }
            }
        });

        let registry = Arc::clone(&self.active);
        let errors = Arc::clone(&self.errors);
        errors.lock().await.remove(id);
        let retries = Arc::clone(&self.retries);
        let auto = self.registry.auto_retry(&cfg).await;
        let me = self.me.clone();
        let closing = self.closing.clone();
        let session_id = id.to_string();
        let store = Arc::clone(&self.store);
        let mut state = stored.state;
        let done = finished.clone();
        tokio::spawn(async move {
            let mut inbox = Inbox::new(in_rx);
            let result = agent.run_loop(&mut state, &mut inbox).await;
            drop(agent); // closes the event channel so the forwarder drains and ends
            let _ = forwarder.await;
            match &result {
                Ok(_) => {
                    retries.lock().await.remove(&session_id);
                }
                Err(oort_agent::AgentError::Cancelled) => {}
                Err(e) => {
                    tracing::warn!(session = %session_id, error = %e, "session loop exited with error");
                    let message = e.to_string();
                    let at = crate::now_ms();
                    let attempt = retries.lock().await.get(&session_id).copied().unwrap_or(0);
                    let delay = (auto.enabled && attempt < auto.max_attempts && is_transient(e))
                        .then(|| retry_delay(&message, attempt));
                    errors.lock().await.insert(
                        session_id.clone(),
                        LoopError {
                            message,
                            at,
                            retry_at: delay.map(|d| at + d.as_millis() as i64),
                            attempt,
                            max_attempts: auto.max_attempts,
                        },
                    );
                    if let Some(delay) = delay {
                        let id = session_id.clone();
                        tokio::spawn(async move {
                            tokio::select! {
                                _ = tokio::time::sleep(delay) => {}
                                _ = closing.cancelled() => return,
                            }
                            if let Some(m) = me.upgrade() {
                                m.auto_retry(&id, at).await;
                            }
                        });
                    }
                }
            }
            let failed = result.is_err();
            hub.publish(|seq| Envelope::LoopExited {
                seq,
                error: result.err().map(|e| e.to_string()),
            });
            let mut reg = registry.lock().await;
            if reg
                .get(&session_id)
                .is_some_and(|a| a.generation == generation)
            {
                reg.remove(&session_id);
            }
            drop(reg);
            // A first turn that failed or was stopped still deserves a readable title; it stays
            // undecided, so a later completed turn can replace it.
            if failed
                && let Some((user, _)) = title::opening(&state)
                && let Some(provisional) = title::fallback(&user)
                && matches!(
                    store.set_provisional_title(&session_id, &provisional).await,
                    Ok(true)
                )
            {
                title::publish(&hub, &session_id, &provisional);
            }
            done.cancel();
        });

        active.insert(
            id.to_string(),
            ActiveSession {
                inbox: in_tx.clone(),
                cancel,
                approval,
                thinking,
                model: live_model,
                server_tools: live_server_tools,
                title_wanted,
                finished,
                generation,
            },
        );
        Ok(Some(in_tx))
    }
}

/// Rate limits, overloads, server errors and dropped connections: worth retrying unchanged.
/// Extends [`oort_llm::Error::is_retryable`] with stream drops and status-less quota errors.
fn is_transient(e: &oort_agent::AgentError) -> bool {
    let oort_agent::AgentError::Llm(err) = e else {
        return false;
    };
    match err {
        oort_llm::Error::Stream(_) => true,
        oort_llm::Error::Api {
            status: None,
            message,
            ..
        } => {
            let m = message.to_ascii_lowercase();
            ["rate limit", "resource_exhausted", "overloaded", "quota"]
                .iter()
                .any(|k| m.contains(k))
        }
        other => other.is_retryable(),
    }
}

/// The provider's hint (`Please retry in 13.09s`, `"retryDelay": "13s"`) plus a second, or an
/// exponential backoff (5s, 10s, 20s, …, at most 2 minutes).
fn retry_delay(message: &str, attempt: u32) -> Duration {
    let hinted = ["retry in ", "retryDelay\": \"", "retryDelay\":\""]
        .iter()
        .find_map(|k| {
            let rest = &message[message.find(k)? + k.len()..];
            let n: String = rest
                .chars()
                .take_while(|c| c.is_ascii_digit() || *c == '.')
                .collect();
            n.parse::<f64>().ok()
        });
    match hinted {
        Some(secs) if secs.is_finite() && secs >= 0.0 => {
            Duration::from_secs_f64(secs.min(600.0) + 1.0)
        }
        _ => Duration::from_secs(5u64.saturating_mul(1 << attempt.min(5)).min(120)),
    }
}

/// What a user's input turns into.
enum Prepared {
    Compact,
    Message(Message),
    Deferred,
}

/// Result of interpreting user input with explicit skills / a leading `/command`.
enum Expanded {
    Compact,
    Text(String),
    /// Handed to a skill subagent; its report is sent to the session when it finishes.
    Deferred,
}

impl SessionManager {
    /// Checks the attachments of a new session's first message (none may be in use yet).
    async fn unsent_attachments(&self, ids: &[String]) -> Result<Vec<Attachment>, ApiError> {
        let mut out = Vec::with_capacity(ids.len());
        for id in ids {
            let found = self.registry.attachments.get_attachment(id).await?;
            match found {
                Some(a) if a.session_id.is_none() => out.push(a),
                _ => return Err(ApiError::BadRequest(format!("unknown attachment {id}"))),
            }
        }
        Ok(out)
    }

    /// One user message from its text, skills and images; binds the images to the session.
    async fn user_input(
        &self,
        id: &str,
        text: String,
        attachment_ids: Vec<String>,
        invoked: Vec<InvokedSkill>,
        mentioned_files: Vec<String>,
    ) -> Result<Prepared, ApiError> {
        check_ids(&attachment_ids)?;
        if text.trim().is_empty()
            && attachment_ids.is_empty()
            && invoked.is_empty()
            && mentioned_files.is_empty()
        {
            return Err(ApiError::BadRequest("the message is empty".into()));
        }
        let stored = self.store.load_state(id).await?;
        let local_roots = self.local_roots_for_lineage(&stored.meta.lineage).await;
        let mention_blocks = crate::mentions::render_mentions_multi_root(
            &local_roots,
            &mentioned_files,
            Some(self.registry.as_ref()),
        )
        .await?;
        let text = if mention_blocks.is_empty() {
            text
        } else if text.trim().is_empty() {
            mention_blocks.join("\n\n")
        } else {
            format!("{}\n\n{text}", mention_blocks.join("\n\n"))
        };
        let expanded = self
            .prepare_user_input(id, &text, &attachment_ids, invoked)
            .await?;
        let text = match expanded {
            Expanded::Compact if attachment_ids.is_empty() => return Ok(Prepared::Compact),
            Expanded::Compact => {
                return Err(ApiError::BadRequest("/compact takes no images".into()));
            }
            Expanded::Deferred => return Ok(Prepared::Deferred),
            Expanded::Text(t) => t,
        };
        let attachments = self
            .registry
            .attachments
            .claim_attachments(id, &attachment_ids)
            .await
            .map_err(|e| match e {
                oort_agent::StoreError::Conflict(m) => ApiError::BadRequest(m),
                other => other.into(),
            })?;
        Ok(Prepared::Message(user_message(&attachments, text)))
    }

    /// Explicit skills (`invoked_skills`, or a leading `/name args`) are appended to *this*
    /// user message as `<active_skill>` blocks — never to the system prompt or older
    /// messages; the engine replaces repeats within an epoch by a short marker. Skills in
    /// `subagent` mode run in an isolated subagent whose report is sent back later.
    /// `/compact` is a command. Other text is unchanged.
    async fn prepare_user_input(
        &self,
        id: &str,
        text: &str,
        attachment_ids: &[String],
        mut invoked: Vec<InvokedSkill>,
    ) -> Result<Expanded, ApiError> {
        // External ACP agents own their own slash commands and compaction; forward the raw text.
        if self.acp_binding(id).await.is_acp() {
            return Ok(Expanded::Text(text.to_string()));
        }
        let mut rest = text.to_string();
        let trimmed = text.trim_start();
        if let Some(cmd) = trimmed.strip_prefix('/') {
            let (name, args) = cmd
                .split_once(char::is_whitespace)
                .map(|(n, r)| (n, r.trim()))
                .unwrap_or((cmd, ""));
            if name == "compact" {
                return Ok(Expanded::Compact);
            }
            if oort_skills::valid_name(name) {
                invoked.insert(
                    0,
                    InvokedSkill {
                        name: name.to_string(),
                        arguments: Some(args.to_string()).filter(|a| !a.is_empty()),
                    },
                );
                rest.clear();
            }
        }
        if invoked.is_empty() {
            return Ok(Expanded::Text(text.to_string()));
        }
        let mut blocks = Vec::new();
        let mut delegated = Vec::new();
        for inv in &invoked {
            let skill = self
                .registry
                .skills
                .by_name(&inv.name)
                .await?
                .ok_or_else(|| {
                    ApiError::BadRequest(format!("unknown command or skill /{}", inv.name))
                })?;
            if !skill.invocation.user_invocable {
                return Err(ApiError::BadRequest(format!(
                    "/{} cannot be invoked directly",
                    skill.name
                )));
            }
            match skill.invocation.execution_mode {
                SkillExecutionMode::Inline => {
                    blocks.push(skill.invocation_block(inv.arguments.as_deref()))
                }
                SkillExecutionMode::Subagent => delegated.push((skill, inv.arguments.clone())),
            }
        }
        let rest = rest.trim().to_string();
        if !delegated.is_empty() {
            // Bound now, so a bad id fails this request rather than the background report.
            self.registry
                .attachments
                .claim_attachments(id, attachment_ids)
                .await?;
            self.delegate_skills(id, delegated, blocks, rest, attachment_ids.to_vec())
                .await?;
            return Ok(Expanded::Deferred);
        }
        let ask = if rest.is_empty() {
            "Follow the skill above.".to_string()
        } else {
            rest
        };
        blocks.push(ask);
        Ok(Expanded::Text(blocks.join("\n\n")))
    }

    /// Runs `subagent`-mode skills in isolated children (progress is relayed to this session's
    /// stream), then sends their reports — plus any inline skills and the user's text — to the
    /// session as one ordinary user message.
    async fn delegate_skills(
        &self,
        id: &str,
        skills: Vec<(oort_skills::Skill, Option<String>)>,
        inline_blocks: Vec<String>,
        user_text: String,
        attachment_ids: Vec<String>,
    ) -> Result<(), ApiError> {
        let stored = self.store.load_state(id).await?;
        let cfg = session_settings(&stored.meta)?;
        let hub = self.hub(id).await;
        let cancel = CancellationToken::new();
        self.skill_runs
            .lock()
            .await
            .entry(id.to_string())
            .or_default()
            .push(cancel.clone());
        let (dummy_tx, _dummy_rx) = mpsc::channel(1);
        let runtime = SubagentRuntime {
            session_id: id.to_string(),
            cfg,
            lineage: stored.meta.lineage.clone(),
            store: self.store.clone(),
            events: dummy_tx,
        };
        let registry = self.registry.clone();
        let me = self.me.clone();
        let session_id = id.to_string();
        tokio::spawn(async move {
            let mut reports = Vec::new();
            let mut runs = Vec::new();
            for (skill, args) in skills {
                let call_id = format!("skill:{}", crate::new_id());
                let task = SubagentTask {
                    task: format!(
                        "{}\n\n{}",
                        skill.invocation_block(args.as_deref()),
                        if user_text.is_empty() {
                            "Follow the skill above."
                        } else {
                            &user_text
                        }
                    ),
                    context: None,
                    profile: skill
                        .invocation
                        .subagent_profile
                        .clone()
                        .unwrap_or_else(|| "explorer".into()),
                    mode: ContextMode::Fresh,
                    tools: None,
                };
                let hub = hub.clone();
                let emit: EventFn =
                    Arc::new(move |event| hub.publish(|seq| Envelope::Agent { seq, event }));
                let (registry, runtime, cancel) =
                    (registry.clone(), runtime.clone(), cancel.clone());
                runs.push((
                    skill.name.clone(),
                    tokio::spawn(async move {
                        run_subagent(&registry, &runtime, &call_id, task, cancel, emit).await
                    }),
                ));
            }
            for (name, run) in runs {
                let report = match run.await {
                    Ok(Ok(o)) => format!(
                        "<subagent_result skill=\"{name}\" session=\"{}\" ending=\"{}\">\n{}\n</subagent_result>",
                        o.sub_session_id, o.ending, o.summary
                    ),
                    Ok(Err(e)) => format!(
                        "<subagent_result skill=\"{name}\" error=\"true\">\n{e}\n</subagent_result>"
                    ),
                    Err(e) => format!(
                        "<subagent_result skill=\"{name}\" error=\"true\">\n{e}\n</subagent_result>"
                    ),
                };
                reports.push(report);
            }
            if cancel.is_cancelled() {
                return;
            }
            let mut parts = inline_blocks;
            parts.extend(reports);
            if !user_text.is_empty() {
                parts.push(user_text);
            }
            if let Some(me) = me.upgrade()
                && let Err(e) = me
                    .deliver_report(
                        &session_id,
                        InputRequest::Steer {
                            text: parts.join("\n\n"),
                            attachment_ids,
                            invoked_skills: vec![],
                            mentioned_files: vec![],
                        },
                    )
                    .await
            {
                tracing::warn!(session = %session_id, error = %e, "could not deliver skill subagent report");
            }
        });
        Ok(())
    }

    /// [`SessionManager::input`] for the task `delegate_skills` spawns. Boxed with an explicit
    /// `Send` for the same reason as `auto_retry`: `input` can reach `delegate_skills` again.
    fn deliver_report<'a>(
        &'a self,
        id: &'a str,
        report: InputRequest,
    ) -> Pin<Box<dyn Future<Output = Result<(), ApiError>> + Send + 'a>> {
        Box::pin(self.input(id, report))
    }
}

/// Canonical, existing directory for the workspace tools.
fn format_project_prompt(project: &oort_storage::projects::Project) -> String {
    let mut out = format!(
        "<project name=\"{}\">\n",
        project.name.replace('"', "&quot;")
    );
    if !project.roots.is_empty() {
        out.push_str("<roots>\n");
        for r in &project.roots {
            let mut tags = Vec::new();
            if r.is_primary {
                tags.push("primary");
            }
            if r.read_only {
                tags.push("read-only");
            }
            if r.ssh_host_id.is_some() {
                tags.push("remote-ssh");
            }
            let suffix = if tags.is_empty() {
                String::new()
            } else {
                format!(" [{}]", tags.join(", "))
            };
            out.push_str(&format!("- {} ({}){}\n", r.alias, r.path, suffix));
        }
        out.push_str("</roots>\n");
        if project.roots.len() > 1 {
            out.push_str(
                "Use `<alias>/<path>` or pass `root: \"<alias>\"` when reading, editing, searching, or running commands in a specific root. Never attempt to modify read-only roots.\n",
            );
        }
    }
    if let Some(inst) = project
        .instructions
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        out.push_str("<instructions>\n");
        out.push_str(inst);
        out.push_str("\n</instructions>\n");
    }
    out.push_str("</project>");
    out
}

/// A remote workspace path as stored: absolute (or `~`-relative), without a trailing slash.
pub(crate) fn remote_workspace_path(root: &str) -> Result<String, ApiError> {
    let t = root.trim();
    if t.is_empty() {
        return Err(ApiError::BadRequest("remote path must not be empty".into()));
    }
    if !(t.starts_with('/') || t == "~" || t.starts_with("~/")) {
        return Err(ApiError::BadRequest(format!(
            "remote path `{t}` must be absolute or start with `~/`"
        )));
    }
    if t.chars().any(char::is_control) || t.split('/').any(|c| c == "..") {
        return Err(ApiError::BadRequest(format!("invalid remote path `{t}`")));
    }
    let trimmed = t.trim_end_matches('/');
    Ok(if trimmed.is_empty() {
        "/".into()
    } else {
        trimmed.to_string()
    })
}

pub(crate) fn canonical_workspace(root: &str) -> Result<String, ApiError> {
    let p = crate::fs_api::expand_path(root)
        .canonicalize()
        .map_err(|e| ApiError::BadRequest(format!("workspace_root {root}: {e}")))?;
    if !p.is_dir() {
        return Err(ApiError::BadRequest(format!(
            "workspace_root {root} is not a directory"
        )));
    }
    Ok(p.to_string_lossy().to_string())
}

/// The session's configuration with its current model (`sessions.model` can change; the
/// stored config keeps the model the session was created with).
fn session_settings(meta: &oort_agent::SessionMeta) -> Result<SessionConfig, ApiError> {
    let mut cfg = settings(&meta.config)?;
    if !meta.model.trim().is_empty() {
        cfg.model = meta.model.clone();
    }
    Ok(cfg)
}

fn page_size(requested: usize) -> usize {
    requested.clamp(1, 500)
}

fn settings(raw: &serde_json::Value) -> Result<SessionConfig, ApiError> {
    serde_json::from_value(raw.clone())
        .map_err(|e| ApiError::Internal(format!("session config: {e}")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use oort_agent::{
        AgentState, ApprovalPolicyKind, LocalToolExecutor, Phase, ReasoningEffort, SessionMeta,
        SessionStatus, StateParts, StoredSession, UsageLedger,
    };
    use oort_llm::{ToolCall, Usage};
    use serde_json::json;

    fn make_usage(input_tokens: u64) -> Usage {
        Usage {
            input_tokens,
            output_tokens: 100,
            total_tokens: Some(input_tokens + 100),
            ..Usage::default()
        }
    }

    fn build_state(messages: Vec<Message>, last: Option<Usage>) -> AgentState {
        AgentState::from_parts(StateParts {
            system_prompt: "You are a helpful assistant.".into(),
            tool_snapshot: None,
            messages,
            checkpoints: Vec::new(),
            phase: Phase::Idle,
            pending_steers: Default::default(),
            compaction_requested: false,
            turn: 2,
            usage: UsageLedger {
                last,
                ..UsageLedger::default()
            },
            loaded_skills: Default::default(),
        })
        .unwrap()
    }

    #[tokio::test]
    async fn server_tool_cumulative_usage_does_not_inflate_context_breakdown() {
        let store = Arc::new(oort_storage::SqliteSessionStore::in_memory().await.unwrap());
        let reg = Arc::new(crate::registry::Registry::new(
            store.clone(),
            Arc::new(LocalToolExecutor::new()),
        ));
        let mgr = SessionManager::new(store, reg);
        let cfg = SessionConfig {
            provider: "openai".into(),
            provider_id: None,
            model: "deepseek-flash".into(),
            max_context_tokens: 200_000,
            max_tokens: None,
            builtin_tools: true,
            mcp_servers: Vec::new(),
            widgets: false,
            skills: Vec::new(),
            approval: None,
        };

        // Turn 1: single-pass tool call (`web_fetch` returning ~16 KB).
        let fetched = "a".repeat(16_000);
        let mut messages = vec![
            Message::user("fetch"),
            Message::assistant_parts(vec![ContentPart::ToolCall(ToolCall::new(
                "c1",
                "web_fetch",
                json!({ "url": "https://example.com" }),
            ))]),
            Message::tool_result("c1", Some("web_fetch"), &fetched, false),
            Message::assistant("Fetched."),
            // Turn 2: provider-executed server tool loop billing 109k cumulative input tokens.
            Message::user("search prices"),
            Message::assistant_parts(vec![
                ContentPart::ServerToolUse {
                    id: "srv_1".into(),
                    name: "web_search_call".into(),
                    action: Some("search".into()),
                    input: json!({ "queries": ["deepseek flash price"] }),
                    raw_provider_payload: None,
                },
                ContentPart::ServerToolResult {
                    tool_use_id: "srv_1".into(),
                    name: "web_search_call".into(),
                    summary: "completed".into(),
                    is_error: false,
                    raw_provider_payload: None,
                },
                ContentPart::text("Done."),
            ]),
        ];

        let state = build_state(messages.clone(), Some(make_usage(109_147)));
        let meta = SessionMeta {
            id: "s1".into(),
            title: String::new(),
            title_source: oort_agent::TitleSource::Default,
            provider: "openai".into(),
            model: "deepseek-flash".into(),
            status: SessionStatus::Idle,
            approval_policy: ApprovalPolicyKind::AutoReadonly,
            reasoning_effort: ReasoningEffort::Default,
            enabled_server_tools: None,
            turn: 2,
            message_count: state.messages().len() as u64,
            config: serde_json::to_value(&cfg).unwrap(),
            lineage: Default::default(),
            created_at: 0,
            updated_at: 0,
            pinned: false,
            archived: false,
            is_branch_hidden: false,
            branch_count: 1,
        };
        let mut stored = StoredSession {
            meta: meta.clone(),
            state,
            message_usage: vec![
                None,
                Some(make_usage(2_000)),
                None,
                Some(make_usage(6_000)),
                None,
                Some(make_usage(109_147)),
            ],
        };

        let breakdown = mgr.context_breakdown(&stored, &cfg).await.unwrap();
        assert!(
            breakdown.estimated,
            "server-tool turn must fall back to local estimate"
        );
        assert!(
            breakdown.used_tokens < 15_000,
            "breakdown must not scale to 109k cumulative tokens: {breakdown:?}"
        );
        let wf = breakdown
            .top_tool_results
            .iter()
            .find(|r| r.name == "web_fetch")
            .expect("web_fetch entry");
        assert!(
            wf.tokens <= 5_000,
            "16 KB web_fetch should stay ~4k tokens, got {}",
            wf.tokens
        );
        assert_eq!(
            breakdown.delta_since_prev_turn,
            Some(breakdown.used_tokens as i64 - 6_000)
        );

        let detail = SessionDetail::build(
            meta.clone(),
            false,
            cfg.clone(),
            &stored.state,
            &stored.message_usage,
            &[],
            None,
        );
        assert_eq!(
            detail.context.tokens, None,
            "context meter should show estimated value instead of cumulative server-tool usage"
        );
        assert_eq!(detail.usage.per_turn[0].server_tool_calls, 0);
        assert_eq!(detail.usage.per_turn[1].server_tool_calls, 0);
        assert_eq!(detail.usage.per_turn[2].server_tool_calls, 1);

        // Turn 3: a normal single-pass turn restores exact billed calibration and skips the
        // server-tool turn when computing `delta_since_prev_turn`.
        messages.push(Message::user("follow-up"));
        messages.push(Message::assistant("ok"));
        stored.state = build_state(messages, Some(make_usage(7_200)));
        stored.message_usage.push(None);
        stored.message_usage.push(Some(make_usage(7_200)));

        let breakdown = mgr.context_breakdown(&stored, &cfg).await.unwrap();
        assert!(!breakdown.estimated);
        assert_eq!(breakdown.used_tokens, 7_200);
        assert_eq!(breakdown.delta_since_prev_turn, Some(1_200));
    }
}

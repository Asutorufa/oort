//! Sessions driven by an external ACP agent (#118): creation, activation and the agent's
//! session state, next to the native paths in the parent module.

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use oort_agent::{AgentEvent, AgentState, Lineage, NewSession, Phase, StoredSession, TitleSource};
use oort_storage::acp::{AcpAgentRecord, AcpSessionBinding, ExternalAgentProtocol};
use serde_json::{Value, json};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use super::{ActiveSession, SessionManager, canonical_workspace, remote_workspace_path};
use crate::api::{ApiError, CreateSessionRequest, Envelope, LoopError};
use crate::approval::ApprovalHandle;
use crate::attachments::{check_ids, user_message};
use crate::config::SessionConfig;
use crate::external_agent::defaults;
use crate::external_agent::driver::{
    ExternalConfigOption, ExternalConfigValue, GoalAction, GoalSnapshot,
};
use crate::external_agent::runner::Runner;
use crate::external_agent::runtime::{probed_commands, probed_config, remember_config};
use crate::title::TitleHook;

/// The provider kind stored for ACP sessions.
pub const ACP_PROVIDER: &str = "acp";

/// What a new ACP session starts from besides the request: the history of an agent session it
/// adopts (`session/list` import) and that session's id.
#[derive(Debug, Default)]
pub(crate) struct AcpSeed {
    pub history: Vec<oort_llm::Message>,
    pub acp_session_id: Option<String>,
}

/// `POST /api/sessions/{id}/acp/disconnect`.
#[derive(Debug, Clone, Default, serde::Deserialize)]
pub struct DisconnectAcpRequest {
    /// Skip `session/close` and shut down the process/transport immediately.
    #[serde(default)]
    pub force: bool,
}

/// `POST /api/acp/agents/{id}/sessions/import`.
#[derive(Debug, Clone, serde::Deserialize)]
pub struct ImportAcpSession {
    pub acp_session_id: String,
    #[serde(default)]
    pub cwd: Option<String>,
    #[serde(default)]
    pub title: Option<String>,
    /// `session/fork` it first, so the agent's original session is left as it was.
    #[serde(default)]
    pub fork: bool,
}

impl SessionManager {
    /// Wires the unified Command PTY backend and live `TerminalUpdated` hub notifications (#127).
    pub(crate) fn init_terminals(self: &Arc<Self>) {
        self.registry
            .set_command_terminal(Arc::new(crate::terminal::TerminalBackendAdapter(
                Arc::clone(&self.terminals),
            )));
        let weak = Arc::downgrade(self);
        self.terminals.set_on_change(Arc::new(move |info, removed| {
            let Some(m) = weak.upgrade() else { return };
            let info = info.clone();
            if let Ok(rt) = tokio::runtime::Handle::try_current() {
                rt.spawn(async move {
                    let hub = m.hubs.lock().await.get(&info.session_id).cloned();
                    if let Some(hub) = hub {
                        hub.publish(|seq| Envelope::TerminalUpdated {
                            seq,
                            terminal: info.clone(),
                            removed,
                        });
                    }
                });
            }
        }));
    }

    /// The ACP runtime field of a session row (`backend = 'native'` when unknown).
    pub async fn acp_binding(&self, id: &str) -> AcpSessionBinding {
        self.registry
            .acp_agents
            .acp_binding(id)
            .await
            .unwrap_or_default()
    }

    /// Fails for operations a session on an ACP agent cannot do (the agent owns its context).
    pub(super) async fn reject_acp(&self, id: &str, what: &str) -> Result<(), ApiError> {
        if self.acp_binding(id).await.is_acp() {
            return Err(ApiError::Conflict(format!(
                "{what} is not available for sessions on an ACP agent"
            )));
        }
        Ok(())
    }

    pub(super) async fn create_acp_session(
        &self,
        req: CreateSessionRequest,
        agent_id: &str,
        created_worktree: &mut Option<oort_storage::worktrees::SessionWorktree>,
        seed: AcpSeed,
    ) -> Result<String, ApiError> {
        let agent = self
            .registry
            .acp_agents
            .get_acp_agent(agent_id)
            .await
            .map_err(|e| match e {
                oort_agent::StoreError::NotFound(_) => {
                    ApiError::BadRequest(format!("unknown ACP agent {agent_id}"))
                }
                other => other.into(),
            })?;
        if !agent.enabled {
            return Err(ApiError::BadRequest(format!(
                "ACP agent `{}` is disabled",
                agent.name
            )));
        }
        let mut initial_acp_config: Vec<(String, Value)> = Vec::new();
        let probed = probed_config(agent.probe.as_ref()).unwrap_or_default();
        if let Some(config) = &req.acp_config {
            for (config_id, value) in config {
                let Some(wanted) = ExternalConfigValue::from_json(value) else {
                    return Err(ApiError::BadRequest(format!(
                        "`acp_config.{config_id}` must be a value id or a boolean"
                    )));
                };
                if !probed.is_empty() {
                    let opt = probed.iter().find(|o| o.id == *config_id).ok_or_else(|| {
                        ApiError::BadRequest(format!("unknown config option `{config_id}`"))
                    })?;
                    if !opt.accepts(&wanted) {
                        return Err(ApiError::BadRequest(format!(
                            "`{value}` is not a value of `{config_id}`"
                        )));
                    }
                }
                initial_acp_config.push((config_id.clone(), wanted.to_json()));
            }
        }
        // What the creator left out starts from the agent's defaults (#235).
        let chosen = initial_acp_config.iter().cloned().collect();
        initial_acp_config.extend(defaults::missing_defaults(&agent, &probed, &chosen));
        let initial_mode = defaults::initial_mode(&agent, req.acp_mode.as_deref());
        if initial_mode.as_ref().is_some_and(|m| m.len() > 100) {
            return Err(ApiError::BadRequest("`acp_mode` must be a mode id".into()));
        }
        let nonempty =
            |s: Option<String>| s.map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
        let project = match nonempty(req.project_id.clone()) {
            Some(pid) => Some(self.registry.projects.get_project(&pid).await?),
            None => None,
        };
        let project_roots = match &project {
            Some(p) => self.registry.named_roots_for_project(p).await,
            None => Vec::new(),
        };
        let requested_ssh = nonempty(req.workspace_ssh_host_id.clone());
        // The agent works in one directory: the Project's primary local root, or the folder.
        let (workspace_root, workspace_ssh_host_id, root_alias) = if !project_roots.is_empty() {
            let primary = project_roots
                .iter()
                .filter(|r| r.ssh.is_none())
                .find(|r| r.is_primary)
                .or_else(|| project_roots.iter().find(|r| r.ssh.is_none()));
            (
                primary.map(|r| r.path.display().to_string()),
                None,
                primary.map(|r| r.alias.clone()).unwrap_or_default(),
            )
        } else {
            match (nonempty(req.workspace_root.clone()), &requested_ssh) {
                (Some(root), Some(host)) => {
                    self.registry.ssh_target(host).await?;
                    (
                        Some(remote_workspace_path(&root)?),
                        Some(host.clone()),
                        String::new(),
                    )
                }
                (Some(root), None) => (Some(canonical_workspace(&root)?), None, String::new()),
                (None, _) => (None, None, String::new()),
            }
        };
        let session_id = crate::new_id();
        let worktree = match req.isolation.as_deref().map(str::trim) {
            // A takeover (#200) works on in the source's worktree.
            None | Some("" | "none") => req.handoff.as_ref().and_then(|h| h.worktree.clone()),
            Some("worktree") => {
                let source = workspace_root
                    .clone()
                    .filter(|_| workspace_ssh_host_id.is_none())
                    .ok_or_else(|| {
                        ApiError::BadRequest(
                            "worktree isolation needs a local workspace folder".into(),
                        )
                    })?;
                let plan = crate::worktree_api::WorktreePlan {
                    root_alias,
                    source_path: source,
                    base_ref: req.worktree_base_ref.clone(),
                    title_hint: nonempty(req.worktree_hint.clone())
                        .or_else(|| nonempty(req.title.clone()))
                        .or_else(|| nonempty(req.message.clone()))
                        .map(|t| t.split_whitespace().take(6).collect::<Vec<_>>().join(" "))
                        .unwrap_or_default(),
                    project_id: project.as_ref().map(|p| p.id.clone()),
                };
                let rec =
                    crate::worktree_api::create_for_session(&self.registry, &session_id, plan)
                        .await?;
                *created_worktree = Some(rec.clone());
                Some(rec.binding())
            }
            Some(other) => {
                return Err(ApiError::BadRequest(format!(
                    "unknown isolation `{other}` (expected `worktree` or `none`)"
                )));
            }
        };
        let mut lineage = Lineage {
            workspace_root: workspace_root.clone(),
            workspace_ssh_host_id: workspace_ssh_host_id.clone(),
            project_id: project.as_ref().map(|p| p.id.clone()),
            worktree,
            kind: nonempty(req.kind.clone()).unwrap_or_else(|| "chat".into()),
            trigger_mode: nonempty(req.trigger_mode.clone()).unwrap_or_else(|| "always".into()),
            ..Default::default()
        };
        if let Some(h) = &req.handoff {
            h.apply(&mut lineage);
        }
        // `@file` mentions are rendered from the directory the agent works in.
        let mut roots = if project_roots.is_empty() {
            workspace_root
                .iter()
                .filter(|_| workspace_ssh_host_id.is_none())
                .map(|r| {
                    crate::mentions::NamedLocalRoot::local(String::new(), r.into(), true, false)
                })
                .collect()
        } else {
            project_roots
        };
        crate::registry::apply_worktree(&lineage, &mut roots);
        check_ids(&req.attachment_ids)?;
        let uploads = self.unsent_attachments(&req.attachment_ids).await?;
        let session_ctx = crate::session_mentions::SessionMentionContext {
            store: self.store.clone(),
            current_session_id: None,
            // External agents have no knowledge tools: `@doc` mentions inline the text.
            project_docs: project
                .as_ref()
                .map(|p| crate::project_docs::ProjectDocsScope {
                    store: self.registry.project_docs.clone(),
                    project_id: p.id.clone(),
                }),
            project_doc_tools: false,
        };
        let mentions = crate::mentions::render_mentions_multi_root_with_sessions(
            &roots,
            &req.mentioned_files,
            Some(self.registry.as_ref()),
            Some(&session_ctx),
        )
        .await?;
        let mut text = req.message.clone().filter(|m| !m.trim().is_empty());
        if !mentions.is_empty() {
            let prefix = mentions.join("\n\n");
            text = Some(match text {
                Some(t) => format!("{prefix}\n\n{t}"),
                None => prefix,
            });
        }
        let mut initial = seed.history;
        initial.extend(
            (text.is_some() || !uploads.is_empty())
                .then(|| user_message(&uploads, text.unwrap_or_default())),
        );
        let sticker_choice = req.sticker_packs.clone();
        let sticker_packs = self
            .registry
            .stickers
            .ai_packs(sticker_choice.as_deref())
            .await?;
        let mut state = AgentState::without_tools(String::new(), initial);
        if req.defer_run {
            state.phase = Phase::Idle;
        }
        let cfg = SessionConfig {
            provider: ACP_PROVIDER.into(),
            provider_id: None,
            model: agent.name.clone(),
            max_context_tokens: 200_000,
            max_tokens: None,
            builtin_tools: false,
            mcp_servers: vec![],
            widgets: false,
            skills: vec![],
            approval: None,
            sticker_packs,
            sticker_choice,
            spawn_depth: req.spawn_depth,
            memory: None,
            prefix_source: None,
        };
        let (title, title_source) = match nonempty(req.title.clone()) {
            Some(t) => (t, TitleSource::Manual),
            None => (String::new(), TitleSource::Default),
        };
        let meta = NewSession {
            id: Some(session_id.clone()),
            title,
            title_source,
            provider: ACP_PROVIDER.into(),
            model: agent.name.clone(),
            config: serde_json::to_value(&cfg).map_err(|e| ApiError::Internal(e.to_string()))?,
            approval_policy: req.approval_policy.unwrap_or_default(),
            lineage,
            reasoning_effort: Default::default(),
            enabled_server_tools: None,
            session_mode: Default::default(),
        };
        let id = self.store.create_session(meta, &state).await?;
        let bound = async {
            self.registry
                .acp_agents
                .bind_acp_session(&id, &agent.id)
                .await?;
            for (config_id, value) in &initial_acp_config {
                self.registry
                    .acp_agents
                    .set_acp_config(&id, config_id, Some(value))
                    .await?;
            }
            if let Some(mode) = &initial_mode {
                self.registry
                    .acp_agents
                    .set_acp_mode(&id, Some(mode))
                    .await?;
            }
            if let Some(sid) = &seed.acp_session_id {
                self.registry
                    .acp_agents
                    .set_acp_session_id(&id, Some(sid))
                    .await?;
            }
            self.registry
                .attachments
                .claim_attachments(&id, &req.attachment_ids)
                .await?;
            Ok::<_, oort_agent::StoreError>(())
        }
        .await;
        if let Err(e) = bound {
            self.store.delete_session(&id).await?;
            return Err(e.into());
        }
        *created_worktree = None;
        if let (Some(root), None) = (&req.workspace_root, &workspace_ssh_host_id)
            && !root.trim().is_empty()
        {
            crate::fs_api::remember(&self.registry.workspaces, root).await;
        }
        if !req.defer_run {
            self.ensure_active(&id).await?;
        }
        Ok(id)
    }

    /// Adopts a session the agent already has (from `session/list`): its history is replayed
    /// with `session/load` into a new Oort chat bound to it, optionally after `session/fork`.
    pub async fn import_acp_session(
        &self,
        agent_id: &str,
        req: ImportAcpSession,
    ) -> Result<String, ApiError> {
        let rec = self.registry.acp_agents.get_acp_agent(agent_id).await?;
        if !rec.enabled {
            return Err(ApiError::BadRequest(format!(
                "ACP agent `{}` is disabled",
                rec.name
            )));
        }
        let wanted = req.acp_session_id.trim();
        if wanted.is_empty() {
            return Err(ApiError::BadRequest("`acp_session_id` is required".into()));
        }
        let cwd = req
            .cwd
            .clone()
            .filter(|c| !c.trim().is_empty())
            .or_else(|| crate::acp::config::working_dir(&rec, None))
            .unwrap_or_else(|| "/".into());
        let (sid, history) = if rec.options.protocol == ExternalAgentProtocol::CodexAppServer {
            crate::codex_app_server::discovery::import_thread(
                &self.registry,
                &rec,
                wanted,
                &cwd,
                req.fork,
            )
            .await?
        } else {
            let mut connected =
                crate::acp::discovery::connect_agent(&self.registry, &rec, &cwd).await?;
            let caps = connected.init.agent_capabilities.clone();
            let client = connected.client.clone();
            let result = async {
                let sid = if req.fork {
                    if caps.session_capabilities.fork.is_none() {
                        return Err(ApiError::Conflict(format!(
                            "ACP agent `{}` does not support session/fork",
                            rec.name
                        )));
                    }
                    client
                        .fork_session(wanted, &cwd, vec![])
                        .await
                        .map_err(|e| ApiError::BadGateway(format!("session/fork: {e}")))?
                        .session_id
                        .0
                        .to_string()
                } else {
                    wanted.to_string()
                };
                let history = if caps.load_session {
                    crate::acp::discovery::replay_history(
                        &client,
                        &mut connected.events,
                        &sid,
                        &cwd,
                    )
                    .await
                    .map_err(|e| ApiError::BadGateway(format!("session/load: {e}")))?
                } else {
                    vec![]
                };
                Ok((sid, history))
            }
            .await;
            client.shutdown().await;
            result?
        };
        let (workspace_root, workspace_ssh_host_id) = match &rec.transport {
            oort_storage::acp::AcpTransport::Ssh { ssh_host_id, .. } => {
                (Some(cwd.clone()), Some(ssh_host_id.clone()))
            }
            oort_storage::acp::AcpTransport::Stdio { .. }
                if std::path::Path::new(&cwd).is_dir() =>
            {
                (Some(cwd.clone()), None)
            }
            _ => (None, None),
        };
        let create = CreateSessionRequest {
            acp_agent_id: Some(rec.id.clone()),
            title: req.title.clone().filter(|t| !t.trim().is_empty()),
            workspace_root,
            workspace_ssh_host_id,
            ..Default::default()
        };
        let mut worktree = None;
        self.create_acp_session(
            create,
            &rec.id,
            &mut worktree,
            AcpSeed {
                history,
                acp_session_id: Some(sid),
            },
        )
        .await
    }

    /// `session/fork` of the session's agent session, for `POST /api/sessions/{id}/fork`:
    /// returns the agent and the new agent session's id.
    pub(super) async fn fork_acp_agent_session(
        &self,
        id: &str,
        binding: &AcpSessionBinding,
        lineage: &Lineage,
    ) -> Result<(String, String), ApiError> {
        let agent_id = binding.acp_agent_id.clone().ok_or_else(|| {
            ApiError::Conflict("the ACP agent of this session was deleted".into())
        })?;
        let src = binding.acp_session_id.clone().ok_or_else(|| {
            ApiError::Conflict("the agent has not opened this session yet; nothing to fork".into())
        })?;
        let rec = self.registry.acp_agents.get_acp_agent(&agent_id).await?;
        let cwd = crate::acp::config::working_dir(
            &rec,
            crate::registry::effective_workspace_root(lineage).as_deref(),
        )
        .unwrap_or_else(|| "/".into());
        let unsupported = || {
            ApiError::Conflict(format!(
                "ACP agent `{}` does not support session/fork",
                rec.name
            ))
        };
        let forked_id = if let Some(conn) = self.acp.get(id).await {
            if !conn.capabilities().fork_session {
                return Err(unsupported());
            }
            conn.touch();
            conn.fork_session(&cwd)
                .await
                .map_err(|e| ApiError::BadGateway(format!("session/fork: {e}")))?
        } else if rec.options.protocol == ExternalAgentProtocol::CodexAppServer {
            crate::codex_app_server::discovery::fork_thread(&self.registry, &rec, &src, &cwd)
                .await?
        } else {
            let connected =
                crate::acp::discovery::connect_agent(&self.registry, &rec, &cwd).await?;
            let r = if connected
                .init
                .agent_capabilities
                .session_capabilities
                .fork
                .is_none()
            {
                connected.client.shutdown().await;
                return Err(unsupported());
            } else {
                connected.client.fork_session(&src, &cwd, vec![]).await
            };
            connected.client.shutdown().await;
            r.map_err(|e| ApiError::BadGateway(format!("session/fork: {e}")))?
                .session_id
                .0
                .to_string()
        };
        Ok((agent_id, forked_id))
    }

    /// Starts the ACP runner of a loaded session (`active` is the locked map).
    pub(super) async fn spawn_acp(
        &self,
        id: &str,
        stored: StoredSession,
        active: &mut std::collections::BTreeMap<String, ActiveSession>,
    ) -> Result<mpsc::Sender<LoopInput>, ApiError> {
        let hub = self.hub(id).await;
        let cancel = CancellationToken::new();
        let approval = ApprovalHandle::for_session(&stored.meta);
        let (ev_tx, mut ev_rx) = mpsc::channel::<AgentEvent>(1024);
        let fwd_hub = Arc::clone(&hub);
        let forwarder = tokio::spawn(async move {
            while let Some(event) = ev_rx.recv().await {
                // Oort's own widgets drawn through the internal MCP bridge.
                let widgets: Vec<(String, Value)> = match &event {
                    AgentEvent::ToolStarted { call }
                        if call.name == crate::session_tools::RENDER_WIDGET =>
                    {
                        vec![(call.id.clone(), call.arguments.clone())]
                    }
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
        let (in_tx, in_rx) = mpsc::channel(64);
        let generation = self.generation.fetch_add(1, Ordering::Relaxed);
        let finished = CancellationToken::new();
        let runner = Runner {
            session_id: id.to_string(),
            store: Arc::clone(&self.store),
            registry: Arc::clone(&self.registry),
            runtime: Arc::clone(&self.acp),
            terminals: Arc::clone(&self.terminals),
            events: ev_tx,
            cancel: cancel.clone(),
            approval: Arc::clone(&approval),
            hub: Arc::clone(&hub),
            lineage: stored.meta.lineage.clone(),
            title_source: stored.meta.title_source,
            shadows: Arc::default(),
        };
        let registry = Arc::clone(&self.active);
        let errors = Arc::clone(&self.errors);
        errors.lock().await.remove(id);
        let session_id = id.to_string();
        let done = finished.clone();
        let state = stored.state;
        let stopped_by_user = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let user_stop = Arc::clone(&stopped_by_user);
        let acp_store = Arc::clone(&self.store);
        tokio::spawn(async move {
            let result = match tokio::spawn(runner.run(state, in_rx)).await {
                Ok(r) => r,
                Err(join_err) => {
                    let message = format!("ACP session runner panicked: {join_err}");
                    tracing::error!(session = %session_id, error = %message, "ACP session runner task panicked");
                    Err(message)
                }
            };
            let _ = forwarder.await;
            // Leave the active map and record the error together, under the map's lock: input
            // sent after that starts a new loop instead of reaching this finished one, and a
            // reconnecting subscriber sees the failure instead of resuming the loop.
            {
                let mut reg = registry.lock().await;
                if let Err(message) = &result {
                    tracing::warn!(session = %session_id, error = %message, "ACP session runner exited with error");
                    errors.lock().await.insert(
                        session_id.clone(),
                        LoopError {
                            message: message.clone(),
                            at: crate::now_ms(),
                            retry_at: None,
                            attempt: 0,
                            max_attempts: 0,
                        },
                    );
                }
                if reg
                    .get(&session_id)
                    .is_some_and(|a| a.generation == generation)
                {
                    reg.remove(&session_id);
                }
            }
            // Stopped by the person: the turn must not resume on the next visit.
            if user_stop.load(std::sync::atomic::Ordering::SeqCst)
                && let Err(e) = super::settle_stopped(acp_store.as_ref(), &session_id).await
            {
                tracing::warn!(session = %session_id, error = %e, "stopped ACP session not marked idle");
            }
            hub.publish(|seq| Envelope::LoopExited {
                seq,
                error: result.err(),
            });
            done.cancel();
        });
        active.insert(
            id.to_string(),
            ActiveSession {
                inbox: in_tx.clone(),
                cancel,
                approval,
                thinking: Arc::new(std::sync::RwLock::new(None)),
                model: Arc::new(std::sync::RwLock::new(stored.meta.model.clone())),
                server_tools: Arc::new(std::sync::RwLock::new(None)),
                title_wanted: TitleHook::wanted_flag(false),
                finished,
                generation,
                stopped_by_user,
            },
        );
        Ok(in_tx)
    }

    /// `PATCH /api/sessions/{id}` with `acp_mode`: `session/set_mode` now when the agent is
    /// connected, else on its next start.
    pub(super) async fn set_acp_mode(&self, id: &str, mode: &str) -> Result<(), ApiError> {
        let mode = mode.trim();
        if mode.is_empty() || mode.len() > 100 {
            return Err(ApiError::BadRequest("`acp_mode` must be a mode id".into()));
        }
        if !self.acp_binding(id).await.is_acp() {
            return Err(ApiError::BadRequest(
                "`acp_mode` applies to ACP sessions only".into(),
            ));
        }
        if let Some(conn) = self.acp.get(id).await {
            let known = conn
                .snapshot()
                .modes
                .is_none_or(|m| m.available_modes.iter().any(|x| x.id == mode));
            if !known {
                return Err(ApiError::BadRequest(format!("unknown mode `{mode}`")));
            }
            conn.set_mode(mode)
                .await
                .map_err(|e| ApiError::BadGateway(format!("session/set_mode: {e}")))?;
            conn.touch();
        }
        self.registry
            .acp_agents
            .set_acp_mode(id, Some(mode))
            .await?;
        self.publish_acp_state(id).await;
        Ok(())
    }

    /// `PATCH /api/sessions/{id}` with `acp_config`: `session/set_config_option` now when the
    /// agent is connected, and remembered so a reconnected agent gets it again.
    pub(super) async fn set_acp_config(
        &self,
        id: &str,
        config_id: &str,
        value: &Value,
    ) -> Result<(), ApiError> {
        if !self.acp_binding(id).await.is_acp() {
            return Err(ApiError::BadRequest(
                "`acp_config` applies to ACP sessions only".into(),
            ));
        }
        let Some(wanted) = ExternalConfigValue::from_json(value) else {
            return Err(ApiError::BadRequest(format!(
                "`acp_config.{config_id}` must be a value id or a boolean"
            )));
        };
        let options = match self.acp.get(id).await {
            Some(conn) => conn.snapshot().config,
            None => self.offline_config(id).await,
        };
        // Offline with an agent that was never probed, the choice is checked on connect.
        if !options.is_empty() {
            let opt = options.iter().find(|o| o.id == config_id).ok_or_else(|| {
                ApiError::BadRequest(format!("unknown config option `{config_id}`"))
            })?;
            if !opt.accepts(&wanted) {
                return Err(ApiError::BadRequest(format!(
                    "`{value}` is not a value of `{config_id}`"
                )));
            }
        }
        if let Some(conn) = self.acp.get(id).await {
            conn.set_config_option(config_id, wanted.clone())
                .await
                .map_err(|e| ApiError::BadGateway(format!("session/set_config_option: {e}")))?;
            conn.touch();
            remember_config(&self.registry, &conn.agent_id, &conn.snapshot().config).await;
        }
        self.registry
            .acp_agents
            .set_acp_config(id, config_id, Some(&wanted.to_json()))
            .await?;
        self.publish_acp_state(id).await;
        Ok(())
    }

    /// Actively terminates a session's live ACP process/connection so the next prompt starts a
    /// fresh one. Cancels any active runner first so a stuck turn unblocks immediately.
    pub async fn disconnect_acp(&self, id: &str, force: bool) -> Result<bool, ApiError> {
        self.store.load_state(id).await?;
        if !self.acp_binding(id).await.is_acp() {
            return Err(ApiError::BadRequest(
                "ACP disconnect applies to ACP sessions only".into(),
            ));
        }
        let finished = self.active.lock().await.get(id).map(|a| {
            a.cancel.cancel();
            a.finished.clone()
        });
        // Force-close when a runner is active so a wedged `session/prompt` does not wait on
        // `session/close` or `CANCEL_GRACE`.
        let disconnected = self.acp.disconnect(id, force || finished.is_some()).await;
        self.acp.allow_restart(id);
        if let Some(f) = finished {
            let _ = tokio::time::timeout(Duration::from_secs(5), f.cancelled()).await;
        }
        // Cleared once the runner has stopped, so an error it records while exiting does not
        // linger; a stale "agent exited" error no longer applies after the explicit restart.
        self.errors.lock().await.remove(id);
        self.publish_acp_state(id).await;
        Ok(disconnected)
    }

    /// Controls the active goal of an external-agent session (`set`, `pause`, `resume`, `clear`).
    pub async fn control_acp_goal(
        &self,
        id: &str,
        action: GoalAction,
    ) -> Result<Option<GoalSnapshot>, ApiError> {
        let binding = self.acp_binding(id).await;
        if !binding.is_acp() {
            return Err(ApiError::BadRequest(
                "goal control applies to external-agent sessions only".into(),
            ));
        }
        let conn = match self.acp.get(id).await {
            Some(c) => c,
            None => {
                let stored = self.store.load_state(id).await?;
                let cwd = crate::registry::effective_workspace_root(&stored.meta.lineage);
                let spawn_depth =
                    serde_json::from_value::<SessionConfig>(stored.meta.config.clone())
                        .map(|c| c.spawn_depth)
                        .unwrap_or(0);
                let bridge_ctx = crate::external_agent::BridgeSessionContext {
                    project_id: stored.meta.lineage.project_id.clone(),
                    spawn_depth,
                };
                let opened = self
                    .acp
                    .connect(
                        &self.registry,
                        id,
                        &binding,
                        cwd,
                        !stored.state.messages().is_empty(),
                        bridge_ctx,
                    )
                    .await?;
                opened.conn
            }
        };
        let updated = conn.control_goal(action).await.map_err(|e| match e {
            crate::external_agent::driver::ExternalDriverError::Unsupported(msg) => {
                ApiError::Conflict(msg)
            }
            other => ApiError::BadGateway(other.to_string()),
        })?;
        self.publish_acp_state(id).await;
        Ok(updated)
    }

    async fn publish_acp_state(&self, id: &str) {
        let view = self.acp_view(id).await;
        self.hub(id).await.publish(|seq| Envelope::Agent {
            seq,
            event: AgentEvent::AcpStateUpdated {
                state: view.unwrap_or(Value::Null),
            },
        });
    }

    /// The config options last probed for the session's agent, with this chat's own choices as
    /// current values (what the composer shows while the agent is not running).
    async fn offline_config(&self, id: &str) -> Vec<ExternalConfigOption> {
        let binding = self.acp_binding(id).await;
        let Some(agent_id) = &binding.acp_agent_id else {
            return vec![];
        };
        let Ok(agent) = self.registry.acp_agents.get_acp_agent(agent_id).await else {
            return vec![];
        };
        let probed = probed_config(agent.probe.as_ref());
        if probed.is_none() || probed_commands(agent.probe.as_ref()).is_none() {
            self.probe_config_in_background(id, agent.clone());
        }
        let Some(mut options) = probed else {
            return vec![];
        };
        for o in &mut options {
            let Some(v) = binding
                .acp_config
                .get(&o.id)
                .and_then(ExternalConfigValue::from_json)
            else {
                continue;
            };
            o.set_current(&v);
        }
        // A session from before its defaults were recorded (#235) shows what it will get.
        for (config_id, v) in defaults::missing_defaults(&agent, &options, &binding.acp_config) {
            if let (Some(o), Some(v)) = (
                options.iter_mut().find(|o| o.id == config_id),
                ExternalConfigValue::from_json(&v),
            ) {
                o.set_current(&v);
            }
        }
        options
    }

    /// Probes an agent whose config options or slash commands are not known yet (never tested,
    /// or tested before it could open a session), then refreshes the chat. Runs once per agent
    /// and process.
    fn probe_config_in_background(&self, id: &str, agent: AcpAgentRecord) {
        if !agent.enabled || !self.acp.claim_probe(&agent.id) {
            return;
        }
        let Some(m) = self.me.upgrade() else {
            return;
        };
        let id = id.to_string();
        tokio::spawn(async move {
            let report = crate::acp::api::probe(&m, &agent).await;
            if !report.ok || (report.config_options.is_empty() && report.commands.is_empty()) {
                tracing::debug!(agent = %agent.id, error = ?report.error, "ACP probe found no config options or commands");
                return;
            }
            let stored = crate::acp::api::stored_probe(&report, agent.probe.as_ref());
            if let Err(e) = m
                .registry
                .acp_agents
                .set_acp_probe(&agent.id, &stored)
                .await
            {
                tracing::warn!(agent = %agent.id, error = %e, "could not store the ACP probe");
                return;
            }
            m.publish_acp_state(&id).await;
        });
    }

    /// What the chat shows about the session's agent (`None` for native sessions).
    pub async fn acp_view(&self, id: &str) -> Option<Value> {
        let binding = self.acp_binding(id).await;
        if !binding.is_acp() {
            return None;
        }
        let agent = match &binding.acp_agent_id {
            Some(a) => self.registry.acp_agents.get_acp_agent(a).await.ok(),
            None => None,
        };
        let live = self.acp.get(id).await;
        let config = match &live {
            Some(c) => c.snapshot().config,
            None => self.offline_config(id).await,
        };
        let (modes, commands, caps, goal, goal_capability, rate_limits, connected) = match &live {
            Some(c) => {
                let s = c.snapshot();
                let modes: Vec<Value> = s
                    .modes
                    .iter()
                    .flat_map(|m| &m.available_modes)
                    .map(|m| json!({ "id": m.id, "name": m.name, "description": m.description }))
                    .collect();
                (
                    Value::Array(modes),
                    serde_json::to_value(s.commands).unwrap_or(Value::Null),
                    c.raw_capabilities(),
                    s.goal,
                    s.goal_capability,
                    s.rate_limits,
                    true,
                )
            }
            None => (
                agent
                    .as_ref()
                    .and_then(|a| a.probe.as_ref())
                    .and_then(|p| p.get("modes").cloned())
                    .unwrap_or_else(|| json!([])),
                // The commands the agent last advertised, so the slash menu has them before
                // the agent starts.
                agent
                    .as_ref()
                    .and_then(|a| probed_commands(a.probe.as_ref()))
                    .unwrap_or_else(|| json!([])),
                agent
                    .as_ref()
                    .and_then(|a| a.probe.as_ref())
                    .and_then(|p| p.get("capabilities").cloned())
                    .unwrap_or(Value::Null),
                None,
                None,
                None,
                false,
            ),
        };
        let mut view = json!({
            "agent_id": binding.acp_agent_id,
            "agent_name": agent.as_ref().map(|a| a.name.clone()),
            "transport": agent.as_ref().map(|a| a.transport.kind()),
            "protocol": agent.as_ref().map(|a| a.options.protocol.as_str()),
            "acp_session_id": binding.acp_session_id,
            "mode": live.as_ref().and_then(|c| c.current_mode()).or(binding.acp_mode).or_else(|| {
                agent.as_ref().and_then(|a| defaults::initial_mode(a, None))
            }),
            "modes": modes,
            "config_options": config,
            "commands": commands,
            "capabilities": caps,
            "connected": connected,
            "usage": binding.acp_usage,
        });
        if let Some(obj) = view.as_object_mut() {
            if let Some(goal) = goal {
                obj.insert("goal".into(), json!(goal));
            }
            if let Some(cap) = goal_capability {
                obj.insert("goal_capability".into(), json!(cap));
            }
            if let Some(limits) = rate_limits {
                obj.insert("rate_limits".into(), json!(limits));
            }
        }
        Some(view)
    }
}

use oort_agent::LoopInput;

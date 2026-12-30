//! Handing a session's task and workspace to another agent, and getting them back (#200).

use std::path::Path;

use oort_agent::{
    ApprovalDecision, HandoffStatus, HandoffWorktreeMode, Phase, SessionMeta, SessionStatus,
    StoredSession,
};
use oort_storage::acp::ExternalAgentProtocol;
use serde_json::Value;

use super::{ACP_PROVIDER, SessionManager, session_settings};
use crate::api::{ApiError, CreateSessionRequest, InputRequest, SessionSummary, latest_plan};
use crate::external_agent::driver::GoalAction;
use crate::handoff::packet::{self, ContextAttrs, Material};
use crate::handoff::*;
use crate::plan_mode;
use crate::workspace_obs::{WorkspaceRootChanges, git_for, inspect_root_git};
use oort_tools::Group;
use oort_workbench::NamedLocalRoot;

/// What a new session takes over from the one that handed it the task.
#[derive(Debug, Clone, Default)]
pub struct HandoffSeed {
    pub from: String,
    pub mode: HandoffWorktreeMode,
    /// Takeover: the source's own worktree (#106), now shared.
    pub worktree: Option<oort_agent::WorktreeBinding>,
    pub base_commit: Option<String>,
}

impl HandoffSeed {
    pub(super) fn apply(&self, lineage: &mut oort_agent::Lineage) {
        lineage.handoff_from_session_id = Some(self.from.clone());
        lineage.handoff_status = Some(HandoffStatus::Active);
        lineage.handoff_worktree_mode = Some(self.mode);
        lineage.handoff_base_commit = self.base_commit.clone();
    }
}

fn plan_steps(stored: &StoredSession) -> Vec<oort_agent::PlanStep> {
    latest_plan(stored.state.messages())
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default()
}

/// The plan of a pending review (#201) as the user left it.
fn reviewed_plan(
    stored: &StoredSession,
    plan: Option<&PlanHandoff>,
) -> Result<Option<Value>, ApiError> {
    let Some(p) = plan else { return Ok(None) };
    let call = SessionManager::pending_plan(stored, &p.call_id)?;
    Ok(Some(plan_mode::proposed_plan(&call, &p.review)?.0))
}

fn check_text(text: &str) -> Result<(), ApiError> {
    if text.trim().is_empty() {
        return Err(ApiError::BadRequest("the handoff text is empty".into()));
    }
    if text.len() > packet::MAX_PACKET_BYTES {
        return Err(ApiError::BadRequest("the handoff text is too long".into()));
    }
    Ok(())
}

impl SessionManager {
    async fn backend_of(&self, id: &str) -> (Backend, Option<String>) {
        let binding = self.acp_binding(id).await;
        if !binding.is_acp() {
            return (Backend::Native, None);
        }
        let agent = match &binding.acp_agent_id {
            Some(a) => self.registry.acp_agents.get_acp_agent(a).await.ok(),
            None => None,
        };
        let backend = match agent.as_ref().map(|a| a.options.protocol) {
            Some(ExternalAgentProtocol::CodexAppServer) => Backend::CodexAppServer,
            _ => Backend::Acp,
        };
        (backend, agent.map(|a| a.name))
    }

    /// The folder a session works in (its worktree, when it has one), if any.
    async fn work_root(&self, meta: &SessionMeta) -> Option<NamedLocalRoot> {
        let mut roots = self.local_roots_for_lineage(&meta.lineage).await;
        if let Some(w) = &meta.lineage.worktree
            && let Some(i) = roots.iter().position(|r| r.path == Path::new(&w.path))
        {
            return Some(roots.swap_remove(i));
        }
        let i = roots.iter().position(|r| r.is_primary).unwrap_or(0);
        (i < roots.len()).then(|| roots.swap_remove(i))
    }

    async fn work_state(
        &self,
        meta: &SessionMeta,
        base: Option<&str>,
    ) -> Option<WorkspaceRootChanges> {
        let root = self.work_root(meta).await?;
        Some(inspect_root_git(&root, base).await)
    }

    /// Writes a text about `stored` with its own model (reusing a cached answer when the
    /// session's messages and model have not changed, unless `refresh` is set). `Err`: why it has
    /// to be assembled without one.
    async fn distill(
        &self,
        stored: &StoredSession,
        m: &Material<'_>,
        returning: bool,
        refresh: bool,
    ) -> Result<(String, DistillCacheKey), String> {
        let cfg = session_settings(&stored.meta).map_err(|e| e.to_string())?;
        if stored.meta.provider == ACP_PROVIDER {
            return Err("an external agent's session has no model of its own here".into());
        }
        if cfg.provider == "mock" {
            return Err("the offline model cannot write a brief".into());
        }
        let key = DistillCacheKey {
            session_id: stored.meta.id.clone(),
            returning,
            message_count: stored.state.messages().len(),
            model: cfg.model.clone(),
        };
        if !refresh && let Some(cached) = self.handoff_distill_cache.lock().await.get(&key) {
            return Ok((cached, key));
        }
        let model = self
            .registry
            .side_ask_model(&cfg, &stored.meta.id)
            .await
            .map_err(|e| e.to_string())?;
        let text = packet::distill(model.as_ref(), &cfg.model, m, returning).await?;
        Ok((text, key))
    }

    // ----- forward -------------------------------------------------------------------------

    pub async fn handoff_preview(
        &self,
        id: &str,
        req: HandoffPreviewRequest,
    ) -> Result<HandoffPreview, ApiError> {
        let stored = self.store.load_state(id).await?;
        self.check_source(&stored, req.plan.is_some())?;
        let workspace = self.work_state(&stored.meta, None).await;
        let material = Material {
            state: &stored.state,
            plan: plan_steps(&stored),
            approved: reviewed_plan(&stored, req.plan.as_ref())?,
            workspace: workspace.as_ref(),
        };
        let mut fallback_reason = None;
        let mut distilled = None;
        if req.mode == PacketMode::Distilled {
            match self.distill(&stored, &material, false, req.refresh).await {
                Ok((text, key)) => {
                    distilled = packet::distilled_context(&material, id, &text);
                    if distilled.is_some() {
                        self.handoff_distill_cache.lock().await.insert(key, text);
                    } else {
                        fallback_reason = Some("the model's brief was not usable".to_string());
                    }
                }
                Err(e) => fallback_reason = Some(e),
            }
        }
        let mode = match distilled {
            Some(_) => PacketMode::Distilled,
            None => PacketMode::Fast,
        };
        let body = distilled.unwrap_or_else(|| packet::fast_context(&material, id));
        let text = packet::wrap_context(
            &body,
            &ContextAttrs {
                from: id,
                source: self.backend_of(id).await.0,
                target: req.target.target_protocol,
                workspace_mode: req.worktree_mode,
            },
        );
        Ok(HandoffPreview {
            estimated_tokens: oort_agent::breakdown::estimate_tokens(&text),
            token_budget: packet::CONTEXT_BUDGET,
            workspace_summary: packet::workspace_summary(workspace.as_ref()),
            branch: workspace.as_ref().and_then(|w| w.branch.clone()),
            dirty_files_count: workspace.as_ref().map_or(0, |w| w.files.len()),
            packet_markdown: text,
            mode,
            fallback_reason,
        })
    }

    /// Whether the session can give its task away now.
    fn check_source(&self, stored: &StoredSession, with_plan: bool) -> Result<(), ApiError> {
        let conflict = |m: &str| Err(ApiError::Conflict(m.into()));
        let lineage = &stored.meta.lineage;
        super::private::reject_private(&stored.meta.id, "a handoff")?;
        if lineage.parent_session_id.is_some() {
            return conflict("subagent sessions cannot be handed off");
        }
        if lineage.lacks_workspace() {
            return conflict(
                "another session works in this one's workspace; return it or take it back first",
            );
        }
        match &stored.state.phase {
            // A plan under review may be handed off instead of approved.
            Phase::AwaitingApproval { calls, .. }
                if with_plan && calls.iter().all(|c| c.name == oort_tools::PROPOSE_PLAN) => {}
            Phase::AwaitingApproval { .. } => {
                return conflict("a tool call waits for your approval; decide it first");
            }
            Phase::Ready | Phase::ToolsPending { .. } => {
                return conflict("the session is still working; stop it first");
            }
            Phase::Idle | Phase::Halted { .. } => {}
        }
        if stored.state.messages().is_empty() {
            return Err(ApiError::BadRequest(
                "there is nothing to hand off yet".into(),
            ));
        }
        Ok(())
    }

    pub async fn handoff(
        &self,
        id: &str,
        req: HandoffRequest,
    ) -> Result<HandoffResponse, ApiError> {
        check_text(&req.packet_text)?;
        let stored = self.store.load_state(id).await?;
        self.check_source(&stored, req.plan.is_some())?;
        // Validates the review before anything is created.
        reviewed_plan(&stored, req.plan.as_ref())?;
        let takeover = req.worktree_mode == HandoffWorktreeMode::Takeover;
        if req.start_goal && req.target.target_protocol != Backend::CodexAppServer {
            return Err(ApiError::BadRequest(
                "goal mode needs a Codex app-server agent".into(),
            ));
        }
        let root = self.work_root(&stored.meta).await;
        let state = match &root {
            Some(r) => Some(inspect_root_git(r, None).await),
            None => None,
        };
        let head = match &root {
            Some(r) => git_for(r, &["rev-parse", "HEAD"])
                .await
                .filter(|o| o.status.success())
                .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string()),
            None => None,
        };
        let (create, label) = self
            .target_request(&stored, &req, root.as_ref(), state.as_ref(), head)
            .await?;
        let source = self.backend_of(id).await.0;
        let text = packet::wrap_context(
            &req.packet_text,
            &ContextAttrs {
                from: id,
                source,
                target: req.target.target_protocol,
                workspace_mode: req.worktree_mode,
            },
        );

        // Created without a message, so that nothing runs before the files are in place.
        let child = self.create(create).await?;
        let started = async {
            if !takeover && req.carry_uncommitted {
                self.carry_changes(root.as_ref(), state.as_ref(), &child)
                    .await?;
            }
            if takeover {
                self.move_workspace(&[(id, HandoffStatus::HandedOff)])
                    .await?;
            }
            self.input(
                &child,
                InputRequest::Steer {
                    text: text.clone(),
                    attachment_ids: vec![],
                    invoked_skills: vec![],
                    mentioned_files: vec![],
                },
            )
            .await
        }
        .await;
        if let Err(e) = started {
            // Deleting the child also gives the workspace back.
            let worktree = self.child_worktree(&child, takeover).await;
            if let Err(undo) = self.delete(&child).await {
                tracing::warn!(session = %child, error = %undo, "could not undo a failed handoff");
            } else if let Some(rec) = worktree {
                crate::worktree_api::rollback(&self.registry, &rec).await;
            }
            return Err(e);
        }
        if let Some(p) = &req.plan {
            let version = plan_mode::review(stored.state.messages(), &p.call_id).version;
            let content = plan_mode::dismissed(version, &label);
            self.answer_plan(id, &p.call_id, ApprovalDecision::Dismiss { content })
                .await?;
        }
        let goal_error = if req.start_goal {
            let objective = packet::goal_objective(&text);
            self.control_acp_goal(&child, GoalAction::Set { objective })
                .await
                .err()
                .map(|e| e.to_string())
        } else {
            None
        };
        if req.stop_source_process
            && source != Backend::Native
            && let Err(e) = self.disconnect_acp(id, false).await
        {
            tracing::warn!(session = %id, error = %e, "could not stop the source agent");
        }
        self.notify_updated(id).await;
        self.mission.touch(&child);
        let meta = self.store.load_state(&child).await?.meta;
        Ok(HandoffResponse {
            session: SessionSummary {
                bot: self.session_bot(&meta).await,
                automation: None,
                meta,
                active: true,
                failed: false,
            },
            goal_error,
        })
    }

    async fn child_worktree(
        &self,
        child: &str,
        takeover: bool,
    ) -> Option<oort_storage::worktrees::SessionWorktree> {
        if takeover {
            return None;
        }
        let binding = self.lineage(child).await.ok()?.worktree?;
        self.registry.worktrees.get_worktree(&binding.id).await.ok()
    }

    /// The request that creates the receiving session, and what to call its agent.
    async fn target_request(
        &self,
        stored: &StoredSession,
        req: &HandoffRequest,
        root: Option<&NamedLocalRoot>,
        state: Option<&WorkspaceRootChanges>,
        head: Option<String>,
    ) -> Result<(CreateSessionRequest, String), ApiError> {
        let meta = &stored.meta;
        let lineage = &meta.lineage;
        let t = &req.target;
        let nonempty = |s: &Option<String>| {
            s.as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        };
        let mut out = CreateSessionRequest {
            project_id: lineage.project_id.clone(),
            workspace_root: lineage.workspace_root.clone(),
            workspace_ssh_host_id: lineage.workspace_ssh_host_id.clone(),
            remote_node_id: lineage.remote_node_id.clone(),
            approval_policy: Some(req.approval_policy.unwrap_or(meta.approval_policy)),
            session_mode: Some(oort_agent::SessionMode::Act),
            ..Default::default()
        };
        let label = match t.target_protocol {
            Backend::Native => {
                self.native_target(&mut out, stored, req, root.is_some())
                    .await?
            }
            external => {
                let agent_id = nonempty(&t.target_agent_id).ok_or_else(|| {
                    ApiError::BadRequest("choose the agent that takes over".into())
                })?;
                let agent = self.registry.acp_agents.get_acp_agent(&agent_id).await?;
                let is_codex = agent.options.protocol == ExternalAgentProtocol::CodexAppServer;
                if is_codex != (external == Backend::CodexAppServer) {
                    return Err(ApiError::BadRequest(format!(
                        "agent `{}` does not speak {}",
                        agent.name,
                        external.as_str()
                    )));
                }
                out.acp_agent_id = Some(agent_id);
                out.acp_config = req.acp_config.clone();
                agent.name
            }
        };
        let title = meta.title.trim();
        out.title = Some(if title.is_empty() {
            format!("Handoff · {label}")
        } else {
            format!("{title} · {label}")
        });

        let mut seed = HandoffSeed {
            from: meta.id.clone(),
            mode: req.worktree_mode,
            worktree: None,
            base_commit: head.clone(),
        };
        match req.worktree_mode {
            HandoffWorktreeMode::Takeover => seed.worktree = lineage.worktree.clone(),
            HandoffWorktreeMode::ForkWorktree => {
                let root = root.filter(|r| !r.is_remote()).ok_or_else(|| {
                    ApiError::BadRequest(
                        "a new worktree needs a local Git workspace; take the workspace over instead"
                            .into(),
                    )
                })?;
                out.isolation = Some("worktree".into());
                out.worktree_root = Some(root.alias.clone()).filter(|a| !a.is_empty());
                // From the source's current commit, by branch name when it is on one.
                out.worktree_base_ref = state
                    .and_then(|s| s.branch.clone())
                    .filter(|b| b != "HEAD")
                    .or(head);
            }
        }
        out.handoff = Some(seed);
        Ok((out, label))
    }

    /// A native receiver: the preset's setup, else the source's own tools, skills and servers.
    async fn native_target(
        &self,
        out: &mut CreateSessionRequest,
        stored: &StoredSession,
        req: &HandoffRequest,
        has_workspace: bool,
    ) -> Result<String, ApiError> {
        let t = &req.target;
        let cfgs = &self.registry.config;
        let cfg = session_settings(&stored.meta)?;
        let from_native = stored.meta.provider != ACP_PROVIDER;
        let preset = match &t.target_preset_id {
            Some(p) => Some(cfgs.get_preset(p).await?),
            None => None,
        };
        out.preset_id = t.target_preset_id.clone();
        out.provider_id = t.target_provider_id.clone();
        out.model = req.target_model.clone();
        out.reasoning_effort = req.reasoning_effort;
        let mut groups = match &preset {
            Some(p) => p.builtin_groups.clone(),
            None if from_native => stored.meta.lineage.builtin_groups.clone(),
            None => vec![
                Group::CoreUx.as_str().to_string(),
                Group::Utilities.as_str().to_string(),
            ],
        };
        // The receiver gets the source's files, not the preset's folder.
        let workspace = Group::Workspace.as_str();
        groups.retain(|g| g != workspace);
        if has_workspace {
            groups.push(workspace.to_string());
        }
        out.builtin_groups = Some(groups);
        if preset.is_none() {
            if out.provider_id.is_none() {
                if !from_native {
                    return Err(ApiError::BadRequest(
                        "choose a preset or a model for the native session".into(),
                    ));
                }
                out.provider_id = cfg
                    .provider_id
                    .clone()
                    .or_else(|| Some(cfg.provider.clone()));
                out.model = out.model.clone().or_else(|| Some(cfg.model.clone()));
            }
            if from_native {
                out.builtin_tools = Some(cfg.builtin_tools);
                out.widgets = Some(cfg.widgets);
                out.sticker_packs = cfg.sticker_choice.clone();
                // What was deleted since is left out.
                let mut skills = Vec::new();
                for s in &cfg.skills {
                    let one = [s.id.clone()];
                    if self.registry.skills.resolve(&one).await.is_ok() {
                        skills.push(s.id.clone());
                    }
                }
                out.skill_ids = Some(skills);
                let mut servers = Vec::new();
                for b in &cfg.mcp_servers {
                    if cfgs.get_mcp_server(&b.id).await.is_ok_and(|s| s.is_enabled) {
                        servers.push(b.id.clone());
                    }
                }
                out.mcp_server_ids = Some(servers);
            }
        }
        Ok(match (&preset, &out.model) {
            (Some(p), _) => p.name.clone(),
            (None, Some(m)) if !m.trim().is_empty() => m.clone(),
            _ => "Oort".into(),
        })
    }

    /// Copies the source's uncommitted changes into the child's new worktree.
    async fn carry_changes(
        &self,
        source: Option<&NamedLocalRoot>,
        state: Option<&WorkspaceRootChanges>,
        child: &str,
    ) -> Result<(), ApiError> {
        let (Some(source), Some(state)) = (source, state) else {
            return Ok(());
        };
        if state.files.is_empty() {
            return Ok(());
        }
        let dest = self.lineage(child).await?.worktree.ok_or_else(|| {
            ApiError::Internal("the new session has no worktree to copy changes to".into())
        })?;
        oort_tools::worktree::copy_changes(&source.path, Path::new(&dest.path))
            .await
            .map_err(|e| {
                ApiError::Conflict(format!("could not carry uncommitted changes over: {e}"))
            })
    }

    // ----- ownership -----------------------------------------------------------------------

    /// Every branch of the conversation `id` belongs to (editing a message makes new ones), the
    /// visible one first.
    async fn conversation(&self, id: &str) -> Result<Vec<SessionMeta>, ApiError> {
        let meta = self.store.load_state(id).await?.meta;
        let Some(root) = meta.lineage.branch_root_id.clone() else {
            return Ok(vec![meta]);
        };
        let mut group = self.store.list_branch_group(&root).await?;
        if group.is_empty() {
            return Ok(vec![meta]);
        }
        group.sort_by_key(|m| m.is_branch_hidden);
        Ok(group)
    }

    /// Records who owns a handed-off workspace: stored in one transaction, then applied to
    /// running loops and shown in open chats.
    async fn move_workspace(&self, changes: &[(&str, HandoffStatus)]) -> Result<(), ApiError> {
        let mut all: Vec<(String, HandoffStatus)> = Vec::new();
        for (id, status) in changes {
            for m in self.conversation(id).await? {
                all.push((m.id, *status));
            }
        }
        let rows: Vec<(&str, Option<HandoffStatus>)> =
            all.iter().map(|(id, s)| (id.as_str(), Some(*s))).collect();
        self.store.set_handoff_status(&rows).await?;
        for (id, _) in &all {
            let lineage = self.store.load_state(id).await?.meta.lineage;
            if let Some(a) = self.active.lock().await.get(id) {
                a.approval.set_handed_off(lineage.lacks_workspace());
            }
            self.notify_updated(id).await;
        }
        Ok(())
    }

    /// The session that now works in `meta`'s files.
    async fn owner_after(&self, meta: &SessionMeta) -> Result<Option<SessionMeta>, ApiError> {
        let takeover = |m: &SessionMeta| {
            m.lineage.handoff_worktree_mode == Some(HandoffWorktreeMode::Takeover)
        };
        match meta.lineage.handoff_status {
            Some(HandoffStatus::HandedOff) => Ok(self
                .store
                .list_handoff_children(&meta.id)
                .await?
                .into_iter()
                .rev()
                .find(|c| {
                    takeover(c) && c.lineage.handoff_status != Some(HandoffStatus::Returned)
                })),
            Some(HandoffStatus::Returned) if takeover(meta) => {
                match &meta.lineage.handoff_from_session_id {
                    Some(p) => Ok(self.conversation(p).await?.into_iter().next()),
                    None => Ok(None),
                }
            }
            _ => Ok(None),
        }
    }

    /// Takes the workspace back without a delivery: the session that has it now becomes
    /// read-only.
    pub async fn reclaim_workspace(&self, id: &str) -> Result<(), ApiError> {
        let meta = self.store.load_state(id).await?.meta;
        if !meta.lineage.lacks_workspace() {
            return Err(ApiError::Conflict(
                "this session already works in its workspace".into(),
            ));
        }
        let owner = self.owner_after(&meta).await?;
        let mut changes = vec![(id, HandoffStatus::Active)];
        if let Some(o) = &owner {
            if o.lineage.handoff_status == Some(HandoffStatus::HandedOff) {
                return Err(ApiError::Conflict(format!(
                    "`{}` handed the workspace on to a further session; return that one first",
                    o.title
                )));
            }
            self.check_stopped(o).await?;
            let after = if meta.lineage.handoff_status == Some(HandoffStatus::HandedOff) {
                HandoffStatus::Returned
            } else {
                HandoffStatus::HandedOff
            };
            changes.push((&o.id, after));
        }
        self.move_workspace(&changes).await
    }

    async fn check_stopped(&self, meta: &SessionMeta) -> Result<(), ApiError> {
        let busy = matches!(
            meta.status,
            SessionStatus::Running | SessionStatus::NeedsApproval
        );
        if busy && self.active.lock().await.contains_key(&meta.id) {
            return Err(ApiError::Conflict(format!(
                "`{}` is still working; stop it first",
                meta.title
            )));
        }
        Ok(())
    }

    /// Before `id` is deleted: the workspace it took over goes back to where it came from.
    pub(super) async fn release_workspace(&self, meta: &SessionMeta) {
        let l = &meta.lineage;
        let owns = l.handoff_status == Some(HandoffStatus::Active)
            && l.handoff_worktree_mode == Some(HandoffWorktreeMode::Takeover);
        if let (true, false, Some(parent)) =
            (owns, meta.is_branch_hidden, &l.handoff_from_session_id)
            && let Err(e) = self
                .move_workspace(&[(parent, HandoffStatus::Active)])
                .await
        {
            tracing::warn!(session = %parent, error = %e, "could not give the workspace back");
        }
    }

    // ----- return --------------------------------------------------------------------------

    /// The parent a session can return to now.
    async fn return_target(&self, stored: &StoredSession) -> Result<SessionMeta, ApiError> {
        let l = &stored.meta.lineage;
        let parent = l.handoff_from_session_id.as_deref().ok_or_else(|| {
            ApiError::BadRequest("no session handed this one its task (or it was deleted)".into())
        })?;
        match l.handoff_status {
            Some(HandoffStatus::Returned) => {
                return Err(ApiError::Conflict(
                    "this session already returned its result".into(),
                ));
            }
            Some(HandoffStatus::HandedOff) => {
                return Err(ApiError::Conflict(
                    "this session handed its workspace on; get it back first".into(),
                ));
            }
            _ => {}
        }
        self.conversation(parent)
            .await?
            .into_iter()
            .next()
            .ok_or_else(|| ApiError::NotFound(parent.to_string()))
    }

    async fn return_status(&self, id: &str) -> &'static str {
        if self.errors.lock().await.contains_key(id) {
            "failed"
        } else {
            "completed"
        }
    }

    pub async fn return_preview(
        &self,
        id: &str,
        req: ReturnPreviewRequest,
    ) -> Result<ReturnPreview, ApiError> {
        let stored = self.store.load_state(id).await?;
        let parent = self.return_target(&stored).await?;
        let base = stored.meta.lineage.handoff_base_commit.clone();
        let workspace = self.work_state(&stored.meta, base.as_deref()).await;
        let checks = packet::verification(stored.state.messages());
        let material = Material {
            state: &stored.state,
            plan: plan_steps(&stored),
            approved: None,
            workspace: workspace.as_ref(),
        };
        let mut fallback_reason = None;
        let mut distilled = None;
        if req.mode == PacketMode::Distilled {
            match self.distill(&stored, &material, true, req.refresh).await {
                Ok((text, key)) => {
                    distilled = packet::return_body(&material, &checks, Some(&text));
                    if distilled.is_some() {
                        self.handoff_distill_cache.lock().await.insert(key, text);
                    } else {
                        fallback_reason = Some("the model's summary was not usable".to_string());
                    }
                }
                Err(e) => fallback_reason = Some(e),
            }
        }
        let mode = match distilled {
            Some(_) => PacketMode::Distilled,
            None => PacketMode::Fast,
        };
        let body = distilled
            .or_else(|| packet::return_body(&material, &checks, None))
            .unwrap_or_default();
        let text = packet::wrap_return(
            &body,
            id,
            self.backend_of(id).await.0,
            self.return_status(id).await,
        );
        Ok(ReturnPreview {
            parent_session_id: parent.id,
            parent_title: parent.title,
            estimated_tokens: oort_agent::breakdown::estimate_tokens(&text),
            token_budget: packet::RETURN_BUDGET,
            return_markdown: text,
            diff_summary: packet::diff_summary(workspace.as_ref()),
            verification: checks,
            process_alive: self.acp.get(id).await.is_some(),
            mode,
            fallback_reason,
        })
    }

    pub async fn return_handoff(
        &self,
        id: &str,
        req: ReturnRequest,
    ) -> Result<ReturnResponse, ApiError> {
        check_text(&req.return_text)?;
        let stored = self.store.load_state(id).await?;
        let parent = self.return_target(&stored).await?;
        self.check_stopped(&stored.meta).await?;
        let backend = self.backend_of(id).await.0;
        let text = packet::wrap_return(&req.return_text, id, backend, self.return_status(id).await);
        // The workspace changes hands before the parent may act on the delivery.
        let takeover =
            stored.meta.lineage.handoff_worktree_mode != Some(HandoffWorktreeMode::ForkWorktree);
        let mut changes = vec![(id, HandoffStatus::Returned)];
        if takeover {
            changes.push((&parent.id, HandoffStatus::Active));
        }
        self.move_workspace(&changes).await?;
        if req.delivery_mode == DeliveryMode::SendNow
            && let Err(e) = self
                .input(
                    &parent.id,
                    InputRequest::Steer {
                        text: text.clone(),
                        attachment_ids: vec![],
                        invoked_skills: vec![],
                        mentioned_files: vec![],
                    },
                )
                .await
        {
            let mut undo = vec![(id, HandoffStatus::Active)];
            if takeover {
                undo.push((&parent.id, HandoffStatus::HandedOff));
            }
            self.move_workspace(&undo).await?;
            return Err(e);
        }
        if req.stop_child_process
            && backend != Backend::Native
            && let Err(e) = self.disconnect_acp(id, false).await
        {
            tracing::warn!(session = %id, error = %e, "could not stop the returning agent");
        }
        Ok(ReturnResponse {
            parent_session_id: parent.id,
            returned_at: crate::now_ms(),
            return_text: text,
        })
    }

    // ----- view ----------------------------------------------------------------------------

    async fn peer(&self, meta: SessionMeta) -> HandoffPeer {
        let (backend, agent) = self.backend_of(&meta.id).await;
        HandoffPeer {
            running: meta.status == SessionStatus::Running
                && self.active.lock().await.contains_key(&meta.id),
            session_id: meta.id,
            title: meta.title,
            backend,
            agent: agent.unwrap_or(meta.model),
            status: meta.lineage.handoff_status,
            worktree_mode: meta.lineage.handoff_worktree_mode,
        }
    }

    /// The session's handoffs; `None` when it has none.
    pub(super) async fn handoff_view(
        &self,
        meta: &SessionMeta,
    ) -> Result<Option<HandoffView>, ApiError> {
        let children = self.store.list_handoff_children(&meta.id).await?;
        let l = &meta.lineage;
        if children.is_empty() && l.handoff_from_session_id.is_none() && l.handoff_status.is_none()
        {
            return Ok(None);
        }
        let parent = match &l.handoff_from_session_id {
            Some(p) => match self.conversation(p).await {
                Ok(group) => group.into_iter().next(),
                Err(_) => None,
            },
            None => None,
        };
        let parent = match parent {
            Some(p) => Some(self.peer(p).await),
            None => None,
        };
        let mut peers = Vec::with_capacity(children.len());
        for c in children {
            peers.push(self.peer(c).await);
        }
        Ok(Some(HandoffView {
            status: l.handoff_status,
            worktree_mode: l.handoff_worktree_mode,
            workspace_locked: l.lacks_workspace(),
            backend: self.backend_of(&meta.id).await.0,
            parent,
            children: peers,
        }))
    }
}

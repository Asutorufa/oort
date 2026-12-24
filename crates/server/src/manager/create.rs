//! Creating sessions: native setup of tools, skills, project prompt and workspace.

use std::sync::Arc;

use oort_agent::{AgentState, NewSession, Phase, SessionMode, TitleSource};
use oort_llm::Message;

use crate::api::{ApiError, CreateSessionRequest};
use crate::attachments::{check_ids, user_message};
use crate::config::PrefixSource;
use crate::plan_mode;
use crate::registry::Registry;
use oort_agent::Lineage;
use oort_tools::Group;

use super::prefix::{Prefix, PrefixPlan};
use super::{SessionManager, canonical_workspace, private, remote_workspace_path};

impl SessionManager {
    pub async fn create(&self, req: CreateSessionRequest) -> Result<String, ApiError> {
        private::check_create(&req)?;
        let mut worktree = None;
        let acp_agent = req
            .acp_agent_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let res = match acp_agent {
            Some(agent) => {
                self.create_acp_session(req, &agent, &mut worktree, Default::default())
                    .await
            }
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

    pub(super) async fn create_session(
        &self,
        req: CreateSessionRequest,
        created_worktree: &mut Option<oort_storage::worktrees::SessionWorktree>,
    ) -> Result<String, ApiError> {
        let handoff = req.handoff.clone();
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
        let session_mode = req
            .session_mode
            .or(preset.as_ref().map(|p| p.session_mode))
            .unwrap_or_default();
        // Fail fast on unusable keys and unreachable servers, before anything is stored.
        let source = PrefixSource::of(&req, effective_preset_id.clone());
        let mut choices = self.choose(&source, preset.as_ref(), session_mode).await?;
        if req.ephemeral {
            private::restrict(&mut choices.groups);
        }
        let requested_root = req
            .workspace_root
            .clone()
            .or_else(|| preset.as_ref().and_then(|p| p.workspace_root.clone()))
            .filter(|r| !r.trim().is_empty());
        // A preset's several folders (or a read-only one) mount as named roots, unless the
        // request names its own root or a Project brings its roots.
        let preset_roots = match &preset {
            Some(p)
                if project.is_none()
                    && req.workspace_root.is_none()
                    && choices.groups.contains(&Group::Workspace)
                    && crate::preset_roots::needs_named_roots(&p.workspace_roots) =>
            {
                crate::preset_roots::resolve(&p.workspace_roots)?
            }
            _ => Vec::new(),
        };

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
        choices.cap.check_workspace(!project_roots.is_empty())?;
        let (workspace_root, workspace_ssh_host_id, local_roots) = if !project_roots.is_empty() {
            if !choices.groups.contains(&Group::Workspace) {
                choices.groups.push(Group::Workspace);
                choices.groups.sort();
            }
            // Only a local root may become the session's `workspace_root` (MCP roots, rules).
            let primary_local = project_roots
                .iter()
                .filter(|r| r.ssh.is_none())
                .find(|r| r.is_primary)
                .or_else(|| project_roots.iter().find(|r| r.ssh.is_none()))
                .map(|r| r.path.display().to_string());
            (primary_local, None, project_roots)
        } else if !preset_roots.is_empty() {
            let primary = preset_roots
                .iter()
                .find(|r| r.is_primary)
                .map(|r| r.path.clone());
            (primary, None, crate::preset_roots::named(&preset_roots))
        } else {
            match (
                choices.groups.contains(&Group::Workspace),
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
                    let named = oort_workbench::NamedLocalRoot {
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
                    let named = oort_workbench::NamedLocalRoot::local(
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
                let target =
                    crate::worktree_api::pick_root(&local_roots, req.worktree_root.as_deref())?;
                Some(crate::worktree_api::WorktreePlan {
                    root_alias: target.alias.clone(),
                    source_path: target.path.display().to_string(),
                    base_ref: req.worktree_base_ref.clone(),
                    title_hint: nonempty(req.worktree_hint.clone())
                        .or_else(|| nonempty(req.title.clone()))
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
        Registry::check_provider(&provider, &model)?;
        let mut bindings = self.registry.bind_servers(&choices.server_ids).await?;
        self.registry.fold_bindings(&mut bindings).await;

        let session_id = if req.ephemeral {
            format!("{}{}", oort_agent::PRIVATE_SESSION_PREFIX, crate::new_id())
        } else {
            crate::new_id()
        };
        let worktree = match worktree_plan {
            Some(plan) => {
                let rec =
                    crate::worktree_api::create_for_session(&self.registry, &session_id, plan)
                        .await?;
                *created_worktree = Some(rec.clone());
                Some(rec.binding())
            }
            // A takeover (#200) works on in the source's worktree.
            None => handoff.as_ref().and_then(|h| h.worktree.clone()),
        };
        let wt_lineage = Lineage {
            workspace_root: workspace_root.clone(),
            workspace_ssh_host_id: workspace_ssh_host_id.clone(),
            worktree: worktree.clone(),
            ..Default::default()
        };
        let native_web_search = enabled_server_tools
            .as_ref()
            .unwrap_or(&provider.default_server_tools)
            .web_search_enabled();
        let prefix = self
            .build_prefix(
                &choices,
                PrefixPlan {
                    session_id: &session_id,
                    provider: &provider,
                    model: model.clone(),
                    bindings,
                    native_web_search,
                    spawn_depth: req.spawn_depth,
                    max_context_tokens: req
                        .max_context_tokens
                        .or(provider.defaults.context_window)
                        .unwrap_or_else(|| {
                            crate::catalog::default_context_window(&provider, &model)
                        }),
                    max_tokens: req.max_tokens,
                    project: project.as_ref(),
                    local_roots,
                    lineage: &wt_lineage,
                    preset_roots: &preset_roots,
                    source,
                },
            )
            .await?;
        let Prefix {
            system_prompt,
            frozen,
            cfg,
            local_roots,
            project_docs_scope,
        } = prefix;
        check_ids(&req.attachment_ids)?;
        let uploads = self.unsent_attachments(&req.attachment_ids).await?;
        let session_ctx = crate::session_mentions::SessionMentionContext {
            store: self.store.clone(),
            current_session_id: None,
            project_docs: project
                .as_ref()
                .map(|p| oort_project_docs::ProjectDocsScope {
                    store: self.registry.project_docs.clone(),
                    project_id: p.id.clone(),
                }),
            project_doc_tools: project_docs_scope.is_some(),
        };
        let mention_blocks = crate::mentions::render_mentions_multi_root_with_sessions(
            &local_roots,
            &req.mentioned_files,
            Some(self.registry.as_ref()),
            Some(&session_ctx),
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
            .then(|| {
                let can_propose = frozen
                    .definitions()
                    .iter()
                    .any(|d| d.name == oort_tools::PROPOSE_PLAN);
                let text = text.unwrap_or_default();
                let text = match session_mode {
                    SessionMode::Act => text,
                    mode => format!("{}\n\n{text}", plan_mode::directive(mode, can_propose)),
                };
                user_message(&uploads, text)
            })
            .into_iter()
            .collect();
        let mut state = AgentState::with_tools(system_prompt, initial, &frozen);
        if req.defer_run {
            state.phase = Phase::Idle;
        }
        // A title given by the caller is theirs; otherwise one is generated (the preset's name
        // stands in until then).
        let (title, title_source) = match nonempty(req.title.clone()) {
            Some(title) => (title, TitleSource::Manual),
            None => (
                preset.as_ref().map(|p| p.name.clone()).unwrap_or_default(),
                TitleSource::Default,
            ),
        };
        let mut lineage = Lineage {
            workspace_root,
            workspace_ssh_host_id: workspace_ssh_host_id.clone(),
            builtin_groups: choices
                .groups
                .iter()
                .map(|g| g.as_str().to_string())
                .collect(),
            project_id: project.as_ref().map(|p| p.id.clone()),
            worktree,
            workspace_roots: preset_roots.clone(),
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
        };
        if let Some(h) = &handoff {
            h.apply(&mut lineage);
        }
        let meta = NewSession {
            id: Some(session_id.clone()),
            title,
            title_source,
            provider: cfg.provider.clone(),
            model,
            config: serde_json::to_value(&cfg).map_err(|e| ApiError::Internal(e.to_string()))?,
            approval_policy,
            lineage,
            reasoning_effort,
            enabled_server_tools,
            session_mode,
        };
        let id = self.store.create_session(meta, &state).await?;
        self.private.touch(&id);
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
            !req.ephemeral && choices.groups.contains(&Group::Workspace),
            &requested_root,
            &workspace_ssh_host_id,
        ) {
            crate::fs_api::remember(&self.registry.workspaces, root).await;
        }
        if !req.defer_run {
            self.ensure_active(&id).await?;
        }
        Ok(id)
    }
}

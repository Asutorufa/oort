//! Creating sessions: native setup of tools, skills, project prompt and workspace.

use std::sync::Arc;

use oort_agent::{AgentState, FrozenToolset, NewSession, SessionMode, TitleSource, Visuals};
use oort_llm::Message;

use crate::api::{ApiError, CreateSessionRequest};
use crate::attachments::{check_ids, user_message};
use crate::config::{SessionConfig, SkillBinding};
use crate::plan_mode;
use crate::registry::{Registry, ToolSelection, parse_groups};
use crate::session_tools::RENDER_WIDGET;
use oort_agent::Lineage;
use oort_tools::Group;

use super::{SessionManager, canonical_workspace, remote_workspace_path};

impl SessionManager {
    pub async fn create(&self, req: CreateSessionRequest) -> Result<String, ApiError> {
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
        let mut server_ids = req
            .mcp_server_ids
            .clone()
            .or_else(|| preset.as_ref().map(|p| p.mcp_server_ids.clone()))
            .unwrap_or_default();
        if req.plugin_mcp {
            self.registry.add_plugin_servers(&mut server_ids).await;
        }
        crate::bots::Cap::of(preset.as_ref())?.clamp_servers(&mut server_ids);
        let builtin = req
            .builtin_tools
            .or(preset.as_ref().map(|p| p.builtin_tools))
            .unwrap_or(true);
        // A bot's persona is frozen in front of its own instructions (#256).
        let system_prompt = req
            .system_prompt
            .clone()
            .or_else(|| {
                preset
                    .as_ref()
                    .map(|p| crate::bots::persona_prompt(p, &p.system_prompt))
            })
            .unwrap_or_default();
        let memory = crate::bots::MemoryPolicy::of(preset.as_ref());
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
        // A Named Bot's allowlists are a hard cap, whatever the request asks for (#256).
        let cap = crate::bots::Cap::of(preset.as_ref())?;
        let session_mode = req
            .session_mode
            .or(preset.as_ref().map(|p| p.session_mode))
            .unwrap_or_default();
        // A session with tools that starts in Plan Mode can propose plans.
        if session_mode == SessionMode::Plan
            && !groups.is_empty()
            && !groups.contains(&Group::CoreUx)
        {
            groups.push(Group::CoreUx);
            groups.sort();
        }
        cap.clamp_groups(&mut groups);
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
                    && groups.contains(&Group::Workspace)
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
        cap.check_workspace(!project_roots.is_empty())?;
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
        } else if !preset_roots.is_empty() {
            let primary = preset_roots
                .iter()
                .find(|r| r.is_primary)
                .map(|r| r.path.clone());
            (primary, None, crate::preset_roots::named(&preset_roots))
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
            // A takeover (#200) works on in the source's worktree.
            None => handoff.as_ref().and_then(|h| h.worktree.clone()),
        };
        let wt_lineage = Lineage {
            workspace_root: workspace_root.clone(),
            workspace_ssh_host_id: workspace_ssh_host_id.clone(),
            worktree: worktree.clone(),
            ..Default::default()
        };
        // Stickers (#45): the request's or preset's packs, else every pack switched on for the
        // AI. The palette is sampled for this session and frozen into its prompt.
        let sticker_choice = req
            .sticker_packs
            .clone()
            .or_else(|| preset.as_ref().and_then(|p| p.sticker_packs.clone()));
        let sticker_packs = self
            .registry
            .stickers
            .ai_packs(sticker_choice.as_deref())
            .await?;
        let (palette, sticker_total) = self
            .registry
            .stickers
            .palette(&sticker_packs, &session_id)
            .await?;
        let sticker_packs = if palette.is_empty() {
            Vec::new()
        } else {
            sticker_packs
        };
        // L2 search for libraries larger than the palette, and in sessions that can make
        // stickers (`self_config`), so ones made mid-session are found at once.
        let has_tools = builtin || !skills.is_empty() || !groups.is_empty() || !bindings.is_empty();
        let sticker_search = (has_tools
            && (sticker_total > palette.len() || groups.contains(&Group::SelfConfig)))
        .then(|| crate::stickers::StickerScope {
            packs: sticker_packs.clone(),
            choice: sticker_choice.clone(),
        });
        // The project's knowledge base (#109): a manifest in `<project>` and two read-only
        // tools, frozen in only when the project has indexed documents now.
        let project_documents = match project.as_ref() {
            Some(p) => {
                self.registry
                    .project_docs
                    .list_project_documents(&p.id)
                    .await?
            }
            None => Vec::new(),
        };
        let project_docs_scope = project
            .as_ref()
            .filter(|_| has_tools && project_documents.iter().any(|d| d.is_ready()))
            .map(|p| crate::project_docs::ProjectDocsScope {
                store: self.registry.project_docs.clone(),
                project_id: p.id.clone(),
            });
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
                    skills: !skills.is_empty(),
                    mcp: &bindings,
                    groups: groups.clone(),
                    workspace_root: local_workspace_root,
                    workspace: workspace_set,
                    runtime: None,
                    depth: 0,
                    spawn_depth: req.spawn_depth,
                    frozen: None,
                    stickers: sticker_search.clone(),
                    instructions: None,
                    project_docs: project_docs_scope.clone(),
                    memory: memory.clone(),
                    native_web_search: enabled_server_tools
                        .as_ref()
                        .unwrap_or(&provider.default_server_tools)
                        .web_search_enabled(),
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
            sticker_packs: sticker_packs.clone(),
            sticker_choice: sticker_choice.clone(),
            spawn_depth: req.spawn_depth,
            memory,
        };
        // Inject `<project>` context (named roots + discovered AGENTS.md / CLAUDE.md + UI override)
        // when bound to a Project (#62, #207). Frozen once at session creation for 100% prefix cache.
        let project_section = if let Some(proj) = project.as_ref() {
            let mut proj_for_discovery = proj.clone();
            // Respect worktree path override if one was created for a root.
            for lr in &local_roots {
                if lr.ssh.is_none()
                    && let Some(pr) = proj_for_discovery
                        .roots
                        .iter_mut()
                        .find(|r| r.alias == lr.alias)
                {
                    pr.path = lr.path.display().to_string();
                }
            }
            let report = tokio::task::spawn_blocking(move || {
                crate::projects_api::discover_for_project(&proj_for_discovery, false)
            })
            .await
            .map_err(|e| ApiError::Internal(e.to_string()))?;
            let manifest = project_docs_scope
                .as_ref()
                .and_then(|_| crate::project_docs::manifest_section(&project_documents));
            Some(format_project_prompt(proj, &report, manifest.as_deref()))
        } else {
            None
        };
        let system_prompt = match project_section {
            Some(section) if !section.is_empty() => {
                if system_prompt.trim().is_empty() {
                    section
                } else {
                    format!("{system_prompt}\n\n{section}")
                }
            }
            _ => system_prompt,
        };
        let remote_note = match (remote_note, preset_roots.is_empty()) {
            (None, false) => Some(crate::preset_roots::prompt_note(&preset_roots)),
            (note, _) => note,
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
        let system_prompt = match crate::stickers::prompt_section(
            &palette,
            sticker_total,
            sticker_search.is_some(),
        ) {
            Some(section) if system_prompt.trim().is_empty() => section,
            Some(section) => format!("{system_prompt}\n\n{section}"),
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
        let session_ctx = crate::session_mentions::SessionMentionContext {
            store: self.store.clone(),
            current_session_id: None,
            project_docs: project
                .as_ref()
                .map(|p| crate::project_docs::ProjectDocsScope {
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
        let mut lineage = Lineage {
            workspace_root,
            workspace_ssh_host_id: workspace_ssh_host_id.clone(),
            builtin_groups: groups.iter().map(|g| g.as_str().to_string()).collect(),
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
}

/// The system prompt section describing the session's project, its roots, and frozen
/// project instructions (global -> UI override -> primary root -> secondary roots, #62, #207).
fn format_project_prompt(
    project: &oort_storage::projects::Project,
    report: &oort_tools::DiscoveryReport,
    documents: Option<&str>,
) -> String {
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
    if let Some(manifest) = documents {
        out.push_str(manifest);
    }
    out.push_str("</project>");

    let inst_sections = report.render_prompt_sections(project.instructions.as_deref());
    if !inst_sections.is_empty() {
        out.push_str("\n\n");
        out.push_str(&inst_sections);
    }
    out
}

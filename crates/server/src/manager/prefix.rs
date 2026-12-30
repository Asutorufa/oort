//! A native session's frozen prefix (system prompt, tool catalog and config): derived at
//! creation, and again on request by "Refresh tools & prompt" ([`super::refresh`]).

use oort_agent::{FrozenToolset, Lineage, PresetRecord, ProviderRecord, SessionMode, Visuals};
use oort_tools::{Group, RemoteHost};

use crate::api::ApiError;
use crate::bots::{Cap, MemoryPolicy};
use crate::config::{McpBinding, PrefixSource, SessionConfig, SkillBinding};
use crate::registry::{ToolSelection, parse_groups};
use crate::session_tools::RENDER_WIDGET;
use oort_workbench::NamedLocalRoot;

use super::SessionManager;

/// What a session is made of once its request (or stored [`PrefixSource`]) is read over its
/// bot or preset.
pub(super) struct Choices<'a> {
    pub server_ids: Vec<String>,
    pub builtin: bool,
    /// The request's own prompt, else the bot's persona and instructions.
    pub base_prompt: String,
    pub memory: Option<MemoryPolicy>,
    pub visuals: Visuals,
    pub widgets: bool,
    pub skills: Vec<oort_skills::Skill>,
    pub groups: Vec<Group>,
    pub sticker_choice: Option<Vec<String>>,
    /// A Named Bot's allowlists: a hard cap, whatever the request asks for (#256).
    pub cap: Cap<'a>,
}

/// Everything else a prefix is built from.
pub(super) struct PrefixPlan<'a> {
    pub session_id: &'a str,
    pub provider: &'a ProviderRecord,
    /// Stored in the config as the model the session was made with.
    pub model: String,
    pub bindings: Vec<McpBinding>,
    pub native_web_search: bool,
    pub spawn_depth: u32,
    pub max_context_tokens: u64,
    pub max_tokens: Option<u32>,
    pub project: Option<&'a oort_storage::projects::Project>,
    /// The session's roots, its worktree already applied.
    pub local_roots: Vec<NamedLocalRoot>,
    /// Workspace root, SSH host and worktree of the session.
    pub lineage: &'a Lineage,
    /// A standalone session's several folders (from its preset).
    pub preset_roots: &'a [oort_agent::WorkspaceRootSpec],
    pub source: PrefixSource,
}

pub(super) struct Prefix {
    pub system_prompt: String,
    pub frozen: FrozenToolset,
    pub cfg: SessionConfig,
    pub local_roots: Vec<NamedLocalRoot>,
    pub project_docs_scope: Option<oort_project_docs::ProjectDocsScope>,
}

impl PrefixSource {
    /// The request's own choices.
    pub(super) fn of(req: &crate::api::CreateSessionRequest, preset_id: Option<String>) -> Self {
        Self {
            preset_id,
            system_prompt: req.system_prompt.clone(),
            mcp_server_ids: req.mcp_server_ids.clone(),
            plugin_mcp: req.plugin_mcp,
            builtin_tools: req.builtin_tools,
            builtin_groups: req.builtin_groups.clone(),
            skill_ids: req.skill_ids.clone(),
            visuals: req.visuals,
            widgets: req.widgets,
            sticker_packs: req.sticker_packs.clone(),
            outreach: req.outreach,
        }
    }

    /// What an existing session uses now, for one that stored no source (or whose bot is
    /// gone). Its prompt cannot be told apart from what was appended to it.
    pub(super) fn of_session(cfg: &SessionConfig, lineage: &Lineage) -> Self {
        Self {
            preset_id: None,
            system_prompt: None,
            mcp_server_ids: Some(cfg.mcp_servers.iter().map(|b| b.id.clone()).collect()),
            plugin_mcp: false,
            builtin_tools: Some(cfg.builtin_tools),
            builtin_groups: Some(lineage.builtin_groups.clone()),
            skill_ids: Some(cfg.skills.iter().map(|s| s.id.clone()).collect()),
            visuals: None,
            widgets: Some(cfg.widgets),
            sticker_packs: cfg.sticker_choice.clone(),
            outreach: Default::default(),
        }
    }

    /// Fills what this source leaves to a bot that is gone with what the session uses now.
    pub(super) fn or(self, fallback: Self) -> Self {
        Self {
            preset_id: self.preset_id,
            system_prompt: self.system_prompt.or(fallback.system_prompt),
            mcp_server_ids: self.mcp_server_ids.or(fallback.mcp_server_ids),
            plugin_mcp: self.plugin_mcp || fallback.plugin_mcp,
            builtin_tools: self.builtin_tools.or(fallback.builtin_tools),
            builtin_groups: self.builtin_groups.or(fallback.builtin_groups),
            skill_ids: self.skill_ids.or(fallback.skill_ids),
            visuals: self.visuals.or(fallback.visuals),
            widgets: self.widgets.or(fallback.widgets),
            sticker_packs: self.sticker_packs.or(fallback.sticker_packs),
            outreach: self.outreach,
        }
    }
}

/// Appends `section` to `prompt`, a blank line apart.
fn append(prompt: String, section: Option<String>) -> String {
    match section {
        Some(section) if prompt.trim().is_empty() => section,
        Some(section) => format!("{prompt}\n\n{section}"),
        None => prompt,
    }
}

impl SessionManager {
    /// Reads `src` over `preset`.
    pub(super) async fn choose<'a>(
        &self,
        src: &PrefixSource,
        preset: Option<&'a PresetRecord>,
        session_mode: SessionMode,
    ) -> Result<Choices<'a>, ApiError> {
        let cap = Cap::of(preset)?;
        let mut server_ids = src
            .mcp_server_ids
            .clone()
            .or_else(|| preset.map(|p| p.mcp_server_ids.clone()))
            .unwrap_or_default();
        if src.plugin_mcp {
            self.registry.add_plugin_servers(&mut server_ids).await;
        }
        cap.clamp_servers(&mut server_ids);
        let builtin = src
            .builtin_tools
            .or(preset.map(|p| p.builtin_tools))
            .unwrap_or(true);
        // A bot's persona is frozen in front of its own instructions (#256).
        let base_prompt = src
            .system_prompt
            .clone()
            .or_else(|| preset.map(|p| crate::bots::persona_prompt(p, &p.system_prompt)))
            .unwrap_or_default();
        let visuals = src
            .visuals
            .or(preset.map(|p| p.visuals))
            .unwrap_or_default();
        let widgets = visuals != Visuals::Off && src.widgets.unwrap_or(true);
        let skill_ids = src
            .skill_ids
            .clone()
            .or_else(|| preset.map(|p| p.skill_ids.clone()))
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
        let group_names = src
            .builtin_groups
            .clone()
            .or_else(|| preset.map(|p| p.builtin_groups.clone()))
            .unwrap_or_default();
        let mut groups = parse_groups(&group_names)?;
        // A session with tools that starts in Plan Mode can propose plans.
        if session_mode == SessionMode::Plan
            && !groups.is_empty()
            && !groups.contains(&Group::CoreUx)
        {
            groups.push(Group::CoreUx);
            groups.sort();
        }
        cap.clamp_groups(&mut groups);
        Ok(Choices {
            server_ids,
            builtin,
            base_prompt,
            memory: MemoryPolicy::of(preset),
            visuals,
            widgets,
            skills,
            groups,
            sticker_choice: src
                .sticker_packs
                .clone()
                .or_else(|| preset.and_then(|p| p.sticker_packs.clone())),
            cap,
        })
    }

    /// Freezes the tool catalog and assembles the system prompt. Deterministic for the same
    /// inputs: the catalog is name-sorted and the sticker palette is seeded by the session id.
    pub(super) async fn build_prefix(
        &self,
        choices: &Choices<'_>,
        plan: PrefixPlan<'_>,
    ) -> Result<Prefix, ApiError> {
        let PrefixPlan {
            session_id,
            provider,
            model,
            bindings,
            native_web_search,
            spawn_depth,
            max_context_tokens,
            max_tokens,
            project,
            mut local_roots,
            lineage,
            preset_roots,
            source,
        } = plan;
        let unattended = source.plugin_mcp;
        let private = oort_agent::is_private_session(session_id);
        let groups = &choices.groups;
        let skills = &choices.skills;
        let outreach = match &choices.memory {
            _ if !source.outreach.is_nothing() => source.outreach,
            Some(bot) if !unattended && !private && spawn_depth == 0 => {
                crate::proactive::tools::Offer::to_bot(&self.registry, &bot.bot_id).await?
            }
            _ => crate::proactive::tools::Offer::Nothing,
        };
        let remote_note = local_roots
            .iter()
            .filter(|_| project.is_none())
            .find_map(|r| Some((r.remote.as_ref()?.host(), r)))
            .map(|(host, r)| {
                let place = match &host {
                    RemoteHost::Ssh(name) => format!("remote SSH host `{name}`"),
                    RemoteHost::Node(name) => format!("remote machine `{name}`"),
                };
                format!(
                    "<workspace>\nThe workspace root `{}` is on the {place}. \
                     File tools and run_command operate on that host.\n</workspace>",
                    r.path.display()
                )
            });
        // Stickers (#45): the request's or preset's packs, else every pack switched on for the
        // AI. The palette is sampled for this session and frozen into its prompt.
        let sticker_choice = choices.sticker_choice.clone();
        let sticker_packs = self
            .registry
            .stickers
            .ai_packs(sticker_choice.as_deref())
            .await?;
        let (palette, sticker_total) = self
            .registry
            .stickers
            .palette(&sticker_packs, session_id)
            .await?;
        let sticker_packs = if palette.is_empty() {
            Vec::new()
        } else {
            sticker_packs
        };
        // L2 search for libraries larger than the palette, and in sessions that can make
        // stickers (`self_config`), so ones made mid-session are found at once.
        let has_tools =
            choices.builtin || !skills.is_empty() || !groups.is_empty() || !bindings.is_empty();
        let sticker_search = (has_tools
            && (sticker_total > palette.len() || groups.contains(&Group::SelfConfig)))
        .then(|| oort_stickers::StickerScope {
            packs: sticker_packs.clone(),
            choice: sticker_choice.clone(),
        });
        // The project's knowledge base (#109): a manifest in `<project>` and two read-only
        // tools, frozen in only when the project has indexed documents now.
        let project_documents = match project {
            Some(p) => {
                self.registry
                    .project_docs
                    .list_project_documents(&p.id)
                    .await?
            }
            None => Vec::new(),
        };
        let project_docs_scope = project
            .filter(|_| has_tools && project_documents.iter().any(|d| d.is_ready()))
            .map(|p| oort_project_docs::ProjectDocsScope {
                store: self.registry.project_docs.clone(),
                project_id: p.id.clone(),
            });
        crate::registry::apply_worktree(lineage, &mut local_roots);
        let workspace_set = crate::registry::workspace_set_from(&local_roots);
        let local_workspace_root = crate::registry::local_workspace_root(lineage);
        let live = self
            .registry
            .live_executor(
                &ToolSelection {
                    builtin: choices.builtin,
                    widgets: choices.widgets,
                    widgets_off: choices.visuals == Visuals::Off,
                    skills: !skills.is_empty(),
                    mcp: &bindings,
                    groups: groups.clone(),
                    workspace_root: local_workspace_root,
                    workspace: workspace_set,
                    runtime: None,
                    depth: 0,
                    spawn_depth,
                    frozen: None,
                    stickers: sticker_search.clone(),
                    instructions: None,
                    project_docs: project_docs_scope.clone(),
                    memory: choices.memory.clone(),
                    private,
                    native_web_search,
                    outreach,
                },
                true,
            )
            .await?;
        // The only place a catalog is frozen: sorted now, never derived again until a refresh.
        let frozen = FrozenToolset::freeze(live.as_ref())
            .map_err(|e| ApiError::BadRequest(e.to_string()))?;

        let folded_prompt = self.registry.folded_prompt(&bindings).await;
        let cfg = SessionConfig {
            provider: provider.kind.as_str().into(),
            provider_id: Some(provider.id.clone()),
            model,
            max_context_tokens,
            max_tokens,
            builtin_tools: choices.builtin,
            mcp_servers: bindings,
            approval: None,
            widgets: choices.widgets,
            skills: skills
                .iter()
                .map(|s| SkillBinding {
                    id: s.id.clone(),
                    name: s.name.clone(),
                })
                .collect(),
            sticker_packs: sticker_packs.clone(),
            sticker_choice,
            spawn_depth,
            memory: choices.memory.clone(),
            prefix_source: Some(source),
        };
        // Inject `<project>` context (named roots + discovered AGENTS.md / CLAUDE.md + UI
        // override) when bound to a Project (#62, #207), frozen for 100% prefix cache.
        let project_section = match project {
            Some(proj) => {
                let mut proj_for_discovery = proj.clone();
                // Respect worktree path override if one was created for a root.
                for lr in &local_roots {
                    if !lr.is_remote()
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
                    .and_then(|_| oort_project_docs::manifest_section(&project_documents));
                Some(format_project_prompt(proj, &report, manifest.as_deref()))
            }
            None => None,
        };
        let system_prompt = append(
            choices.base_prompt.clone(),
            project_section.filter(|s| !s.is_empty()),
        );
        let remote_note = match (remote_note, preset_roots.is_empty()) {
            (None, false) => Some(crate::preset_roots::prompt_note(preset_roots)),
            (note, _) => note,
        };
        let system_prompt = append(system_prompt, remote_note);
        let system_prompt = append(
            system_prompt,
            lineage
                .worktree
                .as_ref()
                .map(crate::worktree_api::prompt_note),
        );
        // The visual policy is part of the frozen prompt, only when the tool is in the catalog.
        let offers_widgets = frozen.definitions().iter().any(|d| d.name == RENDER_WIDGET);
        let system_prompt = append(
            system_prompt,
            oort_widgets::policy(choices.visuals)
                .filter(|_| offers_widgets)
                .map(str::to_string),
        );
        // The memory policy is also frozen into the prompt whenever memory tools are offered.
        let offers_memory = frozen.definitions().iter().any(|d| {
            d.name == oort_tools::builtin::memory::MEMORY_SAVE
                || d.name == oort_tools::builtin::memory::MEMORY_SEARCH
        });
        let system_prompt = append(
            system_prompt,
            offers_memory.then(|| {
                use oort_tools::builtin::memory::{POLICY, READ_ONLY_POLICY};
                if private { READ_ONLY_POLICY } else { POLICY }.to_string()
            }),
        );
        // Nobody reviews the proposals of a schedule or trigger (`plugin_mcp` marks those).
        let proposes_skills = !unattended
            && frozen
                .definitions()
                .iter()
                .any(|d| d.name == oort_tools::builtin::save_skill::SAVE_SKILL)
            && self
                .registry
                .skills
                .store()
                .get_skill_settings()
                .await?
                .suggest_updates;
        let system_prompt = append(
            system_prompt,
            proposes_skills.then(|| oort_tools::builtin::save_skill::POLICY.to_string()),
        );
        let system_prompt = append(
            system_prompt,
            oort_stickers::prompt_section(&palette, sticker_total, sticker_search.is_some()),
        );
        // Progressive disclosure: only the sorted name/description index is frozen into the
        // prefix; bodies come later through `load_skill` or `/name`.
        let system_prompt = append(
            system_prompt,
            (!skills.is_empty()).then(|| oort_skills::index_text(skills)),
        );
        // Last, so that subagents can take it over from the end of the prompt.
        let system_prompt = append(system_prompt, folded_prompt);
        Ok(Prefix {
            system_prompt,
            frozen,
            cfg,
            local_roots,
            project_docs_scope,
        })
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
            if r.remote_node_id.is_some() {
                tags.push("remote-node");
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

use std::collections::BTreeMap;
use std::sync::Arc;

use oort_agent::{
    Agent, AgentEvent, AgentState, CompositeToolExecutor, LlmCompactor, LocalToolExecutor,
    McpServerRecord, Namespace, PersistenceHook, PinnedToolExecutor, RuleBasedCompactor,
    SessionStore, ToolExecutor, TracingHook,
};
use oort_mcp::{McpConfig, ServerEntry};
use oort_storage::analytics::CallPurpose;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use super::*;
use crate::api::ApiError;
use crate::approval::ApprovalHandle;
use crate::config::{McpBinding, SessionConfig};
use crate::deliverables::DeliveringExecutor;
use crate::metering::MeteredExecutor;
use crate::save_attachment::{AttachmentSource, SaveAttachment};
use crate::session_tools;
use crate::subagent::{SpawnSubagent, SubagentRuntime};
use crate::title::TitleHook;
use oort_agent::Lineage;
use oort_mcp::lazy::{LazyMcpExecutor, McpHandle};
use oort_mcp::proxy as mcp_proxy;
use oort_mcp::proxy::{FoldedServer, LiveServers, McpProxy, McpResourceProxy, ResourceServer};
use oort_tools::Group;

impl Registry {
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

    /// Adds the MCP servers of active plugins that are switched on and start; the others are
    /// left out with a warning, so that an unattended run does not fail on them.
    pub async fn add_plugin_servers(&self, ids: &mut Vec<String>) {
        let mut more = self.plugins.active_mcp_ids();
        more.retain(|id| !ids.contains(id));
        ids.extend(self.reachable_servers(&more).await);
    }

    /// Those of `ids` that are switched on and start; the others are left out with a warning.
    pub async fn reachable_servers(&self, ids: &[String]) -> Vec<String> {
        let checks = ids.iter().map(async |id| {
            let rec = match self.config.get_mcp_server(id).await {
                Ok(r) if r.is_enabled => r,
                _ => return None,
            };
            match self.pool.executor(&rec).await {
                Ok(_) => Some(id.clone()),
                Err(e) => {
                    tracing::warn!(server = %rec.name, error = %e, "MCP server left out of an unattended run");
                    None
                }
            }
        });
        let found = futures_util::future::join_all(checks).await;
        found.into_iter().flatten().collect()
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

    /// Whether a session's tools include the built-in `web_search` (#262): a catalog frozen
    /// with it keeps it; a new one gets it unless the provider searches by itself or the
    /// setting is off.
    async fn offers_web_search(&self, sel: &ToolSelection<'_>) -> bool {
        use oort_tools::builtin::web_search::WEB_SEARCH;
        if let Some(frozen) = sel.frozen {
            return frozen.iter().any(|d| d.name == WEB_SEARCH);
        }
        if sel.native_web_search {
            return false;
        }
        match self.web_search.get_web_search_settings().await {
            Ok(s) => s.provider != "disabled",
            Err(e) => {
                tracing::warn!(error = %e, "web search settings not read");
                false
            }
        }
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
        let workspace_set = sel.workspace.clone().or_else(|| {
            sel.workspace_root
                .clone()
                .map(|r| Arc::new(oort_tools::WorkspaceSet::single_local(r)))
        });
        // Unlike delivery, copying an attachment also works on SSH roots (#270).
        if let Some(workspace) = workspace_set
            .clone()
            .filter(|_| primary_local_root.is_some() || sel.groups.contains(&Group::Workspace))
        {
            b = b.add(
                Namespace::None,
                Arc::new(LocalToolExecutor::new().with_tool(Arc::new(SaveAttachment {
                    workspace,
                    source: sel.runtime.as_ref().map(|r| AttachmentSource {
                        store: self.attachments.clone(),
                        session_id: r.session_id.clone(),
                    }),
                }))),
            );
        }
        let present_file = primary_local_root.map(|root| session_tools::PresentFile {
            root,
            target: sel.runtime.as_ref().map(|r| session_tools::DeliveryTarget {
                store: self.attachments.clone(),
                session_id: r.session_id.clone(),
                options: self.deliveries,
                depth: sel.depth,
            }),
        });
        let history = (sel.groups.contains(&Group::CoreUx)
            || sel.groups.contains(&Group::Memory)
            || sel.groups.contains(&Group::SessionControl))
        .then(|| session_tools::HistoryToolsConfig {
            target: sel.runtime.as_ref().map(|r| session_tools::HistoryTarget {
                store: Arc::clone(&r.store),
                session_id: r.session_id.clone(),
                can_read_all_sessions: sel.groups.contains(&Group::SessionControl),
            }),
        });
        // Live discovery (#147): any session with tools can find and use skills and MCP servers
        // added after it started, through fixed tools that never change its frozen prefix.
        let discovery = sel.builtin || sel.skills || !sel.groups.is_empty() || !sel.mcp.is_empty();
        if widgets || discovery || present_file.is_some() || history.is_some() {
            let canvas_preview_base = sel.runtime.as_ref().map(|r| {
                format!(
                    "{}/api/sessions/{}/canvas/preview",
                    self.loopback_url, r.session_id
                )
            });
            let canvas_read_target =
                sel.runtime
                    .as_ref()
                    .map(|r| session_tools::CanvasReadTarget {
                        store: Arc::clone(&r.store),
                        session_id: r.session_id.clone(),
                    });
            let bot_id = sel.memory.as_ref().map(|m| m.bot_id.clone());
            let canvas_index = (!sel.private)
                .then(|| {
                    sel.runtime
                        .as_ref()
                        .map(|r| session_tools::CanvasIndexTarget {
                            library: self.library.clone(),
                            session_id: r.session_id.clone(),
                            bot_id: bot_id.clone(),
                        })
                })
                .flatten();
            let library_cfg = discovery.then(|| session_tools::LibraryToolsConfig {
                store: self.library.clone(),
                session_id: sel.runtime.as_ref().map(|r| r.session_id.clone()),
                bot_id,
                read_only: sel.private,
            });
            b = b.add(
                Namespace::None,
                Arc::new(session_tools::executor(
                    widgets,
                    discovery.then(|| self.skills.clone()),
                    present_file,
                    history,
                    workspace_set,
                    canvas_preview_base,
                    canvas_read_target,
                    canvas_index,
                    library_cfg,
                )),
            );
        }
        // Reactions in the chat the session is, or later gets, bound to (#288). Private chats
        // cannot be bound to one.
        use crate::proactive::tools::Offer;
        let deciding = matches!(sel.outreach, Offer::Decide | Offer::Dream);
        if discovery && !sel.private && !deciding {
            let target = sel
                .runtime
                .as_ref()
                .map(|r| (self.channels.clone(), r.session_id.clone()));
            b = b.add(
                Namespace::None,
                Arc::new(crate::channels::react::executor(target)),
            );
        }
        if let Some(tools) = crate::proactive::tools::executor(
            sel.outreach,
            self,
            sel.runtime.as_ref().map(|r| r.session_id.as_str()),
        ) {
            b = b.add(Namespace::None, Arc::new(tools));
        }
        // Read-only knowledge-base tools over the session's project (#109).
        if let Some(scope) = &sel.project_docs {
            b = b.add(
                Namespace::None,
                Arc::new(oort_project_docs::tools::executor(Some(scope.clone()))),
            );
        }
        if let Some(scope) = &sel.stickers {
            b = b.add(
                Namespace::None,
                Arc::new(LocalToolExecutor::new().with_tool(Arc::new(
                    oort_stickers::SearchStickers {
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
                Arc::new(oort_stickers::tools::executor(
                    self.stickers.clone(),
                    crate::stickers::workspace_files(sticker_root),
                )),
            );
            // So do plugins (#43) and Named Bots (#256).
            b = b.add(
                Namespace::None,
                Arc::new(crate::plugins::tools::executor(self)),
            );
            b = b.add(
                Namespace::None,
                Arc::new(crate::bots::tools::executor(self)),
            );
        }
        if !sel.groups.is_empty() {
            let mut ctx = self.builtin_context_with_workspace(
                sel.workspace_root.clone(),
                sel.workspace.clone(),
                sel.runtime.as_ref().map(|r| r.events.clone()),
                sel.runtime.as_ref().map(|r| r.session_id.clone()),
            );
            ctx.instructions = sel.instructions.clone();
            if sel.groups.contains(&Group::Utilities) && self.offers_web_search(sel).await {
                ctx.web_search = Some(Arc::new(crate::web_search_api::SettingsSource(
                    self.web_search.clone(),
                )));
            }
            ctx.memories = Some(crate::bots::MemoryPolicy::wrap(
                sel.memory.as_ref(),
                self.memories.clone(),
            ));
            ctx.memory_read_only = sel.private;
            ctx.bot_id = sel.memory.as_ref().map(|m| m.bot_id.clone());
            let tools = oort_tools::executor(&sel.groups, &ctx).map_err(ApiError::BadRequest)?;
            b = b.add(Namespace::None, Arc::new(tools));
            if sel.groups.contains(&Group::Subagent) && sel.depth == 0 && !sel.private {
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
            if sel.groups.contains(&Group::SessionControl) {
                let allow_control =
                    sel.spawn_depth < crate::external_agent::MAX_SESSION_SPAWN_DEPTH;
                let sc_scope = sel.runtime.as_ref().and_then(|r| {
                    self.session_manager().map(|mgr| {
                        crate::session_control_tools::SessionControlScope::for_native(
                            mgr,
                            r.session_id.clone(),
                            r.lineage.project_id.clone(),
                            sel.spawn_depth,
                        )
                    })
                });
                b = b.add(
                    Namespace::None,
                    Arc::new(crate::session_control_tools::executor(
                        sc_scope,
                        allow_control,
                        false,
                    )),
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
    pub(super) async fn legacy_bindings(&self, state: &AgentState) -> Vec<McpBinding> {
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
        let instructions = if let Some(pid) = lineage.project_id.as_deref()
            && let Ok(project) = self.projects.get_project(pid).await
        {
            let enabled_roots: std::collections::HashMap<String, bool> = project
                .roots
                .iter()
                .filter(|r| r.ssh_host_id.is_none())
                .map(|r| {
                    (
                        r.alias.clone(),
                        r.effective_instructions_enabled(project.load_from_read_only_roots),
                    )
                })
                .collect();
            let mut root_paths: std::collections::HashMap<String, std::path::PathBuf> = project
                .roots
                .iter()
                .filter(|r| r.ssh_host_id.is_none())
                .map(|r| (r.alias.clone(), std::path::PathBuf::from(&r.path)))
                .collect();
            if let Some(ws) = &workspace {
                for r in ws.roots() {
                    if let Some(p) = r.backend.local_path() {
                        root_paths.insert(r.alias.clone(), p.to_path_buf());
                    }
                }
            }
            let tracker = oort_tools::NestedInstructionTracker::new(
                project.auto_load_instructions,
                project.instruction_files.clone(),
                enabled_roots,
                std::collections::HashSet::new(),
                std::collections::HashSet::new(),
                oort_tools::DEFAULT_MAX_BYTES_PER_ROOT,
                oort_tools::DEFAULT_MAX_TOTAL_BYTES,
            );
            tracker.seed_from_history(&root_paths, state.system_prompt(), state.messages());
            Some(Arc::new(tracker))
        } else {
            None
        };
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
                    spawn_depth: cfg.spawn_depth.max(lineage.depth),
                    frozen: state.tool_snapshot(),
                    // Only sessions that froze it have it; the pinned catalog hides it otherwise.
                    stickers: state
                        .tool_snapshot()
                        .is_some_and(|t| t.iter().any(|d| d.name == oort_stickers::SEARCH_STICKERS))
                        .then(|| oort_stickers::StickerScope {
                            packs: cfg.sticker_packs.clone(),
                            choice: cfg.sticker_choice.clone(),
                        }),
                    instructions,
                    // Only sessions that froze the knowledge tools at creation get them (#109).
                    project_docs: lineage
                        .project_id
                        .clone()
                        .filter(|_| {
                            state.tool_snapshot().is_some_and(|t| {
                                t.iter().any(|d| {
                                    d.name == oort_project_docs::tools::SEARCH_PROJECT_DOCS
                                })
                            })
                        })
                        .map(|project_id| oort_project_docs::ProjectDocsScope {
                            store: self.project_docs.clone(),
                            project_id,
                        }),
                    memory: cfg.memory.clone(),
                    private: oort_agent::is_private_session(session_id),
                    native_web_search: false,
                    outreach: crate::proactive::tools::Offer::of(
                        state.tool_snapshot().unwrap_or_default(),
                    ),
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
        let approval = DynamicApproval::new(
            approval,
            session_id.to_string(),
            Some(cfg.clone()),
            effective_workspace_root(lineage),
            self.approval_rules.clone(),
            self.clone(),
            events.clone(),
        )
        .with_sandbox(self.sandbox.clone())
        .with_workspace(workspace)
        .with_skills(self.skills.store().clone());
        let (tools, approval) = crate::plugins::gate::attach(
            self,
            session_id,
            effective_workspace_root(lineage),
            lineage.parent_session_id.is_none(),
            tools,
            Arc::new(approval),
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
            .hook(approval)
            .output_guard(self.output_guard(cfg, session_id))
            .user_prompter(self.elicitations.prompter(session_id, events.clone()))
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
        self.plugins.stop();
        if tokio::time::timeout(Duration::from_secs(3), self.pool.close_all())
            .await
            .is_err()
        {
            tracing::warn!("timed out closing MCP connections during shutdown");
        }
    }
}

//! Read-only views of sessions: listings, search, details, history pages and workspace files.

use std::collections::{BTreeMap, HashMap};

use oort_agent::composite::{Namespace, exposed_name};
use oort_agent::{
    BreakdownInput, ContextBreakdown, McpPrefix, SessionGroupsQuery, SessionListQuery, SessionMeta,
    StoredSession,
};
use oort_llm::{ContentPart, DocumentSource, Message};

use crate::api::{
    ApiError, HistoryWindow, MessagePage, SessionBot, SessionDetail, SessionGroupTotal,
    SessionGroupsResponse, SessionPageResponse, SessionSearchResult, SessionSummary, call_usage,
    raw_messages, tag_messages,
};
use crate::config::SessionConfig;
use oort_agent::Lineage;
use oort_workbench::NamedLocalRoot;

use super::{SessionManager, session_settings};

impl SessionManager {
    /// Every Named Bot by id, for the sessions' `bot` (#256). A listing failure only drops the
    /// avatars, never the list.
    async fn bots(&self) -> HashMap<String, SessionBot> {
        match self.registry.config.list_presets().await {
            Ok(all) => all
                .iter()
                .filter_map(SessionBot::of)
                .map(|b| (b.id.clone(), b))
                .collect(),
            Err(e) => {
                tracing::warn!(error = %e, "could not list bots for the session list");
                HashMap::new()
            }
        }
    }

    /// The Named Bot one session talks to, if it still exists.
    pub(crate) async fn session_bot(&self, meta: &oort_agent::SessionMeta) -> Option<SessionBot> {
        let id = SessionBot::id_of(meta)?;
        let preset = self.registry.config.get_preset(id).await.ok()?;
        SessionBot::of(&preset)
    }

    pub async fn list(&self) -> Result<Vec<SessionSummary>, ApiError> {
        self.summaries(self.store.list_sessions().await?).await
    }

    pub async fn list_page(
        &self,
        query: &SessionListQuery,
    ) -> Result<SessionPageResponse, ApiError> {
        let page = self.store.list_sessions_page(query).await?;
        Ok(SessionPageResponse {
            items: self.summaries(page.items).await?,
            total: page.total,
            has_more: page.next_cursor.is_some(),
            next_cursor: page.next_cursor.map(|c| c.to_string()),
        })
    }

    pub async fn list_groups(
        &self,
        query: &SessionGroupsQuery,
    ) -> Result<SessionGroupsResponse, ApiError> {
        let found = self.store.session_groups(query).await?;
        Ok(SessionGroupsResponse {
            groups: found
                .totals
                .into_iter()
                .map(|(key, total)| SessionGroupTotal { key, total })
                .collect(),
            items: self.summaries(found.items).await?,
            archived_total: found.archived_total,
        })
    }

    /// Adds what the store does not know: the bot, the latest automation run and the live state.
    async fn summaries(&self, metas: Vec<SessionMeta>) -> Result<Vec<SessionSummary>, ApiError> {
        let bots = self.bots().await;
        let mut automation = self.registry.automation.all_session_automation().await?;
        let active = self.active.lock().await;
        let errors = self.errors.lock().await;
        Ok(metas
            .into_iter()
            .map(|meta| SessionSummary {
                bot: SessionBot::id_of(&meta).and_then(|b| bots.get(b).cloned()),
                active: active.contains_key(&meta.id),
                failed: errors.contains_key(&meta.id),
                automation: automation.remove(&meta.id),
                meta,
            })
            .collect())
    }

    /// What the system tray (#115) shows: sessions waiting for approval and running ones.
    pub async fn tray_snapshot(&self, server_url: &str) -> oort_tray::TraySnapshot {
        let sessions = match self.list().await {
            Ok(s) => s,
            Err(e) => {
                tracing::warn!(error = %e, "tray: failed to list sessions");
                Vec::new()
            }
        };
        let base = server_url.trim_end_matches('/');
        let item = |s: &SessionSummary| oort_tray::TraySessionItem {
            id: s.meta.id.to_string(),
            title: s.meta.title.clone(),
            tool_name: None,
            url: format!("{base}/#/chat/{}", s.meta.id),
        };
        let live = sessions.iter().filter(|s| !s.meta.archived);
        let waiting = live
            .clone()
            .filter(|s| s.meta.status == oort_agent::SessionStatus::NeedsApproval)
            .map(item)
            .collect();
        let running = live
            .filter(|s| s.active && s.meta.status != oort_agent::SessionStatus::NeedsApproval)
            .map(item)
            .collect();
        oort_tray::TraySnapshot::build(server_url, waiting, running)
    }

    pub async fn search(
        &self,
        query: &str,
        limit: usize,
    ) -> Result<Vec<SessionSearchResult>, ApiError> {
        let bots = self.bots().await;
        let mut automation = self.registry.automation.all_session_automation().await?;
        let active = self.active.lock().await;
        let errors = self.errors.lock().await;
        Ok(self
            .store
            .search_sessions(query, limit)
            .await?
            .into_iter()
            .map(|h| SessionSearchResult {
                summary: SessionSummary {
                    bot: SessionBot::id_of(&h.meta).and_then(|b| bots.get(b).cloned()),
                    active: active.contains_key(&h.meta.id),
                    failed: errors.contains_key(&h.meta.id),
                    automation: automation.remove(&h.meta.id),
                    meta: h.meta,
                },
                snippet: h.snippet,
                matched_seq: h.matched_seq,
                score: h.score,
            })
            .collect())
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
        // Read `active` and `last_error` together before `load_state` (the reverse of `run.rs`'s
        // settle_stopped -> active.remove -> errors.insert order) so callers never see a torn
        // snapshot with `last_error` set while `active` is still true or `status` is still running.
        let (active, in_memory_error) = {
            let reg = self.active.lock().await;
            let active = reg.contains_key(id);
            let last_error = self.errors.lock().await.get(id).cloned();
            (active, last_error)
        };
        let last_error = match in_memory_error {
            Some(e) => Some(e),
            None => self
                .store
                .get_last_error(id)
                .await
                .ok()
                .flatten()
                .and_then(|raw| serde_json::from_str::<crate::api::LoopError>(&raw).ok())
                .map(|mut e| {
                    e.retry_at = None;
                    e
                }),
        };
        let stored = self.store.load_state(id).await?;
        let calls = self.store.list_llm_calls(id).await?;
        let cfg = session_settings(&stored.meta)?;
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
        let provider_vendor = (provider_rec.as_ref()).map(|p| p.vendor_id().to_string());
        let effective_server_tools = stored
            .meta
            .enabled_server_tools
            .clone()
            .or_else(|| provider_rec.map(|p| p.default_server_tools))
            .unwrap_or_default();
        let acp = self.acp_view(id).await;
        // External agents (ACP / Codex app-server) manage their own context window and only
        // report total `used` / `size`, not per-category breakdowns. Running Oort's native
        // estimator over un-compacted history against Oort's default window inflates the bar.
        let breakdown = if acp.is_none() {
            Some(self.context_breakdown(&stored, &cfg).await?)
        } else {
            None
        };
        let window_from = tail.map(|tail| {
            let messages = stored.state.messages();
            let start = messages.len().saturating_sub(page_size(tail));
            oort_agent::compact::boundary_at_or_before(
                messages,
                since.map_or(start, |s| start.min(s)),
            )
        });
        // Versions of pending plans (#201) need the whole history, not the window.
        let plan_reviews: BTreeMap<String, serde_json::Value> = match &stored.state.phase {
            oort_agent::Phase::AwaitingApproval { calls, .. } => calls
                .iter()
                .filter(|c| c.name == oort_tools::PROPOSE_PLAN)
                .filter_map(|c| {
                    let review = crate::plan_mode::review(stored.state.messages(), &c.id);
                    Some((c.id.clone(), serde_json::to_value(review).ok()?))
                })
                .collect(),
            _ => BTreeMap::new(),
        };
        let bot = self.session_bot(&stored.meta).await;
        let mut detail = SessionDetail::build(
            stored.meta,
            active,
            cfg,
            &stored.state,
            &stored.message_usage,
            &calls,
            window_from,
        );
        let tags = self.registry.proactive.message_tags(id).await?;
        tag_messages(&mut detail.raw, tags);
        detail.context_breakdown = breakdown;
        detail.notices = self.store.list_notices(id).await?;
        detail.bot = bot;
        detail.last_error = last_error;
        detail.effective_reasoning_effort = effective;
        if let Some(vendor) = provider_vendor {
            detail.provider_vendor = vendor;
        }
        detail.effective_server_tools = effective_server_tools;
        for p in &mut detail.pending_approvals {
            if p.call.name == oort_tools::PROPOSE_PLAN {
                p.preview = plan_reviews.get(&p.call.id).cloned();
            }
        }
        // What each approval card shows: a diff, the command, the settings, …
        let ctx = self.registry.builtin_context_with_workspace(
            root.map(Into::into),
            workspace,
            None,
            None,
        );
        for p in detail
            .pending_approvals
            .iter_mut()
            .filter(|p| p.preview.is_none())
        {
            p.preview = match oort_tools::preview(&p.call.name, &p.call.arguments, &ctx).await {
                Some(v) => Some(v),
                None => {
                    let (name, args) = (&p.call.name, &p.call.arguments);
                    match crate::plugins::tools::preview(&self.registry.plugins, name, args).await {
                        Some(v) => Some(v),
                        None => match crate::bots::tools::preview(&self.registry, name, args).await
                        {
                            Some(v) => Some(v),
                            None => {
                                oort_stickers::tools::preview(&self.registry.stickers, name, args)
                                    .await
                            }
                        },
                    }
                }
            };
            // A new app skill hides the file skill with its name.
            if let Some(v) = p.preview.as_mut().filter(|v| v["kind"] == "skill")
                && let Some(name) = v["name"].as_str()
                && let Some(skill) = self.registry.skills.by_name(name).await?
                && let oort_skills::SkillSource::File { path } = skill.source
            {
                v["overrides_file"] = path.display().to_string().into();
            }
        }
        if acp.is_some() {
            detail.can_open_files = self
                .registry
                .agent_saves_attachments(id, &detail.meta.lineage)
                .await;
        }
        detail.acp = acp;
        detail.automation = self.registry.automation.session_automation(id).await?;
        detail.handoff = self.handoff_view(&detail.meta).await?;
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
        let mut page = raw_messages(messages, &stored.message_usage, &calls, start, end);
        tag_messages(&mut page, self.registry.proactive.message_tags(id).await?);
        Ok(MessagePage {
            messages: page,
            per_turn,
            window: HistoryWindow::new(start, messages.len()),
        })
    }

    /// The request of the latest billed call, or (before one, and right after compaction) the
    /// request the next call would start from.
    pub(super) async fn context_breakdown(
        &self,
        stored: &StoredSession,
        cfg: &SessionConfig,
    ) -> Result<ContextBreakdown, ApiError> {
        let state = &stored.state;
        let policy = cfg.policy();
        let checkpoint = state.latest_checkpoint();
        let from = checkpoint.map_or(0, |c| c.up_to_index);
        // A call with cumulative provider-executed server tools bills input tokens across its
        // internal tool loop rather than one context window, so skip it as a calibration point.
        // Gemini reports single-request `promptTokenCount`, so its server-tool turns stay in.
        let billed: Vec<_> = stored
            .message_usage
            .iter()
            .enumerate()
            .filter(|(seq, _)| {
                !state
                    .messages()
                    .get(*seq)
                    .is_some_and(oort_agent::state::has_cumulative_server_tool_use)
            })
            .filter_map(|(seq, u)| Some((seq, policy.context_tokens(u.as_ref()?))))
            .collect();
        // `last_context_usage()` is `None` right after compaction or when the latest assistant
        // turn executed cumulative server tools; in both cases estimate the next request instead
        // of scaling against an older or cumulative count.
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
    ) -> Vec<oort_workbench::NamedLocalRoot> {
        self.registry.named_roots_for_lineage(lineage).await
    }

    /// Returns the session's local named workspace roots (validating that the session exists).
    /// The session's workspace folders, as its tools see them.
    pub async fn session_workspace_set(
        &self,
        id: &str,
    ) -> Result<Option<std::sync::Arc<oort_tools::WorkspaceSet>>, ApiError> {
        let stored = self.store.load_state(id).await?;
        Ok(self
            .registry
            .workspace_set_for_lineage(&stored.meta.lineage)
            .await)
    }

    pub async fn session_local_roots(
        &self,
        id: &str,
    ) -> Result<Vec<oort_workbench::NamedLocalRoot>, ApiError> {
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
        // `gh:pr` asks the plugin that provides `@gh:` (#252), and nothing else.
        let scope = oort_plugins::ContextScope {
            project_id: stored.meta.lineage.project_id.clone(),
            session_id: Some(id.to_string()),
        };
        if let Some(items) = self
            .registry
            .plugins
            .suggest_context(query, &scope, limit.clamp(1, 50))
            .await
        {
            return Ok(items);
        }
        let mut roots = self.local_roots_for_lineage(&stored.meta.lineage).await;
        // A single root keeps unprefixed paths.
        if roots.len() == 1 {
            roots[0].alias.clear();
        }
        let (remote, local): (Vec<_>, Vec<_>) =
            roots.into_iter().partition(NamedLocalRoot::is_remote);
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

        if let Some(project_id) = stored.meta.lineage.project_id.as_deref() {
            out.extend(
                crate::mentions::project_doc_entries(
                    self.registry.project_docs.as_ref(),
                    project_id,
                    query,
                    limit.min(10),
                )
                .await,
            );
        }
        out.extend(
            crate::library::library_mention_entries(
                self.registry.library.as_ref(),
                query,
                limit.min(10),
            )
            .await,
        );

        let session_limit = limit.min(10);
        if let Ok(sessions) = crate::session_mentions::list_session_mention_candidates(
            self.store.as_ref(),
            Some(id),
            stored.meta.lineage.project_id.as_deref(),
            query,
            session_limit,
        )
        .await
        {
            for cand in sessions {
                let path = format!("session:{}", cand.id);
                let title = cand.title.clone();
                out.push(crate::mentions::WorkspaceFileEntry {
                    path,
                    size_bytes: 0,
                    kind: "session",
                    root: None,
                    server: None,
                    uri: None,
                    mime_type: None,
                    description: Some(title),
                    session: Some(cand),
                    chunk_count: None,
                    context: None,
                });
            }
        }
        Ok(out)
    }

    /// Resolves `<prefix>:<ref>` with the plugin context provider it names (#252).
    pub async fn resolve_context_mention(
        &self,
        id: &str,
        mention: &str,
        refresh: bool,
    ) -> Result<crate::plugins::context::ResolvedContext, ApiError> {
        let stored = self.store.load_state(id).await?;
        let plugins = &self.registry.plugins;
        let (provider, reference) = plugins.match_context(mention).ok_or_else(|| {
            ApiError::BadRequest(format!("no context provider handles `{mention}`"))
        })?;
        let scope = oort_plugins::ContextScope {
            project_id: stored.meta.lineage.project_id.clone(),
            session_id: Some(id.to_string()),
        };
        plugins
            .resolve_context(&provider, &reference, &scope, refresh)
            .await
    }

    /// Lists sessions eligible for `@session` autocomplete, prioritizing same-project sessions (#113).
    pub async fn list_session_mention_candidates(
        &self,
        current_session_id: Option<&str>,
        project_id: Option<&str>,
        query: &str,
        limit: usize,
    ) -> Result<Vec<crate::session_mentions::SessionMentionCandidate>, ApiError> {
        crate::session_mentions::list_session_mention_candidates(
            self.store.as_ref(),
            current_session_id,
            project_id,
            query,
            limit,
        )
        .await
    }

    /// Subagent sessions spawned by `id`.
    pub async fn children(&self, id: &str) -> Result<Vec<SessionSummary>, ApiError> {
        self.store.load_state(id).await?;
        let bots = self.bots().await;
        let mut automation = self.registry.automation.all_session_automation().await?;
        let active = self.active.lock().await;
        let errors = self.errors.lock().await;
        Ok(self
            .store
            .list_children(id)
            .await?
            .into_iter()
            .map(|meta| SessionSummary {
                bot: SessionBot::id_of(&meta).and_then(|b| bots.get(b).cloned()),
                active: active.contains_key(&meta.id),
                failed: errors.contains_key(&meta.id),
                automation: automation.remove(&meta.id),
                meta,
            })
            .collect())
    }
}

fn page_size(requested: usize) -> usize {
    requested.clamp(1, 500)
}

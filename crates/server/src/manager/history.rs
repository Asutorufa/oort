//! Forks, message edits / regeneration and the branches they leave behind.

use std::collections::BTreeMap;

use oort_agent::{AgentState, NewSession, TitleSource};

use crate::api::{
    ApiError, BranchEntry, BranchPoint, EditMessageRequest, ForkSessionRequest, InputRequest,
    RegenerateMessageRequest, SessionBranchesResponse, SessionDetail,
};
use crate::config::SessionConfig;

use super::{SessionManager, session_settings};

impl SessionManager {
    /// Forks a session at `up_to_seq` (default: full history) into a new top-level session,
    /// optionally sending a new/edited user message right away.
    pub async fn fork(&self, id: &str, req: ForkSessionRequest) -> Result<String, ApiError> {
        super::private::reject_private(id, "forking the conversation")?;
        let binding = self.acp_binding(id).await;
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

        // An ACP agent owns its context: it forks whole sessions (`session/fork`) only.
        let acp_fork = if binding.is_acp() {
            if cut != all_msgs.len() {
                return Err(ApiError::Conflict(
                    "ACP sessions can only be forked as a whole (session/fork)".into(),
                ));
            }
            Some(
                self.fork_acp_agent_session(id, &binding, &src.meta.lineage)
                    .await?,
            )
        } else {
            None
        };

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
        // A fork is its own conversation: it neither owns nor waits for a handoff (#200).
        lineage.clear_handoff();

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
            session_mode: src.meta.session_mode,
        };

        let new_id = self.store.create_session(new_meta, &forked_state).await?;
        let bound = async {
            self.store.copy_notices(id, &new_id, cut).await?;
            let Some((agent_id, acp_sid)) = &acp_fork else {
                return Ok(());
            };
            self.registry
                .acp_agents
                .bind_acp_session(&new_id, agent_id)
                .await?;
            self.registry
                .acp_agents
                .set_acp_session_id(&new_id, Some(acp_sid))
                .await?;
            if let Some(mode) = &binding.acp_mode {
                self.registry
                    .acp_agents
                    .set_acp_mode(&new_id, Some(mode))
                    .await?;
            }
            // Its messages are the same, so the same ones are still to be sent.
            if let Some(seq) = binding.acp_consumed_seq {
                self.registry
                    .acp_agents
                    .set_acp_consumed_seq(&new_id, seq)
                    .await?;
            }
            for (k, v) in &binding.acp_config {
                self.registry
                    .acp_agents
                    .set_acp_config(&new_id, k, Some(v))
                    .await?;
            }
            Ok::<_, oort_agent::StoreError>(())
        }
        .await;
        if let Err(e) = bound {
            self.store.delete_session(&new_id).await?;
            return Err(e.into());
        }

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
        let tags = self.registry.proactive.message_tags(id).await?;
        if tags.contains_key(&seq) {
            return Err(ApiError::BadRequest(format!(
                "message seq {seq} was sent by the bot"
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
            session_mode: src.meta.session_mode,
        };

        let new_id = self.store.create_session(new_meta, &forked_state).await?;
        self.store.copy_notices(id, &new_id, seq).await?;
        self.store.switch_active_branch(&root_id, &new_id).await?;

        // Kept attachments from the original session belong to `id`; clone their metadata row
        // for `new_id` (blobs are content-addressed on disk) so `claim_attachments` accepts them.
        let mut resolved_attachments = Vec::with_capacity(req.attachment_ids.len());
        for att_id in &req.attachment_ids {
            if let Some(att) = self.registry.attachments.get_attachment(att_id).await?
                && att.session_id.as_deref() == Some(id)
            {
                let cloned = self
                    .registry
                    .attachments
                    .clone_attachment(&att, &new_id)
                    .await?;
                resolved_attachments.push(cloned.id);
            } else {
                resolved_attachments.push(att_id.clone());
            }
        }

        self.input(
            &new_id,
            InputRequest::Steer {
                text: req.content,
                attachment_ids: resolved_attachments,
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
            session_mode: src.meta.session_mode,
        };

        let new_id = self.store.create_session(new_meta, &forked_state).await?;
        // Not those of the answer that is written again.
        self.store.copy_notices(id, &new_id, user_seq).await?;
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
}

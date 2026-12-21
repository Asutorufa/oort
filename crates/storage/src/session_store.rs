use async_trait::async_trait;
use oort_agent::store::{assemble_state, canonical_tools_json};
use oort_agent::{
    AgentState, ApprovalPolicyKind, CompactionCheckpoint, HandoffStatus, HistoryMessage,
    HistorySearchHit, HistorySearchQuery, HistorySearchScope, LlmCallStats, NewSession,
    ReasoningEffort, ServerToolConfig, SessionId, SessionMeta, SessionMode, SessionSearchHit,
    SessionSnapshot, SessionStore, StepDelta, StoreError, StoredSession, TitleSource,
};
use oort_llm::{Message, Role, Usage};
use sqlx::types::Json;
use sqlx::{QueryBuilder, Row, Sqlite};

use super::*;

#[async_trait]
impl SessionStore for SqliteSessionStore {
    async fn create_session(
        &self,
        meta: NewSession,
        state: &AgentState,
    ) -> Result<SessionId, StoreError> {
        let tools = state.tool_snapshot().ok_or_else(|| {
            StoreError::Corrupt("tool catalog must be frozen before create_session".into())
        })?;
        let id = meta.id.unwrap_or_else(|| uuid::Uuid::now_v7().to_string());
        let snap = SessionSnapshot::from_state(state);
        let now = now_ms();

        let mut tx = self
            .write_pool
            .begin_with("BEGIN IMMEDIATE")
            .await
            .map_err(backend)?;
        sqlx::query(
            "INSERT INTO sessions (id, title, provider, model, config_json, approval_policy, system_prompt, \
             frozen_tools, status, halt_reason, pending_calls, pending_steers, compaction_requested, \
             turn, usage_json, created_at, updated_at, parent_session_id, parent_tool_call_id, depth, \
             workspace_root, enabled_builtin_groups_json, loaded_skills_json, reasoning_effort, \
             enabled_server_tools_json, title_source, forked_from, branch_root_id, fork_point_seq, \
             is_branch_hidden, project_id, kind, trigger_mode, workspace_ssh_host_id, worktree_id, \
             session_mode, handoff_from_session_id, handoff_status, handoff_worktree_mode, \
             handoff_base_commit, workspace_roots_json) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(&id)
        .bind(&meta.title)
        .bind(&meta.provider)
        .bind(&meta.model)
        .bind(Json(&meta.config))
        .bind(meta.approval_policy.as_str())
        .bind(state.system_prompt())
        .bind(canonical_tools_json(tools))
        .bind(snap.status.as_str())
        .bind(&snap.halt_reason)
        .bind(snap.pending_calls.as_ref().map(Json))
        .bind(Json(&snap.pending_steers))
        .bind(snap.compaction_requested)
        .bind(snap.turn)
        .bind(Json(&snap.usage))
        .bind(now)
        .bind(now)
        .bind(&meta.lineage.parent_session_id)
        .bind(&meta.lineage.parent_tool_call_id)
        .bind(meta.lineage.depth)
        .bind(&meta.lineage.workspace_root)
        .bind(Json(&meta.lineage.builtin_groups))
        .bind(Json(&snap.loaded_skills))
        .bind(meta.reasoning_effort.as_str())
        .bind(meta.enabled_server_tools.as_ref().map(Json))
        .bind(meta.title_source.as_str())
        .bind(&meta.lineage.forked_from)
        .bind(&meta.lineage.branch_root_id)
        .bind(meta.lineage.fork_point_seq.map(|s| s as i64))
        .bind(0i64)
        .bind(&meta.lineage.project_id)
        .bind(if meta.lineage.kind.trim().is_empty() {
            "chat"
        } else {
            meta.lineage.kind.as_str()
        })
        .bind(if meta.lineage.trigger_mode.trim().is_empty() {
            "always"
        } else {
            meta.lineage.trigger_mode.as_str()
        })
        .bind(&meta.lineage.workspace_ssh_host_id)
        .bind(meta.lineage.worktree.as_ref().map(|w| &w.id))
        .bind(meta.session_mode.as_str())
        .bind(&meta.lineage.handoff_from_session_id)
        .bind(meta.lineage.handoff_status.map(|s| s.as_str()))
        .bind(meta.lineage.handoff_worktree_mode.map(|m| m.as_str()))
        .bind(&meta.lineage.handoff_base_commit)
        .bind((!meta.lineage.workspace_roots.is_empty()).then_some(Json(&meta.lineage.workspace_roots)))
        .execute(&mut *tx)
        .await
        .map_err(classify)?;
        let fts_tools = self.fts_include_tools();
        for (seq, msg) in state.messages().iter().enumerate() {
            insert_message(&mut tx, &id, seq as u64, msg, None, fts_tools).await?;
        }
        for (i, cp) in state.checkpoints().iter().enumerate() {
            insert_compaction(&mut tx, &id, i as u32 + 1, cp).await?;
        }
        tx.commit().await.map_err(backend)?;
        Ok(id)
    }

    async fn list_sessions(&self) -> Result<Vec<SessionMeta>, StoreError> {
        let rows = sqlx::query(&format!(
            "{META_SELECT} WHERE s.parent_session_id IS NULL AND s.is_branch_hidden = 0 \
             ORDER BY s.pinned DESC, s.updated_at DESC, s.id DESC"
        ))
        .fetch_all(&self.read_pool)
        .await
        .map_err(backend)?;
        rows.iter().map(meta_from_row).collect()
    }

    async fn search_sessions(
        &self,
        query: &str,
        limit: usize,
    ) -> Result<Vec<SessionSearchHit>, StoreError> {
        let limit = limit.clamp(1, 200);
        let text = query.trim();
        if text.is_empty() {
            let metas = self.list_sessions().await?;
            return Ok(metas
                .into_iter()
                .filter(|m| !m.archived)
                .take(limit)
                .map(|meta| SessionSearchHit {
                    meta,
                    snippet: None,
                    matched_seq: None,
                    score: 0.0,
                })
                .collect());
        }

        let terms: Vec<String> = text.split_whitespace().map(str::to_string).collect();
        let like_terms: Vec<String> = terms
            .iter()
            .map(|t| format!("%{}%", t.replace('%', r"\%").replace('_', r"\_")))
            .collect();

        // 1. Title matches (always case-insensitive ASCII / substring LIKE).
        let mut title_q = QueryBuilder::<Sqlite>::new(META_SELECT);
        title_q.push(" WHERE s.parent_session_id IS NULL AND s.is_branch_hidden = 0");
        for t in &like_terms {
            title_q
                .push(" AND s.title LIKE ")
                .push_bind(t)
                .push(" ESCAPE '\\'");
        }
        title_q.push(" ORDER BY s.updated_at DESC, s.id DESC LIMIT 200");
        let title_rows = title_q
            .build()
            .fetch_all(&self.read_pool)
            .await
            .map_err(backend)?;

        let mut best: std::collections::HashMap<String, SessionSearchHit> =
            std::collections::HashMap::new();
        for r in &title_rows {
            let meta = meta_from_row(r)?;
            best.insert(
                meta.id.clone(),
                SessionSearchHit {
                    meta,
                    snippet: None,
                    matched_seq: None,
                    score: 100.0,
                },
            );
        }

        // 2. Message body matches via FTS5 trigram (or LIKE fallback for < 3-char terms).
        let needs_like = terms.iter().any(|t| t.chars().count() < 3);
        let msg_rows = if needs_like {
            let mut q = QueryBuilder::<Sqlite>::new(
                "SELECT s.*, (SELECT COUNT(*) FROM messages mc WHERE mc.session_id = s.id) AS message_count, \
                 CASE WHEN s.branch_root_id IS NOT NULL THEN (SELECT COUNT(*) FROM sessions b WHERE b.branch_root_id = s.branch_root_id AND b.parent_session_id IS NULL) ELSE 1 END AS branch_count, \
                 f.seq AS matched_seq, f.text AS matched_text, 10.0 AS score \
                 FROM messages_fts f JOIN sessions s ON s.id = f.session_id \
                 WHERE s.parent_session_id IS NULL AND s.is_branch_hidden = 0",
            );
            for t in &like_terms {
                q.push(" AND f.text LIKE ")
                    .push_bind(t)
                    .push(" ESCAPE '\\'");
            }
            q.push(" ORDER BY s.updated_at DESC, f.seq DESC LIMIT 500");
            q.build()
                .fetch_all(&self.read_pool)
                .await
                .map_err(backend)?
        } else {
            let fts_q = terms
                .iter()
                .map(|t| format!("\"{}\"", t.replace('"', "\"\"")))
                .collect::<Vec<_>>()
                .join(" ");
            let sql = "SELECT s.*, (SELECT COUNT(*) FROM messages mc WHERE mc.session_id = s.id) AS message_count, \
                 CASE WHEN s.branch_root_id IS NOT NULL THEN (SELECT COUNT(*) FROM sessions b WHERE b.branch_root_id = s.branch_root_id AND b.parent_session_id IS NULL) ELSE 1 END AS branch_count, \
                 f.seq AS matched_seq, f.text AS matched_text, -bm25(messages_fts) AS score \
                 FROM messages_fts f JOIN sessions s ON s.id = f.session_id \
                 WHERE s.parent_session_id IS NULL AND s.is_branch_hidden = 0 AND messages_fts MATCH ? \
                 ORDER BY bm25(messages_fts), s.updated_at DESC LIMIT 500";
            sqlx::query(sql)
                .bind(fts_q)
                .fetch_all(&self.read_pool)
                .await
                .map_err(backend)?
        };

        for r in &msg_rows {
            let meta = meta_from_row(r)?;
            let matched_seq = r.get::<i64, _>("matched_seq") as u64;
            let matched_text: String = r.get("matched_text");
            let raw_score: f64 = r.get("score");
            let snippet = build_snippet(&matched_text, &terms, 120);
            match best.get_mut(&meta.id) {
                Some(hit) => {
                    // Preserve title boost if already matched by title, while attaching body snippet.
                    if hit.snippet.is_none() {
                        hit.snippet = Some(snippet);
                        hit.matched_seq = Some(matched_seq);
                    }
                    if raw_score > hit.score {
                        hit.score = raw_score;
                    }
                }
                None => {
                    best.insert(
                        meta.id.clone(),
                        SessionSearchHit {
                            meta,
                            snippet: Some(snippet),
                            matched_seq: Some(matched_seq),
                            score: raw_score,
                        },
                    );
                }
            }
        }

        let mut hits: Vec<SessionSearchHit> = best.into_values().collect();
        hits.sort_by(|a, b| {
            b.score
                .partial_cmp(&a.score)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| b.meta.updated_at.cmp(&a.meta.updated_at))
                .then_with(|| b.meta.id.cmp(&a.meta.id))
        });
        hits.truncate(limit);
        Ok(hits)
    }

    async fn load_state(&self, id: &str) -> Result<StoredSession, StoreError> {
        let mut conn = self.read_pool.acquire().await.map_err(backend)?;
        let row = sqlx::query(&format!("{META_SELECT} WHERE s.id = ?"))
            .bind(id)
            .fetch_optional(&mut *conn)
            .await
            .map_err(backend)?
            .ok_or_else(|| StoreError::NotFound(id.to_string()))?;
        let meta = meta_from_row(&row)?;
        let snapshot = SessionSnapshot {
            status: meta.status,
            halt_reason: row.get("halt_reason"),
            pending_calls: from_json_opt(row.get("pending_calls"), "pending_calls")?,
            pending_steers: from_json(row.get("pending_steers"), "pending_steers")?,
            compaction_requested: row.get("compaction_requested"),
            turn: row.get("turn"),
            usage: from_json(row.get("usage_json"), "usage_json")?,
            loaded_skills: from_json(row.get("loaded_skills_json"), "loaded_skills_json")?,
        };
        let system_prompt: String = row.get("system_prompt");
        let frozen_tools: String = row.get("frozen_tools");

        let msg_rows = sqlx::query(
            "SELECT seq, role, content_encoding, content_json, content_blob, usage_json \
             FROM messages WHERE session_id = ? ORDER BY seq",
        )
        .bind(id)
        .fetch_all(&mut *conn)
        .await
        .map_err(backend)?;
        let mut messages = Vec::with_capacity(msg_rows.len());
        let mut message_usage = Vec::with_capacity(msg_rows.len());
        for (expected, r) in msg_rows.iter().enumerate() {
            let seq: i64 = r.get("seq");
            if seq != expected as i64 {
                return Err(StoreError::Corrupt(format!(
                    "message seq gap at {expected}"
                )));
            }
            let role: Role = from_json(format!("\"{}\"", r.get::<String, _>("role")), "role")?;
            let content = crate::message_codec::decode_content_parts(r)?;
            messages.push(Message::new(role, content));
            message_usage.push(from_json_opt::<Usage>(r.get("usage_json"), "usage_json")?);
        }

        let cp_rows = sqlx::query(
            "SELECT epoch, up_to_seq, summary_json FROM compactions WHERE session_id = ? ORDER BY epoch",
        )
        .bind(id)
        .fetch_all(&mut *conn)
        .await
        .map_err(backend)?;
        let checkpoints = cp_rows
            .iter()
            .map(|r| {
                Ok(CompactionCheckpoint {
                    up_to_index: r.get::<i64, _>("up_to_seq") as usize,
                    summary_message: from_json(r.get("summary_json"), "summary_json")?,
                })
            })
            .collect::<Result<Vec<_>, StoreError>>()?;

        let state = assemble_state(
            system_prompt,
            &frozen_tools,
            messages,
            checkpoints,
            snapshot,
        )?;
        Ok(StoredSession {
            meta,
            state,
            message_usage,
        })
    }

    async fn append_message(
        &self,
        id: &str,
        seq: u64,
        message: &Message,
        usage: Option<&Usage>,
    ) -> Result<(), StoreError> {
        let mut tx = self
            .write_pool
            .begin_with("BEGIN IMMEDIATE")
            .await
            .map_err(backend)?;
        insert_message(&mut tx, id, seq, message, usage, self.fts_include_tools()).await?;
        touch(&mut tx, id).await?;
        tx.commit().await.map_err(backend)
    }

    async fn save_compaction(
        &self,
        id: &str,
        epoch: u32,
        checkpoint: &CompactionCheckpoint,
    ) -> Result<(), StoreError> {
        let mut tx = self
            .write_pool
            .begin_with("BEGIN IMMEDIATE")
            .await
            .map_err(backend)?;
        insert_compaction(&mut tx, id, epoch, checkpoint).await?;
        touch(&mut tx, id).await?;
        tx.commit().await.map_err(backend)
    }

    async fn update_session_status(
        &self,
        id: &str,
        snapshot: &SessionSnapshot,
    ) -> Result<(), StoreError> {
        let mut conn = self.write_pool.acquire().await.map_err(backend)?;
        update_status(&mut conn, id, snapshot).await
    }

    async fn set_last_error(&self, id: &str, error_json: Option<&str>) -> Result<(), StoreError> {
        sqlx::query("UPDATE sessions SET last_error_json = ? WHERE id = ?")
            .bind(error_json)
            .bind(id)
            .execute(&self.write_pool)
            .await
            .map_err(classify)?;
        Ok(())
    }

    async fn get_last_error(&self, id: &str) -> Result<Option<String>, StoreError> {
        let row: Option<(Option<String>,)> =
            sqlx::query_as("SELECT last_error_json FROM sessions WHERE id = ?")
                .bind(id)
                .fetch_optional(&self.read_pool)
                .await
                .map_err(backend)?;
        Ok(row.and_then(|(v,)| v))
    }

    /// One transaction per step: the stored session is always protocol-consistent.
    async fn commit_step(&self, id: &str, delta: &StepDelta) -> Result<(), StoreError> {
        let mut tx = self
            .write_pool
            .begin_with("BEGIN IMMEDIATE")
            .await
            .map_err(backend)?;
        let fts_tools = self.fts_include_tools();
        for (i, (msg, usage)) in delta.messages.iter().enumerate() {
            insert_message(
                &mut tx,
                id,
                delta.first_seq + i as u64,
                msg,
                usage.as_ref(),
                fts_tools,
            )
            .await?;
        }
        for (i, cp) in delta.checkpoints.iter().enumerate() {
            insert_compaction(&mut tx, id, delta.first_epoch + i as u32, cp).await?;
        }
        for stats in &delta.llm_calls {
            insert_llm_call(&mut tx, id, stats).await?;
        }
        update_status(&mut tx, id, &delta.snapshot).await?;
        tx.commit().await.map_err(backend)
    }

    async fn save_llm_call(&self, id: &str, stats: &LlmCallStats) -> Result<(), StoreError> {
        let mut conn = self.write_pool.acquire().await.map_err(backend)?;
        insert_llm_call(&mut conn, id, stats).await
    }

    async fn list_llm_calls(&self, id: &str) -> Result<Vec<LlmCallStats>, StoreError> {
        let rows = sqlx::query(
            "SELECT seq, turn, ttft_ms, latency_ms, thinking_ms, usage_json, request_json FROM llm_calls \
             WHERE session_id = ? ORDER BY seq",
        )
        .bind(id)
        .fetch_all(&self.read_pool)
        .await
        .map_err(backend)?;
        rows.iter()
            .map(|r| {
                Ok(LlmCallStats {
                    turn: r.get::<i64, _>("turn") as u32,
                    seq: r.get::<i64, _>("seq") as usize,
                    ttft_ms: r.get::<Option<i64>, _>("ttft_ms").map(|v| v as u64),
                    latency_ms: r.get::<i64, _>("latency_ms") as u64,
                    thinking_ms: r.get::<Option<i64>, _>("thinking_ms").map(|v| v as u64),
                    usage: from_json_opt(r.get("usage_json"), "llm_calls.usage_json")?,
                    request: from_json(r.get("request_json"), "llm_calls.request_json")?,
                })
            })
            .collect()
    }

    async fn set_title(&self, id: &str, title: &str) -> Result<(), StoreError> {
        let done = sqlx::query(
            "UPDATE sessions SET title = ?, title_source = 'manual', updated_at = ? WHERE id = ?",
        )
        .bind(title)
        .bind(now_ms())
        .bind(id)
        .execute(&self.write_pool)
        .await
        .map_err(classify)?;
        found(done.rows_affected(), id)
    }

    // Generated titles leave `updated_at` alone: naming a chat is not activity in it.
    async fn set_auto_title(&self, id: &str, title: &str) -> Result<bool, StoreError> {
        let done = sqlx::query(
            "UPDATE sessions SET title = ?, title_source = 'auto' \
                 WHERE id = ? AND title_source != 'manual' AND parent_session_id IS NULL",
        )
        .bind(title)
        .bind(id)
        .execute(&self.write_pool)
        .await
        .map_err(classify)?;
        Ok(done.rows_affected() > 0)
    }

    async fn set_provisional_title(&self, id: &str, title: &str) -> Result<bool, StoreError> {
        let done = sqlx::query(
            "UPDATE sessions SET title = ? WHERE id = ? AND title = '' \
             AND title_source = 'default' AND parent_session_id IS NULL",
        )
        .bind(title)
        .bind(id)
        .execute(&self.write_pool)
        .await
        .map_err(classify)?;
        Ok(done.rows_affected() > 0)
    }

    async fn replace_title(
        &self,
        id: &str,
        title: &str,
        expected: &str,
        source: TitleSource,
    ) -> Result<bool, StoreError> {
        let done = sqlx::query(
            "UPDATE sessions SET title = ?, title_source = 'auto' \
             WHERE id = ? AND title = ? AND title_source = ? AND parent_session_id IS NULL",
        )
        .bind(title)
        .bind(id)
        .bind(expected)
        .bind(source.as_str())
        .execute(&self.write_pool)
        .await
        .map_err(classify)?;
        Ok(done.rows_affected() > 0)
    }

    async fn set_approval_policy(
        &self,
        id: &str,
        policy: ApprovalPolicyKind,
    ) -> Result<(), StoreError> {
        let done =
            sqlx::query("UPDATE sessions SET approval_policy = ?, updated_at = ? WHERE id = ?")
                .bind(policy.as_str())
                .bind(now_ms())
                .bind(id)
                .execute(&self.write_pool)
                .await
                .map_err(classify)?;
        found(done.rows_affected(), id)
    }

    async fn set_session_mode(&self, id: &str, mode: SessionMode) -> Result<(), StoreError> {
        self.write_session_mode(id, mode).await
    }

    async fn set_handoff_status(
        &self,
        changes: &[(&str, Option<HandoffStatus>)],
    ) -> Result<(), StoreError> {
        self.write_handoff_status(changes).await
    }

    async fn list_handoff_children(&self, id: &str) -> Result<Vec<SessionMeta>, StoreError> {
        self.handoff_children(id).await
    }

    async fn set_model(&self, id: &str, model: &str) -> Result<(), StoreError> {
        let done = sqlx::query("UPDATE sessions SET model = ?, updated_at = ? WHERE id = ?")
            .bind(model)
            .bind(now_ms())
            .bind(id)
            .execute(&self.write_pool)
            .await
            .map_err(classify)?;
        found(done.rows_affected(), id)
    }

    async fn set_reasoning_effort(
        &self,
        id: &str,
        effort: ReasoningEffort,
    ) -> Result<(), StoreError> {
        let done =
            sqlx::query("UPDATE sessions SET reasoning_effort = ?, updated_at = ? WHERE id = ?")
                .bind(effort.as_str())
                .bind(now_ms())
                .bind(id)
                .execute(&self.write_pool)
                .await
                .map_err(classify)?;
        found(done.rows_affected(), id)
    }

    async fn set_server_tools(
        &self,
        id: &str,
        tools: Option<&ServerToolConfig>,
    ) -> Result<(), StoreError> {
        let done = sqlx::query(
            "UPDATE sessions SET enabled_server_tools_json = ?, updated_at = ? WHERE id = ?",
        )
        .bind(tools.map(Json))
        .bind(now_ms())
        .bind(id)
        .execute(&self.write_pool)
        .await
        .map_err(classify)?;
        found(done.rows_affected(), id)
    }

    async fn list_children(&self, id: &str) -> Result<Vec<SessionMeta>, StoreError> {
        let rows = sqlx::query(&format!(
            "{META_SELECT} WHERE s.parent_session_id = ? ORDER BY s.created_at, s.id"
        ))
        .bind(id)
        .fetch_all(&self.read_pool)
        .await
        .map_err(backend)?;
        rows.iter().map(meta_from_row).collect()
    }

    async fn set_organization(
        &self,
        id: &str,
        pinned: Option<bool>,
        archived: Option<bool>,
    ) -> Result<(), StoreError> {
        let done = sqlx::query(
            "UPDATE sessions SET pinned = COALESCE(?, pinned), archived = COALESCE(?, archived) \
             WHERE id = ?",
        )
        .bind(pinned)
        .bind(archived)
        .bind(id)
        .execute(&self.write_pool)
        .await
        .map_err(classify)?;
        found(done.rows_affected(), id)
    }

    async fn update_session_prefix(
        &self,
        id: &str,
        update: &oort_agent::PrefixUpdate,
    ) -> Result<(), StoreError> {
        self.write_prefix(id, update).await
    }

    async fn set_workspace_root(
        &self,
        id: &str,
        workspace_root: Option<&str>,
    ) -> Result<(), StoreError> {
        let done = sqlx::query("UPDATE sessions SET workspace_root = ? WHERE id = ?")
            .bind(workspace_root)
            .bind(id)
            .execute(&self.write_pool)
            .await
            .map_err(classify)?;
        found(done.rows_affected(), id)
    }

    /// Deletes the session and its subagent descendants (children first) in one transaction.
    /// Every row is marked `deleting` first, which the delete triggers require.
    async fn search_session_history(
        &self,
        query: &HistorySearchQuery,
    ) -> Result<Vec<HistorySearchHit>, StoreError> {
        let limit = query.limit.clamp(1, 25);
        let text = query.query.trim();
        if text.is_empty() {
            return Ok(Vec::new());
        }
        let terms: Vec<String> = text.split_whitespace().map(str::to_string).collect();
        let like_terms: Vec<String> = terms
            .iter()
            .map(|t| format!("%{}%", t.replace('%', r"\%").replace('_', r"\_")))
            .collect();
        let needs_like = terms.iter().any(|t| t.chars().count() < 3);
        let valid_roles: Vec<&str> = query
            .roles
            .iter()
            .filter_map(|r| match r.as_str() {
                "user" => Some("user"),
                "assistant" => Some("assistant"),
                "tool" => Some("tool"),
                _ => None,
            })
            .collect();

        let scan_tools_in_session = query.scope == HistorySearchScope::Current
            && !self.fts_include_tools()
            && (valid_roles.is_empty() || valid_roles.contains(&"tool"));
        let only_tool_role = valid_roles.len() == 1 && valid_roles[0] == "tool";

        let mut seen = std::collections::HashSet::new();
        let mut hits = Vec::with_capacity(limit);

        if !(scan_tools_in_session && only_tool_role) {
            let mut q = QueryBuilder::<Sqlite>::new(
                "SELECT m.session_id, s.title AS session_title, \
                 (s.parent_session_id IS NOT NULL) AS is_subagent, \
                 m.seq, m.role, m.content_encoding, m.content_json, m.content_blob, m.created_at, \
                 f.text AS matched_text, \
                 COALESCE((SELECT MAX(c.up_to_seq) FROM compactions c WHERE c.session_id = m.session_id), 0) AS compacted_up_to \
                 FROM messages_fts f \
                 JOIN messages m ON m.session_id = f.session_id AND m.seq = f.seq \
                 JOIN sessions s ON s.id = m.session_id WHERE ",
            );

            match query.scope {
                HistorySearchScope::Current => {
                    q.push("m.session_id = ").push_bind(&query.session_id);
                }
                HistorySearchScope::All => {
                    q.push(
                        "s.parent_session_id IS NULL AND s.archived = 0 AND s.is_branch_hidden = 0",
                    );
                }
            }
            if query.before_compaction_only {
                q.push(
                    " AND m.seq < COALESCE((SELECT MAX(c.up_to_seq) FROM compactions c WHERE c.session_id = m.session_id), 0)",
                );
            }
            if !valid_roles.is_empty() {
                q.push(" AND m.role IN (");
                let mut roles = q.separated(", ");
                for r in &valid_roles {
                    roles.push_bind(*r);
                }
                q.push(")");
            }
            if needs_like {
                for t in &like_terms {
                    q.push(" AND f.text LIKE ")
                        .push_bind(t)
                        .push(" ESCAPE '\\'");
                }
                q.push(" ORDER BY m.created_at DESC, m.seq DESC LIMIT ");
            } else {
                let fts_q = terms
                    .iter()
                    .map(|t| format!("\"{}\"", t.replace('"', "\"\"")))
                    .collect::<Vec<_>>()
                    .join(" ");
                q.push(" AND messages_fts MATCH ")
                    .push_bind(fts_q)
                    .push(" ORDER BY bm25(messages_fts), m.created_at DESC, m.seq DESC LIMIT ");
            }
            q.push_bind((limit * 2) as i64);

            let rows = q
                .build()
                .fetch_all(&self.read_pool)
                .await
                .map_err(backend)?;
            for row in &rows {
                let sid: String = row.get("session_id");
                let seq = row.get::<i64, _>("seq") as u64;
                if !seen.insert((sid.clone(), seq)) {
                    continue;
                }
                let title: String = row.get("session_title");
                let is_subagent: bool = row.get::<i64, _>("is_subagent") != 0;
                let role: String = row.get("role");
                let created_at: i64 = row.get("created_at");
                let compacted_up_to = row.get::<i64, _>("compacted_up_to") as u64;
                let matched_text: String = row.get("matched_text");
                let clean_text = if matched_text.trim_start().starts_with('[') {
                    // Legacy 0014 backfill stored raw content_json; strip JSON keys for clean snippets.
                    crate::message_codec::decode_content_parts(row)
                        .map(|parts| extract_searchable_parts(&parts))
                        .unwrap_or(matched_text)
                } else {
                    matched_text
                };
                let snippet = build_snippet(&clean_text, &terms, 180);
                hits.push(HistorySearchHit {
                    session_id: sid,
                    session_title: (!title.trim().is_empty()).then_some(title),
                    is_subagent,
                    seq,
                    role,
                    created_at,
                    compacted: seq < compacted_up_to,
                    snippet,
                });
                if hits.len() >= limit {
                    break;
                }
            }
        }

        if scan_tools_in_session {
            let tool_hits = crate::storage_maintenance::scan_current_session_tools(
                &self.read_pool,
                &query.session_id,
                &terms,
                query.before_compaction_only,
                limit,
            )
            .await?;
            if !tool_hits.is_empty() {
                for hit in tool_hits {
                    if seen.insert((hit.session_id.clone(), hit.seq)) {
                        hits.push(hit);
                    }
                }
                if needs_like {
                    hits.sort_by(|a, b| {
                        b.created_at
                            .cmp(&a.created_at)
                            .then_with(|| b.seq.cmp(&a.seq))
                    });
                }
                hits.truncate(limit);
            }
        }

        Ok(hits)
    }

    async fn read_session_messages(
        &self,
        session_id: &str,
        from_seq: u64,
        to_seq: u64,
    ) -> Result<Vec<HistoryMessage>, StoreError> {
        let rows = sqlx::query(
            "SELECT seq, role, content_encoding, content_json, content_blob, created_at \
             FROM messages WHERE session_id = ? AND seq >= ? AND seq <= ? ORDER BY seq ASC",
        )
        .bind(session_id)
        .bind(from_seq as i64)
        .bind(to_seq as i64)
        .fetch_all(&self.read_pool)
        .await
        .map_err(backend)?;
        let mut out = Vec::with_capacity(rows.len());
        for row in &rows {
            let seq = row.get::<i64, _>("seq") as u64;
            let role_str: String = row.get("role");
            let role = match role_str.as_str() {
                "user" => Role::User,
                "assistant" => Role::Assistant,
                "tool" => Role::Tool,
                other => return Err(StoreError::Corrupt(format!("unknown role {other:?}"))),
            };
            let content = crate::message_codec::decode_content_parts(row)?;
            let created_at: i64 = row.get("created_at");
            out.push(HistoryMessage {
                seq,
                role: role_str,
                created_at,
                message: Message { role, content },
            });
        }
        Ok(out)
    }

    async fn list_branch_group(&self, root_id: &str) -> Result<Vec<SessionMeta>, StoreError> {
        let rows = sqlx::query(&format!(
            "{META_SELECT} WHERE s.parent_session_id IS NULL              AND (s.branch_root_id = ?1 OR s.id = ?1)              ORDER BY s.created_at ASC, s.id ASC"
        ))
        .bind(root_id)
        .fetch_all(&self.read_pool)
        .await
        .map_err(backend)?;
        rows.iter().map(meta_from_row).collect()
    }

    async fn set_branch_root(&self, id: &str, root_id: &str) -> Result<(), StoreError> {
        let done = sqlx::query("UPDATE sessions SET branch_root_id = ? WHERE id = ?")
            .bind(root_id)
            .bind(id)
            .execute(&self.write_pool)
            .await
            .map_err(classify)?;
        found(done.rows_affected(), id)
    }

    async fn switch_active_branch(
        &self,
        root_id: &str,
        target_session_id: &str,
    ) -> Result<(), StoreError> {
        let mut tx = self
            .write_pool
            .begin_with("BEGIN IMMEDIATE")
            .await
            .map_err(backend)?;
        let exists: Option<String> = sqlx::query_scalar(
            "SELECT id FROM sessions WHERE id = ?1 AND (branch_root_id = ?2 OR id = ?2)",
        )
        .bind(target_session_id)
        .bind(root_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(backend)?;
        if exists.is_none() {
            return Err(StoreError::NotFound(target_session_id.to_string()));
        }
        sqlx::query(
            "UPDATE sessions SET branch_root_id = ?1 WHERE id = ?1 AND branch_root_id IS NULL",
        )
        .bind(root_id)
        .execute(&mut *tx)
        .await
        .map_err(classify)?;
        sqlx::query(
            "UPDATE sessions SET is_branch_hidden = 1              WHERE (branch_root_id = ?1 OR id = ?1) AND id <> ?2",
        )
        .bind(root_id)
        .bind(target_session_id)
        .execute(&mut *tx)
        .await
        .map_err(classify)?;
        sqlx::query("UPDATE sessions SET is_branch_hidden = 0, updated_at = ?1 WHERE id = ?2")
            .bind(now_ms())
            .bind(target_session_id)
            .execute(&mut *tx)
            .await
            .map_err(classify)?;
        tx.commit().await.map_err(backend)?;
        Ok(())
    }

    async fn delete_session(&self, id: &str) -> Result<(), StoreError> {
        let _files = self.files_lock.lock().await;
        let mut files = Vec::new();
        let mut tx = self
            .write_pool
            .begin_with("BEGIN IMMEDIATE")
            .await
            .map_err(backend)?;
        let branch_info: Option<(Option<String>, i64)> =
            sqlx::query_as("SELECT branch_root_id, is_branch_hidden FROM sessions WHERE id = ?")
                .bind(id)
                .fetch_optional(&mut *tx)
                .await
                .map_err(backend)?;
        let ids: Vec<String> = sqlx::query_scalar(
            "WITH RECURSIVE tree(id, depth) AS (SELECT id, 0 FROM sessions WHERE id = ? \
             UNION ALL SELECT s.id, t.depth + 1 FROM sessions s JOIN tree t ON s.parent_session_id = t.id) \
             SELECT id FROM tree ORDER BY depth DESC",
        )
        .bind(id)
        .fetch_all(&mut *tx)
        .await
        .map_err(backend)?;
        found(ids.len() as u64, id)?;
        for sid in &ids {
            sqlx::query("UPDATE sessions SET deleting = 1 WHERE id = ?")
                .bind(sid)
                .execute(&mut *tx)
                .await
                .map_err(classify)?;
        }
        for sid in &ids {
            analytics::snapshot_title(&mut tx, sid).await?;
        }
        for sid in &ids {
            files.extend(attachments::delete_session_rows(&mut tx, sid).await?);
            for table in [
                "messages_fts",
                "tool_output_blobs",
                "llm_calls",
                "compactions",
                "messages",
            ] {
                sqlx::query(&format!("DELETE FROM {table} WHERE session_id = ?"))
                    .bind(sid)
                    .execute(&mut *tx)
                    .await
                    .map_err(classify)?;
            }
            // Forks of this session keep reading what it was forked from.
            sqlx::query(
                "UPDATE sessions SET forked_from = (SELECT forked_from FROM sessions WHERE id = ?1) \
                 WHERE forked_from = ?1",
            )
            .bind(sid)
            .execute(&mut *tx)
            .await
            .map_err(classify)?;
            sqlx::query("DELETE FROM sessions WHERE id = ?")
                .bind(sid)
                .execute(&mut *tx)
                .await
                .map_err(classify)?;
        }
        if let Some((Some(root_id), 0)) = branch_info {
            let next_sibling: Option<String> = sqlx::query_scalar(
                "SELECT id FROM sessions WHERE branch_root_id = ? AND parent_session_id IS NULL                  ORDER BY updated_at DESC, id DESC LIMIT 1",
            )
            .bind(&root_id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(backend)?;
            if let Some(next_id) = next_sibling {
                sqlx::query("UPDATE sessions SET is_branch_hidden = 0 WHERE id = ?")
                    .bind(&next_id)
                    .execute(&mut *tx)
                    .await
                    .map_err(classify)?;
            }
        }
        tx.commit().await.map_err(backend)?;
        self.remove_unreferenced(files).await
    }
}

//! SQLite implementation of [`oort_agent::SessionStore`] (sqlx).
//!
//! Connections run with `journal_mode = WAL` (falling back to `DELETE` on filesystems
//! without WAL support, see the `pools` module) and `foreign_keys = ON`. The schema
//! (`migrations/`) enforces the append-only invariants with triggers, so even a buggy caller
//! cannot rewrite history or the frozen prefix.

use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use oort_agent::{
    ApprovalPolicyKind, CompactionCheckpoint, HandoffStatus, HandoffWorktreeMode, Lineage,
    LlmCallStats, ReasoningEffort, SessionMeta, SessionMode, SessionSnapshot, SessionStatus,
    StoreError, TitleSource,
};
use oort_llm::{ContentPart, Message, Role, Usage};
use sqlx::sqlite::{SqliteConnectOptions, SqliteRow};
use sqlx::types::Json;
use sqlx::{Row, SqliteConnection, SqlitePool};

use crate::pools::Pools;

static MIGRATOR: sqlx::migrate::Migrator = sqlx::migrate!("./migrations");

pub mod acp;
pub mod analytics;
pub mod approval_rules;
pub mod attachments;
pub mod audio;
pub mod automation;
pub mod backup;
mod config;
pub mod desktop;
pub mod library;
pub mod mcp_skills;
pub mod message_codec;
mod notices;
pub mod notifications;
pub mod plugins;
pub mod pricing;
pub mod private;
pub mod proactive;
pub mod project_docs;
pub mod projects;
pub mod remote_nodes;
pub mod sandbox;
mod session_prefix;
pub mod shares;
mod skills;
pub mod ssh_hosts;
pub mod stickers;
pub mod storage_maintenance;
pub mod web_search;
pub mod workspaces;
pub mod worktrees;

/// [`SessionStore`] and [`oort_agent::ConfigStore`] backed by one SQLite database.
///
/// Reads and writes run on separate pools (see the `pools` module): writes go through the
/// single-connection `write_pool`, which serializes them structurally, and reads through
/// the read-only `read_pool`. Outside WAL mode both are the same single-connection pool.
#[derive(Debug, Clone)]
pub struct SqliteSessionStore {
    /// One connection: every `INSERT` / `UPDATE` / `DELETE` and write transaction.
    write_pool: SqlitePool,
    /// Read-only connections for `SELECT`s (a clone of `write_pool` outside WAL mode).
    read_pool: SqlitePool,
    attachments_dir: PathBuf,
    /// Imported sticker packs (`<dir>/<pack id>/<file>`), kept apart from attachments.
    stickers_dir: PathBuf,
    /// Files of bots (`<dir>/<bot id>/avatar/<file>`, #328).
    bots_dir: PathBuf,
    /// Serializes writing and removing attachment files (shared by clones).
    files_lock: Arc<tokio::sync::Mutex<()>>,
    /// Cached `storage_settings.fts_include_tools` flag (#231).
    fts_include_tools: Arc<AtomicBool>,
    /// Whether this store is backed by an in-memory SQLite database.
    is_memory: bool,
    /// Holds private chats (#278, see [`private`]): sessions belong here exactly when their id
    /// says they are private.
    private: bool,
}

impl SqliteSessionStore {
    /// Opens (creating if needed) a database such as `sqlite://oort.db` and runs migrations.
    pub async fn connect(url: &str) -> Result<Self, StoreError> {
        let opts = SqliteConnectOptions::from_str(url)
            .map_err(backend)?
            .create_if_missing(true);
        let in_memory = url.contains(":memory:") || url.contains("mode=memory");
        // `<data_dir>/attachments`, `<data_dir>/stickers` and `<data_dir>/bots`, next to the database file.
        let data_dir = (!in_memory).then(|| {
            opts.get_filename()
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or(Path::new("."))
                .to_path_buf()
        });
        if let Some(dir) = &data_dir {
            tokio::fs::create_dir_all(dir)
                .await
                .map_err(|e| backend(format!("create {}: {e}", dir.display())))?;
        }
        let pools = if in_memory {
            Pools::open_memory(opts).await?
        } else {
            Pools::open_file(opts).await?
        };
        let store = Self::from_pools(pools, in_memory).await?;
        Ok(match data_dir {
            Some(dir) => store
                .with_attachments_dir(dir.join("attachments"))
                .with_stickers_dir(dir.join("stickers"))
                .with_bots_dir(dir.join("bots")),
            None => store,
        })
    }

    /// A private in-memory database (`sqlite::memory:`). The pool is pinned to one connection
    /// that never expires, because each in-memory connection is a separate database.
    pub async fn in_memory() -> Result<Self, StoreError> {
        let opts = SqliteConnectOptions::from_str("sqlite::memory:").map_err(backend)?;
        Self::from_pools(Pools::open_memory(opts).await?, true).await
    }

    /// Wraps an existing pool (its connections must enable `foreign_keys`) and migrates it.
    /// The pool serves both reads and writes; give it one connection unless it is in WAL
    /// mode, or concurrent writers may hit `SQLITE_BUSY`.
    pub async fn from_pool(pool: SqlitePool) -> Result<Self, StoreError> {
        Self::from_pools(Pools::shared(pool), true).await
    }

    pub(crate) async fn from_pools(pools: Pools, is_memory: bool) -> Result<Self, StoreError> {
        MIGRATOR.run(&pools.write).await.map_err(backend)?;
        let fts_include =
            storage_maintenance::run_startup_maintenance(&pools.write, is_memory).await?;
        let store = Self {
            write_pool: pools.write,
            read_pool: pools.read,
            // Only for databases without a directory of their own (`connect` sets it).
            attachments_dir: std::env::temp_dir()
                .join(format!("oort-attachments-{}", uuid::Uuid::now_v7())),
            stickers_dir: std::env::temp_dir()
                .join(format!("oort-stickers-{}", uuid::Uuid::now_v7())),
            bots_dir: std::env::temp_dir().join(format!("oort-bots-{}", uuid::Uuid::now_v7())),
            files_lock: Arc::default(),
            fts_include_tools: Arc::new(AtomicBool::new(fts_include)),
            is_memory,
            private: false,
        };
        // Statistics only: a failure must not keep the workbench from starting (the marker
        // is rolled back with it, so the next start tries again).
        if let Err(e) = analytics::backfill(&store).await {
            tracing::warn!(error = %e, "usage backfill failed");
        }
        Ok(store)
    }

    /// Whether global `messages_fts` currently indexes `role = 'tool'` outputs (#231).
    pub fn fts_include_tools(&self) -> bool {
        self.fts_include_tools.load(Ordering::Acquire)
    }

    /// Keeps the files of bots in `dir` instead of next to the database.
    pub fn with_bots_dir(mut self, dir: impl Into<PathBuf>) -> Self {
        self.bots_dir = dir.into();
        self
    }

    /// The writable pool (the single writer connection in WAL mode), for ad-hoc queries.
    pub fn pool(&self) -> &SqlitePool {
        &self.write_pool
    }

    /// The read-only pool (the same pool as [`Self::pool`] outside WAL mode).
    pub fn read_pool(&self) -> &SqlitePool {
        &self.read_pool
    }
}

/// Where the files of bots are kept (#328).
pub trait BotFilesStore: Send + Sync {
    fn bots_dir(&self) -> &Path;
}

impl BotFilesStore for SqliteSessionStore {
    fn bots_dir(&self) -> &Path {
        &self.bots_dir
    }
}

/// Extracts text indexed into global `messages_fts` (#231).
///
/// By default (`include_tools == false`), only `user` and `assistant` text parts are indexed
/// (skipping `role = 'tool'` outputs and raw JSON / large `tool_call` argument blobs).
pub(crate) fn extract_fts_text(role: Role, content: &[ContentPart], include_tools: bool) -> String {
    match role {
        Role::Tool if !include_tools => String::new(),
        Role::Tool => extract_searchable_parts(content),
        Role::User | Role::Assistant => {
            let mut parts = Vec::new();
            for p in content {
                if let ContentPart::Text { text: t, .. } = p
                    && !t.trim().is_empty()
                {
                    parts.push(t.trim().to_string());
                }
            }
            parts.join("\n")
        }
        Role::System => String::new(),
    }
}

pub(crate) fn extract_searchable_parts(content: &[ContentPart]) -> String {
    let mut parts = Vec::new();
    for p in content {
        match p {
            ContentPart::Text { text: t, .. } if !t.trim().is_empty() => {
                parts.push(t.trim().to_string())
            }
            ContentPart::ToolCall(c) if !c.name.trim().is_empty() => {
                parts.push(c.name.trim().to_string());
            }
            ContentPart::ToolResult(r) if !r.content.trim().is_empty() => {
                // Keep tool outputs bounded so huge dumps don't bloat the FTS index.
                let s: String = r.content.trim().chars().take(4_000).collect();
                parts.push(s);
            }
            _ => {}
        }
    }
    parts.join("\n")
}

pub(crate) fn build_snippet(text: &str, terms: &[String], max_chars: usize) -> String {
    let clean: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let chars: Vec<char> = clean.chars().collect();
    if chars.len() <= max_chars {
        return clean;
    }
    let lower = clean.to_lowercase();
    let byte_pos = terms
        .iter()
        .filter_map(|t| lower.find(&t.to_lowercase()))
        .min()
        .unwrap_or(0);
    let char_pos = lower[..byte_pos].chars().count();
    let half = max_chars / 2;
    let start = char_pos.saturating_sub(half);
    let end = (start + max_chars).min(chars.len());
    let start = end.saturating_sub(max_chars);
    let mut out = String::new();
    if start > 0 {
        out.push('…');
    }
    out.extend(&chars[start..end]);
    if end < chars.len() {
        out.push('…');
    }
    out
}

pub(crate) async fn insert_compaction(
    conn: &mut SqliteConnection,
    id: &str,
    epoch: u32,
    cp: &CompactionCheckpoint,
) -> Result<(), StoreError> {
    sqlx::query(
        "INSERT INTO compactions (session_id, epoch, up_to_seq, summary_json, created_at) \
         VALUES (?, ?, ?, ?, ?)",
    )
    .bind(id)
    .bind(epoch)
    .bind(cp.up_to_index as i64)
    .bind(Json(&cp.summary_message))
    .bind(now_ms())
    .execute(conn)
    .await
    .map_err(classify)?;
    Ok(())
}

pub(crate) async fn update_status(
    conn: &mut SqliteConnection,
    id: &str,
    s: &SessionSnapshot,
) -> Result<(), StoreError> {
    let done = sqlx::query(
        "UPDATE sessions SET status = ?, halt_reason = ?, pending_calls = ?, pending_steers = ?, \
         compaction_requested = ?, turn = ?, usage_json = ?, loaded_skills_json = ?, updated_at = ? \
         WHERE id = ?",
    )
    .bind(s.status.as_str())
    .bind(&s.halt_reason)
    .bind(s.pending_calls.as_ref().map(Json))
    .bind(Json(&s.pending_steers))
    .bind(s.compaction_requested)
    .bind(s.turn)
    .bind(Json(&s.usage))
    .bind(Json(&s.loaded_skills))
    .bind(now_ms())
    .bind(id)
    .execute(conn)
    .await
    .map_err(classify)?;
    if done.rows_affected() == 0 {
        return Err(StoreError::NotFound(id.to_string()));
    }
    Ok(())
}

pub(crate) async fn touch(conn: &mut SqliteConnection, id: &str) -> Result<(), StoreError> {
    sqlx::query("UPDATE sessions SET updated_at = ? WHERE id = ?")
        .bind(now_ms())
        .bind(id)
        .execute(conn)
        .await
        .map_err(backend)?;
    Ok(())
}

/// The session's worktree (#106), from the columns [`META_SELECT`] joins in.
pub(crate) fn worktree_from_row(row: &SqliteRow) -> Option<oort_agent::WorktreeBinding> {
    let id: String = row.try_get("worktree_id").ok().flatten()?;
    let get = |c: &str| row.try_get::<Option<String>, _>(c).ok().flatten();
    Some(oort_agent::WorktreeBinding {
        id,
        root_alias: get("wt_root_alias").unwrap_or_default(),
        source_path: get("wt_source")?,
        path: get("wt_path")?,
        branch: get("wt_branch")?,
        base_ref: get("wt_base_ref")?,
        base_commit: get("wt_base_commit")?,
    })
}

pub(crate) fn meta_from_row(row: &SqliteRow) -> Result<SessionMeta, StoreError> {
    Ok(SessionMeta {
        id: row.get("id"),
        title: row.get("title"),
        title_source: TitleSource::parse(row.get("title_source"))?,
        provider: row.get("provider"),
        model: row.get("model"),
        config: from_json(row.get("config_json"), "config_json")?,
        approval_policy: ApprovalPolicyKind::parse(row.get("approval_policy"))?,
        reasoning_effort: ReasoningEffort::parse(row.get("reasoning_effort"))?,
        enabled_server_tools: from_json_opt(
            row.get("enabled_server_tools_json"),
            "enabled_server_tools_json",
        )?,
        lineage: Lineage {
            parent_session_id: row.get("parent_session_id"),
            parent_tool_call_id: row.get("parent_tool_call_id"),
            depth: row.get::<i64, _>("depth") as u32,
            forked_from: row.get("forked_from"),
            branch_root_id: row.get("branch_root_id"),
            fork_point_seq: row
                .get::<Option<i64>, _>("fork_point_seq")
                .map(|s| s as u64),
            workspace_root: row.get("workspace_root"),
            builtin_groups: from_json(
                row.get("enabled_builtin_groups_json"),
                "enabled_builtin_groups_json",
            )?,
            project_id: row.try_get("project_id").ok().flatten(),
            workspace_ssh_host_id: row.try_get("workspace_ssh_host_id").ok().flatten(),
            remote_node_id: row.try_get("remote_node_id").ok().flatten(),
            kind: row
                .try_get::<String, _>("kind")
                .unwrap_or_else(|_| "chat".to_string()),
            trigger_mode: row
                .try_get::<String, _>("trigger_mode")
                .unwrap_or_else(|_| "always".to_string()),
            worktree: worktree_from_row(row),
            handoff_from_session_id: row.try_get("handoff_from_session_id").ok().flatten(),
            handoff_status: row
                .try_get::<Option<String>, _>("handoff_status")
                .ok()
                .flatten()
                .map(|s| HandoffStatus::parse(&s))
                .transpose()?,
            handoff_worktree_mode: row
                .try_get::<Option<String>, _>("handoff_worktree_mode")
                .ok()
                .flatten()
                .map(|s| HandoffWorktreeMode::parse(&s))
                .transpose()?,
            handoff_base_commit: row.try_get("handoff_base_commit").ok().flatten(),
            workspace_roots: row
                .try_get::<Option<String>, _>("workspace_roots_json")
                .ok()
                .flatten()
                .and_then(|j| serde_json::from_str(&j).ok())
                .unwrap_or_default(),
        },
        session_mode: SessionMode::parse(row.get("session_mode"))?,
        status: SessionStatus::parse(row.get("status"))?,
        turn: row.get("turn"),
        message_count: row.get::<i64, _>("message_count") as u64,
        pinned: row.get("pinned"),
        archived: row.get("archived"),
        is_branch_hidden: row.try_get::<bool, _>("is_branch_hidden").unwrap_or(false),
        branch_count: row
            .try_get::<i64, _>("branch_count")
            .map(|n| n.max(1) as u32)
            .unwrap_or(1),
        created_at: row.get("created_at"),
        updated_at: row.get("updated_at"),
    })
}

// ----- conversions ---------------------------------------------------------------------------

pub(crate) fn to_json<T: serde::Serialize + ?Sized>(v: &T) -> String {
    serde_json::to_string(v).expect("agent types are always serializable")
}

pub(crate) fn from_json<T: serde::de::DeserializeOwned>(
    raw: String,
    column: &str,
) -> Result<T, StoreError> {
    serde_json::from_str(&raw).map_err(|e| StoreError::Corrupt(format!("{column}: {e}")))
}

pub(crate) fn from_json_opt<T: serde::de::DeserializeOwned>(
    raw: Option<String>,
    column: &str,
) -> Result<Option<T>, StoreError> {
    raw.map(|r| from_json(r, column)).transpose()
}

pub(crate) fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or_default()
}

pub(crate) fn backend(e: impl std::fmt::Display) -> StoreError {
    StoreError::Backend(e.to_string())
}

/// Trigger aborts (`oort: …`) and key violations are conflicts, not backend failures.
pub(crate) fn classify(e: sqlx::Error) -> StoreError {
    if let sqlx::Error::Database(db) = &e {
        let msg = db.message();
        if msg.starts_with("oort:") || db.is_unique_violation() || db.is_foreign_key_violation() {
            return StoreError::Conflict(msg.to_string());
        }
    }
    backend(e)
}

pub(crate) fn found(rows: u64, id: &str) -> Result<(), StoreError> {
    if rows == 0 {
        Err(StoreError::NotFound(id.to_string()))
    } else {
        Ok(())
    }
}

pub(crate) async fn insert_llm_call(
    conn: &mut SqliteConnection,
    id: &str,
    stats: &LlmCallStats,
) -> Result<(), StoreError> {
    sqlx::query(
        "INSERT INTO llm_calls (session_id, seq, turn, ttft_ms, latency_ms, usage_json, request_json, created_at, thinking_ms) \
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(id)
    .bind(stats.seq as i64)
    .bind(i64::from(stats.turn))
    .bind(stats.ttft_ms.map(|v| v as i64))
    .bind(stats.latency_ms as i64)
    .bind(stats.usage.as_ref().map(Json))
    .bind(Json(&stats.request))
    .bind(now_ms())
    .bind(stats.thinking_ms.map(|v| v as i64))
    .execute(conn)
    .await
    .map_err(classify)?;
    Ok(())
}

// ----- SQL helpers ---------------------------------------------------------------------------

pub(crate) const META_SELECT: &str = "SELECT s.*, \
    (SELECT COUNT(*) FROM messages m WHERE m.session_id = s.id) AS message_count, \
    CASE WHEN s.branch_root_id IS NOT NULL \
        THEN (SELECT COUNT(*) FROM sessions b WHERE b.branch_root_id = s.branch_root_id AND b.parent_session_id IS NULL) \
        ELSE 1 END AS branch_count, \
    wt.root_alias AS wt_root_alias, wt.source_repo_path AS wt_source, wt.worktree_path AS wt_path, \
    wt.branch_name AS wt_branch, wt.base_ref AS wt_base_ref, wt.base_commit_sha AS wt_base_commit \
    FROM sessions s LEFT JOIN session_worktrees wt ON wt.id = s.worktree_id";

pub(crate) async fn insert_message(
    conn: &mut SqliteConnection,
    id: &str,
    seq: u64,
    message: &Message,
    usage: Option<&Usage>,
    fts_include_tools: bool,
) -> Result<(), StoreError> {
    let role = match message.role {
        Role::User => "user",
        Role::Assistant => "assistant",
        Role::Tool => "tool",
        Role::System => {
            return Err(StoreError::Corrupt(
                "system messages are never stored".into(),
            ));
        }
    };
    let encoded = message_codec::encode_message_content(message.role, to_json(&message.content));
    sqlx::query(
        "INSERT INTO messages \
         (session_id, seq, role, content_json, content_encoding, content_blob, usage_json, created_at) \
         VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(id)
    .bind(seq as i64)
    .bind(role)
    .bind(&encoded.text)
    .bind(encoded.encoding.as_i64())
    .bind(&encoded.blob)
    .bind(usage.map(Json))
    .bind(now_ms())
    .execute(&mut *conn)
    .await
    .map_err(classify)?;
    let searchable = extract_fts_text(message.role, &message.content, fts_include_tools);
    if !searchable.is_empty() {
        sqlx::query("INSERT INTO messages_fts (session_id, seq, text) VALUES (?, ?, ?)")
            .bind(id)
            .bind(seq as i64)
            .bind(&searchable)
            .execute(&mut *conn)
            .await
            .map_err(classify)?;
    }
    Ok(())
}

mod blob_store;
mod handoff;
mod pools;
mod session_list;
mod session_store;

#[cfg(test)]
mod tests;

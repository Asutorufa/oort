//! Storage optimization settings, FTS5 rebuild, and Zstd backfill maintenance (#231).

use std::sync::atomic::Ordering;

use async_trait::async_trait;
use oort_agent::{HistorySearchHit, StoreError};
use oort_llm::Role;
use serde::{Deserialize, Serialize};
use sqlx::{Row, SqlitePool};

use crate::message_codec::{
    ContentEncoding, ZSTD_MIN_BYTES, decode_content_parts, encode_message_content,
};
use crate::{
    SqliteSessionStore, backend, build_snippet, extract_fts_text, extract_searchable_parts, now_ms,
};

const BACKFILL_BATCH_SIZE: i64 = 256;
const FTS_REBUILD_BATCH_SIZE: i64 = 500;

/// User-facing storage & full-text search settings (#231).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct StorageSettings {
    /// When false (default), `messages_fts` indexes only `user` and `assistant` text content
    /// (in-session `tool` search still works by scanning the active session). When true, `tool`
    /// outputs are also indexed globally in `messages_fts`.
    #[serde(default)]
    pub fts_include_tools: bool,
}

#[async_trait]
pub trait StorageSettingsStore: Send + Sync {
    async fn get_storage_settings(&self) -> Result<StorageSettings, StoreError>;
    async fn set_fts_include_tools(
        &self,
        include_tools: bool,
    ) -> Result<StorageSettings, StoreError>;
}

const CREATE_MESSAGES_NO_UPDATE_TRIGGER: &str = "\
CREATE TRIGGER IF NOT EXISTS messages_no_update
BEFORE UPDATE ON messages
BEGIN
    SELECT RAISE(ABORT, 'oort: messages are append-only');
END";

/// Runs idempotent one-time startup maintenance after migrations:
/// 1. Rebuilds `messages_fts` to match the configured FTS scope (excluding tool outputs by default).
/// 2. Compresses historical `role = 'tool'` payloads >= 512 bytes with Zstd level 3.
/// 3. Runs `VACUUM` on file-backed databases when rows were rebuilt or compressed so freed pages
///    are returned to disk.
///
/// Returns the persisted `fts_include_tools` preference.
pub(crate) async fn run_startup_maintenance(
    write_pool: &SqlitePool,
    is_memory: bool,
) -> Result<bool, StoreError> {
    let row = sqlx::query(
        "SELECT fts_include_tools, fts_rebuilt_v1, tools_compressed_v1 \
         FROM storage_settings WHERE id = 1",
    )
    .fetch_one(write_pool)
    .await
    .map_err(backend)?;
    let fts_include_tools: bool = row.get::<i64, _>("fts_include_tools") != 0;
    let fts_rebuilt: bool = row.get::<i64, _>("fts_rebuilt_v1") != 0;
    let tools_compressed: bool = row.get::<i64, _>("tools_compressed_v1") != 0;

    if fts_rebuilt && tools_compressed {
        return Ok(fts_include_tools);
    }

    let has_messages: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM messages)")
        .fetch_one(write_pool)
        .await
        .map_err(backend)?;
    if !has_messages {
        sqlx::query(
            "UPDATE storage_settings SET fts_rebuilt_v1 = 1, tools_compressed_v1 = 1, updated_at = ? \
             WHERE id = 1",
        )
        .bind(now_ms())
        .execute(write_pool)
        .await
        .map_err(backend)?;
        return Ok(fts_include_tools);
    }

    let mut should_vacuum = false;
    if !fts_rebuilt {
        tracing::info!(
            fts_include_tools,
            "rebuilding messages_fts for scoped indexing (#231)"
        );
        rebuild_messages_fts(write_pool, fts_include_tools).await?;
        sqlx::query("UPDATE storage_settings SET fts_rebuilt_v1 = 1, updated_at = ? WHERE id = 1")
            .bind(now_ms())
            .execute(write_pool)
            .await
            .map_err(backend)?;
        should_vacuum = true;
    }

    if !tools_compressed {
        let compressed = backfill_compress_tool_messages(write_pool).await?;
        tracing::info!(
            compressed_rows = compressed,
            "completed Zstd backfill for historical tool messages (#231)"
        );
        sqlx::query(
            "UPDATE storage_settings SET tools_compressed_v1 = 1, updated_at = ? WHERE id = 1",
        )
        .bind(now_ms())
        .execute(write_pool)
        .await
        .map_err(backend)?;
        if compressed > 0 {
            should_vacuum = true;
        }
    }

    if should_vacuum
        && !is_memory
        && let Err(e) = sqlx::query("VACUUM").execute(write_pool).await
    {
        tracing::warn!(error = %e, "VACUUM after storage optimization failed");
    }

    Ok(fts_include_tools)
}

/// Atomically rebuilds `messages_fts` from `messages` according to `include_tools`.
pub async fn rebuild_messages_fts(
    write_pool: &SqlitePool,
    include_tools: bool,
) -> Result<(), StoreError> {
    let mut tx = write_pool.begin().await.map_err(backend)?;
    sqlx::query("DELETE FROM messages_fts")
        .execute(&mut *tx)
        .await
        .map_err(backend)?;

    let mut cursor: Option<(String, i64)> = None;
    loop {
        let rows = match (&cursor, include_tools) {
            (None, false) => sqlx::query(
                "SELECT session_id, seq, role, content_encoding, content_json, content_blob \
                 FROM messages WHERE role != 'tool' \
                 ORDER BY session_id ASC, seq ASC LIMIT ?",
            )
            .bind(FTS_REBUILD_BATCH_SIZE)
            .fetch_all(&mut *tx)
            .await
            .map_err(backend)?,
            (Some((sid, seq)), false) => sqlx::query(
                "SELECT session_id, seq, role, content_encoding, content_json, content_blob \
                 FROM messages WHERE role != 'tool' \
                   AND (session_id > ? OR (session_id = ? AND seq > ?)) \
                 ORDER BY session_id ASC, seq ASC LIMIT ?",
            )
            .bind(sid)
            .bind(sid)
            .bind(*seq)
            .bind(FTS_REBUILD_BATCH_SIZE)
            .fetch_all(&mut *tx)
            .await
            .map_err(backend)?,
            (None, true) => sqlx::query(
                "SELECT session_id, seq, role, content_encoding, content_json, content_blob \
                 FROM messages \
                 ORDER BY session_id ASC, seq ASC LIMIT ?",
            )
            .bind(FTS_REBUILD_BATCH_SIZE)
            .fetch_all(&mut *tx)
            .await
            .map_err(backend)?,
            (Some((sid, seq)), true) => sqlx::query(
                "SELECT session_id, seq, role, content_encoding, content_json, content_blob \
                 FROM messages WHERE (session_id > ? OR (session_id = ? AND seq > ?)) \
                 ORDER BY session_id ASC, seq ASC LIMIT ?",
            )
            .bind(sid)
            .bind(sid)
            .bind(*seq)
            .bind(FTS_REBUILD_BATCH_SIZE)
            .fetch_all(&mut *tx)
            .await
            .map_err(backend)?,
        };

        if rows.is_empty() {
            break;
        }
        for row in &rows {
            let sid: String = row.get("session_id");
            let seq: i64 = row.get("seq");
            let role_str: String = row.get("role");
            let role = match role_str.as_str() {
                "user" => Role::User,
                "assistant" => Role::Assistant,
                "tool" => Role::Tool,
                _ => continue,
            };
            if let Ok(parts) = decode_content_parts(row) {
                let text = extract_fts_text(role, &parts, include_tools);
                if !text.is_empty() {
                    sqlx::query(
                        "INSERT INTO messages_fts (session_id, seq, text) VALUES (?, ?, ?)",
                    )
                    .bind(&sid)
                    .bind(seq)
                    .bind(&text)
                    .execute(&mut *tx)
                    .await
                    .map_err(backend)?;
                }
            }
            cursor = Some((sid, seq));
        }
    }

    tx.commit().await.map_err(backend)?;
    Ok(())
}

/// Compresses historical uncompressed `role = 'tool'` rows >= [`ZSTD_MIN_BYTES`] in batches.
///
/// Temporarily drops `messages_no_update` and unconditionally restores it before returning
/// (even on error) so the append-only invariant is never left weakened.
pub async fn backfill_compress_tool_messages(write_pool: &SqlitePool) -> Result<usize, StoreError> {
    let candidate_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM messages \
         WHERE role = 'tool' AND content_encoding = ? AND length(content_json) >= ?",
    )
    .bind(ContentEncoding::Plain.as_i64())
    .bind(ZSTD_MIN_BYTES as i64)
    .fetch_one(write_pool)
    .await
    .map_err(backend)?;

    if candidate_count == 0 {
        return Ok(0);
    }

    let mut conn = write_pool.acquire().await.map_err(backend)?;
    sqlx::query("DROP TRIGGER IF EXISTS messages_no_update")
        .execute(&mut *conn)
        .await
        .map_err(backend)?;

    let result = compress_tool_batches(&mut conn).await;

    // Always restore `messages_no_update` before returning.
    let restore = sqlx::query(CREATE_MESSAGES_NO_UPDATE_TRIGGER)
        .execute(&mut *conn)
        .await
        .map_err(backend);

    match (result, restore) {
        (Ok(count), Ok(_)) => Ok(count),
        (Err(e), _) => Err(e),
        (Ok(_), Err(e)) => Err(e),
    }
}

async fn compress_tool_batches(conn: &mut sqlx::SqliteConnection) -> Result<usize, StoreError> {
    use sqlx::Connection;

    let mut total_compressed = 0usize;
    let mut cursor: Option<(String, i64)> = None;

    loop {
        let rows = match &cursor {
            None => sqlx::query(
                "SELECT session_id, seq, content_json FROM messages \
                 WHERE role = 'tool' AND content_encoding = ? AND length(content_json) >= ? \
                 ORDER BY session_id ASC, seq ASC LIMIT ?",
            )
            .bind(ContentEncoding::Plain.as_i64())
            .bind(ZSTD_MIN_BYTES as i64)
            .bind(BACKFILL_BATCH_SIZE)
            .fetch_all(&mut *conn)
            .await
            .map_err(backend)?,
            Some((sid, seq)) => sqlx::query(
                "SELECT session_id, seq, content_json FROM messages \
                 WHERE role = 'tool' AND content_encoding = ? AND length(content_json) >= ? \
                   AND (session_id > ? OR (session_id = ? AND seq > ?)) \
                 ORDER BY session_id ASC, seq ASC LIMIT ?",
            )
            .bind(ContentEncoding::Plain.as_i64())
            .bind(ZSTD_MIN_BYTES as i64)
            .bind(sid)
            .bind(sid)
            .bind(*seq)
            .bind(BACKFILL_BATCH_SIZE)
            .fetch_all(&mut *conn)
            .await
            .map_err(backend)?,
        };

        if rows.is_empty() {
            break;
        }

        let mut tx = conn.begin().await.map_err(backend)?;
        for row in &rows {
            let sid: String = row.get("session_id");
            let seq: i64 = row.get("seq");
            let raw_json: String = row.get("content_json");
            let encoded = encode_message_content(Role::Tool, raw_json);
            if encoded.encoding == ContentEncoding::Zstd {
                sqlx::query(
                    "UPDATE messages SET content_encoding = ?, content_json = '', content_blob = ? \
                     WHERE session_id = ? AND seq = ?",
                )
                .bind(ContentEncoding::Zstd.as_i64())
                .bind(encoded.blob)
                .bind(&sid)
                .bind(seq)
                .execute(&mut *tx)
                .await
                .map_err(backend)?;
                total_compressed += 1;
            }
            cursor = Some((sid, seq));
        }
        tx.commit().await.map_err(backend)?;
    }

    Ok(total_compressed)
}

#[async_trait]
impl StorageSettingsStore for SqliteSessionStore {
    async fn get_storage_settings(&self) -> Result<StorageSettings, StoreError> {
        let include: i64 =
            sqlx::query_scalar("SELECT fts_include_tools FROM storage_settings WHERE id = 1")
                .fetch_one(&self.read_pool)
                .await
                .map_err(backend)?;
        Ok(StorageSettings {
            fts_include_tools: include != 0,
        })
    }

    async fn set_fts_include_tools(
        &self,
        include_tools: bool,
    ) -> Result<StorageSettings, StoreError> {
        let prev = self.fts_include_tools();
        sqlx::query(
            "UPDATE storage_settings SET fts_include_tools = ?, fts_rebuilt_v1 = 1, updated_at = ? \
             WHERE id = 1",
        )
        .bind(i64::from(include_tools))
        .bind(now_ms())
        .execute(&self.write_pool)
        .await
        .map_err(backend)?;
        self.fts_include_tools
            .store(include_tools, Ordering::Release);

        if prev != include_tools {
            rebuild_messages_fts(&self.write_pool, include_tools).await?;
            if !include_tools
                && !self.is_memory
                && let Err(e) = sqlx::query("VACUUM").execute(&self.write_pool).await
            {
                tracing::warn!(error = %e, "VACUUM after FTS scope change failed");
            }
        }
        Ok(StorageSettings {
            fts_include_tools: include_tools,
        })
    }
}

/// Scans `role = 'tool'` messages of a single session by primary key `(session_id, seq)` and
/// performs case-insensitive multi-term substring matching (#231).
///
/// Used by `search_session_history(scope = Current)` when global `messages_fts` excludes tool
/// outputs so in-session tool recall continues working without bloating global FTS5.
pub(crate) async fn scan_current_session_tools(
    read_pool: &SqlitePool,
    session_id: &str,
    terms: &[String],
    before_compaction_only: bool,
    limit: usize,
) -> Result<Vec<HistorySearchHit>, StoreError> {
    if terms.is_empty() || limit == 0 {
        return Ok(Vec::new());
    }
    let lower_terms: Vec<String> = terms.iter().map(|t| t.to_lowercase()).collect();

    let meta_row = sqlx::query(
        "SELECT s.title AS session_title, \
                (s.parent_session_id IS NOT NULL) AS is_subagent, \
                COALESCE((SELECT MAX(c.up_to_seq) FROM compactions c WHERE c.session_id = s.id), 0) AS compacted_up_to \
         FROM sessions s WHERE s.id = ?",
    )
    .bind(session_id)
    .fetch_optional(read_pool)
    .await
    .map_err(backend)?;
    let Some(meta_row) = meta_row else {
        return Ok(Vec::new());
    };
    let title: String = meta_row.get("session_title");
    let session_title = (!title.trim().is_empty()).then_some(title);
    let is_subagent: bool = meta_row.get::<i64, _>("is_subagent") != 0;
    let compacted_up_to = meta_row.get::<i64, _>("compacted_up_to") as u64;

    let rows = if before_compaction_only {
        sqlx::query(
            "SELECT seq, content_encoding, content_json, content_blob, created_at \
             FROM messages \
             WHERE session_id = ? AND role = 'tool' AND seq < ? \
             ORDER BY seq DESC",
        )
        .bind(session_id)
        .bind(compacted_up_to as i64)
        .fetch_all(read_pool)
        .await
        .map_err(backend)?
    } else {
        sqlx::query(
            "SELECT seq, content_encoding, content_json, content_blob, created_at \
             FROM messages \
             WHERE session_id = ? AND role = 'tool' \
             ORDER BY seq DESC",
        )
        .bind(session_id)
        .fetch_all(read_pool)
        .await
        .map_err(backend)?
    };

    let mut hits = Vec::new();
    for row in &rows {
        let Ok(parts) = decode_content_parts(row) else {
            continue;
        };
        let text = extract_searchable_parts(&parts);
        if text.is_empty() {
            continue;
        }
        let lower = text.to_lowercase();
        if !lower_terms.iter().all(|t| lower.contains(t.as_str())) {
            continue;
        }
        let seq = row.get::<i64, _>("seq") as u64;
        let created_at: i64 = row.get("created_at");
        hits.push(HistorySearchHit {
            session_id: session_id.to_string(),
            session_title: session_title.clone(),
            is_subagent,
            seq,
            role: "tool".to_string(),
            created_at,
            compacted: seq < compacted_up_to,
            snippet: build_snippet(&text, terms, 180),
        });
        if hits.len() >= limit {
            break;
        }
    }
    Ok(hits)
}

use async_trait::async_trait;
use oort_agent::{StoreError, ToolOutputBlob, ToolOutputBlobStore};
use sqlx::Row;

use super::*;

#[async_trait]
impl ToolOutputBlobStore for SqliteSessionStore {
    async fn save_tool_output_blob(&self, blob: &ToolOutputBlob) -> Result<(), StoreError> {
        sqlx::query(
                "INSERT OR REPLACE INTO tool_output_blobs \
             (id, session_id, tool_name, source_hint, content, total_chars, total_lines, created_at) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
            )
            .bind(&blob.id)
            .bind(&blob.session_id)
            .bind(&blob.tool_name)
            .bind(&blob.source_hint)
            .bind(&blob.content)
            .bind(blob.total_chars as i64)
            .bind(blob.total_lines as i64)
            .bind(&blob.created_at)
            .execute(&self.write_pool)
            .await
            .map_err(classify)?;
        Ok(())
    }

    async fn get_tool_output_blob(&self, id: &str) -> Result<Option<ToolOutputBlob>, StoreError> {
        let row = sqlx::query(
            "SELECT id, session_id, tool_name, source_hint, content, total_chars, total_lines, created_at \
             FROM tool_output_blobs WHERE id = ?",
        )
        .bind(id)
        .fetch_optional(&self.read_pool)
        .await
        .map_err(backend)?;
        Ok(row.map(|r| ToolOutputBlob {
            id: r.get("id"),
            session_id: r.get("session_id"),
            tool_name: r.get("tool_name"),
            source_hint: r.get("source_hint"),
            content: r.get("content"),
            total_chars: r.get::<i64, _>("total_chars").max(0) as usize,
            total_lines: r.get::<i64, _>("total_lines").max(0) as usize,
            created_at: r.get("created_at"),
        }))
    }

    async fn can_access_blob(
        &self,
        session_id: &str,
        blob_session_id: &str,
    ) -> Result<bool, StoreError> {
        if session_id == blob_session_id {
            return Ok(true);
        }
        // Also the sessions this one descends from: a subagent's parents, a fork's sources,
        // the sessions a task was handed over from.
        // Access never goes the other way.
        let found: Option<i64> = sqlx::query_scalar(
            "WITH RECURSIVE ancestors(id) AS ( \
                SELECT id FROM sessions WHERE id = ? \
                UNION \
                SELECT p.id FROM ancestors a \
                JOIN sessions s ON s.id = a.id \
                JOIN sessions p ON p.id = s.parent_session_id OR p.id = s.forked_from \
                    OR p.id = s.handoff_from_session_id \
             ) SELECT 1 FROM ancestors WHERE id = ? LIMIT 1",
        )
        .bind(session_id)
        .bind(blob_session_id)
        .fetch_optional(&self.read_pool)
        .await
        .map_err(backend)?;
        Ok(found.is_some())
    }
}

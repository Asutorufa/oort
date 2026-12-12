//! Session mode (#201) and workspace ownership between handed-off sessions (#200).

use oort_agent::{HandoffStatus, SessionMeta, SessionMode, StoreError};

use super::*;

impl SqliteSessionStore {
    pub(crate) async fn write_session_mode(
        &self,
        id: &str,
        mode: SessionMode,
    ) -> Result<(), StoreError> {
        let done = sqlx::query("UPDATE sessions SET session_mode = ? WHERE id = ?")
            .bind(mode.as_str())
            .bind(id)
            .execute(&self.write_pool)
            .await
            .map_err(classify)?;
        found(done.rows_affected(), id)
    }

    /// All changes or none: a workspace never ends up with two owners.
    pub(crate) async fn write_handoff_status(
        &self,
        changes: &[(&str, Option<HandoffStatus>)],
    ) -> Result<(), StoreError> {
        let mut tx = self
            .write_pool
            .begin_with("BEGIN IMMEDIATE")
            .await
            .map_err(backend)?;
        for (id, status) in changes {
            let done = sqlx::query("UPDATE sessions SET handoff_status = ? WHERE id = ?")
                .bind(status.map(HandoffStatus::as_str))
                .bind(id)
                .execute(&mut *tx)
                .await
                .map_err(classify)?;
            found(done.rows_affected(), id)?;
        }
        tx.commit().await.map_err(backend)
    }

    pub(crate) async fn handoff_children(&self, id: &str) -> Result<Vec<SessionMeta>, StoreError> {
        // Editing a message leaves the conversation on a new branch: the handoffs of its other
        // branches are still this conversation's.
        let rows = sqlx::query(&format!(
            "{META_SELECT} WHERE s.is_branch_hidden = 0 AND s.handoff_from_session_id IN ( \
                SELECT g.id FROM sessions me JOIN sessions g \
                  ON g.id = me.id OR g.id = me.branch_root_id OR g.branch_root_id = me.branch_root_id \
                WHERE me.id = ?) \
             ORDER BY s.created_at, s.id"
        ))
        .bind(id)
        .fetch_all(&self.read_pool)
        .await
        .map_err(backend)?;
        rows.iter().map(meta_from_row).collect()
    }
}

//! Notices shown between the messages of a chat (`session_notices`). For display only: they are
//! no part of the history, so no request ever contains one.

use oort_agent::{NoticeLevel, SessionNotice, StoreError};
use sqlx::Row;

use crate::{SqliteSessionStore, backend, classify, from_json_opt};

impl SqliteSessionStore {
    pub(crate) async fn insert_notice(
        &self,
        session_id: &str,
        n: &SessionNotice,
    ) -> Result<(), StoreError> {
        sqlx::query(
            "INSERT INTO session_notices \
             (id, session_id, after_seq, kind, level, message, meta_json, created_at) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(&n.id)
        .bind(session_id)
        .bind(n.after_seq)
        .bind(&n.kind)
        .bind(match n.level {
            NoticeLevel::Info => "info",
            NoticeLevel::Warning => "warning",
        })
        .bind(&n.message)
        .bind(n.meta.as_ref().map(ToString::to_string))
        .bind(n.created_at)
        .execute(&self.write_pool)
        .await
        .map_err(classify)?;
        Ok(())
    }

    pub(crate) async fn select_notices(
        &self,
        session_id: &str,
    ) -> Result<Vec<SessionNotice>, StoreError> {
        let rows = sqlx::query(
            "SELECT id, after_seq, kind, level, message, meta_json, created_at \
             FROM session_notices WHERE session_id = ? ORDER BY after_seq, created_at, rowid",
        )
        .bind(session_id)
        .fetch_all(&self.read_pool)
        .await
        .map_err(backend)?;
        rows.iter()
            .map(|r| {
                Ok(SessionNotice {
                    id: r.get("id"),
                    after_seq: r.get("after_seq"),
                    kind: r.get("kind"),
                    level: match r.get("level") {
                        "warning" => NoticeLevel::Warning,
                        _ => NoticeLevel::Info,
                    },
                    message: r.get("message"),
                    meta: from_json_opt(r.get("meta_json"), "session_notices.meta_json")?,
                    created_at: r.get("created_at"),
                })
            })
            .collect()
    }

    /// Gives a fork the notices of the `messages` it shares with `from`.
    pub(crate) async fn clone_notices(
        &self,
        from: &str,
        to: &str,
        messages: usize,
    ) -> Result<(), StoreError> {
        sqlx::query(
            "INSERT INTO session_notices \
             (id, session_id, after_seq, kind, level, message, meta_json, created_at) \
             SELECT lower(hex(randomblob(16))), ?, after_seq, kind, level, message, meta_json, created_at \
             FROM session_notices WHERE session_id = ? AND after_seq < ? \
             ORDER BY after_seq, created_at, rowid",
        )
        .bind(to)
        .bind(from)
        .bind(messages as i64)
        .execute(&self.write_pool)
        .await
        .map_err(classify)?;
        Ok(())
    }
}

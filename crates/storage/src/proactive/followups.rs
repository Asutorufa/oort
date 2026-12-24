//! What bots mean to come back to by themselves.

use async_trait::async_trait;
use oort_agent::StoreError;
use serde::Serialize;

use super::ChatKey;
use crate::{SqliteSessionStore, backend, classify, now_ms};

/// Ended follow-ups kept per bot.
const KEPT: i64 = 100;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewFollowUp {
    pub id: String,
    pub bot_id: String,
    pub chat: ChatKey,
    pub session_id: String,
    pub intent: String,
    /// A pending one of the same chat and topic is replaced.
    pub topic_key: Option<String>,
    /// Unix milliseconds.
    pub due_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, sqlx::FromRow)]
pub struct FollowUp {
    pub id: String,
    pub bot_id: String,
    pub channel_id: String,
    pub chat_id: String,
    pub thread_id: String,
    pub session_id: Option<String>,
    pub intent: String,
    pub topic_key: Option<String>,
    pub due_at: i64,
    pub next_at: i64,
    pub status: String,
    pub reason: Option<String>,
    pub attempts: u32,
    pub created_at: i64,
    pub updated_at: i64,
}

impl FollowUp {
    pub fn chat(&self) -> ChatKey {
        ChatKey {
            channel_id: self.channel_id.clone(),
            chat_id: self.chat_id.clone(),
            thread_id: self.thread_id.clone(),
        }
    }
}

#[async_trait]
pub trait FollowUpStore: Send + Sync {
    /// `None`: the bot has `cap` pending ones already.
    async fn add_followup(&self, f: &NewFollowUp, cap: u32)
    -> Result<Option<FollowUp>, StoreError>;
    /// Pending ones, the next first.
    async fn pending_followups(&self, bot_id: &str) -> Result<Vec<FollowUp>, StoreError>;
    /// The same, of every bot in a chat.
    async fn chat_followups(&self, chat: &ChatKey) -> Result<Vec<FollowUp>, StoreError>;
    /// Bots with a follow-up to look at by `now`.
    async fn bots_with_due_followups(&self, now: i64) -> Result<Vec<String>, StoreError>;
    /// Takes it on; `false` when it is no longer pending.
    async fn start_followup(&self, id: &str) -> Result<bool, StoreError>;
    /// Pending again (or still), to be looked at at `next_at`.
    async fn postpone_followup(
        &self,
        id: &str,
        next_at: i64,
        reason: &str,
    ) -> Result<(), StoreError>;
    /// `false` when it had ended already.
    async fn end_followup(
        &self,
        id: &str,
        status: &str,
        reason: Option<&str>,
    ) -> Result<bool, StoreError>;
    /// Those an earlier process was at become `cancelled`: one may have sent its message.
    async fn cancel_stale_followups(&self) -> Result<u64, StoreError>;
}

#[async_trait]
impl FollowUpStore for SqliteSessionStore {
    async fn add_followup(
        &self,
        f: &NewFollowUp,
        cap: u32,
    ) -> Result<Option<FollowUp>, StoreError> {
        let mut tx = self
            .write_pool
            .begin_with("BEGIN IMMEDIATE")
            .await
            .map_err(backend)?;
        if f.topic_key.is_some() {
            sqlx::query(
                "UPDATE proactive_followups SET status = 'cancelled', reason = 'replaced', \
                 updated_at = ? WHERE status = 'pending' AND bot_id = ? AND channel_id = ? \
                 AND chat_id = ? AND thread_id = ? AND topic_key = ?",
            )
            .bind(now_ms())
            .bind(&f.bot_id)
            .bind(&f.chat.channel_id)
            .bind(&f.chat.chat_id)
            .bind(&f.chat.thread_id)
            .bind(&f.topic_key)
            .execute(&mut *tx)
            .await
            .map_err(classify)?;
        }
        let pending: u32 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM proactive_followups WHERE status = 'pending' AND bot_id = ?",
        )
        .bind(&f.bot_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(classify)?;
        if pending >= cap {
            return Ok(None);
        }
        let row = sqlx::query_as(
            "INSERT INTO proactive_followups (id, bot_id, channel_id, chat_id, thread_id, \
             session_id, intent, topic_key, due_at, next_at, created_at, updated_at) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?9, ?10, ?10) RETURNING *",
        )
        .bind(&f.id)
        .bind(&f.bot_id)
        .bind(&f.chat.channel_id)
        .bind(&f.chat.chat_id)
        .bind(&f.chat.thread_id)
        .bind(&f.session_id)
        .bind(&f.intent)
        .bind(&f.topic_key)
        .bind(f.due_at)
        .bind(now_ms())
        .fetch_one(&mut *tx)
        .await
        .map_err(classify)?;
        sqlx::query(
            "DELETE FROM proactive_followups WHERE id IN (SELECT id FROM proactive_followups \
             WHERE bot_id = ? AND status NOT IN ('pending', 'running') \
             ORDER BY updated_at DESC, id DESC LIMIT -1 OFFSET ?)",
        )
        .bind(&f.bot_id)
        .bind(KEPT)
        .execute(&mut *tx)
        .await
        .map_err(classify)?;
        tx.commit().await.map_err(backend)?;
        Ok(Some(row))
    }

    async fn pending_followups(&self, bot_id: &str) -> Result<Vec<FollowUp>, StoreError> {
        sqlx::query_as(
            "SELECT * FROM proactive_followups WHERE bot_id = ? AND status = 'pending' \
             ORDER BY next_at, id",
        )
        .bind(bot_id)
        .fetch_all(&self.read_pool)
        .await
        .map_err(classify)
    }

    async fn chat_followups(&self, chat: &ChatKey) -> Result<Vec<FollowUp>, StoreError> {
        sqlx::query_as(
            "SELECT * FROM proactive_followups WHERE channel_id = ? AND chat_id = ? \
             AND thread_id = ? AND status = 'pending' ORDER BY next_at, id",
        )
        .bind(&chat.channel_id)
        .bind(&chat.chat_id)
        .bind(&chat.thread_id)
        .fetch_all(&self.read_pool)
        .await
        .map_err(classify)
    }

    async fn bots_with_due_followups(&self, now: i64) -> Result<Vec<String>, StoreError> {
        sqlx::query_scalar(
            "SELECT DISTINCT bot_id FROM proactive_followups \
             WHERE status = 'pending' AND next_at <= ?",
        )
        .bind(now)
        .fetch_all(&self.read_pool)
        .await
        .map_err(classify)
    }

    async fn start_followup(&self, id: &str) -> Result<bool, StoreError> {
        let done = sqlx::query(
            "UPDATE proactive_followups SET status = 'running', attempts = attempts + 1, \
             updated_at = ? WHERE id = ? AND status = 'pending'",
        )
        .bind(now_ms())
        .bind(id)
        .execute(&self.write_pool)
        .await
        .map_err(classify)?;
        Ok(done.rows_affected() > 0)
    }

    async fn postpone_followup(
        &self,
        id: &str,
        next_at: i64,
        reason: &str,
    ) -> Result<(), StoreError> {
        let mut tx = self
            .write_pool
            .begin_with("BEGIN IMMEDIATE")
            .await
            .map_err(backend)?;
        let done = sqlx::query(
            "UPDATE OR IGNORE proactive_followups SET status = 'pending', next_at = ?, reason = ?, \
             updated_at = ? WHERE id = ? AND status IN ('pending', 'running')",
        )
        .bind(next_at)
        .bind(reason)
        .bind(now_ms())
        .bind(id)
        .execute(&mut *tx)
        .await
        .map_err(classify)?;
        // One for the same topic may have been scheduled while this one was being decided:
        // that is the newer plan.
        if done.rows_affected() == 0 {
            sqlx::query(
                "UPDATE proactive_followups SET status = 'cancelled', reason = 'replaced', \
                 updated_at = ? WHERE id = ? AND status = 'running'",
            )
            .bind(now_ms())
            .bind(id)
            .execute(&mut *tx)
            .await
            .map_err(classify)?;
        }
        tx.commit().await.map_err(backend)
    }

    async fn end_followup(
        &self,
        id: &str,
        status: &str,
        reason: Option<&str>,
    ) -> Result<bool, StoreError> {
        let done = sqlx::query(
            "UPDATE proactive_followups SET status = ?, reason = ?, updated_at = ? \
             WHERE id = ? AND status IN ('pending', 'running')",
        )
        .bind(status)
        .bind(reason)
        .bind(now_ms())
        .bind(id)
        .execute(&self.write_pool)
        .await
        .map_err(classify)?;
        Ok(done.rows_affected() > 0)
    }

    async fn cancel_stale_followups(&self) -> Result<u64, StoreError> {
        let done = sqlx::query(
            "UPDATE proactive_followups SET status = 'cancelled', reason = 'the server stopped', \
             updated_at = ? WHERE status = 'running'",
        )
        .bind(now_ms())
        .execute(&self.write_pool)
        .await
        .map_err(classify)?;
        Ok(done.rows_affected())
    }
}

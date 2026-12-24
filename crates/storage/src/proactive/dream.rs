//! What a bot goes over at night, and when.

use async_trait::async_trait;
use oort_agent::StoreError;

use crate::{SqliteSessionStore, classify};

/// Unix milliseconds.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, sqlx::FromRow)]
pub struct DreamPlan {
    /// `None`: not planned yet.
    pub next_dream_at: Option<i64>,
    /// Messages up to here were gone over; `None` before the first time.
    pub dreamt_until: Option<i64>,
}

#[async_trait]
pub trait DreamStore: Send + Sync {
    /// Bots that do, and either have no night planned or one until `now`.
    async fn bots_with_due_dream(&self, now: i64) -> Result<Vec<String>, StoreError>;
    async fn dream_plan(&self, bot_id: &str) -> Result<DreamPlan, StoreError>;
    async fn plan_dream(&self, bot_id: &str, plan: DreamPlan) -> Result<(), StoreError>;
    /// The user's conversations with the bot that they went on with after `since`, the latest
    /// first: `(session, first new message)`. Not among them: archived ones, subagents,
    /// schedules and triggers, and group chats.
    async fn conversations_since(
        &self,
        bot_id: &str,
        since: i64,
        limit: i64,
    ) -> Result<Vec<(String, i64)>, StoreError>;
}

#[async_trait]
impl DreamStore for SqliteSessionStore {
    async fn bots_with_due_dream(&self, now: i64) -> Result<Vec<String>, StoreError> {
        sqlx::query_scalar(
            "SELECT s.bot_id FROM proactive_settings s \
             JOIN presets p ON p.id = s.bot_id AND p.is_bot \
             LEFT JOIN proactive_state t ON t.bot_id = s.bot_id \
             WHERE s.dreaming AND COALESCE(t.next_dream_at, 0) <= ?",
        )
        .bind(now)
        .fetch_all(&self.read_pool)
        .await
        .map_err(classify)
    }

    async fn dream_plan(&self, bot_id: &str) -> Result<DreamPlan, StoreError> {
        let plan: Option<DreamPlan> = sqlx::query_as(
            "SELECT next_dream_at, dreamt_until FROM proactive_state WHERE bot_id = ?",
        )
        .bind(bot_id)
        .fetch_optional(&self.read_pool)
        .await
        .map_err(classify)?;
        Ok(plan.unwrap_or_default())
    }

    async fn plan_dream(&self, bot_id: &str, plan: DreamPlan) -> Result<(), StoreError> {
        sqlx::query(
            "INSERT INTO proactive_state (bot_id, next_dream_at, dreamt_until) VALUES (?, ?, ?) \
             ON CONFLICT (bot_id) DO UPDATE SET next_dream_at = excluded.next_dream_at, \
             dreamt_until = excluded.dreamt_until",
        )
        .bind(bot_id)
        .bind(plan.next_dream_at)
        .bind(plan.dreamt_until)
        .execute(&self.write_pool)
        .await
        .map_err(classify)?;
        Ok(())
    }

    async fn conversations_since(
        &self,
        bot_id: &str,
        since: i64,
        limit: i64,
    ) -> Result<Vec<(String, i64)>, StoreError> {
        sqlx::query_as(
            "SELECT s.id, MIN(m.seq) FROM sessions s \
             JOIN messages m ON m.session_id = s.id AND m.created_at > ?2 \
             LEFT JOIN message_tags t ON t.session_id = m.session_id AND t.seq = m.seq \
             WHERE json_extract(s.config_json, '$.memory.bot_id') = ?1 \
             AND NOT s.archived AND NOT s.is_branch_hidden AND s.parent_session_id IS NULL \
             AND NOT EXISTS (SELECT 1 FROM session_automation a WHERE a.session_id = s.id) \
             AND NOT EXISTS (SELECT 1 FROM group_sessions g WHERE g.session_id = s.id) \
             AND NOT EXISTS (SELECT 1 FROM channel_session_bindings b \
                 WHERE b.session_id = s.id AND b.is_direct IS NOT 1) \
             GROUP BY s.id HAVING SUM(m.role = 'user' AND t.seq IS NULL) > 0 \
             ORDER BY MAX(m.created_at) DESC LIMIT ?3",
        )
        .bind(bot_id)
        .bind(since)
        .bind(limit)
        .fetch_all(&self.read_pool)
        .await
        .map_err(classify)
    }
}

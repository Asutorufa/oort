//! What a bot keeps from one look to the next: when that is, and its scratchpad.

use async_trait::async_trait;
use oort_agent::StoreError;

use crate::{SqliteSessionStore, classify};

#[async_trait]
pub trait BotStateStore: Send + Sync {
    /// Bots that look by themselves, and either have no time planned or one until `now`.
    async fn bots_with_due_heartbeat(&self, now: i64) -> Result<Vec<String>, StoreError>;
    /// Unix milliseconds.
    async fn next_heartbeat(&self, bot_id: &str) -> Result<Option<i64>, StoreError>;
    /// `None` has it planned anew.
    async fn plan_heartbeat(&self, bot_id: &str, at: Option<i64>) -> Result<(), StoreError>;
    /// Empty when there is none.
    async fn scratchpad(&self, bot_id: &str) -> Result<String, StoreError>;
    async fn save_scratchpad(&self, bot_id: &str, text: &str) -> Result<(), StoreError>;
    /// Whether others than the user may be in the session: it is or was bound to a chat that is
    /// not known to be a direct one.
    async fn may_have_others(&self, session_id: &str) -> Result<bool, StoreError>;
}

#[async_trait]
impl BotStateStore for SqliteSessionStore {
    async fn bots_with_due_heartbeat(&self, now: i64) -> Result<Vec<String>, StoreError> {
        sqlx::query_scalar(
            "SELECT s.bot_id FROM proactive_settings s \
             JOIN presets p ON p.id = s.bot_id AND p.is_bot \
             LEFT JOIN proactive_state t ON t.bot_id = s.bot_id \
             WHERE s.enabled AND s.heartbeats_per_day > 0 \
             AND COALESCE(t.next_heartbeat_at, 0) <= ?",
        )
        .bind(now)
        .fetch_all(&self.read_pool)
        .await
        .map_err(classify)
    }

    async fn next_heartbeat(&self, bot_id: &str) -> Result<Option<i64>, StoreError> {
        let at: Option<Option<i64>> =
            sqlx::query_scalar("SELECT next_heartbeat_at FROM proactive_state WHERE bot_id = ?")
                .bind(bot_id)
                .fetch_optional(&self.read_pool)
                .await
                .map_err(classify)?;
        Ok(at.flatten())
    }

    async fn plan_heartbeat(&self, bot_id: &str, at: Option<i64>) -> Result<(), StoreError> {
        sqlx::query(
            "INSERT INTO proactive_state (bot_id, next_heartbeat_at) VALUES (?, ?) \
             ON CONFLICT (bot_id) DO UPDATE SET next_heartbeat_at = excluded.next_heartbeat_at",
        )
        .bind(bot_id)
        .bind(at)
        .execute(&self.write_pool)
        .await
        .map_err(classify)?;
        Ok(())
    }

    async fn scratchpad(&self, bot_id: &str) -> Result<String, StoreError> {
        let text: Option<String> =
            sqlx::query_scalar("SELECT scratchpad FROM proactive_state WHERE bot_id = ?")
                .bind(bot_id)
                .fetch_optional(&self.read_pool)
                .await
                .map_err(classify)?;
        Ok(text.unwrap_or_default())
    }

    async fn save_scratchpad(&self, bot_id: &str, text: &str) -> Result<(), StoreError> {
        sqlx::query(
            "INSERT INTO proactive_state (bot_id, scratchpad) VALUES (?, ?) \
             ON CONFLICT (bot_id) DO UPDATE SET scratchpad = excluded.scratchpad",
        )
        .bind(bot_id)
        .bind(text)
        .execute(&self.write_pool)
        .await
        .map_err(classify)?;
        Ok(())
    }

    async fn may_have_others(&self, session_id: &str) -> Result<bool, StoreError> {
        sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM group_sessions WHERE session_id = ?1) \
             OR EXISTS (SELECT 1 FROM channel_session_bindings \
             WHERE session_id = ?1 AND is_direct IS NOT 1)",
        )
        .bind(session_id)
        .fetch_one(&self.read_pool)
        .await
        .map_err(classify)
    }
}

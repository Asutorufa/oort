//! When a bot may write first: its settings, what is known about each chat, and its runs.

use async_trait::async_trait;
use oort_agent::StoreError;
use serde::{Deserialize, Serialize};

use super::BotChat;
use crate::notifications::ChannelBinding;
use crate::{SqliteSessionStore, backend, classify, now_ms};

/// Runs kept per bot; older ones go when new ones start.
const KEPT_RUNS: i64 = 200;
/// However many there are, those of the last two days stay: the day's limits are counted from them.
const KEPT_FOR_MS: i64 = 48 * 3600 * 1000;

/// A bot's outreach settings.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, sqlx::FromRow)]
#[serde(deny_unknown_fields)]
pub struct ProactiveSettings {
    pub enabled: bool,
    /// An IANA name; quiet hours and days are in it.
    pub timezone: String,
    /// `HH:MM-HH:MM`, may wrap midnight.
    pub quiet_hours: Option<String>,
    /// Messages a day, in all chats together.
    pub daily_limit: u32,
    /// Between two messages to a chat; doubled for each unanswered one.
    pub cooldown_secs: u32,
    /// After so many unanswered messages in a row the bot waits for the user.
    pub max_unanswered: u32,
    /// For deciding what to say, by the usage records.
    pub daily_budget_usd: Option<f64>,
    /// How often a day the bot looks by itself whether there is something to say.
    pub heartbeats_per_day: u32,
    /// Goes over the day's conversations at night, whether it may write first or not.
    pub dreaming: bool,
    /// The chat those looks go to while it can be written to (all `None`: the one last heard
    /// from). See [`Self::heartbeat_chat`].
    pub heartbeat_channel_id: Option<String>,
    pub heartbeat_chat_id: Option<String>,
    pub heartbeat_thread_id: Option<String>,
}

impl ProactiveSettings {
    pub fn heartbeat_chat(&self) -> Option<ChatKey> {
        Some(ChatKey {
            channel_id: self.heartbeat_channel_id.clone()?,
            chat_id: self.heartbeat_chat_id.clone()?,
            thread_id: self.heartbeat_thread_id.clone().unwrap_or_default(),
        })
    }
}

impl Default for ProactiveSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            timezone: "UTC".into(),
            quiet_hours: Some("22:00-08:00".into()),
            daily_limit: 2,
            cooldown_secs: 4 * 3600,
            max_unanswered: 3,
            daily_budget_usd: None,
            heartbeats_per_day: 0,
            dreaming: false,
            heartbeat_channel_id: None,
            heartbeat_chat_id: None,
            heartbeat_thread_id: None,
        }
    }
}

/// A chat by the platform's own ids.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, sqlx::FromRow)]
pub struct ChatKey {
    pub channel_id: String,
    pub chat_id: String,
    /// Empty when the chat has no threads.
    pub thread_id: String,
}

impl From<&ChannelBinding> for ChatKey {
    fn from(b: &ChannelBinding) -> Self {
        Self {
            channel_id: b.channel_id.clone(),
            chat_id: b.external_chat_id.clone(),
            thread_id: b.external_thread_id.clone(),
        }
    }
}

/// How things stand between a bot and a chat.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, sqlx::FromRow)]
pub struct ChatState {
    pub muted: bool,
    /// As counted when the last message was sent.
    pub unanswered: u32,
    pub last_sent_at: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewRun {
    pub id: String,
    pub bot_id: String,
    pub kind: &'static str,
    pub chat: ChatKey,
}

/// How a run ended.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RunEnd {
    /// `silent`, `error` or `cancelled`; a run that sent something stays `sent` whatever is given.
    pub status: &'static str,
    pub detail: Option<String>,
    pub cost_usd: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, sqlx::FromRow)]
pub struct ProactiveRun {
    pub id: String,
    pub bot_id: String,
    pub kind: String,
    pub channel_id: String,
    pub chat_id: String,
    pub thread_id: String,
    pub session_id: Option<String>,
    pub status: String,
    pub detail: Option<String>,
    pub text: Option<String>,
    pub sent_at: Option<i64>,
    pub cost_usd: Option<f64>,
    pub started_at: i64,
    pub finished_at: Option<i64>,
}

#[async_trait]
pub trait OutreachStore: Send + Sync {
    /// `None`: never set.
    async fn proactive_settings(
        &self,
        bot_id: &str,
    ) -> Result<Option<ProactiveSettings>, StoreError>;
    async fn save_proactive_settings(
        &self,
        bot_id: &str,
        s: &ProactiveSettings,
    ) -> Result<(), StoreError>;
    /// The messaging-app chats bound to sessions with the bot and its chats in the web UI, the
    /// one last heard from first.
    async fn bot_chats(&self, bot_id: &str) -> Result<Vec<BotChat>, StoreError>;
    /// The session as a chat of the web UI; `None` when it is none a bot may write to first.
    async fn web_chat(&self, session_id: &str) -> Result<Option<ChannelBinding>, StoreError>;
    async fn chat_state(&self, bot_id: &str, chat: &ChatKey) -> Result<ChatState, StoreError>;
    async fn set_chat_muted(&self, chat: &ChatKey, muted: bool) -> Result<(), StoreError>;
    /// When a session last got a message that is really the user's (Unix milliseconds).
    async fn last_user_message(&self, session_id: &str) -> Result<Option<i64>, StoreError>;
    /// Messages sent and money spent by the bot since `since` (Unix milliseconds).
    async fn outreach_since(&self, bot_id: &str, since: i64) -> Result<(u32, f64), StoreError>;
    async fn begin_outreach(&self, run: &NewRun) -> Result<(), StoreError>;
    async fn set_outreach_session(&self, run_id: &str, session_id: &str) -> Result<(), StoreError>;
    /// Takes the right to send `text`, at once with the check that nothing else took the last of
    /// the day's messages: `false` when the bot sent `limit` since `since`, or this run did
    /// already or has ended. `unanswered` is what the chat's count becomes.
    async fn claim_outreach(
        &self,
        run_id: &str,
        text: &str,
        unanswered: u32,
        since: i64,
        limit: u32,
    ) -> Result<bool, StoreError>;
    /// Gives it back after a failed delivery; the chat is again as `before`.
    async fn release_outreach(&self, run_id: &str, before: &ChatState) -> Result<(), StoreError>;
    async fn finish_outreach(&self, run_id: &str, end: &RunEnd) -> Result<(), StoreError>;
    /// Newest first.
    async fn list_outreach(
        &self,
        bot_id: &str,
        limit: i64,
    ) -> Result<Vec<ProactiveRun>, StoreError>;
    /// What the bot last sent to the chat by itself, newest first: `(when, text)`.
    async fn recent_outreach(
        &self,
        bot_id: &str,
        chat: &ChatKey,
        limit: i64,
    ) -> Result<Vec<(i64, String)>, StoreError>;
    /// Runs an earlier process left going become `cancelled`.
    async fn cancel_stale_outreach(&self) -> Result<u64, StoreError>;
}

#[async_trait]
impl OutreachStore for SqliteSessionStore {
    async fn proactive_settings(
        &self,
        bot_id: &str,
    ) -> Result<Option<ProactiveSettings>, StoreError> {
        sqlx::query_as("SELECT * FROM proactive_settings WHERE bot_id = ?")
            .bind(bot_id)
            .fetch_optional(&self.read_pool)
            .await
            .map_err(classify)
    }

    async fn save_proactive_settings(
        &self,
        bot_id: &str,
        s: &ProactiveSettings,
    ) -> Result<(), StoreError> {
        sqlx::query(
            "INSERT OR REPLACE INTO proactive_settings (bot_id, enabled, timezone, quiet_hours, \
             daily_limit, cooldown_secs, max_unanswered, daily_budget_usd, \
             heartbeats_per_day, dreaming, heartbeat_channel_id, heartbeat_chat_id, \
             heartbeat_thread_id, updated_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(bot_id)
        .bind(s.enabled)
        .bind(&s.timezone)
        .bind(&s.quiet_hours)
        .bind(s.daily_limit)
        .bind(s.cooldown_secs)
        .bind(s.max_unanswered)
        .bind(s.daily_budget_usd)
        .bind(s.heartbeats_per_day)
        .bind(s.dreaming)
        .bind(&s.heartbeat_channel_id)
        .bind(&s.heartbeat_chat_id)
        .bind(&s.heartbeat_thread_id)
        .bind(now_ms())
        .execute(&self.write_pool)
        .await
        .map_err(classify)?;
        Ok(())
    }

    async fn bot_chats(&self, bot_id: &str) -> Result<Vec<BotChat>, StoreError> {
        self.read_bot_chats(bot_id).await
    }

    async fn web_chat(&self, session_id: &str) -> Result<Option<ChannelBinding>, StoreError> {
        self.read_web_chat(session_id).await
    }

    async fn chat_state(&self, bot_id: &str, chat: &ChatKey) -> Result<ChatState, StoreError> {
        let row: Option<(u32, Option<i64>)> = sqlx::query_as(
            "SELECT unanswered, last_sent_at FROM proactive_chats \
             WHERE bot_id = ? AND channel_id = ? AND chat_id = ? AND thread_id = ?",
        )
        .bind(bot_id)
        .bind(&chat.channel_id)
        .bind(&chat.chat_id)
        .bind(&chat.thread_id)
        .fetch_optional(&self.read_pool)
        .await
        .map_err(classify)?;
        let muted: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM proactive_mutes \
             WHERE channel_id = ? AND chat_id = ? AND thread_id = ?)",
        )
        .bind(&chat.channel_id)
        .bind(&chat.chat_id)
        .bind(&chat.thread_id)
        .fetch_one(&self.read_pool)
        .await
        .map_err(classify)?;
        let (unanswered, last_sent_at) = row.unwrap_or_default();
        Ok(ChatState {
            muted,
            unanswered,
            last_sent_at,
        })
    }

    async fn set_chat_muted(&self, chat: &ChatKey, muted: bool) -> Result<(), StoreError> {
        let q = if muted {
            sqlx::query(
                "INSERT OR IGNORE INTO proactive_mutes (channel_id, chat_id, thread_id, created_at) \
                 VALUES (?1, ?2, ?3, ?4)",
            )
        } else {
            sqlx::query(
                "DELETE FROM proactive_mutes \
                 WHERE channel_id = ?1 AND chat_id = ?2 AND thread_id = ?3 AND ?4 > 0",
            )
        };
        q.bind(&chat.channel_id)
            .bind(&chat.chat_id)
            .bind(&chat.thread_id)
            .bind(now_ms())
            .execute(&self.write_pool)
            .await
            .map_err(classify)?;
        Ok(())
    }

    async fn last_user_message(&self, session_id: &str) -> Result<Option<i64>, StoreError> {
        sqlx::query_scalar(
            "SELECT MAX(m.created_at) FROM messages m WHERE m.session_id = ? AND m.role = 'user' \
             AND NOT EXISTS (SELECT 1 FROM message_tags t \
                 WHERE t.session_id = m.session_id AND t.seq = m.seq)",
        )
        .bind(session_id)
        .fetch_one(&self.read_pool)
        .await
        .map_err(classify)
    }

    async fn outreach_since(&self, bot_id: &str, since: i64) -> Result<(u32, f64), StoreError> {
        sqlx::query_as(
            "SELECT COALESCE(SUM(sent_at >= ?2), 0), \
             COALESCE(SUM(CASE WHEN started_at >= ?2 THEN cost_usd END), 0.0) \
             FROM proactive_runs WHERE bot_id = ?1",
        )
        .bind(bot_id)
        .bind(since)
        .fetch_one(&self.read_pool)
        .await
        .map_err(classify)
    }

    async fn begin_outreach(&self, r: &NewRun) -> Result<(), StoreError> {
        let mut tx = self.write_pool.begin().await.map_err(classify)?;
        let now = now_ms();
        sqlx::query(
            "INSERT INTO proactive_runs (id, bot_id, kind, channel_id, chat_id, thread_id, \
             status, started_at) VALUES (?, ?, ?, ?, ?, ?, 'running', ?)",
        )
        .bind(&r.id)
        .bind(&r.bot_id)
        .bind(r.kind)
        .bind(&r.chat.channel_id)
        .bind(&r.chat.chat_id)
        .bind(&r.chat.thread_id)
        .bind(now)
        .execute(&mut *tx)
        .await
        .map_err(classify)?;
        sqlx::query(
            "DELETE FROM proactive_runs WHERE finished_at IS NOT NULL AND started_at < ?3 \
             AND id IN (SELECT id FROM proactive_runs \
             WHERE bot_id = ?1 ORDER BY started_at DESC, id DESC LIMIT -1 OFFSET ?2)",
        )
        .bind(&r.bot_id)
        .bind(KEPT_RUNS)
        .bind(now - KEPT_FOR_MS)
        .execute(&mut *tx)
        .await
        .map_err(classify)?;
        tx.commit().await.map_err(classify)
    }

    async fn set_outreach_session(&self, run_id: &str, session_id: &str) -> Result<(), StoreError> {
        sqlx::query("UPDATE proactive_runs SET session_id = ? WHERE id = ?")
            .bind(session_id)
            .bind(run_id)
            .execute(&self.write_pool)
            .await
            .map_err(classify)?;
        Ok(())
    }

    async fn claim_outreach(
        &self,
        run_id: &str,
        text: &str,
        unanswered: u32,
        since: i64,
        limit: u32,
    ) -> Result<bool, StoreError> {
        let mut tx = self
            .write_pool
            .begin_with("BEGIN IMMEDIATE")
            .await
            .map_err(backend)?;
        let now = now_ms();
        let done = sqlx::query(
            "UPDATE proactive_runs AS r SET sent_at = ?2, text = ?3, status = 'sent' \
             WHERE r.id = ?1 AND r.sent_at IS NULL AND r.finished_at IS NULL \
             AND (SELECT COUNT(*) FROM proactive_runs o \
             WHERE o.bot_id = r.bot_id AND o.sent_at >= ?4) < ?5",
        )
        .bind(run_id)
        .bind(now)
        .bind(text)
        .bind(since)
        .bind(limit)
        .execute(&mut *tx)
        .await
        .map_err(classify)?;
        if done.rows_affected() == 0 {
            return Ok(false);
        }
        sqlx::query(
            "INSERT OR REPLACE INTO proactive_chats \
             (bot_id, channel_id, chat_id, thread_id, unanswered, last_sent_at) \
             SELECT bot_id, channel_id, chat_id, thread_id, ?2, ?3 FROM proactive_runs WHERE id = ?1",
        )
        .bind(run_id)
        .bind(unanswered)
        .bind(now)
        .execute(&mut *tx)
        .await
        .map_err(classify)?;
        tx.commit().await.map_err(backend)?;
        Ok(true)
    }

    async fn release_outreach(&self, run_id: &str, before: &ChatState) -> Result<(), StoreError> {
        let mut tx = self
            .write_pool
            .begin_with("BEGIN IMMEDIATE")
            .await
            .map_err(backend)?;
        // Only while the chat still says what this run's claim made of it.
        sqlx::query(
            "UPDATE proactive_chats SET unanswered = ?2, last_sent_at = ?3 \
             WHERE (bot_id, channel_id, chat_id, thread_id, last_sent_at) = \
             (SELECT bot_id, channel_id, chat_id, thread_id, sent_at FROM proactive_runs \
             WHERE id = ?1)",
        )
        .bind(run_id)
        .bind(before.unanswered)
        .bind(before.last_sent_at)
        .execute(&mut *tx)
        .await
        .map_err(classify)?;
        sqlx::query(
            "UPDATE proactive_runs SET sent_at = NULL, text = NULL, \
             status = CASE WHEN finished_at IS NULL THEN 'running' ELSE 'error' END WHERE id = ?",
        )
        .bind(run_id)
        .execute(&mut *tx)
        .await
        .map_err(classify)?;
        tx.commit().await.map_err(backend)
    }

    async fn finish_outreach(&self, run_id: &str, end: &RunEnd) -> Result<(), StoreError> {
        sqlx::query(
            "UPDATE proactive_runs SET status = CASE WHEN sent_at IS NULL THEN ? ELSE 'sent' END, \
             detail = ?, cost_usd = ?, finished_at = ? WHERE id = ?",
        )
        .bind(end.status)
        .bind(&end.detail)
        .bind(end.cost_usd)
        .bind(now_ms())
        .bind(run_id)
        .execute(&self.write_pool)
        .await
        .map_err(classify)?;
        Ok(())
    }

    async fn list_outreach(
        &self,
        bot_id: &str,
        limit: i64,
    ) -> Result<Vec<ProactiveRun>, StoreError> {
        sqlx::query_as(
            "SELECT * FROM proactive_runs WHERE bot_id = ? \
             ORDER BY started_at DESC, id DESC LIMIT ?",
        )
        .bind(bot_id)
        .bind(limit)
        .fetch_all(&self.read_pool)
        .await
        .map_err(classify)
    }

    async fn recent_outreach(
        &self,
        bot_id: &str,
        chat: &ChatKey,
        limit: i64,
    ) -> Result<Vec<(i64, String)>, StoreError> {
        sqlx::query_as(
            "SELECT sent_at, text FROM proactive_runs WHERE bot_id = ? AND channel_id = ? \
             AND chat_id = ? AND thread_id = ? AND sent_at IS NOT NULL AND text IS NOT NULL \
             ORDER BY sent_at DESC LIMIT ?",
        )
        .bind(bot_id)
        .bind(&chat.channel_id)
        .bind(&chat.chat_id)
        .bind(&chat.thread_id)
        .bind(limit)
        .fetch_all(&self.read_pool)
        .await
        .map_err(classify)
    }

    async fn cancel_stale_outreach(&self) -> Result<u64, StoreError> {
        let done = sqlx::query(
            "UPDATE proactive_runs SET finished_at = ?, detail = 'the server stopped', \
             status = CASE WHEN sent_at IS NULL THEN 'cancelled' ELSE 'sent' END \
             WHERE finished_at IS NULL",
        )
        .bind(now_ms())
        .execute(&self.write_pool)
        .await
        .map_err(classify)?;
        Ok(done.rows_affected())
    }
}

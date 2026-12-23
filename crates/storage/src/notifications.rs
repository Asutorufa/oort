//! The Web Notification Center's inbox, IM channels and the chats bound to sessions (#98).
//!
//! JSON columns are kept as text: the server owns their shape (rules, policies, adapter
//! configuration) and masks secrets before anything leaves it.

use async_trait::async_trait;
use oort_agent::StoreError;
use serde::{Deserialize, Serialize};

use crate::{SqliteSessionStore, classify, found, now_ms};

/// Notifications kept; older ones go when new ones arrive.
const KEPT_NOTIFICATIONS: i64 = 500;

/// Sent-message references kept; older ones go when new ones arrive.
const KEPT_SENT: i64 = 2000;

/// The inbox's own row in `notification_channels`.
pub const WEB_CHANNEL: &str = "web";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, sqlx::FromRow)]
pub struct Notification {
    pub id: String,
    pub session_id: Option<String>,
    pub event_type: String,
    /// `info`, `ok`, `warn` or `danger`.
    pub severity: String,
    pub title: String,
    pub body: String,
    pub payload_json: String,
    pub is_read: bool,
    pub resolved_at: Option<i64>,
    pub created_at: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NewNotification {
    pub id: String,
    pub session_id: Option<String>,
    pub event_type: String,
    pub severity: String,
    pub title: String,
    pub body: String,
    pub payload_json: String,
}

/// Which notifications a list shows.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum NotificationFilter {
    #[default]
    All,
    Unread,
    /// `needs_approval` items nobody answered yet.
    Approval,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct NotificationCounts {
    pub all: i64,
    pub unread: i64,
    pub approval: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, sqlx::FromRow)]
pub struct ChannelRecord {
    pub id: String,
    pub name: String,
    pub kind: String,
    /// `notify_only` or `bidirectional`.
    pub mode: String,
    pub enabled: bool,
    pub config_json: String,
    pub rules_json: String,
    pub chat_policy_json: String,
    pub created_at: i64,
    pub updated_at: i64,
}

/// A new channel, or every field of an existing one.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ChannelInput {
    pub name: String,
    pub kind: String,
    pub mode: String,
    pub enabled: bool,
    pub config_json: String,
    pub rules_json: String,
    pub chat_policy_json: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, sqlx::FromRow)]
pub struct ChannelBinding {
    pub id: String,
    pub channel_id: String,
    pub external_chat_id: String,
    /// Empty when the chat has no threads.
    pub external_thread_id: String,
    pub session_id: String,
    pub last_message_id: Option<String>,
    /// A direct chat rather than a group; `None`: not known until its next message.
    pub is_direct: Option<bool>,
    /// The chat's last message that was not a command.
    pub last_inbound_at: Option<i64>,
    pub created_at: i64,
    pub updated_at: i64,
}

#[async_trait]
pub trait NotificationStore: Send + Sync {
    /// Marks a session's unread notifications read (open approvals stay in the approval tab).
    async fn mark_session_notifications_read(
        &self,
        session_id: &str,
    ) -> Result<Vec<Notification>, StoreError>;
    /// Stores the notification and drops the oldest beyond the retention limit.
    async fn insert_notification(&self, n: &NewNotification) -> Result<Notification, StoreError>;
    async fn get_notification(&self, id: &str) -> Result<Option<Notification>, StoreError>;
    /// Newest first; `before` is a `created_at` to page from.
    async fn list_notifications(
        &self,
        filter: NotificationFilter,
        limit: i64,
        before: Option<i64>,
    ) -> Result<Vec<Notification>, StoreError>;
    async fn notification_counts(&self) -> Result<NotificationCounts, StoreError>;
    async fn mark_notification_read(&self, id: &str) -> Result<Notification, StoreError>;
    /// Returns how many changed.
    async fn mark_all_notifications_read(&self) -> Result<u64, StoreError>;
    async fn delete_notification(&self, id: &str) -> Result<(), StoreError>;
    /// Deletes the read ones, except approvals still waiting; returns their ids.
    async fn delete_read_notifications(&self) -> Result<Vec<String>, StoreError>;
    /// Marks the session's open approval items as answered (only the one for `call_id` when
    /// given) and returns them.
    async fn resolve_approval_notifications(
        &self,
        session_id: &str,
        call_id: Option<&str>,
    ) -> Result<Vec<Notification>, StoreError>;
    /// Marks one notification as answered. `None` when it is gone or was answered already.
    async fn resolve_notification(&self, id: &str) -> Result<Option<Notification>, StoreError>;
}

#[async_trait]
pub trait ChannelStore: Send + Sync {
    async fn list_channels(&self) -> Result<Vec<ChannelRecord>, StoreError>;
    async fn get_channel(&self, id: &str) -> Result<Option<ChannelRecord>, StoreError>;
    async fn create_channel(&self, id: &str, c: &ChannelInput)
    -> Result<ChannelRecord, StoreError>;
    async fn update_channel(&self, id: &str, c: &ChannelInput)
    -> Result<ChannelRecord, StoreError>;
    /// Also removes its bindings. The inbox's row cannot be deleted.
    async fn delete_channel(&self, id: &str) -> Result<(), StoreError>;
    async fn list_bindings(&self, channel_id: &str) -> Result<Vec<ChannelBinding>, StoreError>;
    async fn session_bindings(&self, session_id: &str) -> Result<Vec<ChannelBinding>, StoreError>;
    async fn find_binding(
        &self,
        channel_id: &str,
        chat_id: &str,
        thread_id: &str,
    ) -> Result<Option<ChannelBinding>, StoreError>;
    /// Binds the chat (and thread) to the session, replacing what it was bound to.
    async fn bind_chat(
        &self,
        channel_id: &str,
        chat_id: &str,
        thread_id: &str,
        session_id: &str,
    ) -> Result<ChannelBinding, StoreError>;
    async fn touch_binding(&self, id: &str, last_message_id: &str) -> Result<(), StoreError>;
    /// Notes what kind of chat a message came from, and with `spoke` that the user wrote
    /// something other than a command. Nothing while the chat is not bound.
    async fn note_inbound(
        &self,
        channel_id: &str,
        chat_id: &str,
        thread_id: &str,
        is_direct: bool,
        spoke: bool,
    ) -> Result<(), StoreError>;
    async fn delete_binding(&self, channel_id: &str, id: &str) -> Result<(), StoreError>;
    /// Remembers what a channel called the message it sent for a notification.
    async fn remember_sent(&self, s: &SentMessage) -> Result<(), StoreError>;
    async fn sent_messages(&self, notification_id: &str) -> Result<Vec<SentMessage>, StoreError>;
    /// The notification a channel's message carried.
    async fn sent_notification(
        &self,
        channel_id: &str,
        platform_message_id: &str,
    ) -> Result<Option<String>, StoreError>;
    /// What `/preset` and `/project` chose in a chat (nothing by default).
    async fn chat_settings(
        &self,
        channel_id: &str,
        chat_id: &str,
        thread_id: &str,
    ) -> Result<ChatSettings, StoreError>;
    async fn save_chat_settings(
        &self,
        channel_id: &str,
        chat_id: &str,
        thread_id: &str,
        s: &ChatSettings,
    ) -> Result<(), StoreError>;
}

/// A chat's own defaults for its next `/new` (#282). A preset and an external agent exclude
/// each other.
#[derive(Debug, Clone, Default, PartialEq, Eq, sqlx::FromRow)]
pub struct ChatSettings {
    pub preset_id: Option<String>,
    pub project_id: Option<String>,
    /// An external agent (#292).
    pub agent_id: Option<String>,
}

/// A message a channel sent for a notification.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, sqlx::FromRow)]
pub struct SentMessage {
    pub notification_id: String,
    pub channel_id: String,
    pub platform_message_id: String,
    pub chat_id: String,
    pub thread_id: Option<String>,
}

const OPEN_APPROVAL: &str = "event_type = 'needs_approval' AND resolved_at IS NULL";

#[async_trait]
impl NotificationStore for SqliteSessionStore {
    async fn mark_session_notifications_read(
        &self,
        session_id: &str,
    ) -> Result<Vec<Notification>, StoreError> {
        sqlx::query_as(
            "UPDATE notifications SET is_read = 1 WHERE session_id = ? AND is_read = 0 RETURNING *",
        )
        .bind(session_id)
        .fetch_all(&self.write_pool)
        .await
        .map_err(classify)
    }

    async fn insert_notification(&self, n: &NewNotification) -> Result<Notification, StoreError> {
        let mut tx = self.write_pool.begin().await.map_err(classify)?;
        let row: Notification = sqlx::query_as(
            "INSERT INTO notifications (id, session_id, event_type, severity, title, body, \
             payload_json, created_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?) RETURNING *",
        )
        .bind(&n.id)
        .bind(&n.session_id)
        .bind(&n.event_type)
        .bind(&n.severity)
        .bind(&n.title)
        .bind(&n.body)
        .bind(&n.payload_json)
        .bind(now_ms())
        .fetch_one(&mut *tx)
        .await
        .map_err(classify)?;
        sqlx::query(
            "DELETE FROM notifications WHERE id IN (SELECT id FROM notifications \
             ORDER BY created_at DESC, id DESC LIMIT -1 OFFSET ?)",
        )
        .bind(KEPT_NOTIFICATIONS)
        .execute(&mut *tx)
        .await
        .map_err(classify)?;
        tx.commit().await.map_err(classify)?;
        Ok(row)
    }

    async fn get_notification(&self, id: &str) -> Result<Option<Notification>, StoreError> {
        sqlx::query_as("SELECT * FROM notifications WHERE id = ?")
            .bind(id)
            .fetch_optional(&self.read_pool)
            .await
            .map_err(classify)
    }

    async fn list_notifications(
        &self,
        filter: NotificationFilter,
        limit: i64,
        before: Option<i64>,
    ) -> Result<Vec<Notification>, StoreError> {
        let only = match filter {
            NotificationFilter::All => "1",
            NotificationFilter::Unread => "is_read = 0",
            NotificationFilter::Approval => OPEN_APPROVAL,
        };
        sqlx::query_as(&format!(
            "SELECT * FROM notifications WHERE {only} AND created_at < ? \
             ORDER BY created_at DESC, id DESC LIMIT ?"
        ))
        .bind(before.unwrap_or(i64::MAX))
        .bind(limit.clamp(1, 200))
        .fetch_all(&self.read_pool)
        .await
        .map_err(classify)
    }

    async fn notification_counts(&self) -> Result<NotificationCounts, StoreError> {
        let (all, unread, approval): (i64, i64, i64) = sqlx::query_as(&format!(
            "SELECT COUNT(*), COALESCE(SUM(is_read = 0), 0), \
             COALESCE(SUM({OPEN_APPROVAL}), 0) FROM notifications"
        ))
        .fetch_one(&self.read_pool)
        .await
        .map_err(classify)?;
        Ok(NotificationCounts {
            all,
            unread,
            approval,
        })
    }

    async fn mark_notification_read(&self, id: &str) -> Result<Notification, StoreError> {
        sqlx::query_as("UPDATE notifications SET is_read = 1 WHERE id = ? RETURNING *")
            .bind(id)
            .fetch_optional(&self.write_pool)
            .await
            .map_err(classify)?
            .ok_or_else(|| StoreError::NotFound(id.to_string()))
    }

    async fn mark_all_notifications_read(&self) -> Result<u64, StoreError> {
        let done = sqlx::query("UPDATE notifications SET is_read = 1 WHERE is_read = 0")
            .execute(&self.write_pool)
            .await
            .map_err(classify)?;
        Ok(done.rows_affected())
    }

    async fn delete_notification(&self, id: &str) -> Result<(), StoreError> {
        let done = sqlx::query("DELETE FROM notifications WHERE id = ?")
            .bind(id)
            .execute(&self.write_pool)
            .await
            .map_err(classify)?;
        found(done.rows_affected(), id)
    }

    async fn delete_read_notifications(&self) -> Result<Vec<String>, StoreError> {
        sqlx::query_scalar(&format!(
            "DELETE FROM notifications WHERE is_read = 1 AND NOT ({OPEN_APPROVAL}) RETURNING id"
        ))
        .fetch_all(&self.write_pool)
        .await
        .map_err(classify)
    }

    async fn resolve_approval_notifications(
        &self,
        session_id: &str,
        call_id: Option<&str>,
    ) -> Result<Vec<Notification>, StoreError> {
        sqlx::query_as(&format!(
            "UPDATE notifications SET resolved_at = ?, is_read = 1 \
             WHERE session_id = ? AND {OPEN_APPROVAL} \
             AND (? IS NULL OR json_extract(payload_json, '$.call_id') = ?) RETURNING *"
        ))
        .bind(now_ms())
        .bind(session_id)
        .bind(call_id)
        .bind(call_id)
        .fetch_all(&self.write_pool)
        .await
        .map_err(classify)
    }

    async fn resolve_notification(&self, id: &str) -> Result<Option<Notification>, StoreError> {
        sqlx::query_as(
            "UPDATE notifications SET resolved_at = ?, is_read = 1 \
             WHERE id = ? AND resolved_at IS NULL RETURNING *",
        )
        .bind(now_ms())
        .bind(id)
        .fetch_optional(&self.write_pool)
        .await
        .map_err(classify)
    }
}

#[async_trait]
impl ChannelStore for SqliteSessionStore {
    async fn list_channels(&self) -> Result<Vec<ChannelRecord>, StoreError> {
        // The inbox first, then in the order they were added.
        sqlx::query_as("SELECT * FROM notification_channels ORDER BY id != 'web', created_at, id")
            .fetch_all(&self.read_pool)
            .await
            .map_err(classify)
    }

    async fn get_channel(&self, id: &str) -> Result<Option<ChannelRecord>, StoreError> {
        sqlx::query_as("SELECT * FROM notification_channels WHERE id = ?")
            .bind(id)
            .fetch_optional(&self.read_pool)
            .await
            .map_err(classify)
    }

    async fn create_channel(
        &self,
        id: &str,
        c: &ChannelInput,
    ) -> Result<ChannelRecord, StoreError> {
        sqlx::query_as(
            "INSERT INTO notification_channels (id, name, kind, mode, enabled, config_json, \
             rules_json, chat_policy_json, created_at, updated_at) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?9, ?9) RETURNING *",
        )
        .bind(id)
        .bind(&c.name)
        .bind(&c.kind)
        .bind(&c.mode)
        .bind(c.enabled)
        .bind(&c.config_json)
        .bind(&c.rules_json)
        .bind(&c.chat_policy_json)
        .bind(now_ms())
        .fetch_one(&self.write_pool)
        .await
        .map_err(classify)
    }

    async fn update_channel(
        &self,
        id: &str,
        c: &ChannelInput,
    ) -> Result<ChannelRecord, StoreError> {
        sqlx::query_as(
            "UPDATE notification_channels SET name = ?, mode = ?, enabled = ?, config_json = ?, \
             rules_json = ?, chat_policy_json = ?, updated_at = ? WHERE id = ? RETURNING *",
        )
        .bind(&c.name)
        .bind(&c.mode)
        .bind(c.enabled)
        .bind(&c.config_json)
        .bind(&c.rules_json)
        .bind(&c.chat_policy_json)
        .bind(now_ms())
        .bind(id)
        .fetch_optional(&self.write_pool)
        .await
        .map_err(classify)?
        .ok_or_else(|| StoreError::NotFound(id.to_string()))
    }

    async fn delete_channel(&self, id: &str) -> Result<(), StoreError> {
        if id == WEB_CHANNEL {
            return Err(StoreError::Conflict(
                "the Web Notification Center cannot be deleted".into(),
            ));
        }
        let done = sqlx::query("DELETE FROM notification_channels WHERE id = ?")
            .bind(id)
            .execute(&self.write_pool)
            .await
            .map_err(classify)?;
        found(done.rows_affected(), id)
    }

    async fn list_bindings(&self, channel_id: &str) -> Result<Vec<ChannelBinding>, StoreError> {
        sqlx::query_as(
            "SELECT * FROM channel_session_bindings WHERE channel_id = ? ORDER BY updated_at DESC",
        )
        .bind(channel_id)
        .fetch_all(&self.read_pool)
        .await
        .map_err(classify)
    }

    async fn session_bindings(&self, session_id: &str) -> Result<Vec<ChannelBinding>, StoreError> {
        sqlx::query_as("SELECT * FROM channel_session_bindings WHERE session_id = ?")
            .bind(session_id)
            .fetch_all(&self.read_pool)
            .await
            .map_err(classify)
    }

    async fn find_binding(
        &self,
        channel_id: &str,
        chat_id: &str,
        thread_id: &str,
    ) -> Result<Option<ChannelBinding>, StoreError> {
        sqlx::query_as(
            "SELECT * FROM channel_session_bindings WHERE channel_id = ? \
             AND external_chat_id = ? AND external_thread_id = ?",
        )
        .bind(channel_id)
        .bind(chat_id)
        .bind(thread_id)
        .fetch_optional(&self.read_pool)
        .await
        .map_err(classify)
    }

    async fn bind_chat(
        &self,
        channel_id: &str,
        chat_id: &str,
        thread_id: &str,
        session_id: &str,
    ) -> Result<ChannelBinding, StoreError> {
        sqlx::query_as(
            "INSERT INTO channel_session_bindings (id, channel_id, external_chat_id, \
             external_thread_id, session_id, created_at, updated_at) \
             VALUES (lower(hex(randomblob(16))), ?1, ?2, ?3, ?4, ?5, ?5) \
             ON CONFLICT (channel_id, external_chat_id, external_thread_id) DO UPDATE SET \
             session_id = excluded.session_id, last_message_id = NULL, \
             updated_at = excluded.updated_at RETURNING *",
        )
        .bind(channel_id)
        .bind(chat_id)
        .bind(thread_id)
        .bind(session_id)
        .bind(now_ms())
        .fetch_one(&self.write_pool)
        .await
        .map_err(classify)
    }

    async fn touch_binding(&self, id: &str, last_message_id: &str) -> Result<(), StoreError> {
        sqlx::query(
            "UPDATE channel_session_bindings SET last_message_id = ?, updated_at = ? WHERE id = ?",
        )
        .bind(last_message_id)
        .bind(now_ms())
        .bind(id)
        .execute(&self.write_pool)
        .await
        .map_err(classify)
        .map(|_| ())
    }

    async fn note_inbound(
        &self,
        channel_id: &str,
        chat_id: &str,
        thread_id: &str,
        is_direct: bool,
        spoke: bool,
    ) -> Result<(), StoreError> {
        sqlx::query(
            "UPDATE channel_session_bindings SET is_direct = ?, \
             last_inbound_at = COALESCE(?, last_inbound_at) \
             WHERE channel_id = ? AND external_chat_id = ? AND external_thread_id = ?",
        )
        .bind(is_direct)
        .bind(spoke.then(now_ms))
        .bind(channel_id)
        .bind(chat_id)
        .bind(thread_id)
        .execute(&self.write_pool)
        .await
        .map_err(classify)
        .map(|_| ())
    }

    async fn delete_binding(&self, channel_id: &str, id: &str) -> Result<(), StoreError> {
        let done =
            sqlx::query("DELETE FROM channel_session_bindings WHERE channel_id = ? AND id = ?")
                .bind(channel_id)
                .bind(id)
                .execute(&self.write_pool)
                .await
                .map_err(classify)?;
        found(done.rows_affected(), id)
    }

    async fn remember_sent(&self, s: &SentMessage) -> Result<(), StoreError> {
        let mut tx = self.write_pool.begin().await.map_err(classify)?;
        sqlx::query(
            "INSERT INTO channel_sent_messages (notification_id, channel_id, platform_message_id, \
             chat_id, thread_id, created_at) VALUES (?, ?, ?, ?, ?, ?) \
             ON CONFLICT (notification_id, channel_id) DO UPDATE SET \
             platform_message_id = excluded.platform_message_id, chat_id = excluded.chat_id, \
             thread_id = excluded.thread_id, created_at = excluded.created_at",
        )
        .bind(&s.notification_id)
        .bind(&s.channel_id)
        .bind(&s.platform_message_id)
        .bind(&s.chat_id)
        .bind(&s.thread_id)
        .bind(now_ms())
        .execute(&mut *tx)
        .await
        .map_err(classify)?;
        sqlx::query(
            "DELETE FROM channel_sent_messages WHERE rowid NOT IN \
             (SELECT rowid FROM channel_sent_messages ORDER BY created_at DESC, rowid DESC LIMIT ?)",
        )
        .bind(KEPT_SENT)
        .execute(&mut *tx)
        .await
        .map_err(classify)?;
        tx.commit().await.map_err(classify)
    }

    async fn sent_messages(&self, notification_id: &str) -> Result<Vec<SentMessage>, StoreError> {
        sqlx::query_as(
            "SELECT notification_id, channel_id, platform_message_id, chat_id, thread_id \
             FROM channel_sent_messages WHERE notification_id = ? ORDER BY channel_id",
        )
        .bind(notification_id)
        .fetch_all(&self.read_pool)
        .await
        .map_err(classify)
    }

    async fn sent_notification(
        &self,
        channel_id: &str,
        platform_message_id: &str,
    ) -> Result<Option<String>, StoreError> {
        sqlx::query_scalar(
            "SELECT notification_id FROM channel_sent_messages \
             WHERE channel_id = ? AND platform_message_id = ? ORDER BY created_at DESC LIMIT 1",
        )
        .bind(channel_id)
        .bind(platform_message_id)
        .fetch_optional(&self.read_pool)
        .await
        .map_err(classify)
    }

    async fn chat_settings(
        &self,
        channel_id: &str,
        chat_id: &str,
        thread_id: &str,
    ) -> Result<ChatSettings, StoreError> {
        sqlx::query_as(
            "SELECT preset_id, project_id, agent_id FROM channel_chat_settings \
             WHERE channel_id = ? AND chat_id = ? AND thread_id = ?",
        )
        .bind(channel_id)
        .bind(chat_id)
        .bind(thread_id)
        .fetch_optional(&self.read_pool)
        .await
        .map_err(classify)
        .map(Option::unwrap_or_default)
    }

    async fn save_chat_settings(
        &self,
        channel_id: &str,
        chat_id: &str,
        thread_id: &str,
        s: &ChatSettings,
    ) -> Result<(), StoreError> {
        sqlx::query(
            "INSERT INTO channel_chat_settings \
             (channel_id, chat_id, thread_id, preset_id, project_id, agent_id, updated_at) \
             VALUES (?, ?, ?, ?, ?, ?, ?) \
             ON CONFLICT (channel_id, chat_id, thread_id) DO UPDATE SET \
             preset_id = excluded.preset_id, project_id = excluded.project_id, \
             agent_id = excluded.agent_id, updated_at = excluded.updated_at",
        )
        .bind(channel_id)
        .bind(chat_id)
        .bind(thread_id)
        .bind(&s.preset_id)
        .bind(&s.project_id)
        .bind(&s.agent_id)
        .bind(now_ms())
        .execute(&self.write_pool)
        .await
        .map_err(classify)
        .map(|_| ())
    }
}

#[cfg(test)]
mod tests;

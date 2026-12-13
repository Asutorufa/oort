//! Web Notification Center and the platform-agnostic IM channel layer (#98).
//!
//! - [`dispatch`] turns session lifecycle events (from [`crate::mission_control::MissionTap`])
//!   and finished scheduled runs into notifications: stored in the inbox (the `web` channel)
//!   and delivered to every enabled channel whose rules match, in detached tasks with a timeout
//!   and retries.
//! - [`inbound`] routes what bidirectional channels receive: chat messages to bound sessions,
//!   button presses to approvals, guarded by each channel's `chat_policy_json`.
//! - [`api`] serves `/api/notifications*` (with an SSE stream) and `/api/channels*`.
//!
//! Concrete platforms (Telegram, Slack, webhooks …) are not built in: the `loopback` adapter
//! stands in for them, and plugins can declare `[[channels]]` kinds for later transports.

pub mod adapter;
mod api;
pub mod dispatch;
pub mod inbound;
pub mod rules;

#[cfg(test)]
mod tests;

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use oort_storage::notifications::{
    ChannelRecord, ChannelStore, Notification, NotificationCounts, NotificationStore,
};
use serde::Serialize;
use serde_json::Value;
use tokio::sync::broadcast;

pub use adapter::{ChannelAdapter, LoopbackOutbox, OutboundMessage, SentMessageRef};
pub use api::routes;
pub use dispatch::{Notice, notify, start};

/// Delivered messages remembered for edits and reply matching.
const MAX_SENT: usize = 2000;

/// A notification as the API shows it (`payload` parsed).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct NotificationView {
    pub id: String,
    pub session_id: Option<String>,
    pub event_type: String,
    pub severity: String,
    pub title: String,
    pub body: String,
    pub payload: Value,
    pub is_read: bool,
    pub resolved_at: Option<i64>,
    pub created_at: i64,
}

impl From<Notification> for NotificationView {
    fn from(n: Notification) -> Self {
        Self {
            payload: serde_json::from_str(&n.payload_json).unwrap_or(Value::Null),
            id: n.id,
            session_id: n.session_id,
            event_type: n.event_type,
            severity: n.severity,
            title: n.title,
            body: n.body,
            is_read: n.is_read,
            resolved_at: n.resolved_at,
            created_at: n.created_at,
        }
    }
}

/// One message of `GET /api/notifications/events`.
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CenterEvent {
    Created {
        notification: Box<NotificationView>,
        counts: NotificationCounts,
    },
    /// Read, or an approval answered.
    Updated {
        notifications: Vec<NotificationView>,
        counts: NotificationCounts,
    },
    Removed {
        ids: Vec<String>,
        counts: NotificationCounts,
    },
    /// Several changed at once (`Mark all read`).
    Reset { counts: NotificationCounts },
}

/// Shared state of the notification center and the channels.
pub struct ChannelHub {
    pub notes: Arc<dyn NotificationStore>,
    pub store: Arc<dyn ChannelStore>,
    events: broadcast::Sender<CenterEvent>,
    pub outbox: Arc<LoopbackOutbox>,
    /// `(notification, channel)` → what the channel called the message.
    sent: Mutex<BTreeMap<(String, String), SentMessageRef>>,
}

impl ChannelHub {
    pub fn new(notes: Arc<dyn NotificationStore>, store: Arc<dyn ChannelStore>) -> Self {
        Self {
            notes,
            store,
            events: broadcast::channel(256).0,
            outbox: Arc::default(),
            sent: Mutex::default(),
        }
    }

    pub fn subscribe(&self) -> broadcast::Receiver<CenterEvent> {
        self.events.subscribe()
    }

    async fn counts(&self) -> NotificationCounts {
        self.notes.notification_counts().await.unwrap_or_default()
    }

    pub(crate) async fn created(&self, n: Notification) {
        let counts = self.counts().await;
        let _ = self.events.send(CenterEvent::Created {
            notification: Box::new(n.into()),
            counts,
        });
    }

    pub(crate) async fn updated(&self, list: Vec<Notification>) {
        if list.is_empty() {
            return;
        }
        let counts = self.counts().await;
        let _ = self.events.send(CenterEvent::Updated {
            notifications: list.into_iter().map(Into::into).collect(),
            counts,
        });
    }

    pub(crate) async fn removed(&self, ids: Vec<String>) {
        let counts = self.counts().await;
        let _ = self.events.send(CenterEvent::Removed { ids, counts });
    }

    pub(crate) async fn reset(&self) {
        let counts = self.counts().await;
        let _ = self.events.send(CenterEvent::Reset { counts });
    }

    fn lock_sent(&self) -> std::sync::MutexGuard<'_, BTreeMap<(String, String), SentMessageRef>> {
        self.sent.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(crate) fn remember(&self, notification: &str, channel: &str, r: SentMessageRef) {
        let mut sent = self.lock_sent();
        if sent.len() >= MAX_SENT
            && let Some(k) = sent.keys().next().cloned()
        {
            sent.remove(&k);
        }
        sent.insert((notification.to_string(), channel.to_string()), r);
    }

    /// Where a notification went: `(channel, message)`.
    pub(crate) fn sent_for(&self, notification: &str) -> Vec<(String, SentMessageRef)> {
        self.lock_sent()
            .iter()
            .filter(|((n, _), _)| n == notification)
            .map(|((_, c), r)| (c.clone(), r.clone()))
            .collect()
    }

    /// The notification a channel's message carried (for replies to it).
    pub(crate) fn notification_of(&self, channel: &str, message_id: &str) -> Option<String> {
        self.lock_sent()
            .iter()
            .find(|((_, c), r)| c == channel && r.platform_message_id == message_id)
            .map(|((n, _), _)| n.clone())
    }

    /// The adapter of a stored channel.
    pub fn adapter(&self, rec: &ChannelRecord) -> Result<Arc<dyn ChannelAdapter>, String> {
        let config: Value = serde_json::from_str(&rec.config_json).unwrap_or(Value::Null);
        adapter::build(rec, &config, &self.outbox).map_err(|e| e.to_string())
    }
}

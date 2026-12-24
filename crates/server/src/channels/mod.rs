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
//! - [`runtime`] runs the processes of plugin channels (`[[channels]]`, duplex NDJSON).
//! - [`delivery`] sends one message (split, retried, with files from [`media`]); [`stream`],
//!   [`presence`] and [`voice`] are the other ways a turn shows in a chat.
//! - [`questions`] puts what running tools ask into chats, [`webhook`] hands HTTP requests to
//!   channel processes.
//! - [`proactive`] sends what a bot says by itself (#293); [`turns`] keeps that and the chat's own
//!   messages apart.
//!
//! The protocol itself (messages, events, adapters, rules) is the `oort-channels` crate.
//! Concrete platforms (Telegram, Slack, webhooks …) are not built in: they are plugins. The
//! `loopback` adapter stands in for them in tests and development.

mod api;
mod commands;
mod delivery;
pub mod dispatch;
mod events;
pub mod inbound;
pub mod media;
mod outreach;
mod pickers;
mod presence;
pub mod proactive;
mod questions;
pub mod react;
pub mod runtime;
mod stickers;
mod stream;
mod turns;
mod voice;
mod webhook;

#[cfg(test)]
mod tests;

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use oort_channels::adapter::{
    self, ChannelAdapter, LoopbackOutbox, OutboundMessage, SentMessageRef,
};
use oort_channels::recent;
use oort_storage::notifications::{
    ChannelRecord, ChannelStore, Notification, NotificationCounts, NotificationStore, SentMessage,
};
use serde::Serialize;
use serde_json::Value;
use tokio::sync::broadcast;

pub use api::routes;
pub use dispatch::{Notice, notify};

/// Starts the dispatcher and the plugin channel processes.
pub fn start(m: &Arc<crate::manager::SessionManager>) {
    dispatch::start(m);
    runtime::start(m);
}

/// The plugins whose `[[channels]]` count.
fn active(all: &[Arc<crate::plugins::Installed>]) -> impl Iterator<Item = &oort_plugins::Plugin> {
    all.iter().filter(|p| p.active()).map(|p| &p.plugin)
}

/// How long a tab counts as looking at a session after it last said so.
const FOCUS_TTL: Duration = Duration::from_secs(75);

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
    pub runtime: runtime::Runtime,
    /// Browser tab → the session it shows in the foreground, until when.
    focus: Mutex<BTreeMap<String, (String, Instant)>>,
    questions: questions::Questions,
    recent: recent::RecentMessages,
    activity: presence::Activity,
    acks: presence::Acks,
    spoken: voice::Spoken,
    listings: pickers::Listings,
    webhooks: webhook::Limit,
    turns: turns::Turns,
}

impl ChannelHub {
    pub fn new(notes: Arc<dyn NotificationStore>, store: Arc<dyn ChannelStore>) -> Self {
        Self {
            notes,
            store,
            events: broadcast::channel(256).0,
            outbox: Arc::default(),
            runtime: Default::default(),
            focus: Mutex::default(),
            questions: Default::default(),
            recent: Default::default(),
            activity: Default::default(),
            acks: Default::default(),
            spoken: Default::default(),
            listings: Default::default(),
            webhooks: Default::default(),
            turns: Default::default(),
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

    /// Remembers (in SQLite, to outlive restarts) what a channel called a notification's message.
    pub(crate) async fn remember(&self, notification: &str, channel: &str, r: SentMessageRef) {
        let row = SentMessage {
            notification_id: notification.into(),
            channel_id: channel.into(),
            platform_message_id: r.platform_message_id,
            chat_id: r.chat_id,
            thread_id: r.thread_id,
        };
        if let Err(e) = self.store.remember_sent(&row).await {
            tracing::warn!(error = %e, "sent message not remembered");
        }
    }

    /// Where a notification went: `(channel, message)`.
    pub(crate) async fn sent_for(&self, notification: &str) -> Vec<(String, SentMessageRef)> {
        let rows = self
            .store
            .sent_messages(notification)
            .await
            .unwrap_or_default();
        rows.into_iter()
            .map(|s| {
                let r = SentMessageRef {
                    platform_message_id: s.platform_message_id,
                    chat_id: s.chat_id,
                    thread_id: s.thread_id,
                };
                (s.channel_id, r)
            })
            .collect()
    }

    /// The notification a channel's message carried (for replies to it).
    pub(crate) async fn notification_of(&self, channel: &str, message_id: &str) -> Option<String> {
        self.store
            .sent_notification(channel, message_id)
            .await
            .ok()
            .flatten()
    }

    /// The adapter of a stored channel: built in, or its plugin's running process.
    pub fn adapter(&self, rec: &ChannelRecord) -> Result<Arc<dyn ChannelAdapter>, String> {
        if rec.kind != adapter::WEB && rec.kind != adapter::LOOPBACK {
            return match self.runtime.adapter(&rec.id) {
                Some(a) => Ok(Arc::new(a)),
                None => Err(adapter::ChannelError::NotRunning.to_string()),
            };
        }
        let config: Value = serde_json::from_str(&rec.config_json).unwrap_or(Value::Null);
        adapter::build(rec, &config, &self.outbox).map_err(|e| e.to_string())
    }

    fn lock_focus(&self) -> std::sync::MutexGuard<'_, BTreeMap<String, (String, Instant)>> {
        self.focus.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// What a browser tab shows in the foreground now: `None` (or hidden) clears it.
    pub fn set_focus(&self, client: &str, session: Option<&str>, visible: bool) {
        let mut focus = self.lock_focus();
        match session.filter(|_| visible) {
            Some(s) => {
                focus.insert(client.into(), (s.into(), Instant::now() + FOCUS_TTL));
            }
            None => {
                focus.remove(client);
            }
        }
    }

    /// Someone is looking at the session in a foreground tab.
    pub fn watched(&self, session: &str) -> bool {
        let now = Instant::now();
        let mut focus = self.lock_focus();
        focus.retain(|_, (_, until)| *until > now);
        focus.values().any(|(s, _)| s == session)
    }
}

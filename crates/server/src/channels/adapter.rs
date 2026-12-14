//! The transport contract every IM channel speaks (#98), the registry of channel kinds and the
//! built-in `loopback` adapter used to try channels without any external service.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::mpsc;

/// Where an outbound message goes.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelTarget {
    #[serde(default)]
    pub chat_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply_to_message_id: Option<String>,
}

/// A button under a message (`Approve` / `Deny` of an approval request).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MessageAction {
    /// Sent back in [`super::inbound::InboundEvent::Action`].
    pub id: String,
    pub label: String,
    /// `primary` or `danger`.
    pub style: String,
}

/// A normalized message: adapters turn it into their platform's format.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct OutboundMessage {
    pub target: ChannelTarget,
    pub title: String,
    pub text: String,
    /// `info`, `ok`, `warn` or `danger`.
    pub severity: String,
    /// A link into Oort (the session), when there is a public URL.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub actions: Vec<MessageAction>,
    /// Stickers sent after the text, for channels with the `stickers` capability; their marker
    /// lines are no longer in `text`. Other channels get the sticker's emoji in the text.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub stickers: Vec<OutboundSticker>,
}

/// A sticker's media, as a channel sends it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct OutboundSticker {
    pub pack: String,
    pub id: String,
    /// `png`, `webp`, `gif`, `webm` or `tgs`.
    pub format: String,
    pub mime: String,
    pub emoji: String,
    /// What to show where the sticker cannot be (`[wave]`).
    pub fallback: String,
    /// Changes when the pack is replaced: a key for caching what the platform made of it.
    pub version: i64,
    /// The file, base64.
    pub data: String,
}

/// What the platform calls a message it accepted: kept to edit it or to match replies to it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SentMessageRef {
    pub platform_message_id: String,
    pub chat_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<String>,
}

#[derive(Debug, thiserror::Error)]
pub enum ChannelError {
    #[error("this channel cannot {0}")]
    Unsupported(&'static str),
    #[error("invalid channel configuration: {0}")]
    Config(String),
    #[error("delivery failed: {0}")]
    Delivery(String),
    #[error("the channel did not answer in time")]
    Timeout,
    /// A plugin channel whose process does not run (switched off, or its plugin is off).
    #[error("the channel's plugin process is not running")]
    NotRunning,
    /// No active plugin provides the kind (any more).
    #[error("`{0}` channels cannot send or receive: no active plugin provides this kind")]
    Unavailable(String),
}

/// Outbound side of a channel.
#[async_trait]
pub trait ChannelAdapter: Send + Sync {
    /// Sends [`OutboundMessage::stickers`] (the `stickers` capability).
    fn stickers(&self) -> bool {
        false
    }

    /// Can update a message in place (the `edit` capability): replies stream by editing.
    fn can_edit(&self) -> bool {
        false
    }

    /// Streams natively (the `stream` capability, #219): `stream_start`, `stream_delta`, `stream_end`.
    fn can_stream(&self) -> bool {
        false
    }

    async fn send(&self, msg: &OutboundMessage) -> Result<SentMessageRef, ChannelError>;

    /// Opens a streamed reply with the text so far.
    async fn stream_start(&self, msg: &OutboundMessage) -> Result<SentMessageRef, ChannelError> {
        let _ = msg;
        Err(ChannelError::Unsupported("stream"))
    }

    /// More of a streamed reply: `delta` is what was added since the last call (empty when the
    /// text was replaced), `msg.text` all of it.
    async fn stream_delta(
        &self,
        stream: &SentMessageRef,
        delta: &str,
        msg: &OutboundMessage,
    ) -> Result<(), ChannelError> {
        let _ = (stream, delta, msg);
        Err(ChannelError::Unsupported("stream"))
    }

    /// Closes a streamed reply with its final text.
    async fn stream_end(
        &self,
        stream: &SentMessageRef,
        msg: &OutboundMessage,
    ) -> Result<(), ChannelError> {
        let _ = (stream, msg);
        Err(ChannelError::Unsupported("stream"))
    }

    /// Updates a message in place (an approval request once it was answered).
    async fn edit(
        &self,
        target: &SentMessageRef,
        msg: &OutboundMessage,
    ) -> Result<(), ChannelError> {
        let _ = (target, msg);
        Err(ChannelError::Unsupported("edit"))
    }

    /// Run by `POST /api/channels/{id}/test` before the test message is sent.
    async fn health_check(&self) -> Result<(), ChannelError> {
        Ok(())
    }
}

/// Inbound side of a bidirectional channel: a background runner that turns platform updates
/// into [`super::inbound::InboundEvent`]s. Supervised by [`super::ChannelHub`].
#[async_trait]
pub trait InboundTransport: Send + Sync {
    async fn start(
        &self,
        tx: mpsc::Sender<super::inbound::InboundEvent>,
    ) -> Result<(), ChannelError>;
    async fn shutdown(&self) {}
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct Capabilities {
    pub send: bool,
    pub edit: bool,
    pub inbound: bool,
    pub stickers: bool,
    /// Native streaming (#219).
    pub stream: bool,
}

/// One entry of `GET /api/channels/kinds`.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct KindInfo {
    pub kind: String,
    pub name: String,
    /// `builtin`, or `plugin:<id>` for a plugin's `[[channels]]`.
    pub source: String,
    pub capabilities: Capabilities,
    /// `notify_only`, and `bidirectional` when it can receive.
    pub modes: Vec<&'static str>,
    /// JSON Schema of `config_json`; `"x-secret": true` marks values masked on `GET`.
    pub config_schema: Value,
    /// Channels of this kind can be added and run.
    pub available: bool,
}

pub const LOOPBACK: &str = "loopback";
pub const WEB: &str = oort_storage::notifications::WEB_CHANNEL;

fn loopback_kind() -> KindInfo {
    KindInfo {
        kind: LOOPBACK.into(),
        name: "Loopback Bridge (Dev)".into(),
        source: "builtin".into(),
        capabilities: Capabilities {
            send: true,
            edit: true,
            inbound: true,
            stickers: true,
            stream: false,
        },
        modes: vec!["notify_only", "bidirectional"],
        config_schema: json!({
            "type": "object",
            "additionalProperties": false,
            "properties": {
                "endpoint": { "type": "string", "default": "loopback://local" },
                "chat_id": { "type": "string",
                    "description": "Where notifications go when the session is not bound." },
                "secret_ref": { "type": "string", "x-secret": true,
                    "description": "Checked by test deliveries only; may be env:NAME." },
                "public_url": { "type": "string", "format": "uri" },
                "fail": { "type": "boolean",
                    "description": "Makes every delivery fail (to try retries)." }
            }
        }),
        available: true,
    }
}

fn web_kind() -> KindInfo {
    KindInfo {
        kind: WEB.into(),
        name: "Web Notification Center".into(),
        source: "builtin".into(),
        capabilities: Capabilities {
            send: true,
            edit: true,
            inbound: false,
            stickers: false,
            stream: false,
        },
        modes: vec!["notify_only"],
        config_schema: json!({ "type": "object", "additionalProperties": false }),
        available: true,
    }
}

/// What is known of a kind no active plugin provides: enough to edit a channel that kept it.
pub fn orphan_kind(kind: &str) -> KindInfo {
    KindInfo {
        kind: kind.into(),
        name: kind.into(),
        source: "plugin".into(),
        capabilities: Capabilities::default(),
        modes: vec!["notify_only", "bidirectional"],
        config_schema: json!({ "type": "object" }),
        available: false,
    }
}

/// Built-in kinds plus the `[[channels]]` of active plugins (the first plugin wins a kind).
pub fn kinds(plugins: &[Arc<crate::plugins::Installed>]) -> Vec<KindInfo> {
    let mut out = vec![web_kind(), loopback_kind()];
    for p in plugins.iter().filter(|p| p.active()) {
        for c in &p.plugin.manifest.channels {
            if out.iter().any(|k| k.kind == c.kind) {
                continue;
            }
            let inbound = c.has("inbound");
            out.push(KindInfo {
                kind: c.kind.clone(),
                name: c.display_name().to_string(),
                source: format!("plugin:{}", p.plugin.id()),
                capabilities: Capabilities {
                    send: true,
                    edit: c.has("edit"),
                    inbound,
                    stickers: c.has("stickers"),
                    stream: c.has("stream"),
                },
                modes: if inbound {
                    vec!["notify_only", "bidirectional"]
                } else {
                    vec!["notify_only"]
                },
                config_schema: p
                    .plugin
                    .channel_schemas
                    .get(&c.kind)
                    .cloned()
                    .unwrap_or_else(|| json!({ "type": "object" })),
                available: true,
            });
        }
    }
    out
}

/// A message the loopback channel "delivered", kept so it can be looked at.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct LoopbackRecord {
    pub message_id: String,
    pub message: OutboundMessage,
    /// Times the message was edited.
    pub edits: u32,
    pub at: i64,
}

/// Messages kept per loopback channel.
const OUTBOX: usize = 100;

/// The loopback channels' outboxes, by channel id (in memory only).
#[derive(Default)]
pub struct LoopbackOutbox(Mutex<BTreeMap<String, Vec<LoopbackRecord>>>);

impl LoopbackOutbox {
    pub fn list(&self, channel_id: &str) -> Vec<LoopbackRecord> {
        self.lock().get(channel_id).cloned().unwrap_or_default()
    }

    pub fn forget(&self, channel_id: &str) {
        self.lock().remove(channel_id);
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, BTreeMap<String, Vec<LoopbackRecord>>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// Delivers into [`LoopbackOutbox`]; its inbound side is `POST /api/channels/{id}/inbound`.
pub struct LoopbackAdapter {
    pub channel_id: String,
    pub outbox: Arc<LoopbackOutbox>,
    pub fail: bool,
}

#[async_trait]
impl ChannelAdapter for LoopbackAdapter {
    fn stickers(&self) -> bool {
        true
    }

    fn can_edit(&self) -> bool {
        true
    }

    async fn send(&self, msg: &OutboundMessage) -> Result<SentMessageRef, ChannelError> {
        if self.fail {
            return Err(ChannelError::Delivery("loopback set to fail".into()));
        }
        let id = crate::new_id();
        let mut all = self.outbox.lock();
        let list = all.entry(self.channel_id.clone()).or_default();
        if list.len() == OUTBOX {
            list.remove(0);
        }
        list.push(LoopbackRecord {
            message_id: id.clone(),
            message: msg.clone(),
            edits: 0,
            at: crate::now_ms(),
        });
        Ok(SentMessageRef {
            platform_message_id: id,
            chat_id: msg.target.chat_id.clone(),
            thread_id: msg.target.thread_id.clone(),
        })
    }

    async fn edit(
        &self,
        target: &SentMessageRef,
        msg: &OutboundMessage,
    ) -> Result<(), ChannelError> {
        let mut all = self.outbox.lock();
        let rec = all
            .get_mut(&self.channel_id)
            .and_then(|l| {
                l.iter_mut()
                    .find(|r| r.message_id == target.platform_message_id)
            })
            .ok_or_else(|| ChannelError::Delivery("no such message".into()))?;
        rec.message = msg.clone();
        rec.edits += 1;
        Ok(())
    }

    async fn health_check(&self) -> Result<(), ChannelError> {
        if self.fail {
            Err(ChannelError::Delivery("loopback set to fail".into()))
        } else {
            Ok(())
        }
    }
}

/// The loopback transport has nothing to poll: events arrive through the API.
#[async_trait]
impl InboundTransport for LoopbackAdapter {
    async fn start(
        &self,
        _tx: mpsc::Sender<super::inbound::InboundEvent>,
    ) -> Result<(), ChannelError> {
        Ok(())
    }
}

/// The adapter of a stored channel, or why there is none.
pub fn build(
    rec: &oort_storage::notifications::ChannelRecord,
    config: &Value,
    outbox: &Arc<LoopbackOutbox>,
) -> Result<Arc<dyn ChannelAdapter>, ChannelError> {
    match rec.kind.as_str() {
        LOOPBACK => Ok(Arc::new(LoopbackAdapter {
            channel_id: rec.id.clone(),
            outbox: Arc::clone(outbox),
            fail: config.get("fail").and_then(Value::as_bool).unwrap_or(false),
        })),
        WEB => Err(ChannelError::Unsupported("be sent to (it is the inbox)")),
        other => Err(ChannelError::Unavailable(other.to_string())),
    }
}

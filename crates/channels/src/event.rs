//! What a channel reports: messages, pressed buttons, and what happens to messages afterwards.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::files::ChannelAttachment;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InboundMessage {
    pub sender_id: String,
    pub chat_id: String,
    #[serde(default)]
    pub thread_id: Option<String>,
    #[serde(default)]
    pub message_id: Option<String>,
    #[serde(default)]
    pub reply_to_message_id: Option<String>,
    /// Empty for a sticker or files alone.
    #[serde(default)]
    pub text: String,
    /// A sticker the sender sent; Oort turns it into text (a marker when it knows it).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sticker: Option<InboundSticker>,
    /// A direct (one-to-one) chat rather than a group.
    #[serde(default)]
    pub is_direct: bool,
    #[serde(default)]
    pub mentioned_bot: bool,
    /// Files sent with it (#282).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<ChannelAttachment>,
    // Who and what it is about, told to the model when given.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sender_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sender_username: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chat_title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply_to_text: Option<String>,
}

/// A sticker from the platform. Telegram: `id` is its `file_unique_id`, `set` its `set_name`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InboundSticker {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub set: Option<String>,
    #[serde(default)]
    pub emoji: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ActionCallback {
    pub sender_id: String,
    pub chat_id: String,
    #[serde(default)]
    pub message_id: Option<String>,
    /// `approve:<notification>`, `deny:<notification>` or `elicit:<question>:<answer>`.
    pub action_id: String,
    #[serde(default)]
    pub payload: Option<Value>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MessageEdited {
    pub message_id: String,
    pub chat_id: String,
    #[serde(default)]
    pub thread_id: Option<String>,
    pub sender_id: String,
    /// The whole new text.
    #[serde(default)]
    pub text: String,
    /// Files that are new or replaced.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<ChannelAttachment>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MessageDeleted {
    pub message_id: String,
    pub chat_id: String,
    #[serde(default)]
    pub thread_id: Option<String>,
    /// Who deleted it, when the platform says.
    #[serde(default)]
    pub sender_id: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Reaction {
    pub sender_id: String,
    pub chat_id: String,
    #[serde(default)]
    pub thread_id: Option<String>,
    pub message_id: String,
    pub emoji: String,
    /// `false`: taken off again.
    pub added: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum InboundEvent {
    Message(InboundMessage),
    Action(ActionCallback),
    MessageEdited(MessageEdited),
    MessageDeleted(MessageDeleted),
    Reaction(Reaction),
}

impl InboundEvent {
    /// The chat it happened in.
    pub fn chat(&self) -> &str {
        match self {
            Self::Message(e) => &e.chat_id,
            Self::Action(e) => &e.chat_id,
            Self::MessageEdited(e) => &e.chat_id,
            Self::MessageDeleted(e) => &e.chat_id,
            Self::Reaction(e) => &e.chat_id,
        }
    }
}

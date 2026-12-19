//! Which channels a session's notices reach (`Rules::scope`). A two-way chat bot hears about
//! its own conversations, not every session's: Bot A's approvals must not land in Bot B's chat.

use std::collections::BTreeMap;

use oort_storage::notifications::{ChannelBinding, ChannelRecord};
use serde_json::Value;

use super::adapter::ChannelTarget;
use super::rules::{ChatPolicy, NotifyScope, Rules};

/// What a notice's session is tied to, read once per notice.
#[derive(Debug, Default, Clone)]
pub struct Related {
    /// The session's chat in each channel it is bound to, by channel id.
    pub bindings: BTreeMap<String, ChannelBinding>,
    /// The Named Bot the session talks to.
    pub bot_id: Option<String>,
}

impl Related {
    pub fn new(bindings: Vec<ChannelBinding>, bot_id: Option<String>) -> Self {
        Self {
            bindings: bindings
                .into_iter()
                .map(|b| (b.channel_id.clone(), b))
                .collect(),
            bot_id,
        }
    }
}

/// The scope a channel acts on: `auto` is `bound` for a two-way chat, `all` for a sink.
pub fn effective(ch: &ChannelRecord) -> NotifyScope {
    match Rules::parse(&ch.rules_json).scope {
        NotifyScope::Auto if ch.mode == "bidirectional" => NotifyScope::Bound,
        NotifyScope::Auto => NotifyScope::All,
        scope => scope,
    }
}

/// The `chat_id` a channel's config names, if any.
fn configured_chat(ch: &ChannelRecord) -> Option<String> {
    let config: Value = serde_json::from_str(&ch.config_json).unwrap_or(Value::Null);
    config
        .get("chat_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

/// Whether a channel hears about a notice of a session tied to `related`. With `bound`, only
/// the session's own chat there, or the chat of the channel that fronts the session's bot.
pub fn reaches(ch: &ChannelRecord, related: Option<&Related>) -> bool {
    match effective(ch) {
        NotifyScope::All | NotifyScope::Auto => true,
        NotifyScope::Bound => {
            let Some(related) = related else {
                return false;
            };
            if related.bindings.contains_key(&ch.id) {
                return true;
            }
            let fronts_bot = related.bot_id.is_some()
                && ChatPolicy::parse(&ch.chat_policy_json).default_preset_id == related.bot_id;
            fronts_bot && configured_chat(ch).is_some()
        }
    }
}

/// Where a channel sends a notice: the session's bound chat there, else the configured chat.
/// A two-way chat with neither gets nothing (there is no chat to post into); a one-way sink
/// keeps the `default` placeholder its adapter ignores.
pub fn target(ch: &ChannelRecord, related: Option<&Related>) -> Option<ChannelTarget> {
    let bidirectional = ch.mode == "bidirectional";
    if bidirectional && let Some(b) = related.and_then(|r| r.bindings.get(&ch.id)) {
        return Some(ChannelTarget {
            chat_id: b.external_chat_id.clone(),
            thread_id: Some(b.external_thread_id.clone()).filter(|t| !t.is_empty()),
            reply_to_message_id: b.last_message_id.clone(),
        });
    }
    match configured_chat(ch) {
        Some(chat_id) => Some(ChannelTarget {
            chat_id,
            ..Default::default()
        }),
        None if bidirectional => None,
        None => Some(ChannelTarget {
            chat_id: DEFAULT_CHAT.into(),
            ..Default::default()
        }),
    }
}

/// The chat a one-way channel without a `chat_id` is addressed to (its adapter ignores it).
const DEFAULT_CHAT: &str = "default";

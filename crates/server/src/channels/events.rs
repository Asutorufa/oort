//! What happens to messages after they were sent (#282): edits, deletions and reactions. The
//! history is append-only, so each becomes a new note in the session of a message Oort knows.

use std::sync::Arc;

use oort_llm::Message;
use oort_storage::notifications::ChannelRecord;
use serde::{Deserialize, Serialize};

use super::inbound::{Chat, InboundMessage, InboundOutcome, rejected, steer};
use super::media::{self, ChannelAttachment};
use super::recent::Recent;
use super::rules::ChatPolicy;
use crate::api::ApiError;
use crate::manager::SessionManager;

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

fn accepted(session: String) -> InboundOutcome {
    InboundOutcome {
        accepted: true,
        session_id: Some(session),
        ..Default::default()
    }
}

/// The message an event is about, while its chat is still bound to the same session.
async fn known(
    m: &SessionManager,
    ch: &ChannelRecord,
    chat: &str,
    thread: &Option<String>,
    message: &str,
) -> Result<Result<Recent, InboundOutcome>, ApiError> {
    let hub = &m.registry().channels;
    let Some(r) = hub.recent.find(&ch.id, chat, message) else {
        return Ok(Err(rejected("not a message Oort knows")));
    };
    // Some platforms leave the thread out of these events.
    let bound = match thread {
        Some(t) => hub
            .store
            .find_binding(&ch.id, chat, t)
            .await?
            .is_some_and(|b| b.session_id == r.session),
        None => hub
            .store
            .session_bindings(&r.session)
            .await?
            .iter()
            .any(|b| b.channel_id == ch.id && b.external_chat_id == chat),
    };
    Ok(match bound {
        true => Ok(r),
        false => Err(rejected("the chat is no longer bound to that session")),
    })
}

/// Adds a note without starting a turn; a running turn sees it at its next step.
async fn note(m: &SessionManager, session: &str, text: String) -> Result<(), ApiError> {
    match m.append_idle(session, &Message::user(text.clone())).await {
        Err(ApiError::Conflict(_)) => steer(m, session, text, vec![]).await,
        r => r,
    }
}

pub(super) async fn edited(
    m: &Arc<SessionManager>,
    ch: &ChannelRecord,
    policy: &ChatPolicy,
    e: MessageEdited,
) -> Result<InboundOutcome, ApiError> {
    let staging = media::staging_dir(m, &ch.id);
    let refuse = |out: InboundOutcome| {
        media::discard(Some(&staging), &e.attachments);
        Ok(out)
    };
    if !policy.allows_sender(&e.sender_id) {
        return refuse(rejected(format!(
            "sender `{}` is not in allowed_senders",
            e.sender_id
        )));
    }
    let r = match known(m, ch, &e.chat_id, &e.thread_id, &e.message_id).await? {
        Ok(r) => r,
        Err(out) => return refuse(out),
    };
    if r.sender.as_ref() != Some(&e.sender_id) {
        return refuse(rejected("only the sender's own edits count"));
    }
    let text = e.text.trim();
    if text.starts_with('/') {
        return refuse(rejected("an edited command is not run again"));
    }
    if text.is_empty() && e.attachments.is_empty() {
        return refuse(rejected("empty message"));
    }
    let text = match (text, r.snippet.as_str()) {
        ("", _) => "[I changed the files of an earlier message.]".to_string(),
        (t, "") => format!("[I edited an earlier message. It now reads:]\n{t}"),
        (t, was) => format!("[I edited my message \"{was}\". It now reads:]\n{t}"),
    };
    let mut chat = Chat {
        m,
        ch,
        policy,
        msg: InboundMessage {
            sender_id: e.sender_id,
            chat_id: e.chat_id,
            thread_id: e.thread_id,
            message_id: Some(e.message_id),
            text: e.text,
            attachments: e.attachments,
            ..Default::default()
        },
    };
    let prompt = chat.prompt(&text).await;
    chat.steer(&r.session, prompt).await?;
    Ok(accepted(r.session))
}

pub(super) async fn deleted(
    m: &Arc<SessionManager>,
    ch: &ChannelRecord,
    policy: &ChatPolicy,
    e: MessageDeleted,
) -> Result<InboundOutcome, ApiError> {
    if let Some(s) = e.sender_id.as_deref().filter(|s| !policy.allows_sender(s)) {
        return Ok(rejected(format!("sender `{s}` is not in allowed_senders")));
    }
    let r = match known(m, ch, &e.chat_id, &e.thread_id, &e.message_id).await? {
        Ok(r) => r,
        Err(out) => return Ok(out),
    };
    m.registry()
        .channels
        .recent
        .remove(&ch.id, &e.chat_id, &e.message_id);
    let whose = if r.sender.is_some() { "my" } else { "your" };
    let text = format!(
        "[I deleted {whose} message \"{}\" from the chat; do not act on it any more.]",
        r.snippet
    );
    note(m, &r.session, text).await?;
    Ok(accepted(r.session))
}

pub(super) async fn reacted(
    m: &Arc<SessionManager>,
    ch: &ChannelRecord,
    policy: &ChatPolicy,
    e: Reaction,
) -> Result<InboundOutcome, ApiError> {
    if !policy.allows_sender(&e.sender_id) {
        return Ok(rejected(format!(
            "sender `{}` is not in allowed_senders",
            e.sender_id
        )));
    }
    if !e.added {
        return Ok(rejected("a reaction taken off changes nothing"));
    }
    let emoji: String = e
        .emoji
        .chars()
        .filter(|c| !c.is_control() && !matches!(c, '[' | ']'))
        .take(32)
        .collect();
    if emoji.trim().is_empty() {
        return Ok(rejected("the reaction has no emoji"));
    }
    let r = match known(m, ch, &e.chat_id, &e.thread_id, &e.message_id).await? {
        Ok(r) => r,
        Err(out) => return Ok(out),
    };
    let whose = if r.sender.is_some() { "my" } else { "your" };
    let text = format!("[I reacted {emoji} to {whose} message \"{}\"]", r.snippet);
    note(m, &r.session, text).await?;
    Ok(accepted(r.session))
}

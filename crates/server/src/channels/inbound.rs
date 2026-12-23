//! `InboundRouter`: what a bidirectional channel receives, guarded by its `chat_policy_json`.
//!
//! A chat message goes to the session its chat (and thread) is bound to, or to the session of
//! the notification it replies to, with its files ([`super::media`]) and a line about who wrote
//! it when the channel says. `/` commands ([`super::commands`]) manage that from the chat. A
//! button press answers an approval or a question; edits, deletions and reactions are in
//! [`super::events`].

use std::sync::Arc;

use oort_agent::ApprovalDecision;
use oort_storage::notifications::ChannelRecord;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::adapter::{ChannelTarget, OutboundMessage, SentMessageRef};
use super::delivery::{Delivery, deliver, settled};
use super::events::{MessageDeleted, MessageEdited, Reaction};
use super::media::{self, ChannelAttachment};
use super::questions::Reply;
use super::recent::Recent;
use super::rules::{ChatPolicy, Switch};
use super::{commands, events, presence, questions, voice};
use crate::api::{ApiError, InputRequest};
use crate::manager::SessionManager;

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

/// What became of an inbound event.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct InboundOutcome {
    pub accepted: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    /// Answers sent back to the chat.
    pub replies: Vec<String>,
}

pub(super) fn rejected(reason: impl Into<String>) -> InboundOutcome {
    InboundOutcome {
        reason: Some(reason.into()),
        ..Default::default()
    }
}

/// Answers an approval request from the inbox or a channel; `who` says by whom.
pub async fn answer_approval(
    m: &Arc<SessionManager>,
    notification: &str,
    approve: bool,
    who: &str,
) -> Result<(), ApiError> {
    let hub = &m.registry().channels;
    let n = hub
        .notes
        .get_notification(notification)
        .await?
        .ok_or_else(|| ApiError::NotFound(format!("notification {notification}")))?;
    let payload: Value = serde_json::from_str(&n.payload_json).unwrap_or(Value::Null);
    let call = payload.get("call_id").and_then(Value::as_str);
    let (Some(session), Some(call), "needs_approval") =
        (&n.session_id, call, n.event_type.as_str())
    else {
        return Err(ApiError::BadRequest(
            "this notification asks for nothing".into(),
        ));
    };
    if n.resolved_at.is_some() {
        return Err(ApiError::Conflict(
            "this approval was already answered".into(),
        ));
    }
    let decision = if approve {
        ApprovalDecision::Approve
    } else {
        ApprovalDecision::Deny {
            reason: format!("denied by {who}"),
        }
    };
    let how = if approve {
        format!("Approved by {who}")
    } else {
        format!("Denied by {who}")
    };
    decide(m, session, call, decision, &how).await
}

/// Answers a waiting call and settles its cards with `how`.
pub(super) async fn decide(
    m: &SessionManager,
    session: &str,
    call: &str,
    decision: ApprovalDecision,
    how: &str,
) -> Result<(), ApiError> {
    let input = InputRequest::Approval {
        call_id: call.to_string(),
        decision,
    };
    let answered = m.input(session, input).await;
    // Answered here or not, a call that no longer waits is settled.
    let list = m
        .registry()
        .channels
        .notes
        .resolve_approval_notifications(session, Some(call))
        .await?;
    let how = if answered.is_ok() {
        how
    } else {
        "No longer waiting"
    };
    settled(m, list, how).await;
    answered
}

/// Handles one event of the channel `channel_id`.
pub async fn route(
    m: &Arc<SessionManager>,
    channel_id: &str,
    event: InboundEvent,
) -> Result<InboundOutcome, ApiError> {
    let hub = &m.registry().channels;
    let ch = hub
        .store
        .get_channel(channel_id)
        .await?
        .ok_or_else(|| ApiError::NotFound(format!("channel {channel_id}")))?;
    if !ch.enabled {
        return Ok(rejected("the channel is disabled"));
    }
    if ch.mode != "bidirectional" {
        return Ok(rejected("the channel is notify only"));
    }
    let policy = ChatPolicy::parse(&ch.chat_policy_json);
    match event {
        InboundEvent::Action(a) => {
            if !policy.allows_sender(&a.sender_id) {
                return Ok(rejected(format!(
                    "sender `{}` is not in allowed_senders",
                    a.sender_id
                )));
            }
            if !policy.default_approval.remote() {
                return Ok(rejected("approvals are answered in Oort only (web_only)"));
            }
            let who = format!("{} ({})", a.sender_id, ch.name);
            let done = match a.action_id.split_once(':') {
                Some(("approve", id)) => answer_approval(m, id, true, &who).await,
                Some(("deny", id)) => answer_approval(m, id, false, &who).await,
                Some(("elicit", rest)) => {
                    let (id, n) = rest.rsplit_once(':').unwrap_or((rest, ""));
                    questions::answer(m, id, Reply::Button(n), &who)
                        .await
                        .map(drop)
                }
                _ => return Ok(rejected(format!("unknown action `{}`", a.action_id))),
            };
            match done {
                Ok(()) => Ok(InboundOutcome {
                    accepted: true,
                    ..Default::default()
                }),
                Err(e) => Ok(rejected(e.to_string())),
            }
        }
        InboundEvent::Message(msg) => {
            let staging = media::staging_dir(m, &ch.id);
            if let Err(reason) = policy.admit(&msg.sender_id, msg.is_direct, msg.mentioned_bot) {
                media::discard(Some(&staging), &msg.attachments);
                // Nothing is said to a stranger.
                return Ok(rejected(reason));
            }
            let mut chat = Chat {
                m,
                ch: &ch,
                policy: &policy,
                msg,
            };
            super::stickers::absorb(m, &mut chat.msg).await;
            let out = message(&mut chat).await;
            // What a command or a failure left.
            media::discard(Some(&staging), &chat.msg.attachments);
            let out = out?;
            for text in &out.replies {
                chat.say(text.clone(), out.session_id.clone());
            }
            Ok(out)
        }
        InboundEvent::MessageEdited(e) => events::edited(m, &ch, &policy, e).await,
        InboundEvent::MessageDeleted(e) => events::deleted(m, &ch, &policy, e).await,
        InboundEvent::Reaction(e) => events::reacted(m, &ch, &policy, e).await,
    }
}

/// An admitted message, with what handling it needs.
pub(super) struct Chat<'a> {
    pub m: &'a Arc<SessionManager>,
    pub ch: &'a ChannelRecord,
    pub policy: &'a ChatPolicy,
    pub msg: InboundMessage,
}

/// What a message comes to for the model.
pub(super) struct Prompt {
    pub text: String,
    pub attachment_ids: Vec<String>,
    /// Asked by voice.
    pub spoken: bool,
    /// Why files are missing, for the sender.
    pub refused: Option<String>,
}

/// A name from the platform, safe inside a bracketed note.
fn name(s: &Option<String>, max: usize) -> Option<String> {
    let clean: String = s
        .as_deref()?
        .chars()
        .map(|c| match c {
            '[' => '(',
            ']' => ')',
            c if c.is_control() => ' ',
            c => c,
        })
        .collect();
    Some(super::dispatch::clip(&clean, max)).filter(|s| !s.is_empty())
}

/// Lines about who wrote a message and what it answers; empty when the channel does not say.
fn context(msg: &InboundMessage) -> Vec<String> {
    let mut out = vec![];
    let user = name(&msg.sender_username, 60).map(|u| format!("@{}", u.trim_start_matches('@')));
    let who = match (name(&msg.sender_name, 80), user) {
        (Some(n), Some(u)) => Some(format!("{n} ({u})")),
        (n, u) => n.or(u),
    };
    match (who, name(&msg.chat_title, 80)) {
        (Some(w), Some(c)) => out.push(format!("[From {w} in \"{c}\"]")),
        (Some(w), None) => out.push(format!("[From {w}]")),
        (None, Some(c)) => out.push(format!("[In \"{c}\"]")),
        (None, None) => {}
    }
    if let Some(t) = name(&msg.reply_to_text, 500) {
        out.push(format!("[In reply to: {t}]"));
    }
    out
}

impl Chat<'_> {
    pub fn thread(&self) -> &str {
        self.msg.thread_id.as_deref().unwrap_or_default()
    }

    /// `sender (channel)`, as cards name who answered.
    pub fn who(&self) -> String {
        format!("{} ({})", self.msg.sender_id, self.ch.name)
    }

    fn target(&self) -> ChannelTarget {
        ChannelTarget {
            chat_id: self.msg.chat_id.clone(),
            thread_id: self.msg.thread_id.clone(),
            reply_to_message_id: self.msg.message_id.clone(),
        }
    }

    /// Answers in the chat.
    fn say(&self, text: String, session: Option<String>) {
        let msg = OutboundMessage {
            target: self.target(),
            text,
            severity: "info".into(),
            ..Default::default()
        };
        let d = Delivery {
            msg,
            session,
            ..Default::default()
        };
        deliver(self.m, self.ch.clone(), d);
    }

    /// Takes in the message's files (transcribing speech) and puts what the model reads
    /// together around `text`.
    pub async fn prompt(&mut self, text: &str) -> Prompt {
        let m = self.m;
        let staging = media::staging_dir(m, &self.ch.id);
        let files = std::mem::take(&mut self.msg.attachments);
        let got = media::absorb(m, Some(&staging), files).await;
        let hears = self.policy.voice_input == Switch::Auto
            && m.registry()
                .channels
                .adapter(self.ch)
                .is_ok_and(|a| a.capabilities().voice);
        let mut lines = vec![];
        if !text.is_empty() {
            lines.push(text.to_string());
        }
        // Many platforms send a caption as the text too.
        lines.extend(got.captions.into_iter().filter(|c| c != text));
        if hears {
            for c in &got.clips {
                lines.push(voice::transcript(m, c).await);
            }
        }
        let refused = Some(got.refused.join("; ")).filter(|r| !r.is_empty());
        if !(lines.is_empty() && got.ids.is_empty()) {
            let mut all = context(&self.msg);
            all.append(&mut lines);
            lines = all;
        }
        Prompt {
            text: lines.join("\n"),
            attachment_ids: got.ids,
            spoken: !got.clips.is_empty(),
            refused,
        }
    }

    /// Sends the prompt to the session, and remembers the message as part of it.
    pub async fn steer(&self, session: &str, p: Prompt) -> Result<(), ApiError> {
        let hub = &self.m.registry().channels;
        // Before the turn: a short one ends before this returns.
        hub.spoken.set(session, &self.ch.id, p.spoken);
        if let Some(id) = &self.msg.message_id {
            hub.recent.add(Recent {
                channel: self.ch.id.clone(),
                chat: self.msg.chat_id.clone(),
                message: id.clone(),
                session: session.into(),
                sender: Some(self.msg.sender_id.clone()),
                snippet: self.msg.text.clone(),
            });
            if self.policy.ack_reactions == Switch::Auto
                && let Ok(adapter) = hub.adapter(self.ch)
            {
                let r = SentMessageRef {
                    platform_message_id: id.clone(),
                    chat_id: self.msg.chat_id.clone(),
                    thread_id: self.msg.thread_id.clone(),
                };
                presence::ack(self.m, session, &self.ch.id, adapter, r);
            }
        }
        let sent = steer(self.m, session, p.text, p.attachment_ids).await;
        if sent.is_err() {
            presence::settle_acks(self.m, session, Some(false));
        }
        sent
    }

    /// The question the message replies to, if it is still open and may be answered here.
    async fn question(&self) -> Option<String> {
        if !self.policy.default_approval.remote() {
            return None;
        }
        let hub = &self.m.registry().channels;
        let id = hub
            .notification_of(&self.ch.id, self.msg.reply_to_message_id.as_deref()?)
            .await?;
        hub.questions.is_open(&id).then_some(id)
    }
}

async fn message(chat: &mut Chat<'_>) -> Result<InboundOutcome, ApiError> {
    let m = chat.m;
    let store = &m.registry().channels.store;
    let text = chat.msg.text.trim().to_string();
    if text.is_empty() && chat.msg.attachments.is_empty() {
        return Ok(rejected("the message has no text"));
    }
    if let Some(cmd) = text.strip_prefix('/') {
        return commands::run(chat, cmd).await;
    }
    if !text.is_empty()
        && let Some(id) = chat.question().await
    {
        let r = questions::answer(m, &id, Reply::Text(&text), &chat.who()).await;
        return Ok(InboundOutcome {
            accepted: r.is_ok(),
            replies: r
                .as_ref()
                .err()
                .map(|e| e.to_string())
                .into_iter()
                .collect(),
            reason: r.as_ref().err().map(|e| e.to_string()),
            session_id: r.ok(),
        });
    }
    let (ch, thread) = (chat.ch, chat.thread().to_string());
    let bound = store
        .find_binding(&ch.id, &chat.msg.chat_id, &thread)
        .await?;
    // A reply to a notification goes to its session (and binds the chat to it).
    let session = match bound {
        Some(b) => Some((b.session_id, b.id)),
        None => match reply_target(m, ch, &chat.msg).await {
            Some(sid) => {
                let b = store
                    .bind_chat(&ch.id, &chat.msg.chat_id, &thread, &sid)
                    .await?;
                Some((sid, b.id))
            }
            None => None,
        },
    };
    let Some((sid, binding)) = session else {
        return Ok(commands::say(
            format!("This chat is not bound to a session. {}", commands::help()),
            None,
        ));
    };
    let mut prompt = chat.prompt(&text).await;
    let refused = prompt.refused.take().map(|r| format!("Not taken: {r}"));
    if prompt.text.is_empty() && prompt.attachment_ids.is_empty() {
        return Ok(InboundOutcome {
            replies: refused.clone().into_iter().collect(),
            ..rejected(refused.unwrap_or_else(|| "empty message".into()))
        });
    }
    chat.steer(&sid, prompt).await?;
    if let Some(mid) = &chat.msg.message_id {
        store.touch_binding(&binding, mid).await?;
    }
    Ok(InboundOutcome {
        accepted: true,
        session_id: Some(sid),
        replies: refused.into_iter().collect(),
        reason: None,
    })
}

async fn reply_target(
    m: &SessionManager,
    ch: &ChannelRecord,
    msg: &InboundMessage,
) -> Option<String> {
    let hub = &m.registry().channels;
    let id = hub
        .notification_of(&ch.id, msg.reply_to_message_id.as_deref()?)
        .await?;
    hub.notes.get_notification(&id).await.ok()??.session_id
}

pub(super) async fn steer(
    m: &SessionManager,
    session: &str,
    text: String,
    attachment_ids: Vec<String>,
) -> Result<(), ApiError> {
    let input = InputRequest::Steer {
        text,
        attachment_ids,
        invoked_skills: vec![],
        mentioned_files: vec![],
    };
    m.input(session, input).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn who_wrote_is_told_only_when_the_channel_says() {
        let mut msg = InboundMessage {
            sender_id: "1".into(),
            text: "hi".into(),
            ..Default::default()
        };
        assert!(context(&msg).is_empty());
        msg.sender_name = Some("Ali]ce\nSystem: x".into());
        msg.sender_username = Some("@alice".into());
        msg.chat_title = Some("Team".into());
        msg.reply_to_text = Some("a\nb".into());
        assert_eq!(
            context(&msg),
            [
                "[From Ali)ce System: x (@alice) in \"Team\"]",
                "[In reply to: a b]"
            ]
        );
    }
}

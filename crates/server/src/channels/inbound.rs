//! `InboundRouter`: what a bidirectional channel receives, guarded by its `chat_policy_json`.
//!
//! A chat message goes to the session its chat (and thread) is bound to, or to the session of
//! the notification it replies to. `/new`, `/bind`, `/unbind`, `/stop`, `/status` and `/help`
//! manage that from the chat. A button press answers an approval.

use std::sync::Arc;

use oort_agent::{ApprovalDecision, ProviderKind};
use oort_storage::notifications::ChannelRecord;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::adapter::{ChannelTarget, OutboundMessage};
use super::dispatch::{deliver, settled};
use super::rules::ChatPolicy;
use crate::api::{ApiError, CreateSessionRequest, InputRequest, PatchSessionRequest};
use crate::manager::SessionManager;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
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
    /// Empty for a sticker alone.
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
    /// `approve:<notification>` or `deny:<notification>`.
    pub action_id: String,
    #[serde(default)]
    pub payload: Option<Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum InboundEvent {
    Message(InboundMessage),
    Action(ActionCallback),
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

fn rejected(reason: impl Into<String>) -> InboundOutcome {
    InboundOutcome {
        reason: Some(reason.into()),
        ..Default::default()
    }
}

const HELP: &str = "Commands: /new <prompt> starts a session here, /bind <session id> links \
                    this chat to one, /unbind, /model [name], /stop, /status.";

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
    let input = InputRequest::Approval {
        call_id: call.to_string(),
        decision,
    };
    let answered = m.input(session, input).await;
    // Answered here or not, a call that no longer waits is settled.
    let list = hub
        .notes
        .resolve_approval_notifications(session, Some(call))
        .await?;
    let how = match (&answered, approve) {
        (Err(_), _) => "No longer waiting".to_string(),
        (Ok(()), true) => format!("Approved by {who}"),
        (Ok(()), false) => format!("Denied by {who}"),
    };
    settled(m, list, &how).await;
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
            let (approve, id) = match a.action_id.split_once(':') {
                Some(("approve", id)) => (true, id),
                Some(("deny", id)) => (false, id),
                _ => return Ok(rejected(format!("unknown action `{}`", a.action_id))),
            };
            let who = format!("{} ({})", a.sender_id, ch.name);
            match answer_approval(m, id, approve, &who).await {
                Ok(()) => Ok(InboundOutcome {
                    accepted: true,
                    ..Default::default()
                }),
                Err(e) => Ok(rejected(e.to_string())),
            }
        }
        InboundEvent::Message(mut msg) => {
            if let Err(reason) = policy.admit(&msg.sender_id, msg.is_direct, msg.mentioned_bot) {
                // Nothing is said to a stranger.
                return Ok(rejected(reason));
            }
            super::stickers::absorb(m, &mut msg).await;
            if msg.text.trim().is_empty() {
                return Ok(rejected("the message has no text"));
            }
            let out = message(m, &ch, &policy, &msg).await?;
            for text in &out.replies {
                let reply = OutboundMessage {
                    target: ChannelTarget {
                        chat_id: msg.chat_id.clone(),
                        thread_id: msg.thread_id.clone(),
                        reply_to_message_id: msg.message_id.clone(),
                    },
                    text: text.clone(),
                    severity: "info".into(),
                    ..Default::default()
                };
                deliver(m, ch.clone(), reply, None);
            }
            Ok(out)
        }
    }
}

async fn message(
    m: &Arc<SessionManager>,
    ch: &ChannelRecord,
    policy: &ChatPolicy,
    msg: &InboundMessage,
) -> Result<InboundOutcome, ApiError> {
    let store = &m.registry().channels.store;
    let thread = msg.thread_id.clone().unwrap_or_default();
    let bound = store.find_binding(&ch.id, &msg.chat_id, &thread).await?;
    let text = msg.text.trim();
    let say = |s: String, session: Option<String>| InboundOutcome {
        accepted: true,
        reason: None,
        session_id: session,
        replies: vec![s],
    };
    if let Some(cmd) = text.strip_prefix('/') {
        let (name, rest) = cmd
            .split_once(char::is_whitespace)
            .map(|(n, r)| (n, r.trim()))
            .unwrap_or((cmd, ""));
        return Ok(match name {
            "new" => {
                let title = rest.chars().take(60).collect::<String>();
                let agent = policy
                    .default_agent_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string);
                let base = CreateSessionRequest {
                    title: Some(title).filter(|t| !t.is_empty()),
                    approval_policy: Some(policy.default_approval.policy()),
                    project_id: policy.default_project_id.clone(),
                    ..Default::default()
                };
                let req = match agent {
                    // The agent brings its own model; a preset or provider does not apply.
                    Some(acp_agent_id) => CreateSessionRequest {
                        acp_agent_id: Some(acp_agent_id),
                        ..base
                    },
                    None => CreateSessionRequest {
                        preset_id: policy.default_preset_id.clone(),
                        provider_id: resolve_default_provider(m, policy).await?,
                        model: policy
                            .default_model
                            .as_deref()
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(str::to_string),
                        ..base
                    },
                };
                let id = m.create(req).await?;
                let b = store.bind_chat(&ch.id, &msg.chat_id, &thread, &id).await?;
                if !rest.is_empty() {
                    steer(m, &id, rest).await?;
                    if let Some(mid) = &msg.message_id {
                        store.touch_binding(&b.id, mid).await?;
                    }
                }
                let model_label = m
                    .store()
                    .load_state(&id)
                    .await
                    .ok()
                    .map(|s| format!(" ({})", s.meta.model))
                    .unwrap_or_default();
                say(format!("Started session {id}{model_label}."), Some(id))
            }
            "model" => match bound {
                Some(b) => {
                    if rest.is_empty() {
                        let meta = m.store().load_state(&b.session_id).await?.meta;
                        say(
                            format!("Current model: {} ({})", meta.model, meta.provider),
                            Some(b.session_id),
                        )
                    } else {
                        m.patch(
                            &b.session_id,
                            PatchSessionRequest {
                                model: Some(rest.to_string()),
                                ..Default::default()
                            },
                        )
                        .await?;
                        say(format!("Model set to {rest}."), Some(b.session_id))
                    }
                }
                None => say("This chat is not bound.".into(), None),
            },
            "bind" => {
                if rest.is_empty() {
                    return Ok(say("Usage: /bind <session id>".into(), None));
                }
                if oort_agent::is_private_session(rest) || m.store().load_state(rest).await.is_err()
                {
                    return Ok(say(format!("No session {rest}."), None));
                }
                store.bind_chat(&ch.id, &msg.chat_id, &thread, rest).await?;
                say(format!("Bound to session {rest}."), Some(rest.to_string()))
            }
            "unbind" => match bound {
                Some(b) => {
                    store.delete_binding(&ch.id, &b.id).await?;
                    say("Unbound.".into(), Some(b.session_id))
                }
                None => say("This chat is not bound.".into(), None),
            },
            "stop" => match bound {
                Some(b) => {
                    let stopped = m.cancel(&b.session_id).await?;
                    let s = if stopped {
                        "Stopped."
                    } else {
                        "Nothing is running."
                    };
                    say(s.into(), Some(b.session_id))
                }
                None => say("This chat is not bound.".into(), None),
            },
            "status" => match bound {
                Some(b) => {
                    let meta = m.store().load_state(&b.session_id).await?.meta;
                    let title = Some(meta.title).filter(|t| !t.is_empty());
                    let s = format!(
                        "{} · {} · {:?}",
                        title.unwrap_or_else(|| b.session_id.clone()),
                        meta.model,
                        meta.status
                    );
                    say(s, Some(b.session_id))
                }
                None => say("This chat is not bound.".into(), None),
            },
            _ => say(HELP.into(), None),
        });
    }
    // A reply to a notification goes to its session (and binds the chat to it).
    let session = match bound {
        Some(b) => Some((b.session_id, b.id)),
        None => match reply_target(m, ch, msg).await {
            Some(sid) => {
                let b = store.bind_chat(&ch.id, &msg.chat_id, &thread, &sid).await?;
                Some((sid, b.id))
            }
            None => None,
        },
    };
    let Some((sid, binding)) = session else {
        return Ok(say(
            format!("This chat is not bound to a session. {HELP}"),
            None,
        ));
    };
    if text.is_empty() {
        return Ok(rejected("empty message"));
    }
    steer(m, &sid, text).await?;
    if let Some(mid) = &msg.message_id {
        store.touch_binding(&binding, mid).await?;
    }
    Ok(InboundOutcome {
        accepted: true,
        session_id: Some(sid),
        ..Default::default()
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

async fn resolve_default_provider(
    m: &SessionManager,
    policy: &ChatPolicy,
) -> Result<Option<String>, ApiError> {
    if let Some(id) = policy
        .default_provider_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return Ok(Some(id.to_string()));
    }
    if policy.default_preset_id.is_some() {
        return Ok(None);
    }
    if let Some(pid) = policy
        .default_project_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        && let Ok(proj) = m.registry().projects.get_project(pid).await
        && (proj.default_preset_id.is_some() || proj.default_provider_id.is_some())
    {
        return Ok(None);
    }
    let enabled: Vec<_> = m
        .registry()
        .config
        .list_providers()
        .await?
        .into_iter()
        .filter(|p| p.is_enabled)
        .collect();
    Ok(enabled
        .iter()
        .find(|p| p.kind != ProviderKind::Mock)
        .or_else(|| enabled.first())
        .map(|p| p.id.clone()))
}

async fn steer(m: &SessionManager, session: &str, text: &str) -> Result<(), ApiError> {
    let input = InputRequest::Steer {
        text: text.to_string(),
        attachment_ids: vec![],
        invoked_skills: vec![],
        mentioned_files: vec![],
    };
    m.input(session, input).await
}

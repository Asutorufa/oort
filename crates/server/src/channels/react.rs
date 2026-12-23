//! `channel_react`: the model puts an emoji on a message of a chat its session is bound to, or
//! takes it off (#288).
//!
//! A session's tools are fixed when it starts and a chat can be bound later, so the tool is
//! always there and checks on each call what the session may reach.

use std::sync::Arc;

use async_trait::async_trait;
use oort_agent::{LocalTool, LocalToolExecutor, Tool, ToolContext, ToolError, ToolOutput};
use oort_channels::adapter::{ATTEMPT_TIMEOUT, ChannelAdapter, ChannelError, SentMessageRef};
use oort_channels::recent::Recent;
use oort_llm::ToolDefinition;
use oort_storage::notifications::{ChannelBinding, ChannelRecord};
use serde_json::{Value, json};

use super::ChannelHub;

pub const CHANNEL_REACT: &str = "channel_react";

const DESCRIPTION: &str = "React with an emoji to a message in the messaging-app chat (Telegram, \
Slack, …) this session is bound to, or take a reaction off. Without `message_id` it is the latest \
message received from the chat. Use it when a reaction says enough or adds warmth, not on every \
message; the user sees it at once, so do not announce it. Fails when the session is bound to no \
chat, or its channel has no reactions or not that emoji.";

/// Longest `emoji`: joined emoji, or a platform's name for a custom one.
const MAX_EMOJI: usize = 64;

pub struct ChannelReact {
    /// The session whose chats it reaches; absent while only freezing a catalog.
    pub target: Option<(Arc<ChannelHub>, String)>,
}

pub fn executor(target: Option<(Arc<ChannelHub>, String)>) -> LocalToolExecutor {
    LocalToolExecutor::new().with_tool(Arc::new(ChannelReact { target }))
}

impl Tool for ChannelReact {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition::new(
            CHANNEL_REACT,
            DESCRIPTION,
            json!({
                "type": "object",
                "properties": {
                    "emoji": { "type": "string", "description": "the emoji, e.g. '👍'" },
                    "message_id": { "type": "string", "description": "the platform's id of a message in the bound chat, as an earlier call returned it (default: the latest message received)" },
                    "remove": { "type": "boolean", "description": "take the reaction off (default false)" },
                    "channel_id": { "type": "string", "description": "only for a session bound to chats of several channels" }
                },
                "required": ["emoji"]
            }),
        )
    }

    /// Like an answer, it only reaches the session's own chat: nothing to approve.
    fn is_read_only(&self) -> bool {
        true
    }
}

fn failed(e: impl ToString) -> ToolError {
    ToolError::Failed(e.to_string())
}

fn text<'a>(args: &'a Value, key: &str) -> Result<Option<&'a str>, ToolError> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => Ok(Some(s.trim()).filter(|s| !s.is_empty())),
        Some(_) => Err(ToolError::InvalidArguments(format!(
            "`{key}` must be a string"
        ))),
    }
}

struct Bound {
    binding: ChannelBinding,
    channel: ChannelRecord,
}

impl Bound {
    fn has(&self, r: &Recent) -> bool {
        self.binding.channel_id == r.channel
            && self.binding.external_chat_id == r.chat
            // Not every platform names the thread of a message it sent.
            && r.thread.as_ref().is_none_or(|t| *t == self.binding.external_thread_id)
    }

    fn message(&self, id: &str) -> SentMessageRef {
        SentMessageRef {
            platform_message_id: id.into(),
            chat_id: self.binding.external_chat_id.clone(),
            thread_id: Some(self.binding.external_thread_id.clone()).filter(|t| !t.is_empty()),
        }
    }
}

/// The session's two-way chats that are switched on.
async fn chats(
    hub: &ChannelHub,
    session: &str,
    only: Option<&str>,
) -> Result<Vec<Bound>, ToolError> {
    let mut bindings = hub.store.session_bindings(session).await.map_err(failed)?;
    if bindings.is_empty() {
        return Err(failed("this session is not bound to a chat"));
    }
    if let Some(id) = only {
        bindings.retain(|b| b.channel_id == id);
        if bindings.is_empty() {
            return Err(failed(format!(
                "this session is not bound to a chat of channel `{id}`"
            )));
        }
    }
    let mut out = vec![];
    for binding in bindings {
        let channel = hub.store.get_channel(&binding.channel_id).await;
        if let Some(channel) = channel.map_err(failed)?
            && channel.enabled
            && channel.mode == "bidirectional"
        {
            out.push(Bound { binding, channel });
        }
    }
    if out.is_empty() {
        return Err(failed("the channel of the bound chat is switched off"));
    }
    Ok(out)
}

/// The message meant, and its chat.
fn pick<'a>(
    hub: &ChannelHub,
    session: &str,
    chats: &'a [Bound],
    message: Option<&str>,
) -> Result<(&'a Bound, SentMessageRef), ToolError> {
    if let Some(id) = message {
        return chats
            .iter()
            .find(|c| {
                let b = &c.binding;
                b.last_message_id.as_deref() == Some(id)
                    || hub
                        .recent
                        .find(&b.channel_id, &b.external_chat_id, id)
                        .is_some_and(|r| r.session == session && c.has(&r))
            })
            .map(|c| (c, c.message(id)))
            .ok_or_else(|| failed(format!("`{id}` is not a recent message of this session")));
    }
    // The binding learns of a message only after the turn began, so it may name the one before.
    let latest = hub
        .recent
        .latest_received(session, |r| chats.iter().any(|c| c.has(r)));
    if let Some(r) = latest
        && let Some(c) = chats.iter().find(|c| c.has(&r))
    {
        return Ok((c, c.message(&r.message)));
    }
    chats
        .iter()
        .filter_map(|c| Some((c, c.binding.last_message_id.as_deref()?)))
        .max_by_key(|(c, _)| c.binding.updated_at)
        .map(|(c, id)| (c, c.message(id)))
        .ok_or_else(|| failed("no message was received from the bound chat yet"))
}

async fn react(
    hub: &ChannelHub,
    session: &str,
    channel: &str,
    adapter: &dyn ChannelAdapter,
    to: &SentMessageRef,
    emoji: &str,
    remove: bool,
) -> Result<(), ChannelError> {
    // Many platforms keep one reaction of a bot per message: Oort's own marks would replace the
    // model's, so they go first and do not come back.
    let mark = match remove {
        true => None,
        false => hub.acks.lift(session, channel, adapter, to).await,
    };
    let r = tokio::time::timeout(ATTEMPT_TIMEOUT, adapter.react(to, emoji, remove, None))
        .await
        .unwrap_or(Err(ChannelError::Timeout));
    if r.is_err()
        && let Some(mark) = mark
    {
        hub.acks.put_back(session, mark);
    }
    r
}

#[async_trait]
impl LocalTool for ChannelReact {
    async fn run(&self, args: Value, _ctx: ToolContext) -> Result<ToolOutput, ToolError> {
        let emoji = text(&args, "emoji")?
            .ok_or_else(|| ToolError::InvalidArguments("missing string argument `emoji`".into()))?;
        if emoji.chars().count() > MAX_EMOJI || emoji.chars().any(char::is_control) {
            return Err(ToolError::InvalidArguments(
                "`emoji` must be one emoji".into(),
            ));
        }
        let remove = match args.get("remove") {
            None | Some(Value::Null) => false,
            Some(v) => v.as_bool().ok_or_else(|| {
                ToolError::InvalidArguments("`remove` must be true or false".into())
            })?,
        };
        let (hub, session) = self
            .target
            .as_ref()
            .ok_or_else(|| failed("no session to react for"))?;

        let chats = chats(hub, session, text(&args, "channel_id")?).await?;
        let (chat, to) = pick(hub, session, &chats, text(&args, "message_id")?)?;
        let ch = &chat.channel;
        let adapter = hub.adapter(ch).map_err(failed)?;
        if !adapter.capabilities().reactions {
            return Err(failed(format!(
                "the channel \"{}\" does not support reactions",
                ch.name
            )));
        }
        react(hub, session, &ch.id, adapter.as_ref(), &to, emoji, remove)
            .await
            .map_err(|e| failed(format!("the reaction was not set: {e}")))?;
        Ok(ToolOutput::ok(
            json!({
                "status": if remove { "removed" } else { "added" },
                "emoji": emoji,
                "message_id": to.platform_message_id,
                "channel_id": ch.id,
            })
            .to_string(),
        ))
    }
}

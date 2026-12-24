//! What a bot can do about writing to its chat first: make, list and cancel notes to come back to
//! something, and in the session where it decides ([`super::decide`]) send a message.
//!
//! All of them count as read-only, like an answer in the chat: they reach only the bot's own chat,
//! under its limits, and nothing outside is changed.

use std::collections::BTreeMap;
use std::sync::{Arc, Weak};

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use oort_agent::{LocalTool, LocalToolExecutor, StoreError, Tool, ToolContext, ToolError};
use oort_agent::{ToolOutput, is_private_session};
use oort_llm::ToolDefinition;
use oort_proactive::dream::{MAX_NOTE, Topic};
use oort_proactive::when;
use oort_storage::proactive::{ChatKey, FollowUp, NewFollowUp};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::gate::Bot;
use crate::channels::proactive::DirectChat;
use crate::manager::SessionManager;
use crate::registry::Registry;

pub const SCHEDULE: &str = "schedule_followup";
pub const LIST: &str = "list_followups";
pub const CANCEL: &str = "cancel_followup";
pub const SCRATCHPAD: &str = "outreach_scratchpad";
pub const SAVE_NOTES: &str = "save_notes";
pub const SEND: &str = "send_proactive_message";

/// Longest note and topic (characters).
const MAX_INTENT: usize = 500;
const MAX_TOPIC: usize = 60;
const MAX_MESSAGE: usize = 4000;
pub const MAX_SCRATCHPAD: usize = 4000;

/// Which of the tools a session has.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Offer {
    #[default]
    Nothing,
    FollowUps,
    /// Without the follow-up tools: one that made the next would never end.
    Decide,
    /// Only the tool that saves the notes of the night.
    Dream,
}

impl Offer {
    pub fn is_nothing(&self) -> bool {
        *self == Self::Nothing
    }

    /// What a new session with the bot gets.
    pub async fn to_bot(reg: &Registry, bot: &str) -> Result<Self, StoreError> {
        let settings = reg.outreach.proactive_settings(bot).await?;
        Ok(match settings {
            Some(s) if s.enabled => Self::FollowUps,
            _ => Self::Nothing,
        })
    }

    /// What a session got when its catalog was frozen.
    pub fn of(frozen: &[ToolDefinition]) -> Self {
        let has = |n: &str| frozen.iter().any(|d| d.name == n);
        match () {
            _ if has(SAVE_NOTES) => Self::Dream,
            _ if has(SEND) => Self::Decide,
            _ if has(SCHEDULE) => Self::FollowUps,
            _ => Self::Nothing,
        }
    }
}

/// `session`: absent while only freezing a catalog.
pub fn executor(offer: Offer, reg: &Registry, session: Option<&str>) -> Option<LocalToolExecutor> {
    let at = |kind| {
        let target = session.and_then(|s| Some((reg.session_manager()?, s.to_string())));
        Arc::new(OutreachTool { kind, target })
    };
    let tools = LocalToolExecutor::new();
    match offer {
        Offer::Nothing => None,
        Offer::Dream => Some(tools.with_tool(at(Kind::Notes))),
        Offer::Decide => Some(
            tools
                .with_tool(at(Kind::Send))
                .with_tool(at(Kind::Scratchpad)),
        ),
        Offer::FollowUps => Some(
            tools
                .with_tool(at(Kind::Schedule))
                .with_tool(at(Kind::List))
                .with_tool(at(Kind::Cancel))
                .with_tool(at(Kind::Scratchpad)),
        ),
    }
}

#[derive(Clone, Copy)]
enum Kind {
    Schedule,
    List,
    Cancel,
    Scratchpad,
    Send,
    Notes,
}

struct OutreachTool {
    kind: Kind,
    target: Option<(Weak<SessionManager>, String)>,
}

impl Tool for OutreachTool {
    fn definition(&self) -> ToolDefinition {
        match self.kind {
            Kind::Schedule => ToolDefinition::new(
                SCHEDULE,
                "Make a note to come back to something in this chat later, by yourself: an exam \
                 tomorrow, a parcel that should arrive, something the user wanted to think \
                 about. At that time you see the note and the conversation again \
                 and decide whether a message is still worth it, so it may be late or never \
                 come: for reminders the user relies on, say so. Use it sparingly, when a \
                 considerate person would ask again; no need to announce it. Works only in a \
                 chat with nobody but the user.",
                json!({
                    "type": "object",
                    "properties": {
                        "intent": { "type": "string", "description": "what to come back to and why, with the context you will need then (at most 500 characters)" },
                        "at": { "type": "string", "description": "when, as the user's local time, e.g. 2026-12-24T18:30; or RFC 3339 with an offset" },
                        "in_minutes": { "type": "integer", "description": "instead of `at`: minutes from now" },
                        "topic_key": { "type": "string", "description": "short name of the topic, e.g. `exam`: a pending note with the same one is replaced" }
                    },
                    "required": ["intent"]
                }),
            ),
            Kind::List => ToolDefinition::new(
                LIST,
                "List your pending notes to come back to something in this chat.",
                json!({ "type": "object", "properties": {} }),
            ),
            Kind::Cancel => ToolDefinition::new(
                CANCEL,
                "Drop a pending note to come back to something: when it is settled, or the user \
                 does not want to be asked.",
                json!({
                    "type": "object",
                    "properties": {
                        "id": { "type": "string", "description": "its `id`" },
                        "topic_key": { "type": "string", "description": "or its `topic_key`" }
                    }
                }),
            ),
            Kind::Scratchpad => ToolDefinition::new(
                SCRATCHPAD,
                "Your scratchpad for writing to the user first: what is going on with them, what \
                 could be worth asking about, what they do not want to hear. You see it each \
                 time you decide whether to write. Without `text` it returns what is there; \
                 `text` replaces all of it, so read it first and keep it short. The user can \
                 read it. Lasting facts belong into memory instead. Does not work in a group \
                 chat.",
                json!({
                    "type": "object",
                    "properties": {
                        "text": { "type": "string", "description": "the whole new content (at most 4000 characters)" }
                    }
                }),
            ),
            Kind::Notes => {
                let note = |t: Topic| {
                    (
                        t.key().to_string(),
                        json!({ "type": "string", "description": t.about() }),
                    )
                };
                let notes: serde_json::Map<String, Value> =
                    Topic::ALL.map(note).into_iter().collect();
                ToolDefinition::new(
                    SAVE_NOTES,
                    "Save your notes. Each one given replaces the whole old text; an empty one \
                     removes the note.",
                    json!({ "type": "object", "properties": notes }),
                )
            }
            Kind::Send => ToolDefinition::new(
                SEND,
                "Send the user one message in your chat with them. Only what you pass here \
                 reaches them. Works once.",
                json!({
                    "type": "object",
                    "properties": {
                        "text": { "type": "string", "description": "the message, as you would write it in the chat" }
                    },
                    "required": ["text"]
                }),
            ),
        }
    }

    fn is_read_only(&self) -> bool {
        true
    }
}

fn failed(e: impl ToString) -> ToolError {
    ToolError::Failed(e.to_string())
}

fn invalid(e: impl ToString) -> ToolError {
    ToolError::InvalidArguments(e.to_string())
}

/// A string argument of at most `max` characters; an empty one counts as absent.
fn text(args: &Value, key: &str, max: usize) -> Result<Option<String>, ToolError> {
    let s = match args.get(key) {
        None | Some(Value::Null) => return Ok(None),
        Some(Value::String(s)) => s.trim(),
        Some(_) => return Err(invalid(format!("`{key}` must be a string"))),
    };
    if s.chars().count() > max {
        return Err(invalid(format!("`{key}` is longer than {max} characters")));
    }
    Ok(Some(s.to_string()).filter(|s| !s.is_empty()))
}

/// The bot of a session and its chat: the direct one it is bound to, or itself in the web UI.
async fn place(m: &SessionManager, session: &str) -> Result<(Bot, ChatKey), ToolError> {
    if is_private_session(session) {
        return Err(failed("not in a private chat"));
    }
    let bot = Bot::of_session(m, session).await.map_err(failed)?;
    let bot = bot.ok_or_else(|| failed("this session has no bot"))?;
    let store = &m.registry().channels.store;
    let mut bindings = store.session_bindings(session).await.map_err(failed)?;
    if bindings.is_empty() {
        let web = m.registry().outreach.web_chat(session).await;
        bindings.extend(web.map_err(failed)?);
    }
    bindings.sort_by_key(|b| std::cmp::Reverse(b.last_inbound_at));
    let mut why = "this session is no chat with the user".to_string();
    for b in bindings {
        match DirectChat::of(m, b).await {
            Ok(c) => return Ok((bot, ChatKey::from(&c.binding))),
            Err(e) => why = e.to_string(),
        }
    }
    Err(failed(why))
}

fn shown(f: &FollowUp, bot: &Bot) -> Value {
    let at = DateTime::from_timestamp_millis(f.next_at).unwrap_or_default();
    json!({
        "id": f.id,
        "at": at.with_timezone(&bot.tz).format("%Y-%m-%dT%H:%M %Z").to_string(),
        "intent": f.intent,
        "topic_key": f.topic_key,
    })
}

/// The bot's pending notes in the chat.
async fn pending(
    m: &SessionManager,
    bot: &Bot,
    chat: &ChatKey,
) -> Result<Vec<FollowUp>, ToolError> {
    let mut all = (m.registry().followups.chat_followups(chat).await).map_err(failed)?;
    all.retain(|f| f.bot_id == bot.id);
    Ok(all)
}

async fn schedule(m: &SessionManager, session: &str, args: &Value) -> Result<Value, ToolError> {
    let intent = text(args, "intent", MAX_INTENT)?
        .ok_or_else(|| invalid("missing string argument `intent`"))?;
    let topic_key = text(args, "topic_key", MAX_TOPIC)?.map(|t| t.to_lowercase());
    let at = text(args, "at", 40)?;
    let in_minutes = match args.get("in_minutes") {
        None | Some(Value::Null) => None,
        Some(v) => Some(
            v.as_i64()
                .ok_or_else(|| invalid("`in_minutes` must be a whole number"))?,
        ),
    };
    let (bot, chat) = place(m, session).await?;
    let state = (m.registry().outreach.chat_state(&bot.id, &chat).await).map_err(failed)?;
    if !bot.settings.enabled || state.muted {
        return Err(failed(
            "the user does not want to be written to first here; do not offer it",
        ));
    }
    let now = Utc::now();
    let due = when::due(at.as_deref(), in_minutes, now, bot.tz).map_err(invalid)?;
    let new = NewFollowUp {
        id: crate::new_id(),
        bot_id: bot.id.clone(),
        chat,
        session_id: session.into(),
        intent,
        topic_key,
        due_at: when::jitter(due, now, super::random()).timestamp_millis(),
    };
    let added = m.registry().followups.add_followup(&new, when::MAX_PENDING);
    let f = added.await.map_err(failed)?.ok_or_else(|| {
        failed(format!(
            "{} notes are pending already; cancel one that matters less",
            when::MAX_PENDING
        ))
    })?;
    Ok(json!({ "status": "scheduled", "followup": shown(&f, &bot) }))
}

async fn cancel(m: &SessionManager, session: &str, args: &Value) -> Result<Value, ToolError> {
    let id = text(args, "id", 100)?;
    let topic = text(args, "topic_key", MAX_TOPIC)?.map(|t| t.to_lowercase());
    if id.is_none() && topic.is_none() {
        return Err(invalid("give `id` or `topic_key`"));
    }
    let (bot, chat) = place(m, session).await?;
    let found = pending(m, &bot, &chat).await?.into_iter().find(|f| {
        id.as_ref().is_none_or(|id| *id == f.id) && (topic.is_none() || topic == f.topic_key)
    });
    let f = found.ok_or_else(|| failed("no such pending note"))?;
    let why = Some("cancelled by the bot");
    let ended = m.registry().followups.end_followup(&f.id, "cancelled", why);
    if !ended.await.map_err(failed)? {
        return Err(failed("no such pending note"));
    }
    Ok(json!({ "status": "cancelled", "id": f.id }))
}

async fn scratchpad(m: &SessionManager, session: &str, args: &Value) -> Result<Value, ToolError> {
    let store = &m.registry().bot_state;
    // It is about the user, and what it says goes into every decision: nothing for others to read
    // or write.
    if is_private_session(session) || store.may_have_others(session).await.map_err(failed)? {
        return Err(failed("the scratchpad is only for direct chats"));
    }
    let bot = Bot::of_session(m, session).await.map_err(failed)?;
    let bot = bot.ok_or_else(|| failed("this session has no bot"))?;
    if args.get("text").is_none_or(Value::is_null) {
        let text = store.scratchpad(&bot.id).await.map_err(failed)?;
        return Ok(json!({ "text": text }));
    }
    let text = text(args, "text", MAX_SCRATCHPAD)?.unwrap_or_default();
    store
        .save_scratchpad(&bot.id, &text)
        .await
        .map_err(failed)?;
    Ok(json!({ "status": "saved" }))
}

async fn save_notes(m: &SessionManager, session: &str, args: &Value) -> Result<Value, ToolError> {
    let notes = (m.registry().decisions.notes(session))
        .ok_or_else(|| failed("the night this session was for is over"))?;
    let mut texts = BTreeMap::new();
    for t in Topic::ALL {
        if args.get(t.key()).is_some_and(|v| !v.is_null()) {
            let text = text(args, t.key(), MAX_NOTE)?.unwrap_or_default();
            texts.insert(t.key(), text);
        }
    }
    if texts.is_empty() {
        return Err(invalid("no note given"));
    }
    notes.save(m, &texts).await.map_err(failed)?;
    Ok(json!({ "status": "saved" }))
}

async fn send(m: &Arc<SessionManager>, session: &str, args: &Value) -> Result<Value, ToolError> {
    let text = text(args, "text", MAX_MESSAGE)?
        .ok_or_else(|| invalid("missing string argument `text`"))?;
    let decision = (m.registry().decisions.get(session))
        .ok_or_else(|| failed("the decision made in this session is over"))?;
    decision.send(m, &text).await.map_err(|e| {
        failed(format!(
            "not sent: {e}. Do not try again; end here with a short answer"
        ))
    })?;
    Ok(json!({ "status": "sent" }))
}

#[async_trait]
impl LocalTool for OutreachTool {
    async fn run(&self, args: Value, _ctx: ToolContext) -> Result<ToolOutput, ToolError> {
        let gone = || failed("no session to do this in");
        let (m, session) = self.target.as_ref().ok_or_else(gone)?;
        let m = m.upgrade().ok_or_else(gone)?;
        let out = match self.kind {
            Kind::Schedule => schedule(&m, session, &args).await?,
            Kind::List => {
                let (bot, chat) = place(&m, session).await?;
                let all = pending(&m, &bot, &chat).await?;
                json!({ "followups": all.iter().map(|f| shown(f, &bot)).collect::<Vec<_>>() })
            }
            Kind::Cancel => cancel(&m, session, &args).await?,
            Kind::Scratchpad => scratchpad(&m, session, &args).await?,
            Kind::Notes => save_notes(&m, session, &args).await?,
            Kind::Send => send(&m, session, &args).await?,
        };
        Ok(ToolOutput::ok(out.to_string()))
    }
}

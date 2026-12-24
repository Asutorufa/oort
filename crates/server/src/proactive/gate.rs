//! Whether a bot may write to a chat now, asked before spending a token and again right before
//! sending.

use std::collections::HashMap;
use std::sync::Arc;

use chrono::{DateTime, Utc};
use chrono_tz::Tz;
use oort_channels::rules::parse_quiet_hours;
use oort_proactive::{Block, Facts, check, clock, unanswered};
use oort_storage::notifications::ChannelBinding;
use oort_storage::proactive::{ChatKey, ChatState, ProactiveSettings};

use crate::api::{ApiError, SessionBot};
use crate::automation::parse_zone;
use crate::channels::proactive::{self as chats, DirectChat};
use crate::manager::SessionManager;

/// A bot and how it may write first.
#[derive(Debug, Clone)]
pub struct Bot {
    pub id: String,
    pub name: String,
    pub settings: ProactiveSettings,
    pub tz: Tz,
}

impl Bot {
    pub async fn load(m: &SessionManager, id: &str) -> Result<Self, ApiError> {
        let reg = m.registry();
        let preset = reg.config.get_preset(id).await?;
        if !preset.bot.is_bot {
            return Err(ApiError::BadRequest(format!("`{id}` is not a bot")));
        }
        let settings = reg.outreach.proactive_settings(id).await?;
        let settings = settings.unwrap_or_default();
        Ok(Self {
            id: preset.id.clone(),
            name: crate::bots::display_name(&preset).to_string(),
            tz: parse_zone(&settings.timezone).map_err(ApiError::Internal)?,
            settings,
        })
    }

    /// The bot a session talks to; `None` without one, or when it is gone.
    pub async fn of_session(m: &SessionManager, session: &str) -> Result<Option<Self>, ApiError> {
        let meta = m.store().load_state(session).await?.meta;
        let Some(id) = SessionBot::id_of(&meta) else {
            return Ok(None);
        };
        match Self::load(m, id).await {
            Ok(b) => Ok(Some(b)),
            Err(ApiError::NotFound(_) | ApiError::BadRequest(_)) => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// `22:00-08:00 (Asia/Tokyo)`
    pub fn quiet_label(&self) -> Option<String> {
        let q = self.settings.quiet_hours.as_deref()?;
        parse_quiet_hours(q)?;
        Some(format!("{q} ({})", self.settings.timezone))
    }
}

fn time(ms: Option<i64>) -> Option<DateTime<Utc>> {
    DateTime::from_timestamp_millis(ms?)
}

/// What is known about a bot in a chat.
#[derive(Debug, Clone)]
pub struct Standing {
    pub facts: Facts,
    state: ChatState,
}

pub async fn standing(
    m: &SessionManager,
    bot: &Bot,
    chat: &ChannelBinding,
    now: DateTime<Utc>,
) -> Result<Standing, ApiError> {
    let store = &m.registry().outreach;
    let state = store.chat_state(&bot.id, &ChatKey::from(chat)).await?;
    let since = clock::day_start(now, bot.tz).timestamp_millis();
    let (sent_today, spent_today_usd) = store.outreach_since(&bot.id, since).await?;
    // In the chat, also before a `/new`, or in its session.
    let last_user_at = time(
        store
            .last_user_message(&chat.session_id)
            .await?
            .max(chat.last_inbound_at),
    );
    let last_sent_at = time(state.last_sent_at);
    let facts = Facts {
        muted: state.muted,
        sent_today,
        spent_today_usd,
        last_sent_at,
        unanswered: unanswered(state.unanswered, last_sent_at, last_user_at),
        last_user_at,
    };
    Ok(Standing { facts, state })
}

/// `Ok(Err(_))`: not now, and why.
pub async fn allowed(
    m: &SessionManager,
    bot: &Bot,
    chat: &ChannelBinding,
) -> Result<Result<(), Block>, ApiError> {
    let now = Utc::now();
    let s = standing(m, bot, chat, now).await?;
    Ok(check(&bot.settings, bot.tz, &s.facts, now))
}

/// The chat as it was when the bot began to think about it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Seen {
    pub session_id: String,
    /// Messages in the session: any new one, wherever it came from, makes what the bot was
    /// about to say stale.
    pub messages: usize,
    pub last_inbound_at: Option<i64>,
}

impl Seen {
    pub async fn now(m: &SessionManager, chat: &ChannelBinding) -> Result<Self, ApiError> {
        let stored = m.store().load_state(&chat.session_id).await?;
        Ok(Self {
            session_id: chat.session_id.clone(),
            messages: stored.state.messages().len(),
            last_inbound_at: chat.last_inbound_at,
        })
    }
}

/// Sends `text` as what the run `run` decided to say, if the chat is as `seen` and every limit
/// still allows it. At most once per run.
pub async fn send(
    m: &Arc<SessionManager>,
    bot: &str,
    run: &str,
    chat: &ChannelBinding,
    seen: &Seen,
    text: &str,
) -> Result<(), ApiError> {
    let store = &m.registry().outreach;
    // Switched off or changed since the run began.
    let bot = Bot::load(m, bot).await?;
    let mut before = None;
    let sent = chats::send(m, chat, text, bot.tz, async |to: &DirectChat| {
        if Seen::now(m, &to.binding).await? != *seen {
            return Err(ApiError::Conflict(
                "the conversation went on in the meantime".into(),
            ));
        }
        let now = Utc::now();
        let s = standing(m, &bot, &to.binding, now).await?;
        check(&bot.settings, bot.tz, &s.facts, now)
            .map_err(|b| ApiError::Conflict(b.reason.to_string()))?;
        let since = clock::day_start(now, bot.tz).timestamp_millis();
        let count = s.facts.unanswered + 1;
        let limit = bot.settings.daily_limit;
        if !store
            .claim_outreach(run, text.trim(), count, since, limit)
            .await?
        {
            return Err(ApiError::Conflict(
                "a message was sent already, or today's limit is reached".into(),
            ));
        }
        before = Some(s.state);
        Ok(())
    })
    .await;
    if let (Err(_), Some(before)) = (&sent, before) {
        store.release_outreach(run, &before).await?;
    }
    sent.map(drop)
}

/// The chats of the bot it may write to, the one last heard from first: direct ones, neither
/// muted nor archived.
pub async fn open_chats(m: &SessionManager, bot: &str) -> Result<Vec<DirectChat>, ApiError> {
    let reg = m.registry();
    let channels = reg.channels.store.list_channels().await?.into_iter();
    let channels: HashMap<_, _> = channels.map(|c| (c.id.clone(), c)).collect();
    let chats = reg.outreach.bot_chats(bot).await?.into_iter();
    Ok(chats
        .filter(|c| !c.state.muted && !c.archived)
        .filter_map(|c| {
            let channel = channels.get(&c.binding.channel_id).cloned();
            DirectChat::on(channel, c.binding).ok()
        })
        .collect())
}

/// Where the bot looks whether there is something to say: the chat chosen for it, or while that
/// one is not open the one last heard from.
pub async fn heartbeat_chat(m: &SessionManager, bot: &Bot) -> Result<Option<DirectChat>, ApiError> {
    let mut chats = open_chats(m, &bot.id).await?;
    let chosen = bot.settings.heartbeat_chat();
    let i = chats
        .iter()
        .position(|c| chosen.as_ref() == Some(&ChatKey::from(&c.binding)))
        .unwrap_or(0);
    Ok((i < chats.len()).then(|| chats.swap_remove(i)))
}

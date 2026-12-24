//! - `GET /api/bots/{id}/proactive` — settings, the bot's chats and its latest runs
//! - `PUT /api/bots/{id}/proactive` — any part of the settings; `heartbeat_channel_id`,
//!   `heartbeat_chat_id` and `heartbeat_thread_id` choose the chat of the looks, `null` none
//! - `DELETE /api/bots/{id}/proactive/followups/{followup}` — drops a pending follow-up
//! - `PUT /api/bots/{id}/proactive/scratchpad` — `{text}`
//! - `POST /api/bots/{id}/proactive/mute` — `{channel_id, chat_id, thread_id?, muted}`

use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;

use axum::Router;
use axum::extract::{Json, Path, State};
use axum::routing::{delete, get, post, put};
use chrono::{DateTime, Utc};
use oort_storage::notifications::WEB_CHANNEL;
use oort_storage::proactive::{ChatKey, FollowUp, ProactiveRun, ProactiveSettings};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::gate::{Bot, open_chats};
use crate::api::ApiError;
use crate::automation::{merged, parse_zone};
use crate::manager::SessionManager;

const RUNS: i64 = 20;

type AppState = Arc<SessionManager>;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/bots/{id}/proactive", get(show).put(update))
        .route("/bots/{id}/proactive/mute", post(mute))
        .route("/bots/{id}/proactive/scratchpad", put(scratchpad))
        .route(
            "/bots/{id}/proactive/followups/{followup}",
            delete(cancel_followup),
        )
}

/// A messaging-app chat bound to a session with the bot, or such a session in the web UI.
#[derive(Debug, Serialize)]
struct ChatView {
    #[serde(flatten)]
    chat: ChatKey,
    channel: String,
    /// The session itself is the chat.
    is_web: bool,
    /// The session's.
    title: String,
    session_id: String,
    /// `None`: not known until its next message. Only direct chats get anything.
    is_direct: Option<bool>,
    muted: bool,
    /// Nothing about the chat itself stands against a message: looks can be sent there.
    open: bool,
    unanswered: u32,
    /// Unix milliseconds, like every time here.
    last_sent_at: Option<i64>,
    last_user_at: Option<i64>,
}

#[derive(Debug, Serialize)]
struct View {
    /// Whether the settings were ever saved; the defaults otherwise.
    configured: bool,
    settings: ProactiveSettings,
    sent_today: u32,
    spent_today_usd: f64,
    chats: Vec<ChatView>,
    /// Pending ones, the next first.
    followups: Vec<FollowUp>,
    runs: Vec<ProactiveRun>,
    next_heartbeat_at: Option<i64>,
    next_dream_at: Option<i64>,
    scratchpad: String,
}

async fn view(m: &SessionManager, id: &str) -> Result<View, ApiError> {
    let bot = Bot::load(m, id).await?;
    let reg = m.registry();
    let configured = reg.outreach.proactive_settings(id).await?.is_some();
    let now = Utc::now();
    let mut chats = vec![];
    let channels = reg.channels.store.list_channels().await?.into_iter();
    let channels: HashMap<_, _> = channels.map(|c| (c.id, c.name)).collect();
    let open = open_chats(m, id).await?;
    let open: BTreeSet<_> = open.iter().map(|c| ChatKey::from(&c.binding)).collect();
    let time = |ms: Option<i64>| DateTime::from_timestamp_millis(ms?);
    for c in reg.outreach.bot_chats(id).await? {
        let (chat, s) = (c.key(), c.state);
        let unanswered = oort_proactive::unanswered;
        chats.push(ChatView {
            channel: channels.get(&chat.channel_id).cloned().unwrap_or_default(),
            is_web: chat.channel_id == WEB_CHANNEL,
            title: c.title,
            session_id: c.binding.session_id,
            is_direct: c.binding.is_direct,
            muted: s.muted,
            open: open.contains(&chat),
            unanswered: unanswered(s.unanswered, time(s.last_sent_at), time(c.last_user_at)),
            last_sent_at: s.last_sent_at,
            last_user_at: c.last_user_at,
            chat,
        });
    }
    let since = oort_proactive::clock::day_start(now, bot.tz).timestamp_millis();
    let (sent_today, spent_today_usd) = reg.outreach.outreach_since(id, since).await?;
    let looks = bot.settings.enabled && bot.settings.heartbeats_per_day > 0;
    let dreams = bot.settings.dreaming;
    Ok(View {
        configured,
        settings: bot.settings,
        sent_today,
        spent_today_usd,
        chats,
        followups: reg.followups.pending_followups(id).await?,
        runs: reg.outreach.list_outreach(id, RUNS).await?,
        next_heartbeat_at: match looks {
            true => reg.bot_state.next_heartbeat(id).await?,
            false => None,
        },
        next_dream_at: match dreams {
            true => reg.dreams.dream_plan(id).await?.next_dream_at,
            false => None,
        },
        scratchpad: reg.bot_state.scratchpad(id).await?,
    })
}

async fn show(State(m): State<AppState>, Path(id): Path<String>) -> Result<Json<View>, ApiError> {
    Ok(Json(view(&m, &id).await?))
}

async fn update(
    State(m): State<AppState>,
    Path(id): Path<String>,
    Json(patch): Json<Value>,
) -> Result<Json<View>, ApiError> {
    let bot = Bot::load(&m, &id).await?;
    let mut s: ProactiveSettings = merged(&bot.settings, patch)?;
    s.timezone = s.timezone.trim().to_string();
    parse_zone(&s.timezone).map_err(ApiError::BadRequest)?;
    s.quiet_hours = crate::automation::nonempty(s.quiet_hours);
    s.heartbeat_thread_id = s.heartbeat_thread_id.filter(|t| !t.is_empty());
    oort_proactive::validate(&s).map_err(ApiError::BadRequest)?;
    // One chosen before may be closed by now; it stays the choice.
    if let Some(chat) = s.heartbeat_chat()
        && Some(&chat) != bot.settings.heartbeat_chat().as_ref()
        && !(open_chats(&m, &id).await?.iter()).any(|c| ChatKey::from(&c.binding) == chat)
    {
        return Err(ApiError::BadRequest(
            "the bot cannot write first in that chat".into(),
        ));
    }
    m.registry()
        .outreach
        .save_proactive_settings(&id, &s)
        .await?;
    let plan = |s: &ProactiveSettings| {
        let (quiet, zone) = (s.quiet_hours.clone(), s.timezone.clone());
        (s.enabled, s.heartbeats_per_day, quiet, zone)
    };
    if plan(&s) != plan(&bot.settings) {
        m.registry().bot_state.plan_heartbeat(&id, None).await?;
    }
    if (s.dreaming, &s.timezone) != (bot.settings.dreaming, &bot.settings.timezone) {
        let store = &m.registry().dreams;
        let mut plan = store.dream_plan(&id).await?;
        // Planned anew within seconds.
        plan.next_dream_at = None;
        if !bot.settings.dreaming {
            // What was said while it was off stays unread.
            plan.dreamt_until = None;
        }
        store.plan_dream(&id, plan).await?;
    }
    Ok(Json(view(&m, &id).await?))
}

async fn cancel_followup(
    State(m): State<AppState>,
    Path((id, followup)): Path<(String, String)>,
) -> Result<Json<View>, ApiError> {
    let store = &m.registry().followups;
    let mut pending = store.pending_followups(&id).await?.into_iter();
    if !pending.any(|f| f.id == followup)
        || !store
            .end_followup(&followup, "cancelled", Some("cancelled by the user"))
            .await?
    {
        return Err(ApiError::NotFound("no such pending follow-up".into()));
    }
    Ok(Json(view(&m, &id).await?))
}

#[derive(Debug, Deserialize)]
struct Scratchpad {
    text: String,
}

async fn scratchpad(
    State(m): State<AppState>,
    Path(id): Path<String>,
    Json(r): Json<Scratchpad>,
) -> Result<Json<View>, ApiError> {
    let text = r.text.trim();
    if text.chars().count() > super::tools::MAX_SCRATCHPAD {
        return Err(ApiError::BadRequest(format!(
            "the scratchpad is at most {} characters",
            super::tools::MAX_SCRATCHPAD
        )));
    }
    Bot::load(&m, &id).await?;
    m.registry().bot_state.save_scratchpad(&id, text).await?;
    Ok(Json(view(&m, &id).await?))
}

#[derive(Debug, Deserialize)]
struct MuteRequest {
    channel_id: String,
    chat_id: String,
    #[serde(default)]
    thread_id: String,
    muted: bool,
}

async fn mute(
    State(m): State<AppState>,
    Path(id): Path<String>,
    Json(r): Json<MuteRequest>,
) -> Result<Json<View>, ApiError> {
    let chat = ChatKey {
        channel_id: r.channel_id,
        chat_id: r.chat_id,
        thread_id: r.thread_id,
    };
    Bot::load(&m, &id).await?;
    let chats = m.registry().outreach.bot_chats(&id).await?;
    if !chats.iter().any(|c| c.key() == chat) {
        return Err(ApiError::NotFound("the bot has no such chat".into()));
    }
    super::set_muted(&m, &chat, r.muted).await?;
    Ok(Json(view(&m, &id).await?))
}

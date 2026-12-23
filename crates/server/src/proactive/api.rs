//! - `GET /api/bots/{id}/proactive` — settings, the bot's chats and its latest runs
//! - `PUT /api/bots/{id}/proactive` — any part of the settings
//! - `DELETE /api/bots/{id}/proactive/followups/{followup}` — drops a pending follow-up
//! - `POST /api/bots/{id}/proactive/mute` — `{channel_id, chat_id, thread_id?, muted}`

use std::sync::Arc;

use axum::Router;
use axum::extract::{Json, Path, State};
use axum::routing::{delete, get, post};
use chrono::Utc;
use oort_storage::proactive::{ChatKey, FollowUp, ProactiveRun, ProactiveSettings};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::gate::{Bot, standing};
use crate::api::ApiError;
use crate::automation::{merged, parse_zone};
use crate::manager::SessionManager;

const RUNS: i64 = 20;

type AppState = Arc<SessionManager>;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/bots/{id}/proactive", get(show).put(update))
        .route("/bots/{id}/proactive/mute", post(mute))
        .route(
            "/bots/{id}/proactive/followups/{followup}",
            delete(cancel_followup),
        )
}

/// A chat bound to a session with the bot.
#[derive(Debug, Serialize)]
struct ChatView {
    #[serde(flatten)]
    chat: ChatKey,
    channel: String,
    session_id: String,
    /// `None`: not known until its next message. Only direct chats get anything.
    is_direct: Option<bool>,
    muted: bool,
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
}

async fn view(m: &SessionManager, id: &str) -> Result<View, ApiError> {
    let bot = Bot::load(m, id).await?;
    let reg = m.registry();
    let configured = reg.outreach.proactive_settings(id).await?.is_some();
    let now = Utc::now();
    let mut chats = vec![];
    for b in reg.outreach.bot_chats(id).await? {
        let f = standing(m, &bot, &b, now).await?.facts;
        let channel = reg.channels.store.get_channel(&b.channel_id).await?;
        chats.push(ChatView {
            chat: ChatKey::from(&b),
            channel: channel.map(|c| c.name).unwrap_or_default(),
            session_id: b.session_id,
            is_direct: b.is_direct,
            muted: f.muted,
            unanswered: f.unanswered,
            last_sent_at: f.last_sent_at.map(|t| t.timestamp_millis()),
            last_user_at: f.last_user_at.map(|t| t.timestamp_millis()),
        });
    }
    let since = oort_proactive::clock::day_start(now, bot.tz).timestamp_millis();
    let (sent_today, spent_today_usd) = reg.outreach.outreach_since(id, since).await?;
    Ok(View {
        configured,
        settings: bot.settings,
        sent_today,
        spent_today_usd,
        chats,
        followups: reg.followups.pending_followups(id).await?,
        runs: reg.outreach.list_outreach(id, RUNS).await?,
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
    oort_proactive::validate(&s).map_err(ApiError::BadRequest)?;
    m.registry()
        .outreach
        .save_proactive_settings(&id, &s)
        .await?;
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
    super::set_muted(&m, &chat, r.muted).await?;
    Ok(Json(view(&m, &id).await?))
}

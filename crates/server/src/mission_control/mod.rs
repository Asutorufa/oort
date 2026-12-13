//! Mission Control (#199): one live board over every top-level session, whatever runs it
//! (Oort's own loop, an ACP agent or `codex app-server`).
//!
//! - `GET /api/mission-control/snapshot`: the board ([`card::MissionSnapshot`]).
//! - `GET /api/mission-control/events`: one multiplexed SSE stream for the whole board. It
//!   starts with a `snapshot`, then sends `card_upsert` / `card_removed` / `quota_updated` /
//!   `counts_updated` deltas when a session's lifecycle changes (never token deltas).
//! - `POST /api/mission-control/batch-approve`: approves low-risk calls, re-checked here.
//! - `POST /api/mission-control/dispatch`: creates a session (optionally in a worktree) and
//!   sends its first prompt in one step.
//!
//! Everything is projected from existing tables and in-memory registries: no schema change.

use std::collections::BTreeMap;
use std::convert::Infallible;
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::extract::{Json, Query, State};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::routing::{get, post};
use futures_util::Stream;
use serde::{Deserialize, Serialize};
use tokio::sync::broadcast;
use tokio::sync::broadcast::error::RecvError;

use crate::api::{ApiError, CreateSessionRequest};
use crate::manager::SessionManager;

pub mod batch;
pub mod card;
mod tap;

pub use card::{BoardQuery, MissionSessionCard, MissionSnapshot};
pub use tap::{DiffSummary, MissionTap, ReviewerVerdict, TapNotice};

type AppState = Arc<SessionManager>;
type ApiResult<T> = Result<Json<T>, ApiError>;

/// Changes closer together than this are sent as one update.
const DEBOUNCE: Duration = Duration::from_millis(300);
/// The board is recomputed this often even without events (elapsed times, diffs, processes).
const TICK: Duration = Duration::from_secs(15);

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/mission-control/snapshot", get(snapshot))
        .route("/mission-control/events", get(events))
        .route("/mission-control/batch-approve", post(batch_approve))
        .route("/mission-control/dispatch", post(dispatch))
}

async fn snapshot(
    State(m): State<AppState>,
    Query(q): Query<BoardQuery>,
) -> ApiResult<MissionSnapshot> {
    Ok(Json(card::snapshot(&m, &q).await?))
}

async fn batch_approve(
    State(m): State<AppState>,
    Json(req): Json<batch::BatchApproveRequest>,
) -> ApiResult<batch::BatchApproveResponse> {
    if req.items.is_empty() {
        return Err(ApiError::BadRequest("`items` must not be empty".into()));
    }
    let res = batch::batch_approve(&m, req).await;
    Ok(Json(res))
}

/// `POST /api/mission-control/dispatch`: a session request whose `message` is required, plus
/// an optional goal for external agents that support goals.
#[derive(Debug, Deserialize)]
struct DispatchRequest {
    #[serde(flatten)]
    session: CreateSessionRequest,
    #[serde(default)]
    goal: Option<String>,
}

#[derive(Debug, Serialize)]
struct DispatchResponse {
    session_id: String,
    /// Set when the goal could not be applied (the session itself was created).
    #[serde(skip_serializing_if = "Option::is_none")]
    goal_error: Option<String>,
}

async fn dispatch(
    State(m): State<AppState>,
    Json(req): Json<DispatchRequest>,
) -> ApiResult<DispatchResponse> {
    let message = req
        .session
        .message
        .as_deref()
        .map(str::trim)
        .unwrap_or_default();
    if message.is_empty() {
        return Err(ApiError::BadRequest(
            "a task needs a prompt (`message`)".into(),
        ));
    }
    let goal = req
        .goal
        .map(|g| g.trim().to_string())
        .filter(|g| !g.is_empty());
    if goal.is_some() && req.session.acp_agent_id.is_none() {
        return Err(ApiError::BadRequest(
            "a goal needs an external agent that supports goals".into(),
        ));
    }
    let id = m.create(req.session).await?;
    let goal_error = match goal {
        Some(objective) => m
            .control_acp_goal(
                &id,
                crate::external_agent::driver::GoalAction::Set { objective },
            )
            .await
            .err()
            .map(|e| e.to_string()),
        None => None,
    };
    m.mission().touch(&id);
    Ok(Json(DispatchResponse {
        session_id: id,
        goal_error,
    }))
}

/// One message of the board stream.
#[derive(Debug, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum BoardEvent<'a> {
    Snapshot {
        #[serde(flatten)]
        snapshot: &'a MissionSnapshot,
    },
    CardUpsert {
        card: &'a MissionSessionCard,
    },
    CardRemoved {
        session_id: &'a str,
    },
    QuotaUpdated {
        account_quotas: &'a [card::AccountQuota],
    },
    CountsUpdated {
        counts: &'a card::BoardCounts,
    },
}

fn event(e: &BoardEvent<'_>) -> Event {
    Event::default().json_data(e).unwrap_or_default()
}

/// What one connection last sent.
#[derive(Default)]
struct Sent {
    cards: BTreeMap<String, MissionSessionCard>,
    quotas: Vec<card::AccountQuota>,
    counts: Option<card::BoardCounts>,
}

impl Sent {
    /// Events that bring the client from what it has to `snap`.
    fn diff(&mut self, snap: &MissionSnapshot) -> Vec<Event> {
        let mut out = Vec::new();
        let mut seen = BTreeMap::new();
        for c in &snap.cards {
            if self.cards.get(&c.session_id) != Some(c) {
                out.push(event(&BoardEvent::CardUpsert { card: c }));
            }
            seen.insert(c.session_id.clone(), c.clone());
        }
        for id in self.cards.keys().filter(|id| !seen.contains_key(*id)) {
            out.push(event(&BoardEvent::CardRemoved { session_id: id }));
        }
        self.cards = seen;
        if self.quotas != snap.account_quotas {
            out.push(event(&BoardEvent::QuotaUpdated {
                account_quotas: &snap.account_quotas,
            }));
            self.quotas = snap.account_quotas.clone();
        }
        if self.counts.as_ref() != Some(&snap.counts) {
            out.push(event(&BoardEvent::CountsUpdated {
                counts: &snap.counts,
            }));
            self.counts = Some(snap.counts.clone());
        }
        out
    }
}

struct StreamState {
    m: AppState,
    q: BoardQuery,
    rx: broadcast::Receiver<String>,
    sent: Option<Sent>,
}

/// Waits for a change (or the periodic tick), then for the burst to settle.
async fn next_change(rx: &mut broadcast::Receiver<String>) -> bool {
    match tokio::time::timeout(TICK, rx.recv()).await {
        Err(_) => return true, // tick
        Ok(Err(RecvError::Closed)) => return false,
        Ok(Ok(_) | Err(RecvError::Lagged(_))) => {}
    }
    tokio::time::sleep(DEBOUNCE).await;
    loop {
        match rx.try_recv() {
            Ok(_) | Err(broadcast::error::TryRecvError::Lagged(_)) => {}
            Err(_) => return true,
        }
    }
}

async fn events(
    State(m): State<AppState>,
    Query(q): Query<BoardQuery>,
) -> Sse<impl Stream<Item = Result<Event, Infallible>>> {
    let closing = m.closing();
    let st = StreamState {
        rx: m.mission().subscribe(),
        m,
        q,
        sent: None,
    };
    let stream = futures_util::stream::unfold(st, |mut st| async move {
        loop {
            if st.sent.is_some() && !next_change(&mut st.rx).await {
                return None;
            }
            let snap = match card::snapshot(&st.m, &st.q).await {
                Ok(s) => s,
                Err(e) => {
                    tracing::warn!(error = %e, "mission control: snapshot failed");
                    if st.sent.is_none() {
                        st.sent = Some(Sent::default());
                    }
                    continue;
                }
            };
            let events = match &mut st.sent {
                None => {
                    let mut sent = Sent::default();
                    let _ = sent.diff(&snap);
                    st.sent = Some(sent);
                    vec![event(&BoardEvent::Snapshot { snapshot: &snap })]
                }
                Some(sent) => sent.diff(&snap),
            };
            if !events.is_empty() {
                return Some((futures_util::stream::iter(events.into_iter().map(Ok)), st));
            }
        }
    });
    use futures_util::StreamExt;
    let events = stream
        .flatten()
        // Long-lived streams would otherwise block the server's graceful shutdown forever.
        .take_until(closing.cancelled_owned());
    Sse::new(events).keep_alive(KeepAlive::default())
}

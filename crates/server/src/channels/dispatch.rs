//! `NotificationDispatcher`: lifecycle events → inbox + channel deliveries.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::Duration;

use oort_storage::notifications::{
    ChannelRecord, NewNotification, Notification, NotificationFilter,
};
use serde_json::{Value, json};
use tokio::sync::broadcast::error::RecvError;

use super::adapter::{ChannelTarget, MessageAction, OutboundMessage, WEB};
use super::rules::{ChatPolicy, Rules, local_minute};
use super::scope::{self, Related};
use super::stream::{self, End, Relay};
use crate::manager::SessionManager;
use crate::mission_control::TapNotice;

/// How long one delivery attempt may take.
pub(super) const ATTEMPT_TIMEOUT: Duration = Duration::from_secs(10);
/// Delivery attempts per message (waiting 1 s, then 2 s between them).
const ATTEMPTS: u32 = 3;
/// Longest text one outbound message carries; longer answers go in several.
pub(super) const CHUNK: usize = 3500;

/// A notification about to be made.
#[derive(Debug, Clone, Default)]
pub struct Notice {
    pub event_type: &'static str,
    /// `info`, `ok`, `warn` or `danger`.
    pub severity: &'static str,
    pub title: String,
    pub body: String,
    pub session_id: Option<String>,
    pub payload: Value,
    /// For `min_turn_duration_secs`.
    pub turn_secs: Option<u64>,
}

pub(super) fn clip(s: &str, max: usize) -> String {
    let s = s.trim();
    match s.char_indices().nth(max) {
        Some((i, _)) => format!("{}…", s[..i].trim_end()),
        None => s.to_string(),
    }
}

/// A short form of a tool call's arguments: the command, path or URL when there is one.
pub(crate) fn call_summary(args: &Value) -> String {
    for key in [
        "command",
        "cmd",
        "path",
        "file_path",
        "url",
        "query",
        "name",
    ] {
        if let Some(v) = args.get(key).and_then(Value::as_str) {
            return clip(v, 120);
        }
    }
    clip(&args.to_string(), 120)
}

fn session_url(m: &SessionManager, session: Option<&str>) -> Option<String> {
    session.map(|s| format!("{}/#/chat/{s}", m.registry().public_base_url()))
}

/// Stores the notification (when the inbox's rules want it) and sends it to every enabled
/// channel whose rules match. Returns the stored notification.
pub async fn notify(m: &Arc<SessionManager>, n: Notice) -> Option<Notification> {
    notify_skip(m, n, &BTreeSet::new()).await
}

async fn notify_skip(
    m: &Arc<SessionManager>,
    n: Notice,
    skip: &BTreeSet<String>,
) -> Option<Notification> {
    let hub = &m.registry().channels;
    let channels = match hub.store.list_channels().await {
        Ok(c) => c,
        Err(e) => {
            tracing::warn!(error = %e, "notification channels not read");
            return None;
        }
    };
    let minute = local_minute();
    // Someone has the session open in a foreground tab: they see it happen.
    let watched = n.session_id.as_deref().is_some_and(|s| hub.watched(s));
    let wants = |c: &ChannelRecord| {
        let rules = Rules::parse(&c.rules_json);
        c.enabled
            && !(watched && rules.only_when_unattended)
            && rules.allows(n.event_type, n.turn_secs, minute)
    };
    let id = crate::new_id();
    let mut stored = None;
    if channels.iter().any(|c| c.id == WEB && wants(c)) {
        let new = NewNotification {
            id: id.clone(),
            session_id: n.session_id.clone(),
            event_type: n.event_type.into(),
            severity: n.severity.into(),
            title: n.title.clone(),
            body: n.body.clone(),
            payload_json: n.payload.to_string(),
        };
        match hub.notes.insert_notification(&new).await {
            Ok(row) => {
                hub.created(row.clone()).await;
                stored = Some(row);
            }
            Err(e) => tracing::warn!(error = %e, "notification not stored"),
        }
    }
    let mut sinks: Vec<ChannelRecord> = channels
        .into_iter()
        .filter(|c| c.id != WEB && !skip.contains(&c.id) && wants(c))
        .collect();
    // The session's bindings and bot, read once, and only when some channel needs them.
    let related = match &n.session_id {
        Some(sid) if !sinks.is_empty() => Some(related(m, sid).await),
        _ => None,
    };
    sinks.retain(|c| scope::reaches(c, related.as_ref()));
    for ch in sinks {
        // A two-way chat with no chat for this session stays quiet.
        if let Some(msg) = outbound(m, &ch, &n, &id, related.as_ref()) {
            deliver(m, ch, msg, Some(id.clone()));
        }
    }
    stored
}

/// What a session is tied to: its chat bindings and its Named Bot.
async fn related(m: &SessionManager, sid: &str) -> Related {
    let bindings = match m.registry().channels.store.session_bindings(sid).await {
        Ok(b) => b,
        Err(e) => {
            tracing::warn!(error = %e, "session bindings not read");
            Vec::new()
        }
    };
    let bot_id = match m.store().load_state(sid).await {
        Ok(s) => crate::api::SessionBot::id_of(&s.meta).map(str::to_string),
        Err(_) => None,
    };
    Related::new(bindings, bot_id)
}

/// The message a channel gets for a notice: in the bound chat when the session has one there,
/// `None` when a two-way chat has nowhere to post it.
fn outbound(
    m: &SessionManager,
    ch: &ChannelRecord,
    n: &Notice,
    id: &str,
    related: Option<&Related>,
) -> Option<OutboundMessage> {
    let bidirectional = ch.mode == "bidirectional";
    let target = scope::target(ch, related)?;
    let remote = bidirectional
        && ChatPolicy::parse(&ch.chat_policy_json)
            .default_approval
            .remote();
    let actions = if n.event_type == "needs_approval" && remote {
        vec![
            MessageAction {
                id: format!("deny:{id}"),
                label: "Deny".into(),
                style: "danger".into(),
            },
            MessageAction {
                id: format!("approve:{id}"),
                label: "Approve".into(),
                style: "primary".into(),
            },
        ]
    } else {
        vec![]
    };
    Some(OutboundMessage {
        target,
        title: n.title.clone(),
        text: n.body.clone(),
        severity: n.severity.into(),
        url: session_url(m, n.session_id.as_deref()),
        actions,
        stickers: vec![],
    })
}

/// Sends in a detached task: a slow or unreachable channel never holds anything up.
pub(crate) fn deliver(
    m: &Arc<SessionManager>,
    ch: ChannelRecord,
    mut msg: OutboundMessage,
    notification: Option<String>,
) {
    let m = Arc::clone(m);
    tokio::spawn(async move {
        let hub = &m.registry().channels;
        let adapter = match hub.adapter(&ch) {
            Ok(a) => a,
            Err(e) => {
                tracing::debug!(channel = %ch.name, error = %e, "channel skipped");
                return;
            }
        };
        super::stickers::prepare(&m, &mut msg, adapter.stickers()).await;
        let mut wait = Duration::from_secs(1);
        for attempt in 1..=ATTEMPTS {
            let r = tokio::time::timeout(ATTEMPT_TIMEOUT, adapter.send(&msg)).await;
            match r {
                Ok(Ok(sent)) => {
                    if let Some(n) = &notification {
                        hub.remember(n, &ch.id, sent).await;
                    }
                    return;
                }
                Ok(Err(e)) if attempt == ATTEMPTS => {
                    tracing::warn!(channel = %ch.name, error = %e, "notification not delivered");
                }
                Err(_) if attempt == ATTEMPTS => {
                    tracing::warn!(channel = %ch.name, "notification delivery timed out");
                }
                _ => {}
            }
            tokio::time::sleep(wait).await;
            wait *= 2;
        }
    });
}

/// Marks answered approvals, and updates the messages channels got for them.
pub(crate) async fn settled(m: &Arc<SessionManager>, list: Vec<Notification>, how: &str) {
    let hub = &m.registry().channels;
    for n in &list {
        for (channel, sent) in hub.sent_for(&n.id).await {
            let Ok(Some(ch)) = hub.store.get_channel(&channel).await else {
                continue;
            };
            let Ok(adapter) = hub.adapter(&ch) else {
                continue;
            };
            let mut msg = OutboundMessage {
                target: ChannelTarget {
                    chat_id: sent.chat_id.clone(),
                    thread_id: sent.thread_id.clone(),
                    reply_to_message_id: None,
                },
                title: n.title.clone(),
                text: format!("{}\n{how}", n.body),
                severity: "info".into(),
                url: session_url(m, n.session_id.as_deref()),
                ..Default::default()
            };
            // An edit changes text only.
            super::stickers::prepare(m, &mut msg, false).await;
            tokio::spawn(async move {
                let r = tokio::time::timeout(ATTEMPT_TIMEOUT, adapter.edit(&sent, &msg)).await;
                if !matches!(r, Ok(Ok(()))) {
                    tracing::debug!(channel = %ch.name, "approval message not updated");
                }
            });
        }
    }
    hub.updated(list).await;
}

/// The answer of a finished turn, sent back to the chats bound to the session.
/// Returns the channel ids that already received the reply so `turn_completed` is not sent twice.
/// `streamed`: channels whose streamed reply already shows it (#219).
async fn reply_to_bound_chats(
    m: &Arc<SessionManager>,
    session: &str,
    text: &str,
    streamed: &BTreeSet<String>,
) -> BTreeSet<String> {
    let mut replied = streamed.clone();
    if text.trim().is_empty() {
        return replied;
    }
    let hub = &m.registry().channels;
    let Ok(bindings) = hub.store.session_bindings(session).await else {
        return replied;
    };
    for b in bindings {
        let Ok(Some(ch)) = hub.store.get_channel(&b.channel_id).await else {
            continue;
        };
        if !ch.enabled || ch.mode != "bidirectional" {
            continue;
        }
        if !replied.insert(ch.id.clone()) {
            continue;
        }
        let chars: Vec<char> = text.chars().collect();
        for (i, part) in chars.chunks(CHUNK).enumerate() {
            let msg = OutboundMessage {
                target: ChannelTarget {
                    chat_id: b.external_chat_id.clone(),
                    thread_id: Some(b.external_thread_id.clone()).filter(|t| !t.is_empty()),
                    reply_to_message_id: (i == 0).then(|| b.last_message_id.clone()).flatten(),
                },
                title: String::new(),
                text: part.iter().collect(),
                severity: "info".into(),
                url: None,
                ..Default::default()
            };
            deliver(m, ch.clone(), msg, None);
        }
    }
    replied
}

struct Session {
    title: String,
    subagent: bool,
    answer: String,
}

async fn session(m: &SessionManager, id: &str) -> Option<Session> {
    let s = m.store().load_state(id).await.ok()?;
    Some(Session {
        title: Some(s.meta.title.trim().to_string())
            .filter(|t| !t.is_empty())
            .unwrap_or_else(|| "Untitled".into()),
        subagent: s.meta.lineage.parent_session_id.is_some(),
        answer: crate::plugins::last_answer(&s.state),
    })
}

fn duration(secs: u64) -> String {
    match secs {
        s if s < 60 => format!("{s}s"),
        s if s < 3600 => format!("{}m {}s", s / 60, s % 60),
        s => format!("{}h {}m", s / 3600, (s % 3600) / 60),
    }
}

async fn on_notice(
    m: &Arc<SessionManager>,
    pending: &mut BTreeSet<(String, String)>,
    relays: &mut BTreeMap<String, Relay>,
    sid: String,
    notice: TapNotice,
) {
    let hub = &m.registry().channels;
    match notice {
        TapNotice::TurnStarted => {
            // Unattended runs are told about once, when they end; nobody chats with them.
            if m.registry().unattended.get(&sid).is_some()
                || relays.get(&sid).is_some_and(Relay::alive)
            {
                return;
            }
            relays.remove(&sid);
            if let Some(r) = stream::start(m, &sid).await {
                relays.insert(sid, r);
            }
        }
        TapNotice::CallSettled { call_id } => {
            if pending.remove(&(sid.clone(), call_id.clone())) {
                let list = hub
                    .notes
                    .resolve_approval_notifications(&sid, Some(&call_id))
                    .await
                    .unwrap_or_default();
                settled(m, list, "Answered in Oort").await;
            }
        }
        TapNotice::ApprovalRequired { calls } => {
            let Some(s) = session(m, &sid).await else {
                return;
            };
            for call in calls {
                pending.insert((sid.clone(), call.id.clone()));
                let summary = call_summary(&call.arguments);
                notify(
                    m,
                    Notice {
                        event_type: "needs_approval",
                        severity: "warn",
                        title: "Tool approval required".into(),
                        body: format!("{} · {}: {summary}", s.title, call.name),
                        session_id: Some(sid.clone()),
                        payload: json!({ "call_id": call.id, "tool": call.name,
                            "summary": summary, "session_title": s.title }),
                        turn_secs: None,
                    },
                )
                .await;
            }
        }
        TapNotice::TurnEnded { error, started_ms } => {
            let relay = relays.remove(&sid);
            // Whatever the turn waited for is over.
            if pending.iter().any(|(s, _)| *s == sid) {
                pending.retain(|(s, _)| *s != sid);
                let list = hub
                    .notes
                    .resolve_approval_notifications(&sid, None)
                    .await
                    .unwrap_or_default();
                settled(m, list, "The turn ended").await;
            }
            // Unattended runs are told about once, when they end (see `scheduled_run`).
            if m.registry().unattended.get(&sid).is_some() {
                return;
            }
            let Some(s) = session(m, &sid).await else {
                return;
            };
            if s.subagent {
                return;
            }
            let secs = started_ms.map(|at| ((crate::now_ms() - at).max(0) / 1000) as u64);
            let took = secs.map(duration).unwrap_or_default();
            // The last updates of a streamed reply may take a while: the next notices go on.
            if let Some(relay) = relay {
                let m = Arc::clone(m);
                tokio::spawn(async move {
                    let end = match &error {
                        None => End::Completed(s.answer.clone()),
                        Some(reason) => End::Halted(reason.clone()),
                    };
                    let streamed = relay.finish(end).await;
                    turn_ended(&m, sid, s, error, secs, took, &streamed).await;
                });
                return;
            }
            turn_ended(m, sid, s, error, secs, took, &BTreeSet::new()).await;
        }
    }
}

/// The reply and the notification of a finished turn.
async fn turn_ended(
    m: &Arc<SessionManager>,
    sid: String,
    s: Session,
    error: Option<String>,
    secs: Option<u64>,
    took: String,
    streamed: &BTreeSet<String>,
) {
    {
        {
            let (notice, skip) = match &error {
                None => {
                    let replied = reply_to_bound_chats(m, &sid, &s.answer, streamed).await;
                    (
                        Notice {
                            event_type: "turn_completed",
                            severity: "ok",
                            title: format!("{} · turn completed", s.title),
                            body: clip(&s.answer, 200),
                            session_id: Some(sid.clone()),
                            payload: json!({ "duration_secs": secs, "took": took,
                                "session_title": s.title }),
                            turn_secs: secs,
                        },
                        replied,
                    )
                }
                Some(reason) => (
                    Notice {
                        event_type: "session_halted",
                        severity: "danger",
                        title: format!("Session halted · {}", s.title),
                        body: clip(reason, 300),
                        session_id: Some(sid.clone()),
                        payload: json!({ "session_title": s.title }),
                        turn_secs: secs,
                    },
                    BTreeSet::new(),
                ),
            };
            notify_skip(m, notice, &skip).await;
        }
    }
}

/// A finished scheduled run (#53).
pub async fn scheduled_run(
    m: &Arc<SessionManager>,
    schedule: &str,
    session: Option<&str>,
    status: &str,
    secs: u64,
    cost_usd: Option<f64>,
    error: Option<&str>,
) {
    let cost = cost_usd.map(|c| format!(" (${c:.2})")).unwrap_or_default();
    let ok = status == "ok";
    let body = match error {
        Some(e) if !ok => format!("Scheduled run {status}: {}", clip(e, 240)),
        _ => format!("Scheduled run completed in {}{cost}.", duration(secs)),
    };
    notify(
        m,
        Notice {
            event_type: "scheduled_run_completed",
            severity: if ok { "ok" } else { "danger" },
            title: format!("{schedule} {}", if ok { "finished" } else { "failed" }),
            body,
            session_id: session.map(str::to_string),
            payload: json!({ "status": status, "duration_secs": secs, "cost_usd": cost_usd }),
            turn_secs: Some(secs),
        },
    )
    .await;
}

/// Follows every session until the manager shuts down.
pub fn start(m: &Arc<SessionManager>) {
    let mut rx = m.mission().notices();
    let me = Arc::downgrade(m);
    let closing = m.closing();
    tokio::spawn(async move {
        // Approvals still open from an earlier run settle when their sessions go on.
        let mut pending = BTreeSet::new();
        let mut relays = BTreeMap::new();
        if let Some(m) = me.upgrade() {
            let open = m
                .registry()
                .channels
                .notes
                .list_notifications(NotificationFilter::Approval, 200, None)
                .await
                .unwrap_or_default();
            for n in open {
                let call = serde_json::from_str::<Value>(&n.payload_json)
                    .ok()
                    .and_then(|p| p.get("call_id")?.as_str().map(str::to_string));
                if let (Some(s), Some(c)) = (n.session_id, call) {
                    pending.insert((s, c));
                }
            }
        }
        loop {
            let (sid, notice) = tokio::select! {
                _ = closing.cancelled() => return,
                r = rx.recv() => match r {
                    Ok(x) => x,
                    Err(RecvError::Lagged(n)) => {
                        tracing::warn!(missed = n, "notification events missed");
                        continue;
                    }
                    Err(RecvError::Closed) => return,
                },
            };
            let Some(m) = me.upgrade() else {
                return;
            };
            on_notice(&m, &mut pending, &mut relays, sid, notice).await;
        }
    });
}

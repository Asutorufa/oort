//! Deciding whether to write, in a session of its own.
//!
//! The session ([`super::apart`]) has the bot's persona, memory and read-only tools, and one more
//! tool that sends ([`super::tools::SEND`]). Whatever goes wrong in it stays in it:
//! the chat only ever gets what that tool was given.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, MutexGuard};

use chrono::{DateTime, Utc};
use oort_proactive::prompt::{Bundle, Why};
use oort_storage::notifications::ChannelBinding;
use oort_storage::proactive::{ChatKey, NewRun, RunEnd};

use super::apart::{Apart, prune, said};
use super::dream::Notes;
use super::gate::{self, Bot, Seen, Standing};
use super::tools::{Offer, SEND};
use crate::api::ApiError;
use crate::manager::SessionManager;

/// Model calls to look things up and make up its mind.
const MAX_TURNS: u32 = 8;
/// Messages of the conversation it is shown.
const TALK: usize = 16;
/// Its own latest messages it is shown.
const SENT: i64 = 5;
/// What came of asking.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decided {
    Sent,
    /// It chose not to write, and why.
    Silent(String),
    /// It wanted to write, but by then a limit or something new stood against it.
    Stopped(String),
    Failed(String),
    Cancelled(String),
}

#[derive(Debug, Clone, Default)]
enum Outcome {
    #[default]
    Open,
    Sent,
    /// A limit or something new stood against it.
    Refused(String),
    /// It was allowed, but did not get through.
    Undelivered(String),
}

/// A bot making up its mind.
pub struct Decision {
    bot: String,
    run: String,
    chat: ChannelBinding,
    seen: Seen,
    /// Held while sending, so that two calls at once cannot both send.
    outcome: tokio::sync::Mutex<Outcome>,
}

impl Decision {
    /// Sends what it decided to say.
    pub async fn send(&self, m: &Arc<SessionManager>, text: &str) -> Result<(), String> {
        let mut outcome = self.outcome.lock().await;
        match &*outcome {
            Outcome::Open => {}
            Outcome::Sent => return Err("a message was sent already; one is all".into()),
            // Part of one that did not get through may have.
            Outcome::Refused(why) | Outcome::Undelivered(why) => return Err(why.clone()),
        }
        let sent = gate::send(m, &self.bot, &self.run, &self.chat, &self.seen, text).await;
        *outcome = match &sent {
            Ok(()) => Outcome::Sent,
            Err(ApiError::BadGateway(e)) => Outcome::Undelivered(e.clone()),
            Err(e) => Outcome::Refused(e.to_string()),
        };
        sent.map_err(|e| e.to_string())
    }
}

/// The decisions going on, by session, and the bots at work.
#[derive(Default)]
pub struct Decisions {
    sessions: Mutex<BTreeMap<String, Arc<Decision>>>,
    nights: Mutex<BTreeMap<String, Notes>>,
    bots: Mutex<BTreeSet<String>>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl Decisions {
    pub fn get(&self, session: &str) -> Option<Arc<Decision>> {
        lock(&self.sessions).get(session).cloned()
    }

    /// The notes a session may write now.
    pub fn notes(&self, session: &str) -> Option<Notes> {
        lock(&self.nights).get(session).cloned()
    }

    /// While the result lives, the session may write `notes`.
    pub(super) fn dream(self: &Arc<Self>, session: &str, notes: Notes) -> Open {
        lock(&self.nights).insert(session.to_string(), notes);
        Open(self.clone(), session.to_string())
    }

    /// One thing at a time per bot; `None` while it is at something.
    pub fn take(self: &Arc<Self>, bot: &str) -> Option<BotTurn> {
        lock(&self.bots)
            .insert(bot.to_string())
            .then(|| BotTurn(self.clone(), bot.to_string()))
    }

    fn enter(self: &Arc<Self>, session: &str, d: Arc<Decision>) -> Open {
        lock(&self.sessions).insert(session.to_string(), d);
        Open(self.clone(), session.to_string())
    }
}

/// Ends when dropped.
pub struct BotTurn(Arc<Decisions>, String);

impl Drop for BotTurn {
    fn drop(&mut self) {
        lock(&self.0.bots).remove(&self.1);
    }
}

/// While this lives, the session's own tool works.
pub(super) struct Open(Arc<Decisions>, String);

impl Drop for Open {
    fn drop(&mut self) {
        lock(&self.0.sessions).remove(&self.1);
        lock(&self.0.nights).remove(&self.1);
    }
}

/// Asks the bot whether to write to `chat` now. The limits were asked before (`standing` is what
/// they saw) and are asked again when it sends.
pub async fn decide(
    m: &Arc<SessionManager>,
    bot: &Bot,
    chat: &ChannelBinding,
    standing: &Standing,
    kind: &'static str,
    why: Why,
) -> Result<Decided, ApiError> {
    let reg = m.registry();
    let decision = Arc::new(Decision {
        bot: bot.id.clone(),
        run: crate::new_id(),
        chat: chat.clone(),
        seen: Seen::now(m, chat).await?,
        outcome: Default::default(),
    });
    let run = NewRun {
        id: decision.run.clone(),
        bot_id: bot.id.clone(),
        kind,
        chat: ChatKey::from(chat),
    };
    reg.outreach.begin_outreach(&run).await?;
    let (decided, cost_usd) = match in_session(m, bot, standing, kind, why, &decision).await {
        Ok(r) => r,
        Err(e) => (Decided::Failed(e.to_string()), None),
    };
    let (status, detail) = match &decided {
        Decided::Sent => ("sent", None),
        Decided::Silent(why) => ("silent", Some(why.clone())),
        Decided::Stopped(why) | Decided::Cancelled(why) => ("cancelled", Some(why.clone())),
        Decided::Failed(why) => ("error", Some(why.clone())),
    };
    let end = RunEnd {
        status,
        detail: detail.map(|d| crate::plugins::clip(&d, 500).to_string()),
        cost_usd,
    };
    reg.outreach.finish_outreach(&run.id, &end).await?;
    prune(m, &bot.id).await;
    Ok(decided)
}

async fn in_session(
    m: &Arc<SessionManager>,
    bot: &Bot,
    standing: &Standing,
    kind: &'static str,
    why: Why,
    decision: &Arc<Decision>,
) -> Result<(Decided, Option<f64>), ApiError> {
    let now = Utc::now();
    let prompt = bundle(m, bot, standing, why, &decision.chat, now)
        .await?
        .prompt(SEND);
    let apart = Apart {
        bot,
        run: &decision.run,
        kind,
        offer: Offer::Decide,
        max_turns: MAX_TURNS,
        spent_usd: standing.facts.spent_today_usd,
    };
    let session = apart.open(m).await?;
    let open = m.registry().decisions.enter(&session, decision.clone());
    let ran = apart.ask(m, &session, prompt).await?;
    drop(open);
    let decided = match (&*decision.outcome.lock().await, ran.status) {
        (Outcome::Sent, _) => Decided::Sent,
        (Outcome::Refused(why), _) => Decided::Stopped(why.clone()),
        (Outcome::Undelivered(why), _) => Decided::Failed(why.clone()),
        (Outcome::Open, "ok") => Decided::Silent(ran.text),
        (Outcome::Open, "cancelled") => Decided::Cancelled(ran.error.unwrap_or_default()),
        (Outcome::Open, _) => Decided::Failed(ran.error.unwrap_or_default()),
    };
    Ok((decided, ran.cost_usd))
}

async fn bundle(
    m: &SessionManager,
    bot: &Bot,
    standing: &Standing,
    why: Why,
    chat: &ChannelBinding,
    now: DateTime<Utc>,
) -> Result<Bundle, ApiError> {
    let state = m.store().load_state(&chat.session_id).await?.state;
    let said = state.messages().iter().rev().filter_map(said);
    let mut talk: Vec<_> = said.take(TALK).collect();
    talk.reverse();
    let sent = m
        .registry()
        .outreach
        .recent_outreach(&bot.id, &ChatKey::from(chat), SENT)
        .await?;
    let planned = m.registry().followups.pending_followups(&bot.id).await?;
    let time = |(at, text)| Some((DateTime::from_timestamp_millis(at)?, text));
    Ok(Bundle {
        why,
        now,
        tz: bot.tz,
        last_user_at: standing.facts.last_user_at,
        talk,
        sent: sent.into_iter().filter_map(time).collect(),
        planned: planned
            .into_iter()
            .filter(|f| f.chat() == ChatKey::from(chat))
            .filter_map(|f| time((f.next_at, f.intent)))
            .collect(),
        scratchpad: m.registry().bot_state.scratchpad(&bot.id).await?,
    })
}

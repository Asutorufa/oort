//! Deciding whether to write, in a session of its own.
//!
//! The session has the bot's persona, memory and read-only tools, and one more tool that sends
//! ([`super::tools::SEND`]). It is archived from the start. Whatever goes wrong in it stays in it:
//! the chat only ever gets what that tool was given.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, MutexGuard};

use chrono::{DateTime, Utc};
use oort_agent::SessionMode;
use oort_llm::Role;
use oort_proactive::prompt::{Bundle, Who, Why};
use oort_storage::automation::AutomationStart;
use oort_storage::notifications::ChannelBinding;
use oort_storage::proactive::{ChatKey, NewRun, RunEnd};
use oort_tools::Group;

use super::gate::{self, Bot, Seen, Standing};
use super::tools::{Offer, SEND};
use crate::api::{ApiError, CreateSessionRequest, PatchSessionRequest};
use crate::automation::RunRequest;
use crate::automation::guard::{Limits, ToolPolicy};
use crate::manager::SessionManager;

/// Model calls to look things up and make up its mind.
const MAX_TURNS: u32 = 8;
/// Messages of the conversation it is shown.
const TALK: usize = 16;
/// Its own latest messages it is shown.
const SENT: i64 = 5;
/// Sessions kept per bot; older ones are deleted.
const KEPT_SESSIONS: usize = 30;

/// Groups with something to look up. The others change things or wait for a person.
const GROUPS: [Group; 2] = [Group::Memory, Group::Utilities];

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
    Refused(String),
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
        if let Outcome::Sent = *outcome {
            return Err("a message was sent already; one is all".into());
        }
        let sent = gate::send(m, &self.bot, &self.run, &self.chat, &self.seen, text).await;
        *outcome = match &sent {
            Ok(()) => Outcome::Sent,
            Err(e) => Outcome::Refused(e.to_string()),
        };
        sent.map_err(|e| e.to_string())
    }
}

/// The decisions going on, by session, and the bots at work.
#[derive(Default)]
pub struct Decisions {
    sessions: Mutex<BTreeMap<String, Arc<Decision>>>,
    bots: Mutex<BTreeSet<String>>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl Decisions {
    pub fn get(&self, session: &str) -> Option<Arc<Decision>> {
        lock(&self.sessions).get(session).cloned()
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

/// While this lives, the session's send tool works.
struct Open(Arc<Decisions>, String);

impl Drop for Open {
    fn drop(&mut self) {
        lock(&self.0.sessions).remove(&self.1);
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
    let reg = m.registry();
    let now = Utc::now();
    let prompt = bundle(m, bot, standing, why, &decision.chat, now)
        .await?
        .prompt(SEND);
    let session = create(m, bot, kind).await?;
    reg.outreach
        .set_outreach_session(&decision.run, &session)
        .await?;
    let left = (bot.settings.daily_budget_usd).map(|b| b - standing.facts.spent_today_usd);
    let open = reg.decisions.enter(&session, decision.clone());
    let ran = m
        .run_unattended(RunRequest {
            start: AutomationStart {
                session_id: session.clone(),
                source: "schedule",
                source_id: bot.id.clone(),
                source_name: bot.name.clone(),
                label: now.with_timezone(&bot.tz).format("%H:%M %Z").to_string(),
                run_id: decision.run.clone(),
                entity_key: None,
                tool_policy: "none".into(),
                max_turns: MAX_TURNS.into(),
            },
            limits: Limits {
                policy: ToolPolicy::None,
                max_turns: MAX_TURNS,
                max_budget_usd: left,
            },
            prompt,
            model: None,
            // The bot's own note, but written while it read things from outside.
            trusted: false,
        })
        .await;
    drop(open);
    // Its dot in the sidebar would be about something the user has seen in the chat, or that
    // did not happen.
    reg.automation.mark_session_read(&session).await?;
    let ran = ran?;
    let decided = match (&*decision.outcome.lock().await, ran.status) {
        (Outcome::Sent, _) => Decided::Sent,
        (Outcome::Refused(why), _) => Decided::Stopped(why.clone()),
        (Outcome::Open, "ok") => Decided::Silent(ran.text),
        (Outcome::Open, "cancelled") => Decided::Cancelled(ran.error.unwrap_or_default()),
        (Outcome::Open, _) => Decided::Failed(ran.error.unwrap_or_default()),
    };
    Ok((decided, ran.cost_usd))
}

async fn create(m: &SessionManager, bot: &Bot, kind: &str) -> Result<String, ApiError> {
    let preset = m.registry().config.get_preset(&bot.id).await?;
    let groups = GROUPS.map(|g| g.as_str().to_string());
    let groups = groups
        .into_iter()
        .filter(|g| preset.builtin_groups.contains(g));
    let id = m
        .create(CreateSessionRequest {
            title: Some(format!("{} · {}", bot.name, kind.replace('_', "-"))),
            preset_id: Some(bot.id.clone()),
            builtin_tools: Some(false),
            builtin_groups: Some(groups.collect()),
            widgets: Some(false),
            visuals: Some(oort_agent::Visuals::Off),
            session_mode: Some(SessionMode::Act),
            approval_policy: Some(oort_agent::ApprovalPolicyKind::AutoReadonly),
            outreach: Offer::Decide,
            ..Default::default()
        })
        .await?;
    let archive = PatchSessionRequest {
        archived: Some(true),
        ..Default::default()
    };
    m.patch(&id, archive).await?;
    Ok(id)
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
    let said = state.messages().iter().rev().filter_map(|msg| {
        let who = match msg.role {
            Role::User => Who::User,
            Role::Assistant => Who::Bot,
            _ => return None,
        };
        let text = crate::title::without_host_blocks(&msg.text());
        (!text.is_empty()).then_some((who, text))
    });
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

/// Deletes the sessions of old decisions.
async fn prune(m: &SessionManager, bot: &str) {
    let runs = match m.registry().outreach.list_outreach(bot, i64::MAX).await {
        Ok(r) => r,
        Err(e) => return tracing::warn!(error = %e, "old outreach not read"),
    };
    let sessions = runs.into_iter().filter_map(|r| r.session_id);
    for id in sessions.skip(KEPT_SESSIONS) {
        if let Err(e) = m.delete(&id).await {
            tracing::warn!(session = %id, error = %e, "old outreach session not deleted");
        }
    }
}

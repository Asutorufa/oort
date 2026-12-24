//! Going over the day's conversations at night, to keep three notes in the Memory Notebook.
//!
//! The notes are private to the bot whatever its memory access is: they mix what was said in all
//! of its chats. What the person did with one stays: a disabled note is neither shown nor written.

use std::collections::BTreeMap;
use std::sync::Arc;

use chrono::{DateTime, Utc};
use oort_agent::{MemoryAuthor, MemoryCategory, MemoryRecord, MemoryVisibility, StoreError};
use oort_proactive::clock;
use oort_proactive::dream::{self, Night, Topic};
use oort_proactive::prompt::Who;
use oort_storage::proactive::{ChatKey, DreamPlan, NewRun, RunEnd};

use super::apart::{Apart, prune, said};
use super::gate::Bot;
use super::tools::{Offer, SAVE_NOTES};
use crate::api::ApiError;
use crate::manager::SessionManager;

const KIND: &str = "dreaming";
/// Conversations of one night, the latest.
const MAX_TALKS: i64 = 10;
/// One call to save, one to end, and one to correct a refused call.
const MAX_TURNS: u32 = 3;

/// The notes one night may write.
#[derive(Debug, Clone)]
pub struct Notes {
    bot: String,
    session: String,
    topics: Vec<Topic>,
}

fn note_id(bot: &str, topic: Topic) -> String {
    format!("dream-{bot}-{}", topic.key())
}

impl Notes {
    /// Saves the texts given by [`Topic::key`]; an empty one removes the note. Refused when
    /// dreaming was switched off since the night began.
    pub async fn save(
        &self,
        m: &SessionManager,
        texts: &BTreeMap<&'static str, String>,
    ) -> Result<(), StoreError> {
        let settings = m.registry().outreach.proactive_settings(&self.bot).await?;
        if !settings.is_some_and(|s| s.dreaming) {
            return Err(StoreError::Conflict("night notes were switched off".into()));
        }
        let store = &m.registry().memories;
        let now = crate::now_ms();
        for topic in &self.topics {
            let Some(text) = texts.get(topic.key()) else {
                continue;
            };
            let id = note_id(&self.bot, *topic);
            let old = match store.get_memory(&id).await {
                Ok(r) => Some(r),
                Err(StoreError::NotFound(_)) => None,
                Err(e) => return Err(e),
            };
            let content = dream::note(text);
            match old {
                // Switched off in the meantime.
                Some(old) if !old.enabled => {}
                Some(_) if content.is_empty() => store.delete_memory(&id).await?,
                Some(old) if old.content == content => {}
                Some(old) => {
                    let rec = MemoryRecord {
                        content,
                        source_session_id: Some(self.session.clone()),
                        source_message_id: None,
                        updated_by: MemoryAuthor::Agent,
                        updated_at: now,
                        ..old
                    };
                    store.update_memory(&rec).await?;
                }
                None if content.is_empty() => {}
                None => {
                    let rec = MemoryRecord {
                        tags: vec![KIND.into()],
                        category: match topic {
                            Topic::Preferences => MemoryCategory::Preferences,
                            _ => MemoryCategory::General,
                        },
                        scope_type: MemoryVisibility::BotOnly,
                        allowed_bot_ids: vec![self.bot.clone()],
                        source_session_id: Some(self.session.clone()),
                        ..MemoryRecord::new(id, topic.title(), content, now)
                    };
                    store.create_memory(&rec).await?;
                }
            }
        }
        Ok(())
    }
}

/// Plans the next night, and goes over the day if one is due. Unlike a message this is as good
/// late as on time, so one missed while the server was down is made up for.
pub(super) async fn run_due(m: &Arc<SessionManager>, bot: &str) -> Result<(), ApiError> {
    let store = &m.registry().dreams;
    let bot = match Bot::load(m, bot).await {
        Ok(b) => b,
        Err(ApiError::NotFound(_) | ApiError::BadRequest(_)) => return Ok(()),
        Err(e) => return Err(e),
    };
    let now = Utc::now();
    let plan = store.dream_plan(&bot.id).await?;
    let due = plan.next_dream_at.and_then(DateTime::from_timestamp_millis);
    if !bot.settings.dreaming || due.is_some_and(|at| at > now) {
        return Ok(());
    }
    // From when it was switched on.
    let since = plan.dreamt_until.unwrap_or(now.timestamp_millis());
    let mut plan = DreamPlan {
        next_dream_at: Some(dream::next(now, bot.tz, super::random()).timestamp_millis()),
        dreamt_until: Some(since),
    };
    // First, so that one that goes wrong is tried the next night, not every few seconds.
    store.plan_dream(&bot.id, plan).await?;
    if due.is_none() || !night(m, &bot, since, now).await? {
        return Ok(());
    }
    // Its settings may have been changed meanwhile, which plans the next one anew.
    let changed = store.dream_plan(&bot.id).await?;
    if changed.dreamt_until.is_none() {
        // Switched off: what is said until it is on again stays unread.
        return Ok(());
    }
    plan.next_dream_at = changed.next_dream_at;
    plan.dreamt_until = Some(now.timestamp_millis());
    store.plan_dream(&bot.id, plan).await?;
    Ok(())
}

/// `false` when it is to be tried again. Costs nothing when nothing was said.
async fn night(
    m: &Arc<SessionManager>,
    bot: &Bot,
    since: i64,
    now: DateTime<Utc>,
) -> Result<bool, ApiError> {
    let reg = m.registry();
    let talks = talks(m, &bot.id, since).await?;
    if talks.is_empty() {
        return Ok(true);
    }
    let today = clock::day_start(now, bot.tz).timestamp_millis();
    let (_, spent_usd) = reg.outreach.outreach_since(&bot.id, today).await?;
    if (bot.settings.daily_budget_usd).is_some_and(|b| spent_usd >= b) {
        return Ok(false);
    }
    let mut notes = vec![];
    for topic in Topic::ALL {
        match reg.memories.get_memory(&note_id(&bot.id, topic)).await {
            Ok(r) if r.enabled => notes.push((topic, r.content)),
            Ok(_) => {}
            Err(StoreError::NotFound(_)) => notes.push((topic, String::new())),
            Err(e) => return Err(e.into()),
        }
    }
    if notes.is_empty() {
        return Ok(true);
    }
    let run = NewRun {
        id: crate::new_id(),
        bot_id: bot.id.clone(),
        kind: KIND,
        // Of no chat.
        chat: ChatKey {
            channel_id: String::new(),
            chat_id: String::new(),
            thread_id: String::new(),
        },
    };
    reg.outreach.begin_outreach(&run).await?;
    let apart = Apart {
        bot,
        run: &run.id,
        kind: KIND,
        offer: Offer::Dream,
        max_turns: MAX_TURNS,
        spent_usd,
    };
    let topics = notes.iter().map(|(t, _)| *t).collect();
    let night = Night {
        now,
        tz: bot.tz,
        notes,
        talks,
    };
    let ran = async {
        let session = apart.open(m).await?;
        let notes = Notes {
            bot: bot.id.clone(),
            session: session.clone(),
            topics,
        };
        let _open = reg.decisions.dream(&session, notes);
        apart.ask(m, &session, night.prompt(SAVE_NOTES)).await
    };
    let end = match ran.await {
        Ok(r) => RunEnd {
            status: match r.status {
                "ok" => "done",
                s => s,
            },
            detail: r.error,
            cost_usd: r.cost_usd,
        },
        Err(e) => RunEnd {
            status: "error",
            detail: Some(e.to_string()),
            cost_usd: None,
        },
    };
    reg.outreach.finish_outreach(&run.id, &end).await?;
    prune(m, &bot.id).await;
    Ok(end.status == "done")
}

/// What is new in the bot's conversations.
async fn talks(
    m: &SessionManager,
    bot: &str,
    since: i64,
) -> Result<Vec<Vec<(Who, String)>>, ApiError> {
    let reg = m.registry();
    let mut out = vec![];
    for (session, first) in reg
        .dreams
        .conversations_since(bot, since, MAX_TALKS)
        .await?
    {
        let state = match m.store().load_state(&session).await {
            Ok(s) => s.state,
            // Deleted a moment ago.
            Err(StoreError::NotFound(_)) => continue,
            Err(e) => return Err(e.into()),
        };
        let tags = reg.proactive.message_tags(&session).await?;
        let new = state.messages().iter().enumerate();
        let new = new.skip(usize::try_from(first).unwrap_or(0));
        let talk: Vec<_> = new
            .filter_map(|(seq, msg)| match tags.get(&seq) {
                Some(t) => Some((Who::Bot, format!("(on your own) {}", t.text))),
                None => said(msg),
            })
            .collect();
        if !talk.is_empty() {
            out.push(talk);
        }
    }
    Ok(out)
}

//! `/proactive`: whether bots may write to this chat first, and what they plan to (#293).

use chrono::DateTime;
use oort_storage::proactive::ChatKey;

use super::inbound::Chat;
use crate::api::ApiError;
use crate::manager::SessionManager;
use crate::proactive::{gate::Bot, set_muted};

pub(super) async fn run(chat: &Chat<'_>, rest: &str) -> Result<String, ApiError> {
    let m = chat.m;
    let store = &m.registry().outreach;
    let key = ChatKey {
        channel_id: chat.ch.id.clone(),
        chat_id: chat.msg.chat_id.clone(),
        thread_id: chat.thread().to_string(),
    };
    let words: Vec<String> = rest
        .split_whitespace()
        .map(str::to_ascii_lowercase)
        .collect();
    match &*words.iter().map(String::as_str).collect::<Vec<_>>() {
        ["off"] => {
            set_muted(m, &key, true).await?;
            return Ok(
                "Off: no bot writes to this chat first any more. /proactive on allows it again."
                    .into(),
            );
        }
        ["on"] => set_muted(m, &key, false).await?,
        [] => {}
        ["cancel", n] => return cancel(m, &key, n).await,
        _ => return Ok("Usage: /proactive [on|off|cancel <number>]".into()),
    }
    if !chat.msg.is_direct {
        return Ok("Bots only write first in direct chats.".into());
    }
    if store.chat_state("", &key).await?.muted {
        return Ok("Off in this chat. /proactive on allows bots to write first.".into());
    }
    let bound = m
        .registry()
        .channels
        .store
        .find_binding(&key.channel_id, &key.chat_id, &key.thread_id)
        .await?;
    let bot = match &bound {
        Some(b) => Bot::of_session(m, &b.session_id).await?,
        None => None,
    };
    let Some(bot) = bot else {
        return Ok("Allowed in this chat, but it does not talk to a bot now.".into());
    };
    if !bot.settings.enabled {
        return Ok(format!(
            "Allowed in this chat, but {} does not write first: that is switched on in the bot's \
             settings in Oort.",
            bot.name
        ));
    }
    let quiet = bot
        .quiet_label()
        .map(|q| format!(", not during {q}"))
        .unwrap_or_default();
    let mut out = format!(
        "On: {} may write here first, at most {} times a day{quiet}. /proactive off stops it.",
        bot.name, bot.settings.daily_limit
    );
    let planned = m.registry().followups.chat_followups(&key).await?;
    if !planned.is_empty() {
        out.push_str("\n\nWants to come back to (/proactive cancel <number> drops one):");
    }
    for (i, f) in planned.iter().enumerate() {
        let at = DateTime::from_timestamp_millis(f.next_at).unwrap_or_default();
        let at = at.with_timezone(&bot.tz).format("%a %Y-%m-%d %H:%M");
        out.push_str(&format!("\n{}. {at}: {}", i + 1, f.intent));
    }
    Ok(out)
}

/// `n` as the list numbers them, or `all`.
async fn cancel(m: &SessionManager, chat: &ChatKey, n: &str) -> Result<String, ApiError> {
    let store = &m.registry().followups;
    let mut planned = store.chat_followups(chat).await?;
    if n != "all" {
        let i = n.parse::<usize>().ok().and_then(|n| n.checked_sub(1));
        planned = i
            .and_then(|i| planned.into_iter().nth(i))
            .into_iter()
            .collect();
    }
    let mut dropped = 0;
    for f in &planned {
        let why = Some("cancelled by the user");
        dropped += usize::from(store.end_followup(&f.id, "cancelled", why).await?);
    }
    Ok(match (dropped, &planned[..]) {
        (0, _) => "Nothing there to cancel. /proactive lists what is planned.".into(),
        (1, [f]) => format!("Cancelled: {}", f.intent),
        (n, _) => format!("Cancelled {n} follow-ups."),
    })
}

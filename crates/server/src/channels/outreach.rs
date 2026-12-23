//! `/proactive`: whether bots may write to this chat first (#293).

use oort_storage::proactive::ChatKey;

use super::inbound::Chat;
use crate::api::ApiError;
use crate::proactive::gate::Bot;

pub(super) async fn run(chat: &Chat<'_>, rest: &str) -> Result<String, ApiError> {
    let m = chat.m;
    let store = &m.registry().outreach;
    let key = ChatKey {
        channel_id: chat.ch.id.clone(),
        chat_id: chat.msg.chat_id.clone(),
        thread_id: chat.thread().to_string(),
    };
    match rest.to_ascii_lowercase().as_str() {
        "off" => {
            store.set_chat_muted(&key, true).await?;
            return Ok(
                "Off: no bot writes to this chat first any more. /proactive on allows it again."
                    .into(),
            );
        }
        "on" => store.set_chat_muted(&key, false).await?,
        "" => {}
        _ => return Ok("Usage: /proactive [on|off]".into()),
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
    Ok(format!(
        "On: {} may write here first, at most {} times a day{quiet}. /proactive off stops it.",
        bot.name, bot.settings.daily_limit
    ))
}

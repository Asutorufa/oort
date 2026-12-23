//! Sticker markers in messages to channels: a line that is only a marker becomes a sticker the
//! channel sends (with the `stickers` capability); every other marker becomes its emoji.

use base64::Engine;
use oort_channels::adapter::{OutboundMessage, OutboundSticker};
use oort_channels::event::{InboundMessage, InboundSticker};
use oort_storage::stickers::Sticker;

use crate::manager::SessionManager;
use crate::stickers::{label_of, markers, telegram};

/// Stickers one message carries; the rest fall back to text.
const MAX_STICKERS: usize = 3;

/// Marks where a sticker was taken out (never in real text).
const SLOT: char = '\u{0}';

/// What a channel without stickers shows for one: its emoji, else its label (`[wave]`).
fn fallback(s: &Sticker) -> String {
    if s.emoji.is_empty() {
        label_of(s)
    } else {
        s.emoji.clone()
    }
}

/// The text without the markers that become stickers, and those stickers (at most
/// [`MAX_STICKERS`], only when `rich`); the others become their emoji. A marker in the middle of
/// a line counts too: models write `こんにちは！[sticker:…]`, and the UI draws it as a sticker.
/// Unknown markers and code are left alone.
pub fn split<'a>(
    text: &str,
    lookup: impl Fn(&str, &str) -> Option<&'a Sticker>,
    rich: bool,
) -> (String, Vec<&'a Sticker>) {
    let mut stickers: Vec<&'a Sticker> = Vec::new();
    let Some(replaced) = markers::map_lines(text, |m| {
        let s = lookup(m.pack, m.id)?;
        if rich && stickers.len() < MAX_STICKERS {
            stickers.push(s);
            // Marks where it was, so a line left empty can go.
            Some(SLOT.to_string())
        } else {
            Some(fallback(s))
        }
    }) else {
        return (text.to_string(), Vec::new());
    };
    let lines: Vec<String> = replaced
        .split('\n')
        .filter_map(|line| {
            if !line.contains(SLOT) {
                return Some(line.to_string());
            }
            let rest = line.replace(&format!(" {SLOT} "), " ").replace(SLOT, "");
            let rest = rest.trim_end();
            (!rest.trim().is_empty()).then(|| rest.to_string())
        })
        .collect();
    (lines.join("\n").trim().to_string(), stickers)
}

/// Rewrites `msg` for a channel: its stickers attached when `rich`, otherwise as text.
pub async fn prepare(m: &SessionManager, msg: &mut OutboundMessage, rich: bool) {
    if !msg.text.contains(markers::PREFIX) {
        return;
    }
    let service = &m.registry().stickers;
    let Ok(catalog) = service.catalog().await else {
        return;
    };
    let (text, chosen) = split(&msg.text, |p, i| catalog.get(p, i), rich);
    msg.text = text;
    for s in chosen {
        match service.file(&s.pack_id, &s.id).await {
            Ok((bytes, mime)) => msg.stickers.push(OutboundSticker {
                pack: s.pack_id.clone(),
                id: s.id.clone(),
                format: s.format.clone(),
                mime: mime.to_string(),
                emoji: s.emoji.clone(),
                fallback: fallback(s),
                version: s.updated_at,
                data: base64::engine::general_purpose::STANDARD.encode(bytes),
            }),
            Err(e) => {
                tracing::debug!(sticker = %s.id, error = %e, "sticker sent as text");
                if !msg.text.is_empty() {
                    msg.text.push('\n');
                }
                msg.text.push_str(&fallback(s));
            }
        }
    }
}

/// The line a received sticker becomes: the marker of the imported pack that has it (by its
/// set, else any pack), or a note with its emoji the model can still read.
pub fn inbound_line<'a>(
    sticker: &InboundSticker,
    lookup: impl Fn(&str, &str) -> Option<&'a Sticker>,
    all: &'a [Sticker],
) -> String {
    let id = telegram::sticker_id(&sticker.id);
    let known = sticker
        .set
        .as_deref()
        .and_then(|set| lookup(&telegram::pack_id(set), &id))
        .or_else(|| all.iter().find(|s| !id.is_empty() && s.id == id));
    if let Some(s) = known {
        return format!("[sticker:{}/{}]", s.pack_id, s.id);
    }
    let emoji = Some(sticker.emoji.trim()).filter(|e| !e.is_empty());
    match (emoji, sticker.set.as_deref()) {
        (Some(e), Some(set)) => format!("(a sticker: {e}, from the set {set})"),
        (Some(e), None) => format!("(a sticker: {e})"),
        (None, Some(set)) => format!("(a sticker from the set {set})"),
        (None, None) => "(a sticker)".into(),
    }
}

/// Puts a received sticker into the message's text, on a line of its own.
pub async fn absorb(m: &SessionManager, msg: &mut InboundMessage) {
    let Some(sticker) = msg.sticker.take() else {
        return;
    };
    let line = match m.registry().stickers.catalog().await {
        Ok(c) => inbound_line(&sticker, |p, i| c.get(p, i), &c.stickers),
        Err(_) => inbound_line(&sticker, |_, _| None, &[]),
    };
    let text = msg.text.trim_end();
    msg.text = if text.is_empty() {
        line
    } else {
        format!("{text}\n{line}")
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sticker(id: &str, emoji: &str) -> Sticker {
        Sticker {
            pack_id: "p".into(),
            id: id.into(),
            file: format!("{id}.tgs"),
            format: "tgs".into(),
            label: id.into(),
            emoji: emoji.into(),
            text: String::new(),
            mood: vec![],
            when: String::new(),
            tagged: true,
            starred: false,
            position: 0,
            use_count: 0,
            last_used_at: None,
            updated_at: 1,
        }
    }

    #[test]
    fn marker_lines_become_stickers_and_the_rest_emoji() {
        let all = [sticker("wave", "👋"), sticker("plain", "")];
        let lookup = |p: &str, i: &str| all.iter().find(|s| s.pack_id == p && s.id == i);
        let text = "こんにちは！\n[sticker:p/wave]\ninline [sticker:p/plain] here\n\
                    `[sticker:p/wave]`\n[sticker:p/missing]";
        let (rich, stickers) = split(text, lookup, true);
        assert_eq!(
            rich,
            "こんにちは！\ninline here\n`[sticker:p/wave]`\n[sticker:p/missing]"
        );
        let ids: Vec<_> = stickers.iter().map(|s| s.id.as_str()).collect();
        assert_eq!(ids, ["wave", "plain"]);

        // What the model wrote in the chat that showed the problem.
        let (said, one) = split("こんにちは！[sticker:p/wave]", lookup, true);
        assert_eq!((said.as_str(), one.len()), ("こんにちは！", 1));

        let (plain, none) = split(text, lookup, false);
        assert!(none.is_empty());
        assert!(
            plain.starts_with("こんにちは！\n👋\ninline [plain] here"),
            "{plain}"
        );
    }

    #[tokio::test]
    async fn prepare_attaches_the_built_in_file_or_falls_back_to_text() {
        let store =
            std::sync::Arc::new(oort_storage::SqliteSessionStore::in_memory().await.unwrap());
        let reg = std::sync::Arc::new(crate::registry::Registry::new(
            store.clone(),
            std::sync::Arc::new(oort_agent::LocalToolExecutor::new()),
        ));
        let m = SessionManager::new(store, reg);
        let text = "やあ\n[sticker:oort-basic/wave]";
        let mut rich = OutboundMessage {
            text: text.into(),
            ..Default::default()
        };
        prepare(&m, &mut rich, true).await;
        assert_eq!(rich.text, "やあ");
        let s = &rich.stickers[0];
        assert_eq!(
            (s.format.as_str(), s.mime.as_str()),
            ("tgs", "application/x-tgsticker")
        );
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(&s.data)
            .unwrap();
        assert_eq!(bytes[..2], [0x1f, 0x8b], "gzip");

        let mut plain = OutboundMessage {
            text: text.into(),
            ..Default::default()
        };
        prepare(&m, &mut plain, false).await;
        assert!(plain.stickers.is_empty());
        assert_eq!(plain.text, format!("やあ\n{}", s.fallback));
    }

    #[test]
    fn a_received_sticker_becomes_its_marker_or_a_note() {
        let mut cat = sticker("AgADxyz", "😳");
        cat.pack_id = "cat-memes".into();
        let all = [cat];
        let lookup = |p: &str, i: &str| all.iter().find(|s| s.pack_id == p && s.id == i);
        let got = |id: &str, set: Option<&str>, emoji: &str| {
            let s = InboundSticker {
                id: id.into(),
                set: set.map(str::to_string),
                emoji: emoji.into(),
            };
            inbound_line(&s, lookup, &all)
        };
        assert_eq!(
            got("AgADxyz", Some("Cat_Memes"), "😳"),
            "[sticker:cat-memes/AgADxyz]"
        );
        // Found by its id when the pack was imported under another name.
        assert_eq!(
            got("AgADxyz", Some("Other"), ""),
            "[sticker:cat-memes/AgADxyz]"
        );
        assert_eq!(
            got("AgADnew", Some("Other"), "😳"),
            "(a sticker: 😳, from the set Other)"
        );
        assert_eq!(got("AgADnew", None, ""), "(a sticker)");
    }

    #[test]
    fn a_message_of_only_stickers_has_no_text_and_at_most_three() {
        let all = [sticker("wave", "👋")];
        let lookup = |p: &str, i: &str| all.iter().find(|s| s.pack_id == p && s.id == i);
        let text = "[sticker:p/wave]\n".repeat(5);
        let (rest, stickers) = split(&text, lookup, true);
        assert_eq!(stickers.len(), 3);
        assert_eq!(rest, "👋\n👋");
    }
}

//! Sticker markers in messages to channels: a line that is only a marker becomes a sticker the
//! channel sends (with the `stickers` capability); every other marker becomes its emoji.

use base64::Engine;
use oort_storage::stickers::Sticker;

use super::adapter::{OutboundMessage, OutboundSticker};
use crate::manager::SessionManager;
use crate::stickers::{label_of, markers};

/// Stickers one message carries; the rest fall back to text.
const MAX_STICKERS: usize = 3;

/// Marks a marker in the text while lines are looked at (never in real text).
const SLOT: char = '\u{0}';

/// What a channel without stickers shows for one: its emoji, else its label (`[wave]`).
fn fallback(s: &Sticker) -> String {
    if s.emoji.is_empty() {
        label_of(s)
    } else {
        s.emoji.clone()
    }
}

/// The text without the lines that become stickers, and those stickers (at most
/// [`MAX_STICKERS`], only when `rich`). Unknown markers and code are left alone.
pub fn split<'a>(
    text: &str,
    lookup: impl Fn(&str, &str) -> Option<&'a Sticker>,
    rich: bool,
) -> (String, Vec<&'a Sticker>) {
    let mut found: Vec<&'a Sticker> = Vec::new();
    let Some(slotted) = markers::map_lines(text, |m| {
        let s = lookup(m.pack, m.id)?;
        found.push(s);
        Some(format!("{SLOT}{}{SLOT}", found.len() - 1))
    }) else {
        return (text.to_string(), Vec::new());
    };
    let slot_of = |line: &str| -> Option<usize> {
        line.trim()
            .strip_prefix(SLOT)?
            .strip_suffix(SLOT)?
            .parse()
            .ok()
    };
    let mut stickers = Vec::new();
    let mut lines = Vec::new();
    for line in slotted.split('\n') {
        if rich
            && stickers.len() < MAX_STICKERS
            && let Some(i) = slot_of(line)
        {
            stickers.push(found[i]);
            continue;
        }
        let mut out = String::new();
        let mut parts = line.split(SLOT);
        out.push_str(parts.next().unwrap_or_default());
        while let (Some(index), Some(rest)) = (parts.next(), parts.next()) {
            if let Some(s) = index.parse::<usize>().ok().and_then(|i| found.get(i)) {
                out.push_str(&fallback(s));
            }
            out.push_str(rest);
        }
        lines.push(out);
    }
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
            "こんにちは！\ninline [plain] here\n`[sticker:p/wave]`\n[sticker:p/missing]"
        );
        assert_eq!(stickers.len(), 1);
        assert_eq!(stickers[0].id, "wave");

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
    fn a_message_of_only_stickers_has_no_text_and_at_most_three() {
        let all = [sticker("wave", "👋")];
        let lookup = |p: &str, i: &str| all.iter().find(|s| s.pack_id == p && s.id == i);
        let text = "[sticker:p/wave]\n".repeat(5);
        let (rest, stickers) = split(&text, lookup, true);
        assert_eq!(stickers.len(), 3);
        assert_eq!(rest, "👋\n👋");
    }
}

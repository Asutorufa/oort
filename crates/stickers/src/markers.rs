//! `[sticker:<pack>/<id>]` markers: whole-line or inline, never inside code.

use std::collections::HashSet;

use oort_storage::stickers::valid_id;

pub const PREFIX: &str = "[sticker:";
const MAX_INNER: usize = 64 + 1 + 64;

/// A sticker reference parsed from a marker.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Marker<'a> {
    pub pack: &'a str,
    pub id: &'a str,
}

fn parse_marker_at(line: &str, start: usize) -> Option<(usize, Marker<'_>)> {
    let rest = line.get(start..)?.strip_prefix(PREFIX)?;
    let close = rest.find(']')?;
    if close > MAX_INNER {
        return None;
    }
    let (pack, id) = rest[..close].split_once('/')?;
    (valid_id(pack) && valid_id(id))
        .then_some((start + PREFIX.len() + close + 1, Marker { pack, id }))
}

/// The marker a (trimmed) line consists of, if any.
pub fn parse_line(line: &str) -> Option<Marker<'_>> {
    let t = line.trim();
    let (end, marker) = parse_marker_at(t, 0)?;
    (end == t.len()).then_some(marker)
}

/// Whether a line opens or closes a fenced code block.
fn is_fence(line: &str) -> bool {
    let t = line.trim_start();
    t.starts_with("```") || t.starts_with("~~~")
}

/// Finds the end byte index (exclusive) of a CommonMark inline code span starting at `start`.
fn find_code_span_end(bytes: &[u8], start: usize, tick_len: usize) -> Option<usize> {
    let mut i = start + tick_len;
    while i < bytes.len() {
        if bytes[i] == b'`' {
            let mut end = i + 1;
            while end < bytes.len() && bytes[end] == b'`' {
                end += 1;
            }
            if end - i == tick_len {
                return Some(end);
            }
            i = end;
        } else {
            i += 1;
        }
    }
    None
}

/// Rewrites every marker outside code fences and inline code spans with `f` (which may keep it by
/// returning `None`). Returns `None` when nothing changed, so callers can keep the original.
pub fn map_lines(text: &str, mut f: impl FnMut(Marker<'_>) -> Option<String>) -> Option<String> {
    if !text.contains(PREFIX) {
        return None;
    }
    let mut out = String::with_capacity(text.len() + 64);
    let mut fenced = false;
    let mut changed = false;
    for (line_idx, line) in text.split('\n').enumerate() {
        if line_idx > 0 {
            out.push('\n');
        }
        if is_fence(line) {
            fenced = !fenced;
            out.push_str(line);
            continue;
        }
        if fenced || !line.contains(PREFIX) {
            out.push_str(line);
            continue;
        }
        let bytes = line.as_bytes();
        let mut unmatched_ticks: Option<HashSet<usize>> = None;
        let mut pos = 0;
        let mut i = 0;
        while i < bytes.len() {
            if bytes[i] == b'`' {
                let mut run_end = i + 1;
                while run_end < bytes.len() && bytes[run_end] == b'`' {
                    run_end += 1;
                }
                let tick_len = run_end - i;
                let known_unmatched = unmatched_ticks
                    .as_ref()
                    .is_some_and(|set| set.contains(&tick_len));
                if !known_unmatched {
                    if let Some(close_end) = find_code_span_end(bytes, i, tick_len) {
                        i = close_end;
                        continue;
                    }
                    unmatched_ticks
                        .get_or_insert_with(HashSet::new)
                        .insert(tick_len);
                }
                i = run_end;
                continue;
            }
            if bytes[i] == b'['
                && let Some((end, m)) = parse_marker_at(line, i)
            {
                if let Some(new) = f(m) {
                    out.push_str(&line[pos..i]);
                    out.push_str(&new);
                    pos = end;
                    changed = true;
                }
                i = end;
                continue;
            }
            i += 1;
        }
        out.push_str(&line[pos..]);
    }
    changed.then_some(out)
}

/// The markers of a text (outside code fences and inline code spans), in order.
pub fn all(text: &str) -> Vec<(String, String)> {
    let mut found = Vec::new();
    map_lines(text, |m| {
        found.push((m.pack.to_string(), m.id.to_string()));
        None
    });
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_whole_line_markers_only() {
        assert_eq!(
            parse_line("  [sticker:cat/side_eye] "),
            Some(Marker {
                pack: "cat",
                id: "side_eye"
            })
        );
        assert_eq!(parse_line("see [sticker:cat/side_eye]"), None);
        assert_eq!(parse_line("[sticker:cat/../x]"), None);
        assert_eq!(parse_line("[sticker:cat]"), None);
    }

    #[test]
    fn skips_code_blocks_and_inline_code() {
        let text = "hi [sticker:a/b]\n`[sticker:a/inline]`\n```\n[sticker:a/c]\n```\n[sticker:a/d]";
        assert_eq!(
            all(text),
            [("a".into(), "b".into()), ("a".into(), "d".into())]
        );
        let out = map_lines(text, |m| Some(format!("<{}>", m.id))).unwrap();
        assert_eq!(
            out,
            "hi <b>\n`[sticker:a/inline]`\n```\n[sticker:a/c]\n```\n<d>"
        );
        assert_eq!(map_lines("plain", |_| Some(String::new())), None);
    }

    #[test]
    fn parses_inline_markers_with_utf8_and_unmatched_backticks() {
        let text = "你好！👋 [sticker:oort-basic/wave] 和 ` [sticker:oort-basic/ok]";
        assert_eq!(
            all(text),
            [
                ("oort-basic".into(), "wave".into()),
                ("oort-basic".into(), "ok".into())
            ]
        );
        let out = map_lines(text, |m| Some(format!("<{}>", m.id))).unwrap();
        assert_eq!(out, "你好！👋 <wave> 和 ` <ok>");
    }
}

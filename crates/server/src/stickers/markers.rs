//! `[sticker:<pack>/<id>]` markers: a whole line each, never inside a code block.

use oort_storage::stickers::valid_id;

pub const PREFIX: &str = "[sticker:";

/// A sticker reference parsed from a marker line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Marker<'a> {
    pub pack: &'a str,
    pub id: &'a str,
}

/// The marker a (trimmed) line consists of, if any.
pub fn parse_line(line: &str) -> Option<Marker<'_>> {
    let inner = line.trim().strip_prefix(PREFIX)?.strip_suffix(']')?;
    let (pack, id) = inner.split_once('/')?;
    (valid_id(pack) && valid_id(id)).then_some(Marker { pack, id })
}

/// Whether a line opens or closes a fenced code block.
fn is_fence(line: &str) -> bool {
    let t = line.trim_start();
    t.starts_with("```") || t.starts_with("~~~")
}

/// Rewrites every marker line outside code fences with `f` (which may keep it by returning
/// `None`). Returns `None` when nothing changed, so callers can keep the original.
pub fn map_lines(text: &str, mut f: impl FnMut(Marker<'_>) -> Option<String>) -> Option<String> {
    if !text.contains(PREFIX) {
        return None;
    }
    let mut out = String::with_capacity(text.len() + 64);
    let mut fenced = false;
    let mut changed = false;
    for (i, line) in text.split('\n').enumerate() {
        if i > 0 {
            out.push('\n');
        }
        if is_fence(line) {
            fenced = !fenced;
        } else if !fenced
            && let Some(m) = parse_line(line)
            && let Some(new) = f(m)
        {
            out.push_str(&new);
            changed = true;
            continue;
        }
        out.push_str(line);
    }
    changed.then_some(out)
}

/// The markers of a text (outside code fences), in order.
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
    fn skips_code_blocks() {
        let text = "hi\n[sticker:a/b]\n```\n[sticker:a/c]\n```\n[sticker:a/d]";
        assert_eq!(
            all(text),
            [("a".into(), "b".into()), ("a".into(), "d".into())]
        );
        let out = map_lines(text, |m| Some(format!("<{}>", m.id))).unwrap();
        assert_eq!(out, "hi\n<b>\n```\n[sticker:a/c]\n```\n<d>");
        assert_eq!(map_lines("plain", |_| Some(String::new())), None);
    }
}

//! Splits a long answer into messages without breaking its Markdown (#282): at paragraphs, then
//! lines, then words; a code block cut in two is closed and opened again, and a link stays whole.

/// The shortest limit a channel can ask for; less leaves no room for anything.
pub const MIN_LEN: usize = 200;
/// Longer than any platform takes.
pub const MAX_LEN: usize = 100_000;
/// Longest opening line of a code block that is repeated in the next message.
const MAX_OPENER: usize = 64;

/// An open code block: its opening line, and the marks that close it.
#[derive(Debug, Clone, PartialEq)]
struct Fence {
    open: String,
    close: String,
}

/// Follows code blocks over one line.
fn step(fence: Option<Fence>, line: &str) -> Option<Fence> {
    let body = line.trim_end_matches(['\n', '\r']);
    let t = body.trim_start();
    let mark = match t.chars().next() {
        Some(c @ ('`' | '~')) => c,
        _ => return fence,
    };
    let run = t.chars().take_while(|c| *c == mark).count();
    if run < 3 {
        return fence;
    }
    let rest = &t[run..];
    match fence {
        Some(f) => {
            let closes =
                rest.trim().is_empty() && f.close.starts_with(mark) && run >= f.close.len();
            (!closes).then_some(f)
        }
        // "```inline```" is no opening.
        None if mark == '`' && rest.contains('`') => None,
        None => {
            let close = mark.to_string().repeat(run);
            let open = if body.chars().count() <= MAX_OPENER {
                body.to_string()
            } else {
                close.clone()
            };
            Some(Fence { open, close })
        }
    }
}

fn len(s: &str) -> usize {
    s.chars().count()
}

/// The byte index after `max` characters.
fn after(s: &str, max: usize) -> usize {
    s.char_indices().nth(max).map_or(s.len(), |(i, _)| i)
}

/// Byte ranges of `s` that must not be cut: `[text](url)` and bare URLs.
fn whole(s: &str) -> Vec<(usize, usize)> {
    let mut out = vec![];
    let mut from = 0;
    while let Some(i) = s[from..].find('[').map(|i| from + i) {
        from = i + 1;
        let Some(mid) = s[i..].find("](").map(|k| i + k) else {
            break;
        };
        if s[i..mid].contains('\n') {
            continue;
        }
        if let Some(end) = s[mid..].find(')').map(|k| mid + k + 1)
            && !s[mid..end].contains(char::is_whitespace)
        {
            out.push((i, end));
            from = end;
        }
    }
    for scheme in ["http://", "https://"] {
        for (i, _) in s.match_indices(scheme) {
            let end = s[i..].find(char::is_whitespace).map_or(s.len(), |k| i + k);
            out.push((i, end));
        }
    }
    out
}

/// Where to cut a line longer than `max` characters.
fn cut(line: &str, max: usize) -> usize {
    let hard = after(line, max);
    let keep = whole(line);
    let inside = |i: usize| keep.iter().find(|(a, b)| *a < i && i < *b);
    let word = line[..hard]
        .char_indices()
        .rev()
        .filter(|(_, c)| c.is_whitespace())
        .map(|(i, c)| i + c.len_utf8())
        .find(|i| inside(*i).is_none() && len(&line[..*i]) * 3 > max);
    if let Some(i) = word {
        return i;
    }
    match inside(hard) {
        // A link that fits a message of its own moves there whole.
        Some((a, _)) if *a > 0 => *a,
        _ => hard,
    }
}

/// `text` in pieces of at most `max` characters.
pub fn split(text: &str, max: usize) -> Vec<String> {
    let max = max.clamp(MIN_LEN, MAX_LEN);
    if len(text) <= max {
        return vec![text.to_string()];
    }
    let mut out = Vec::new();
    let mut rest = text.to_string();
    while len(&rest) > max {
        let (head, tail) = first(&rest, max);
        let shown = head.trim_end();
        if !shown.trim().is_empty() {
            out.push(shown.to_string());
        }
        rest = tail;
    }
    if !rest.trim().is_empty() {
        out.push(rest.trim_end().to_string());
    }
    out
}

/// The first piece, and what follows it (with a code block opened again).
fn first(text: &str, max: usize) -> (String, String) {
    let mut fence: Option<Fence> = None;
    let (mut at, mut used) = (0, 0);
    // Ends of the last paragraph and line outside code, and of the last line within it.
    let (mut paragraph, mut line_end) = (0, 0);
    let mut in_code: Option<(usize, Fence)> = None;
    for line in text.split_inclusive('\n') {
        let next = step(fence.clone(), line);
        // Room to close the block the piece would end in.
        let closing = next.as_ref().map_or(0, |f| len(&f.close) + 1);
        if used + len(line) + closing > max {
            break;
        }
        at += line.len();
        used += len(line);
        match &next {
            None => {
                line_end = at;
                if line.trim().is_empty() {
                    paragraph = at;
                }
            }
            // Not right after the opening: that would leave an empty block.
            Some(f) if fence.is_some() => in_code = Some((at, f.clone())),
            Some(_) => {}
        }
        fence = next;
    }
    let long_enough = |i: usize| len(&text[..i]) * 3 > max;
    let plain = |i: usize| (text[..i].to_string(), text[i..].to_string());
    for i in [paragraph, line_end] {
        if i > 0 && long_enough(i) {
            return plain(i);
        }
    }
    let reopened = |i: usize, f: &Fence| {
        let head = text[..i].trim_end_matches('\n');
        (
            format!("{head}\n{}", f.close),
            format!("{}\n{}", f.open, &text[i..]),
        )
    };
    if let Some((i, f)) = in_code.filter(|(i, _)| long_enough(*i)) {
        return reopened(i, &f);
    }
    // One long line: cut it, after the lines before it.
    let room = max.saturating_sub(used);
    match &fence {
        Some(f) => {
            let room = room.saturating_sub(len(&f.close) + 1).max(1);
            let i = at + after(&text[at..], room);
            reopened(i, f)
        }
        None if room * 3 < max && line_end > 0 => plain(line_end),
        None => plain(at + cut(&text[at..], room)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(parts: &[String], max: usize) {
        for p in parts {
            assert!(len(p) <= max, "{} > {max}: {p}", len(p));
            let open = p.split_inclusive('\n').fold(None, step);
            assert_eq!(open, None, "an open code block: {p}");
        }
    }

    #[test]
    fn short_text_is_one_message() {
        assert_eq!(split("hi\n", 200), ["hi\n"]);
        assert_eq!(split("", 200), [""]);
    }

    #[test]
    fn paragraphs_come_before_lines() {
        let a = "a ".repeat(60);
        let text = format!("{a}\n\n{a}\nline\n{a}");
        let parts = split(&text, 250);
        check(&parts, 250);
        assert_eq!(parts[0], a.trim_end());
        assert!(parts[1].starts_with("a a"));
    }

    #[test]
    fn a_long_code_block_is_closed_and_opened_again() {
        let code: String = (0..80).map(|i| format!("let x{i} = {i};\n")).collect();
        let text = format!("Here:\n\n```rust\n{code}```\n\nDone.");
        let parts = split(&text, 300);
        check(&parts, 300);
        assert!(parts.len() > 3);
        assert!(parts[1].starts_with("```rust\nlet x"), "{}", parts[1]);
        assert!(parts[0].ends_with("\n```"));
        let all: Vec<&str> = parts
            .iter()
            .flat_map(|p| p.lines())
            .filter(|l| l.starts_with("let"))
            .collect();
        assert_eq!(all.len(), 80, "no line is lost or cut");
        assert!(parts.last().unwrap().ends_with("Done."));
    }

    #[test]
    fn one_endless_code_line_and_one_endless_word_end() {
        let text = format!("~~~\n{}\n~~~\nend", "x".repeat(1000));
        let parts = split(&text, 200);
        check(&parts, 200);
        let xs: usize = parts.iter().map(|p| p.matches('x').count()).sum();
        assert_eq!(xs, 1000);
        let word = "あ".repeat(1000);
        let parts = split(&word, 200);
        check(&parts, 200);
        assert_eq!(parts.concat(), word);
    }

    #[test]
    fn links_stay_whole() {
        let link = format!("[the docs](https://example.com/{})", "p".repeat(80));
        let text = format!("{}{link} and {}", "word ".repeat(30), "more ".repeat(40));
        let parts = split(&text, 200);
        check(&parts, 200);
        assert_eq!(parts.iter().filter(|p| p.contains(&link)).count(), 1);
        // Without a space before it too.
        let text = format!("{}{link}", "字".repeat(150));
        let parts = split(&text, 200);
        check(&parts, 200);
        assert!(parts.contains(&link), "{parts:?}");
    }

    #[test]
    fn any_text_ends_within_the_limit() {
        // A cheap generator: every mix of the pieces that matter.
        let bits = [
            "word ",
            "\n",
            "\n\n",
            "```\n",
            "```rust\n",
            "~~~~\n",
            "[a](http://x.y/z) ",
            "長い文",
        ];
        let mut seed = 7_u64;
        for _ in 0..300 {
            let mut text = String::new();
            for _ in 0..400 {
                seed = seed
                    .wrapping_mul(6364136223846793005)
                    .wrapping_add(1442695040888963407);
                text.push_str(bits[(seed >> 33) as usize % bits.len()]);
            }
            let parts = split(&text, 200);
            for p in &parts {
                assert!(len(p) <= 200, "{p}");
            }
            let words = |s: &str| s.matches("word").count();
            assert_eq!(parts.iter().map(|p| words(p)).sum::<usize>(), words(&text));
        }
    }
}

//! ANSI escape stripping, carriage-return folding, and byte-bounded output normalization
//! for PTY command output returned to LLMs and ACP agents (#127).

/// Converts raw PTY bytes into LLM-safe plain text:
/// - Strips CSI (`\x1b[...`), OSC/DCS/APC/PM/SOS (`\x1b]...BEL|ST`), and two-char escapes.
/// - Collapses `\r`-overwritten progress lines (keeping only the final state of each line).
/// - Applies `\x08` backspaces.
/// - Drops other control characters except `\t` and `\n`.
pub fn normalize_pty_output(raw: &[u8]) -> String {
    let s = String::from_utf8_lossy(raw);
    let mut out = String::with_capacity(s.len());
    let mut line = String::new();
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\x1b' => match chars.peek() {
                // CSI: parameters and intermediates, then one final byte in 0x40..=0x7E.
                Some('[') => {
                    chars.next();
                    for c in chars.by_ref() {
                        if ('@'..='~').contains(&c) {
                            break;
                        }
                    }
                }
                // OSC / DCS / APC / PM / SOS: up to BEL or ST (`ESC \`).
                Some(']' | 'P' | '_' | '^' | 'X') => {
                    chars.next();
                    while let Some(c) = chars.next() {
                        if c == '\x07' {
                            break;
                        }
                        if c == '\x1b' && chars.peek() == Some(&'\\') {
                            chars.next();
                            break;
                        }
                    }
                }
                // Charset selection takes two more bytes.
                Some('(' | ')' | '*' | '+') => {
                    chars.next();
                    chars.next();
                }
                Some(_) => {
                    chars.next();
                }
                None => {}
            },
            '\r' => {
                // On Unix PTYs with ONLCR, `\r\n` from a program arrives as `\r\r\n`.
                // Treat any run of `\r` immediately followed by `\n` as a line ending, not an overwrite.
                while chars.peek() == Some(&'\r') {
                    chars.next();
                }
                if chars.peek() != Some(&'\n') {
                    line.clear();
                }
            }
            '\n' => {
                out.push_str(line.trim_end());
                out.push('\n');
                line.clear();
            }
            '\x08' => {
                line.pop();
            }
            '\t' => line.push(c),
            c if c.is_control() => {}
            c => line.push(c),
        }
    }
    out.push_str(line.trim_end());
    out
}

/// Truncates `text` from the beginning so the returned tail is at most `max_bytes` bytes long,
/// always cutting on a valid UTF-8 character boundary.
///
/// Returns `(result, truncated)`.
pub fn truncate_from_start(text: &str, max_bytes: usize) -> (String, bool) {
    if text.len() <= max_bytes {
        return (text.to_string(), false);
    }
    if max_bytes == 0 {
        return (String::new(), !text.is_empty());
    }
    let mut start = text.len() - max_bytes;
    while start < text.len() && !text.is_char_boundary(start) {
        start += 1;
    }
    (text[start..].to_string(), true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_ansi_and_folds_carriage_returns() {
        let raw = b"\x1b[1;32mok\x1b[0m done\r\n\x1b[33m10%\r50%\r100%\x1b[0m\n\x1b]0;window\x07$ lsx\x08\n";
        assert_eq!(normalize_pty_output(raw), "ok done\n100%\n$ ls\n");
    }

    #[test]
    fn handles_osc_with_st_terminator() {
        let raw = b"\x1b]8;;https://example.com\x1b\\link\x1b]8;;\x1b\\\n";
        assert_eq!(normalize_pty_output(raw), "link\n");
    }

    #[test]
    fn truncates_from_start_on_utf8_boundary() {
        let text = "hello 世界!";
        // "世界!" is 3 + 3 + 1 = 7 bytes; asking for 5 bytes should drop "世" cleanly.
        let (out, truncated) = truncate_from_start(text, 5);
        assert!(truncated);
        assert!(out.len() <= 5);
        assert_eq!(out, "界!");

        let (full, not_trunc) = truncate_from_start(text, 100);
        assert!(!not_trunc);
        assert_eq!(full, text);
    }
}

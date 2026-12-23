//! Structure-aware chunking (#109): sections stay whole when small and are split into
//! overlapping windows, preferring paragraph, line and sentence boundaries, when large.

use oort_storage::project_docs::NewDocChunk;

use super::extract::Section;

/// Preferred chunk size in characters.
pub const TARGET_CHARS: usize = 1_000;
/// Hard upper bound of a chunk in characters.
pub const MAX_CHARS: usize = 1_200;
/// Characters repeated at the start of the next window of a split section.
pub const OVERLAP_CHARS: usize = 150;

/// A rough token count: about four ASCII characters per token, one per other character
/// (CJK text tokenizes close to one token per character).
pub fn estimate_tokens(text: &str) -> i64 {
    let (ascii, other) = text.chars().fold((0usize, 0usize), |(a, o), c| {
        if c.is_ascii() { (a + 1, o) } else { (a, o + 1) }
    });
    (ascii.div_ceil(4) + other) as i64
}

/// The end (exclusive) of a window starting at `start`, at the best boundary in
/// `[start + TARGET/2, start + MAX]`.
fn window_end(chars: &[char], start: usize) -> usize {
    let hard = (start + MAX_CHARS).min(chars.len());
    if hard == chars.len() {
        return hard;
    }
    let soft = start + TARGET_CHARS / 2;
    let find = |pred: &dyn Fn(usize) -> bool| (soft..hard).rev().find(|&i| pred(i));
    find(&|i| chars[i] == '\n' && i > 0 && chars[i - 1] == '\n')
        .or_else(|| find(&|i| chars[i] == '\n'))
        .or_else(|| {
            find(&|i| {
                matches!(chars[i - 1], '.' | '!' | '?' | '。' | '！' | '？')
                    && (chars[i].is_whitespace() || !chars[i - 1].is_ascii())
            })
        })
        .or_else(|| find(&|i| chars[i].is_whitespace()))
        .unwrap_or(hard)
}

/// Splits one section into `(char_offset_in_section, text)` windows.
fn windows(text: &str) -> Vec<(usize, String)> {
    let chars: Vec<char> = text.chars().collect();
    let mut out = Vec::new();
    let mut start = 0;
    while start < chars.len() {
        let end = window_end(&chars, start);
        let piece: String = chars[start..end].iter().collect();
        if !piece.trim().is_empty() {
            out.push((start, piece.trim().to_string()));
        }
        if end >= chars.len() {
            break;
        }
        // Step back for overlap, then forward to a word start so no window opens mid-word.
        let mut next = end.saturating_sub(OVERLAP_CHARS).max(start + 1);
        if let Some(ws) = (next..end.min(next + 40)).find(|&i| chars[i].is_whitespace()) {
            next = ws + 1;
        }
        start = next;
    }
    out
}

/// `Lines a–b` for a window of plain text.
fn line_locator(text: &str, char_start: usize, piece: &str) -> String {
    let first = text.chars().take(char_start).filter(|&c| c == '\n').count() + 1;
    let last = first + piece.chars().filter(|&c| c == '\n').count();
    if first == last {
        format!("Line {first}")
    } else {
        format!("Lines {first}–{last}")
    }
}

/// Chunks the extracted sections of a document, in order.
pub fn chunk_sections(sections: &[Section]) -> Vec<NewDocChunk> {
    let mut out = Vec::new();
    let mut doc_offset = 0usize;
    for section in sections {
        let parts = windows(&section.text);
        let split = parts.len() > 1;
        for (k, (offset, content)) in parts.into_iter().enumerate() {
            let locator = if section.locator.is_empty() {
                line_locator(&section.text, offset, &content)
            } else if split {
                format!("{} (part {})", section.locator, k + 1)
            } else {
                section.locator.clone()
            };
            out.push(NewDocChunk {
                token_estimate: estimate_tokens(&content),
                char_offset: (doc_offset + offset) as i64,
                locator,
                content,
            });
        }
        doc_offset += section.text.chars().count();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn section(locator: &str, text: &str) -> Section {
        Section {
            locator: locator.into(),
            text: text.into(),
        }
    }

    #[test]
    fn small_sections_stay_whole() {
        let chunks = chunk_sections(&[section("## A", "alpha"), section("## B", "beta")]);
        assert_eq!(chunks.len(), 2);
        assert_eq!(chunks[1].locator, "## B");
        assert_eq!(chunks[1].char_offset, 5);
    }

    #[test]
    fn large_sections_split_with_overlap_at_paragraphs() {
        let para = "word ".repeat(150); // 750 chars
        let text = format!("{para}\n\n{para}\n\n{para}");
        let chunks = chunk_sections(&[section("Page 2", &text)]);
        assert!(chunks.len() >= 2);
        assert!(
            chunks
                .iter()
                .all(|c| c.content.chars().count() <= MAX_CHARS)
        );
        assert_eq!(chunks[0].locator, "Page 2 (part 1)");
        // Consecutive windows overlap.
        let first_end = chunks[0].char_offset as usize + chunks[0].content.len();
        assert!((chunks[1].char_offset as usize) < first_end);
    }

    #[test]
    fn plain_text_gets_line_ranges_and_cjk_token_estimates() {
        let text: String = (1..=200).map(|i| format!("row {i},value\n")).collect();
        let chunks = chunk_sections(&[section("", &text)]);
        assert!(chunks[0].locator.starts_with("Lines 1–"));
        assert!(chunks.last().unwrap().locator.contains("200"));
        assert_eq!(estimate_tokens("abcdefgh"), 2);
        assert_eq!(estimate_tokens("認証フロー"), 5);
    }

    #[test]
    fn unbroken_text_still_terminates() {
        let text = "x".repeat(5_000);
        let chunks = chunk_sections(&[section("", &text)]);
        assert!(chunks.len() >= 4);
        assert!(chunks.iter().all(|c| c.content.len() <= MAX_CHARS));
    }
}

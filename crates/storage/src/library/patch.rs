//! Atomic search-and-replace patching and excerpt helpers shared by Library writes.

use super::types::LibraryPatch;

#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum PatchError {
    #[error("patches must not be empty")]
    EmptyPatches,
    #[error("patch[{index}].search must not be empty")]
    EmptySearch { index: usize },
    #[error(
        "patch[{index}] search text was not found in the current document; call read_library_item first to inspect the latest content"
    )]
    NotFound { index: usize },
    #[error(
        "patch[{index}] search text matched {occurrences} locations; provide more surrounding context so it matches uniquely"
    )]
    Ambiguous { index: usize, occurrences: usize },
}

/// Applies ordered search-and-replace patches atomically (all-or-nothing).
///
/// Each `search` snippet must match **exactly once** in the running document state; otherwise the
/// entire operation fails with a descriptive error so long-lived notes are never partially mutated.
pub fn apply_patches_atomic(base: &str, patches: &[LibraryPatch]) -> Result<String, PatchError> {
    if patches.is_empty() {
        return Err(PatchError::EmptyPatches);
    }
    let mut current = base.to_string();
    for (index, patch) in patches.iter().enumerate() {
        if patch.search.is_empty() {
            return Err(PatchError::EmptySearch { index });
        }
        let mut matches = current.match_indices(&patch.search);
        let Some((pos, matched)) = matches.next() else {
            return Err(PatchError::NotFound { index });
        };
        let extra = matches.count();
        if extra > 0 {
            return Err(PatchError::Ambiguous {
                index,
                occurrences: 1 + extra,
            });
        }
        let end = pos + matched.len();
        let mut next = String::with_capacity(current.len() - matched.len() + patch.replace.len());
        next.push_str(&current[..pos]);
        next.push_str(&patch.replace);
        next.push_str(&current[end..]);
        current = next;
    }
    Ok(current)
}

/// Builds a compact single-line excerpt (at most ~160 chars) for the hot `library_items` table.
pub fn build_excerpt(kind: &str, content: &str) -> String {
    let raw = match kind {
        "markdown" => content
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && !l.starts_with("```") && !l.starts_with("---"))
            .map(|l| {
                l.trim_start_matches('#')
                    .trim_start_matches(['-', '*', '>'])
                    .trim()
            })
            .filter(|l| !l.is_empty())
            .take(4)
            .collect::<Vec<_>>()
            .join(" "),
        "html" => strip_html_tags(content),
        _ => content
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .take(3)
            .collect::<Vec<_>>()
            .join(" "),
    };
    let collapsed: String = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    truncate_chars(&collapsed, 160)
}

/// The first visible text of a document: tags become spaces, and `<script>`/`<style>` bodies go.
fn strip_html_tags(html: &str) -> String {
    let mut out = String::new();
    let mut rest = html;
    while out.len() < 400 {
        let Some(open) = rest.find('<') else {
            out.push_str(rest);
            break;
        };
        out.push_str(&rest[..open]);
        out.push(' ');
        rest = &rest[open..];
        let hidden = ["script", "style"].into_iter().find(|name| {
            rest.get(1..=name.len())
                .is_some_and(|tag| tag.eq_ignore_ascii_case(name))
        });
        if let Some(name) = hidden {
            let Some(end) = find_closing_tag(rest, name) else {
                break;
            };
            rest = &rest[end..];
        }
        let Some(close) = rest.find('>') else {
            break;
        };
        rest = &rest[close + 1..];
    }
    out
}

/// Where `</name` starts in `html`, ignoring ASCII case.
fn find_closing_tag(html: &str, name: &str) -> Option<usize> {
    html.match_indices("</").map(|(at, _)| at).find(|at| {
        html.get(at + 2..at + 2 + name.len())
            .is_some_and(|tag| tag.eq_ignore_ascii_case(name))
    })
}

fn truncate_chars(s: &str, max_chars: usize) -> String {
    for (count, (idx, _)) in s.char_indices().enumerate() {
        if count == max_chars {
            let mut res = s[..idx].trim_end().to_string();
            res.push('…');
            return res;
        }
    }
    s.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn atomic_patches_apply_in_order() {
        let base = "alpha\nbeta\ngamma\n";
        let out = apply_patches_atomic(
            base,
            &[
                LibraryPatch {
                    search: "beta".into(),
                    replace: "BETA".into(),
                },
                LibraryPatch {
                    search: "BETA\ngamma".into(),
                    replace: "BETA\nGAMMA".into(),
                },
            ],
        )
        .unwrap();
        assert_eq!(out, "alpha\nBETA\nGAMMA\n");
    }

    #[test]
    fn html_excerpts_skip_scripts_and_styles() {
        let html = "<STYLE>.見出し{}</STYLE><h1>予定</h1><script>const 文 = '<b>';</script >\
                    <p>牛乳</p><script>途中";
        assert_eq!(build_excerpt("html", html), "予定 牛乳");
        assert_eq!(build_excerpt("html", "開始<b"), "開始");
    }

    #[test]
    fn atomic_patches_reject_missing_or_ambiguous() {
        let err = apply_patches_atomic(
            "foo bar foo",
            &[LibraryPatch {
                search: "foo".into(),
                replace: "baz".into(),
            }],
        )
        .unwrap_err();
        assert_eq!(
            err,
            PatchError::Ambiguous {
                index: 0,
                occurrences: 2
            }
        );

        let err2 = apply_patches_atomic(
            "hello",
            &[LibraryPatch {
                search: "missing".into(),
                replace: "x".into(),
            }],
        )
        .unwrap_err();
        assert_eq!(err2, PatchError::NotFound { index: 0 });
    }
}

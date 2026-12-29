//! Atomic search-and-replace patching and excerpt helpers shared by Library writes.

use std::fmt;

use super::types::LibraryPatch;

#[derive(Debug, PartialEq, Eq)]
pub enum PatchError {
    EmptyPatches,
    EmptySearch { index: usize },
    NotFound { index: usize },
    Ambiguous { index: usize, occurrences: usize },
}

impl fmt::Display for PatchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EmptyPatches => write!(f, "patches must not be empty"),
            Self::EmptySearch { index } => write!(f, "patch[{index}].search must not be empty"),
            Self::NotFound { index } => write!(
                f,
                "patch[{index}] search text was not found in the current document; call read_library_item first to inspect the latest content"
            ),
            Self::Ambiguous { index, occurrences } => write!(
                f,
                "patch[{index}] search text matched {occurrences} locations; provide more surrounding context so it matches uniquely"
            ),
        }
    }
}

impl std::error::Error for PatchError {}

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

fn strip_html_tags(html: &str) -> String {
    let mut out = String::new();
    let mut in_tag = false;
    let mut in_style_or_script = false;
    let lower = html.to_ascii_lowercase();
    let bytes = html.as_bytes();
    let mut i = 0;
    while i < bytes.len() && out.len() < 400 {
        if !in_tag && (lower[i..].starts_with("<script") || lower[i..].starts_with("<style")) {
            in_style_or_script = true;
        } else if in_style_or_script && lower[i..].starts_with("</script>") {
            in_style_or_script = false;
            i += 9;
            continue;
        } else if in_style_or_script && lower[i..].starts_with("</style>") {
            in_style_or_script = false;
            i += 8;
            continue;
        }
        if in_style_or_script {
            i += 1;
            continue;
        }
        let Some(ch) = html[i..].chars().next() else {
            break;
        };
        if ch == '<' {
            in_tag = true;
            out.push(' ');
        } else if ch == '>' {
            in_tag = false;
        } else if !in_tag {
            out.push(ch);
        }
        i += ch.len_utf8();
    }
    out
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

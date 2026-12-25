//! Clean Markdown rendering of a conversation (#72): YAML frontmatter, then the user and
//! assistant turns in order. Thinking and tool activity are optional `<details>` blocks, and a
//! selection of turns can be taken out of a longer conversation.

use std::fmt::Write as _;

use oort_llm::{Citation, ContentPart, DocumentSource, ImageSource, Message, Role};

use crate::{Sanitizer, conversation, iso};

#[derive(Debug, Clone, Default)]
pub struct MarkdownOptions {
    pub include_thinking: bool,
    pub include_tools: bool,
    /// First `seq` of each turn to include; `None` for all of them.
    pub turns: Option<Vec<usize>>,
}

/// Longest tool argument / result text kept in the export.
const TOOL_TEXT_LIMIT: usize = 4000;

pub struct Header<'a> {
    pub title: &'a str,
    pub model: &'a str,
    pub provider: Option<&'a str>,
    pub created_at: i64,
    pub updated_at: i64,
    pub now: i64,
}

/// Renders the conversation. With a sanitizer, every text of it is cleaned on the way.
pub fn render(
    header: &Header<'_>,
    messages: &[Message],
    opts: &MarkdownOptions,
    clean: Option<&Sanitizer>,
) -> String {
    let out = render_as_is(header, messages, opts);
    // The output is prose, code and tool activity in one text; the strict reading fits the
    // last, and the others lose nothing but paths by it.
    match clean {
        Some(clean) if opts.include_tools => clean.strict(&out),
        Some(clean) => clean.text(&out),
        None => out,
    }
}

fn render_as_is(header: &Header<'_>, messages: &[Message], opts: &MarkdownOptions) -> String {
    let mut out = String::new();
    out.push_str("---\n");
    let _ = writeln!(out, "title: {}", yaml_str(header.title));
    let _ = writeln!(out, "model: {}", yaml_str(header.model));
    if let Some(p) = header.provider {
        let _ = writeln!(out, "provider: {}", yaml_str(p));
    }
    let _ = writeln!(out, "created: {}", iso(header.created_at));
    let _ = writeln!(out, "updated: {}", iso(header.updated_at));
    let _ = writeln!(out, "exported: {}", iso(header.now));
    out.push_str("---\n\n");
    let _ = writeln!(out, "# {}\n", one_line(header.title));

    // Tool results arrive as their own `tool` messages; render them right under the call.
    let results: std::collections::HashMap<&str, &oort_llm::ToolResult> = messages
        .iter()
        .filter(|m| m.role == Role::Tool)
        .flat_map(|m| &m.content)
        .filter_map(|p| match p {
            ContentPart::ToolResult(r) => Some((r.tool_call_id.as_str(), r)),
            _ => None,
        })
        .collect();

    let chosen = conversation::chosen(messages, opts.turns.as_deref());
    let mut last_role: Option<Role> = None;
    for (seq, m) in messages.iter().enumerate() {
        if !chosen.contains(&seq) {
            continue;
        }
        let role = match m.role {
            Role::User if is_tool_only(m) => continue,
            Role::User | Role::Assistant => m.role,
            Role::System | Role::Tool => continue,
        };
        let body = render_parts(&m.content, &results, opts, role);
        if body.trim().is_empty() {
            continue;
        }
        // Consecutive assistant steps (text → tools → text) read as one turn.
        if last_role != Some(role) {
            let _ = writeln!(
                out,
                "## {}\n",
                if role == Role::User {
                    "User"
                } else {
                    "Assistant"
                }
            );
        }
        out.push_str(body.trim_end());
        out.push_str("\n\n");
        last_role = Some(role);
    }
    let trimmed = out.trim_end().len();
    out.truncate(trimmed);
    out.push('\n');
    out
}

fn is_tool_only(m: &Message) -> bool {
    !m.content.is_empty()
        && m.content
            .iter()
            .all(|p| matches!(p, ContentPart::ToolResult(_)))
}

fn render_parts(
    parts: &[ContentPart],
    results: &std::collections::HashMap<&str, &oort_llm::ToolResult>,
    opts: &MarkdownOptions,
    role: Role,
) -> String {
    let mut out = String::new();
    for part in parts {
        match part {
            ContentPart::Text { text, citations } => {
                let text = if role == Role::User {
                    strip_injected(text)
                } else {
                    text.clone()
                };
                if text.trim().is_empty() {
                    continue;
                }
                out.push_str(text.trim_end());
                out.push_str("\n\n");
                push_citations(&mut out, citations);
            }
            ContentPart::Thinking { thinking, .. } if opts.include_thinking => {
                if thinking.trim().is_empty() {
                    continue;
                }
                let _ = write!(
                    out,
                    "<details>\n<summary>Thinking</summary>\n\n{}\n\n</details>\n\n",
                    thinking.trim()
                );
            }
            ContentPart::Thinking { .. } => {}
            ContentPart::Image { source } => {
                let label = match source {
                    ImageSource::Attachment { filename, .. } => {
                        filename.as_deref().unwrap_or("image")
                    }
                    ImageSource::Url { url } if !url.starts_with("data:") => url,
                    _ => "image",
                };
                let _ = writeln!(out, "_[image: {label}]_\n");
            }
            ContentPart::Document { source, filename } => {
                let label = filename.as_deref().unwrap_or(match source {
                    DocumentSource::Url { url, .. } => url,
                    _ => "document",
                });
                let _ = writeln!(out, "_[document: {label}]_\n");
            }
            ContentPart::ToolCall(call) if opts.include_tools => {
                let args = serde_json::to_string_pretty(&call.arguments).unwrap_or_default();
                let _ = write!(
                    out,
                    "<details>\n<summary>Tool: <code>{}</code></summary>\n\n{}",
                    html_escape(&call.name),
                    fence("json", &clip(&args))
                );
                if let Some(r) = results.get(call.id.as_str()) {
                    let label = if r.is_error { "Error" } else { "Result" };
                    let _ = write!(out, "\n{label}:\n\n{}", fence("", &clip(&r.content)));
                }
                out.push_str("\n</details>\n\n");
            }
            ContentPart::ServerToolUse { name, input, .. } if opts.include_tools => {
                let args = serde_json::to_string_pretty(input).unwrap_or_default();
                let _ = write!(
                    out,
                    "<details>\n<summary>Server tool: <code>{}</code></summary>\n\n{}\n</details>\n\n",
                    html_escape(name),
                    fence("json", &clip(&args))
                );
            }
            ContentPart::ServerToolResult { name, summary, .. } if opts.include_tools => {
                if !summary.trim().is_empty() {
                    let _ = write!(
                        out,
                        "<details>\n<summary>Server tool result: <code>{}</code></summary>\n\n{}\n\n</details>\n\n",
                        html_escape(name),
                        clip(summary.trim())
                    );
                }
            }
            ContentPart::ToolCall(_)
            | ContentPart::ToolResult(_)
            | ContentPart::ServerToolUse { .. }
            | ContentPart::ServerToolResult { .. } => {}
        }
    }
    out
}

fn push_citations(out: &mut String, citations: &[Citation]) {
    if citations.is_empty() {
        return;
    }
    let mut seen = std::collections::HashSet::new();
    out.push_str("Sources:\n");
    for c in citations {
        if !seen.insert(c.url.as_str()) {
            continue;
        }
        let title = if c.title.trim().is_empty() {
            c.url.as_str()
        } else {
            c.title.trim()
        };
        let _ = writeln!(out, "- [{}]({})", title.replace(['[', ']'], ""), c.url);
    }
    out.push('\n');
}

/// Drops the skill bodies the app appends to user messages, leaving a short marker.
fn strip_injected(text: &str) -> String {
    const OPEN: &str = "<active_skill name=\"";
    const CLOSE: &str = "</active_skill>";
    const LOADED: &str = "<skill_already_loaded name=\"";
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    loop {
        let next = [
            rest.find(OPEN).map(|i| (i, true)),
            rest.find(LOADED).map(|i| (i, false)),
        ]
        .into_iter()
        .flatten()
        .min_by_key(|(i, _)| *i);
        let Some((start, block)) = next else { break };
        out.push_str(&rest[..start]);
        let after = &rest[start + if block { OPEN.len() } else { LOADED.len() }..];
        let Some(name_end) = after.find('"') else {
            out.push_str(&rest[start..]);
            return out;
        };
        let name = &after[..name_end];
        let end = if block {
            after.find(CLOSE).map(|c| c + CLOSE.len())
        } else {
            after.find("/>").map(|c| c + 2)
        };
        let Some(end) = end else {
            out.push_str(&rest[start..]);
            return out;
        };
        let _ = write!(out, "_(skill: {name})_");
        rest = &after[end..];
    }
    out.push_str(rest);
    out
}

/// A code fence long enough not to be closed by backtick runs inside `body`.
fn fence(lang: &str, body: &str) -> String {
    let mut longest = 0;
    let mut run = 0;
    for ch in body.chars() {
        if ch == '`' {
            run += 1;
            longest = longest.max(run);
        } else {
            run = 0;
        }
    }
    let ticks = "`".repeat(longest.max(2) + 1);
    format!("{ticks}{lang}\n{}\n{ticks}\n", body.trim_end())
}

fn clip(s: &str) -> String {
    if s.chars().count() <= TOOL_TEXT_LIMIT {
        return s.to_string();
    }
    let cut: String = s.chars().take(TOOL_TEXT_LIMIT).collect();
    format!("{cut}\n… (truncated)")
}

fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn one_line(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn yaml_str(s: &str) -> String {
    serde_json::to_string(&one_line(s)).unwrap_or_else(|_| "\"\"".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use oort_llm::ToolCall;
    use serde_json::json;

    fn header() -> Header<'static> {
        Header {
            title: "SQLite: schema & FTS5",
            model: "m-1",
            provider: Some("Mock"),
            created_at: 0,
            updated_at: 1000,
            now: 2000,
        }
    }

    fn convo() -> Vec<Message> {
        vec![
            Message::system("sys"),
            Message::user(format!(
                "How?{}",
                "<active_skill name=\"db\">\nBODY\n</active_skill>"
            )),
            Message::assistant_parts(vec![
                ContentPart::thinking("hmm", None),
                ContentPart::text("Let me check."),
                ContentPart::ToolCall(ToolCall::new("c1", "read_file", json!({"path": "a.rs"}))),
            ]),
            Message::tool_result("c1", Some("read_file"), "fn main() {}", false),
            Message::assistant("Use ```triggers```."),
        ]
    }

    #[test]
    fn default_export_is_clean() {
        let md = render(&header(), &convo(), &MarkdownOptions::default(), None);
        assert!(md.starts_with("---\ntitle: \"SQLite: schema & FTS5\"\nmodel: \"m-1\"\n"));
        assert!(md.contains("## User\n\nHow?_(skill: db)_"));
        assert!(!md.contains("BODY"));
        assert!(!md.contains("hmm"));
        assert!(!md.contains("read_file"));
        assert!(!md.contains("sys"));
        // Both assistant steps form one turn.
        assert_eq!(md.matches("## Assistant").count(), 1);
        assert!(md.contains("Let me check.\n\nUse ```triggers```."));
    }

    #[test]
    fn optional_blocks() {
        let md = render(
            &header(),
            &convo(),
            &MarkdownOptions {
                include_thinking: true,
                include_tools: true,
                turns: None,
            },
            None,
        );
        assert!(md.contains("<summary>Thinking</summary>\n\nhmm"));
        assert!(md.contains("<summary>Tool: <code>read_file</code></summary>"));
        assert!(md.contains("Result:\n\n```\nfn main() {}\n```"));
    }

    #[test]
    fn a_cleaned_selection() {
        let mut messages = convo();
        messages.push(Message::user(
            "Now /home/ann/x with sk-abcdefghij0123456789",
        ));
        messages.push(Message::assistant("OK"));
        let opts = MarkdownOptions {
            turns: Some(vec![5, 6]),
            ..MarkdownOptions::default()
        };
        let md = render(&header(), &messages, &opts, Some(&Sanitizer::new()));
        assert!(md.contains("## User\n\nNow <path> with <redacted>\n\n## Assistant\n\nOK\n"));
        assert!(!md.contains("How?"));
    }

    #[test]
    fn fences_outgrow_their_content() {
        assert!(fence("", "a ``` b").starts_with("````\n"));
    }
}

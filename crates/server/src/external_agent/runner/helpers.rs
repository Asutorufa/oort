use std::collections::{BTreeMap, VecDeque};

use oort_agent::{AgentEvent, AgentState, ApprovalDecision, ApprovalPolicyKind, Phase, PhaseKind};
use oort_llm::{ContentPart, Message, Role};
use oort_storage::acp::PermissionPolicy;
use serde_json::{Value, json};

use super::*;
use crate::channels::react::CHANNEL_REACT;
use crate::library::{
    LIST_LIBRARY_NOTEBOOKS, READ_LIBRARY_ITEM, SAVE_LIBRARY_ITEM, SEARCH_LIBRARY,
};
use crate::session_tools::{RENDER_CANVAS, RENDER_WIDGET};
use oort_stickers::SEARCH_STICKERS;

/// Updates that are the agent working (as opposed to state and info changes): while no turn
/// runs, they start an unprompted one.
pub(super) fn starts_turn(update: &ExternalUpdate) -> bool {
    matches!(
        update,
        ExternalUpdate::AgentTextDelta(_)
            | ExternalUpdate::AgentThoughtDelta(_)
            | ExternalUpdate::AgentImage { .. }
            | ExternalUpdate::ToolCall(_)
            | ExternalUpdate::ToolCallUpdate(_)
            | ExternalUpdate::Plan(_)
            | ExternalUpdate::TurnStarted
    )
}

pub(super) fn needs_turn(state: &AgentState) -> bool {
    state.phase == Phase::Ready
        && state
            .messages()
            .last()
            .is_some_and(|m| m.role == Role::User)
}

/// Where the messages still to be sent begin: after the last answer, and after what a completed
/// turn took (`consumed`), which may have left no answer behind (`/compact`).
pub(super) fn unsent_from(messages: &[Message], consumed: Option<i64>) -> usize {
    let answered = messages
        .iter()
        .rposition(|m| m.role != Role::User)
        .map_or(0, |i| i + 1);
    let taken = consumed.map_or(0, |seq| usize::try_from(seq + 1).unwrap_or(0));
    answered.max(taken).min(messages.len())
}

pub(super) fn phase_kind(p: &Phase) -> PhaseKind {
    match p {
        Phase::Ready => PhaseKind::Ready,
        Phase::ToolsPending { .. } => PhaseKind::ToolsPending,
        Phase::AwaitingApproval { .. } => PhaseKind::AwaitingApproval,
        Phase::Idle => PhaseKind::Idle,
        Phase::Halted { .. } => PhaseKind::Halted,
    }
}

/// What the chat keeps in place of an answer to a secret field.
const SECRET_MASK: &str = "••••••";

/// The reply to an elicitation request from the card's answer, with what the chat keeps of it
/// and whether it was declined.
///
/// The card answers with JSON: `{"action": "accept", "content": {...}}` or
/// `{"action": "decline"}`. Anything else is taken as a plain-text answer to a single-field form
/// (`{"value": text}`), and a denial as a decline.
///
/// `call` is the `ask_user` card the answer is for: fields its schema marks as secret
/// (`"format": "password"`) are masked in what the chat keeps, while the agent still gets them.
pub(super) fn elicitation_answer(
    decision: &ApprovalDecision,
    call: &ToolCall,
) -> (ExternalElicitationAction, String, bool) {
    let secret = |k: &str| {
        call.arguments
            .pointer("/elicitation/schema/properties")
            .and_then(|p| p.get(k))
            .and_then(|p| p.get("format"))
            .and_then(Value::as_str)
            == Some("password")
    };
    let content = match decision {
        ApprovalDecision::Approve => {
            return (
                ExternalElicitationAction::Accept { content: None },
                "accepted".into(),
                false,
            );
        }
        ApprovalDecision::Deny { .. } => {
            return (ExternalElicitationAction::Decline, "declined".into(), true);
        }
        ApprovalDecision::Answer { content } | ApprovalDecision::Dismiss { content } => content,
    };
    let parsed: Option<Value> = serde_json::from_str(content).ok();
    match parsed
        .as_ref()
        .and_then(|v| v.get("action"))
        .and_then(Value::as_str)
    {
        Some("decline") => (ExternalElicitationAction::Decline, "declined".into(), true),
        Some("cancel") => (ExternalElicitationAction::Cancel, "cancelled".into(), true),
        Some(_) => {
            let fields = parsed
                .as_ref()
                .and_then(|v| v.get("content"))
                .cloned()
                .unwrap_or(Value::Null);
            // An empty object (a URL elicitation) is sent as no content at all.
            let map: Option<BTreeMap<String, Value>> = serde_json::from_value(fields.clone())
                .ok()
                .filter(|m: &BTreeMap<_, _>| !m.is_empty());
            let shown = match &fields {
                Value::Object(o) if !o.is_empty() => o
                    .iter()
                    .map(|(k, v)| match v {
                        _ if secret(k) => format!("{k}: {SECRET_MASK}"),
                        Value::String(s) => format!("{k}: {s}"),
                        Value::Array(a) => format!(
                            "{k}: {}",
                            a.iter()
                                .filter_map(Value::as_str)
                                .collect::<Vec<_>>()
                                .join(", ")
                        ),
                        other => format!("{k}: {other}"),
                    })
                    .collect::<Vec<_>>()
                    .join("\n"),
                _ => "accepted".into(),
            };
            (
                ExternalElicitationAction::Accept { content: map },
                shown,
                false,
            )
        }
        None => {
            let map = BTreeMap::from([("value".to_string(), Value::String(content.clone()))]);
            (
                ExternalElicitationAction::Accept { content: Some(map) },
                content.clone(),
                false,
            )
        }
    }
}

/// Oort's own display, reaction and read-only sticker/library tools (through the internal MCP
/// bridge): they touch nothing outside this chat, so the agent's permission requests for them are
/// allowed without a card unless the session asks for every call.
pub(super) fn is_display_only(name: &str) -> bool {
    [
        RENDER_WIDGET,
        RENDER_CANVAS,
        SEARCH_STICKERS,
        CHANNEL_REACT,
        LIST_LIBRARY_NOTEBOOKS,
        SEARCH_LIBRARY,
        READ_LIBRARY_ITEM,
    ]
    .contains(&name)
}

/// A permission answered without asking, by the agent's policy and the session's.
pub fn auto_choice(
    agent: PermissionPolicy,
    session: ApprovalPolicyKind,
    kind: Option<&str>,
) -> Option<ExternalPermissionChoice> {
    if session == ApprovalPolicyKind::AlwaysAsk {
        return None;
    }
    if session == ApprovalPolicyKind::AutoAll || agent == PermissionPolicy::Delegate {
        return Some(ExternalPermissionChoice::AllowOnce);
    }
    let read_only = matches!(kind, Some("read" | "search" | "think" | "fetch"));
    read_only.then_some(ExternalPermissionChoice::AllowOnce)
}

pub(super) fn stop_note(stop: &ExternalStopReason) -> Option<String> {
    stop.stop_note()
}

/// The earlier conversation, for an agent that starts without it.
pub(super) fn handoff(earlier: &[Message]) -> String {
    const MAX: usize = 12_000;
    let mut lines = Vec::new();
    for m in earlier {
        let who = match m.role {
            Role::User => "User",
            Role::Assistant => "Assistant",
            _ => continue,
        };
        let mut text = m.text();
        for p in &m.content {
            if let ContentPart::ToolCall(c) = p {
                text.push_str(&format!("\n[tool: {}]", c.name));
            }
        }
        let text = text.trim();
        if text.is_empty() {
            continue;
        }
        let short: String = text.chars().take(2000).collect();
        lines.push(format!("{who}: {short}"));
    }
    let mut body = lines.join("\n\n");
    if body.len() > MAX {
        let cut = body.len() - MAX;
        let cut = (cut..body.len())
            .find(|i| body.is_char_boundary(*i))
            .unwrap_or(0);
        body = format!("…{}", &body[cut..]);
    }
    format!(
        "<conversation_history>\nThis conversation continues from an earlier session that could \
         not be restored. The transcript so far:\n\n{body}\n</conversation_history>\n"
    )
}

/// Streams an agent-owned terminal chunk into the call's card.
pub(super) async fn stream_chunk(r: &Runner, call_id: &str, chunk: Option<String>) {
    if let Some(delta) = chunk {
        r.emit(AgentEvent::ToolOutputDelta {
            call_id: call_id.to_string(),
            stream: "stdout".into(),
            delta,
        })
        .await;
    }
}

pub(super) fn is_terminal(c: &ExternalToolCall) -> bool {
    matches!(
        c.status,
        ExternalToolStatus::Completed | ExternalToolStatus::Failed
    )
}

/// The text of a tool call's content: text blocks and diffs; else its raw output.
pub(super) fn render(c: &ExternalToolCall) -> String {
    let out = render_blocks(c);
    clip(if out.is_empty() {
        agent_term::raw_text(c).unwrap_or_default()
    } else {
        out
    })
}

/// A tool call's text and diff blocks (terminals are resolved by [`agent_term::result_text`]).
pub(super) fn render_blocks(c: &ExternalToolCall) -> String {
    let mut out = String::new();
    for item in &c.content {
        let piece = match item {
            ExternalToolContent::Text(t) => Some(t.clone()),
            ExternalToolContent::Diff {
                path,
                old_text,
                new_text,
            } => Some(oort_tools::builtin::workspace::unified_diff(
                &path.display().to_string(),
                old_text.as_deref().unwrap_or(""),
                new_text,
            )),
            _ => None,
        };
        if let Some(p) = piece {
            if !out.is_empty() {
                out.push('\n');
            }
            out.push_str(&p);
        }
    }
    out
}

pub(super) fn clip(mut out: String) -> String {
    if out.chars().count() > MAX_RESULT_CHARS {
        out = out.chars().take(MAX_RESULT_CHARS).collect::<String>() + "\n…(truncated)";
    }
    out
}

/// What the approval card shows for a permission request.
pub(super) fn preview(c: &ExternalToolCall, options: &[ExternalPermissionOption]) -> Value {
    let diff = c.content.iter().find_map(|x| match x {
        ExternalToolContent::Diff {
            path,
            old_text,
            new_text,
        } => Some((path, old_text, new_text)),
        _ => None,
    });
    let mut v = match diff {
        Some((path, old_text, new_text)) => {
            let path = path.display().to_string();
            json!({
                "kind": "diff",
                "path": path,
                "created": old_text.is_none(),
                "diff": oort_tools::builtin::workspace::unified_diff(
                    &path,
                    old_text.as_deref().unwrap_or(""),
                    new_text,
                ),
            })
        }
        None => {
            let command =
                c.raw_input
                    .as_ref()
                    .and_then(|r| r.get("command"))
                    .map(|cmd| match cmd {
                        Value::String(s) => s.clone(),
                        Value::Array(a) => a
                            .iter()
                            .filter_map(Value::as_str)
                            .collect::<Vec<_>>()
                            .join(" "),
                        other => other.to_string(),
                    });
            match command {
                Some(command) => json!({ "kind": "command", "command": command }),
                None => json!({ "kind": "acp" }),
            }
        }
    };
    v["title"] = json!((!c.title.is_empty()).then_some(&c.title));
    if !c.locations.is_empty() {
        v["locations"] = locations_json(&c.locations);
    }
    v["acp_kind"] = json!(c.kind.wire_name());
    v["acp_options"] = json!(options);
    v
}

/// Names a tool call. Oort's own widgets (through the internal MCP bridge) keep Oort's names
/// so that the chat renders them.
pub(super) fn call_name(c: &ExternalToolCall) -> String {
    // Subagent cards keep their name: the chat shows them as subagents (#181).
    if let Some(n) = c
        .name
        .as_deref()
        .filter(|n| n.starts_with("codex_subagent:"))
    {
        return n.to_string();
    }
    let title = c.title.clone();
    let base = title
        .rsplit(['_', '.', '/', ':'])
        .next()
        .unwrap_or_default();
    for (suffix, name) in [
        ("render_widget", RENDER_WIDGET),
        ("render_canvas", RENDER_CANVAS),
        ("search_stickers", SEARCH_STICKERS),
        ("channel_react", CHANNEL_REACT),
        ("list_library_notebooks", LIST_LIBRARY_NOTEBOOKS),
        ("search_library", SEARCH_LIBRARY),
        ("read_library_item", READ_LIBRARY_ITEM),
        ("save_library_item", SAVE_LIBRARY_ITEM),
    ] {
        let full = title.trim();
        if (full.ends_with(suffix) || base == suffix)
            && c.raw_input.as_ref().is_some_and(Value::is_object)
            && (full.contains("oort") || full == suffix)
        {
            return name.to_string();
        }
    }
    let label = if title.trim().is_empty() {
        c.name
            .clone()
            .unwrap_or_else(|| c.kind.wire_name().to_string())
    } else {
        title.trim().to_string()
    };
    label.chars().take(120).collect()
}

/// The first internal MCP bridge call id (`oort_mcp_` and 32 hex digits) in a result's text.
pub(super) fn bridge_call_id(text: &str) -> Option<&str> {
    const PREFIX: &str = "oort_mcp_";
    const HEX: usize = 32;
    text.match_indices(PREFIX).find_map(|(at, _)| {
        let end = at + PREFIX.len() + HEX;
        let id = text.get(at..end)?;
        let hex = id[PREFIX.len()..].bytes().all(|b| b.is_ascii_hexdigit());
        let bounded = !text[end..]
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_');
        (hex && bounded).then_some(id)
    })
}

/// The call's arguments: its raw input, plus the files it touches (`locations`) under
/// `acp_locations`, where the chat finds them to link the call to the workspace viewer.
pub(super) fn call_args(c: &ExternalToolCall) -> Value {
    let mut args = match &c.raw_input {
        Some(v @ Value::Object(_)) => v.clone(),
        Some(Value::Null) | None => json!({}),
        Some(other) => json!({ "input": other }),
    };
    if !c.locations.is_empty()
        && let Some(o) = args.as_object_mut()
    {
        o.insert("acp_locations".into(), locations_json(&c.locations));
    }
    args
}

pub(super) fn locations_json(locations: &[ExternalToolLocation]) -> Value {
    Value::Array(
        locations
            .iter()
            .take(50)
            .map(|l| {
                let mut v = json!({ "path": l.path.display().to_string() });
                if let Some(line) = l.line {
                    v["line"] = json!(line);
                }
                v
            })
            .collect(),
    )
}

/// An agent request waiting for the user.
pub(super) enum Asked {
    Permission(Box<ExternalPermissionRequest>),
    Elicitation(ExternalElicitationRequest),
    FsWrite(ExternalFsWriteRequest),
}

impl Asked {
    /// The backend's id of the request ([`ExternalUpdate::RequestResolved`]).
    pub(super) fn key(&self) -> Option<&str> {
        match self {
            Asked::Permission(p) => p.key.as_deref(),
            Asked::Elicitation(e) => e.key.as_deref(),
            Asked::FsWrite(_) => None,
        }
    }
}

/// The backend's id of a request waiting in the backlog.
pub(super) fn event_key(ev: &ExternalEvent) -> Option<&str> {
    match ev {
        ExternalEvent::Permission(p) => p.key.as_deref(),
        ExternalEvent::Elicitation(e) => e.key.as_deref(),
        _ => None,
    }
}

/// What the chat keeps for a question the agent stopped waiting for (#183).
pub(super) const RESOLVED_BY_AGENT: &str = "No longer needed: the agent resolved this request.";

/// Answers every queued request as cancelled.
pub(super) fn cancel_all(queued: &mut VecDeque<Asked>) {
    for asked in queued.drain(..) {
        match asked {
            Asked::Permission(p) => p.respond(ExternalPermissionOutcome::Cancelled),
            Asked::Elicitation(e) => e.respond(ExternalElicitationAction::Cancel),
            Asked::FsWrite(w) => w.fail("the turn was stopped"),
        }
    }
}

/// Whether `path` looks like a safe absolute local file path (not an Oort server route).
pub(super) fn is_safe_local_path(path: &str) -> bool {
    path.len() > 1
        && path.starts_with('/')
        && !path.starts_with("//")
        && !path.starts_with("/api/")
        && !path.starts_with("/s/")
        && !path.contains("/../")
        && !path.ends_with("/..")
}

/// Whether `path` looks like a safe absolute local image file path.
pub(super) fn is_local_image_path(path: &str) -> bool {
    const EXTS: [&str; 6] = ["png", "jpg", "jpeg", "webp", "gif", "bmp"];
    let ext = path
        .rsplit_once('.')
        .map(|(_, e)| e.to_ascii_lowercase())
        .unwrap_or_default();
    is_safe_local_path(path) && EXTS.contains(&ext.as_str())
}

fn parse_line_fragment(fragment: &str) -> Option<u32> {
    let rest = fragment
        .strip_prefix('L')
        .or_else(|| fragment.strip_prefix('l'))
        .unwrap_or(fragment);
    let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    digits.parse::<u32>().ok().filter(|&n| n > 0)
}

/// Strips a trailing `#L42` / `#L42-L50` / `:42` / `:42:10` line suffix from a local path.
pub(super) fn strip_line_suffix(raw: &str) -> (&str, Option<u32>) {
    if let Some((before, frag)) = raw.split_once('#')
        && let Some(line) = parse_line_fragment(frag)
    {
        return (before, Some(line));
    }
    // Strip trailing `:line` or `:line:col` when the part before `:` looks like a path.
    if let Some((a, b)) = raw.rsplit_once(':')
        && !b.is_empty()
        && b.bytes().all(|ch| ch.is_ascii_digit())
    {
        if let Some((base, line_str)) = a.rsplit_once(':')
            && !line_str.is_empty()
            && line_str.bytes().all(|ch| ch.is_ascii_digit())
            && base.contains('/')
            && let Ok(line) = line_str.parse::<u32>()
            && line > 0
        {
            return (base, Some(line));
        }
        if a.contains('/')
            && let Ok(line) = b.parse::<u32>()
            && line > 0
        {
            return (a, Some(line));
        }
    }
    (raw, None)
}

fn decode_local_path(raw: &str) -> Option<(String, Option<u32>)> {
    if raw
        .get(..7)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("file://"))
    {
        let u = url::Url::parse(raw).ok()?;
        let frag_line = u.fragment().and_then(parse_line_fragment);
        let p = u.to_file_path().ok()?.to_string_lossy().into_owned();
        let (clean, suffix_line) = strip_line_suffix(&p);
        Some((clean.to_string(), frag_line.or(suffix_line)))
    } else {
        let (clean, line) = strip_line_suffix(raw);
        Some((clean.to_string(), line))
    }
}

/// Unique local image paths referenced by a finished tool call: from its `locations` first, then
/// bare or bracketed lines in its rendered output (such as Codex's `View Image` returning
/// `[/tmp/.../shot.png]`). Shell commands and searches are skipped: their output and locations
/// routinely list image files (`find`, `ls`, `rg --files`) that nobody asked to look at.
pub(super) fn tool_local_image_paths(c: &ExternalToolCall, rendered: &str) -> Vec<String> {
    const MAX_IMAGES: usize = 10;
    if matches!(c.kind, ExternalToolKind::Execute | ExternalToolKind::Search) {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut push = |raw: &str| {
        if out.len() >= MAX_IMAGES {
            return;
        }
        let Some((path, _)) = decode_local_path(raw) else {
            return;
        };
        if is_local_image_path(&path) && !out.contains(&path) {
            out.push(path);
        }
    };
    for loc in &c.locations {
        let p = loc.path.display().to_string();
        push(&p);
    }
    for line in rendered.lines() {
        let trimmed = line
            .trim()
            .trim_start_matches('[')
            .trim_end_matches(']')
            .trim_matches(|ch| ch == '"' || ch == '\'' || ch == '`')
            .trim();
        push(trimmed);
    }
    out
}

/// A Markdown link or image target pointing at a local filesystem path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct LocalFileTarget {
    pub range: std::ops::Range<usize>,
    pub path: String,
    pub is_image: bool,
    pub line: Option<u32>,
}

/// Whether the `](` at `close_bracket` closes a Markdown image (`![...]`) rather than a link.
fn is_image_syntax(text: &str, close_bracket: usize) -> bool {
    let bytes = text.as_bytes();
    let mut depth = 0usize;
    let mut i = close_bracket;
    while i > 0 {
        i -= 1;
        match bytes[i] {
            b']' => depth += 1,
            b'[' => {
                if depth == 0 {
                    return i > 0 && bytes[i - 1] == b'!' && (i < 2 || bytes[i - 2] != b'\\');
                }
                depth -= 1;
            }
            b'\n' => return false,
            _ => {}
        }
    }
    false
}

/// The targets of Markdown links and images (`[..](target)`, `![..](target "title")`) that
/// name a local file by absolute path or `file://` URL. Non-image targets are only collected
/// from links (not `![...]` images).
pub(super) fn local_file_targets(text: &str) -> Vec<LocalFileTarget> {
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(i) = text[from..].find("](") {
        let close_bracket = from + i;
        let start = close_bracket + 2;
        from = start;
        let rest = &text[start..];
        let (inner, len) = if let Some(r) = rest.strip_prefix('<') {
            match r.find('>') {
                Some(e) => (&r[..e], e + 2),
                None => continue,
            }
        } else {
            // Balanced parentheses belong to the destination (CommonMark).
            let mut depth = 0usize;
            let end = rest
                .char_indices()
                .find(|&(_, c)| match c {
                    '(' => {
                        depth += 1;
                        false
                    }
                    ')' if depth == 0 => true,
                    ')' => {
                        depth -= 1;
                        false
                    }
                    c => c.is_whitespace(),
                })
                .map_or(rest.len(), |(i, _)| i);
            (&rest[..end], end)
        };
        // `file://` URLs are percent-decoded (non-ASCII names, `file://localhost/…`).
        let Some((path, line)) = decode_local_path(inner) else {
            continue;
        };
        if is_local_image_path(&path) {
            out.push(LocalFileTarget {
                range: start..start + len,
                path,
                is_image: true,
                line,
            });
        } else if !is_image_syntax(text, close_bracket) && is_safe_local_path(&path) {
            out.push(LocalFileTarget {
                range: start..start + len,
                path,
                is_image: false,
                line,
            });
        }
        from = start + len;
    }
    out
}

/// The targets of Markdown links and images that name a local image file.
#[cfg(test)]
pub(super) fn local_image_targets(text: &str) -> Vec<(std::ops::Range<usize>, String)> {
    local_file_targets(text)
        .into_iter()
        .filter(|t| t.is_image)
        .map(|t| (t.range, t.path))
        .collect()
}

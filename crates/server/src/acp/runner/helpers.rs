use std::collections::VecDeque;

use oort_acp::protocol::{
    ElicitationAction, PermissionChoice, PermissionOption, SessionUpdate, StopReason,
    ToolCall as AcpCall, ToolCallContent, ToolCallStatus, ToolCallUpdate, ToolKind, wire_name,
};
use oort_agent::{AgentEvent, AgentState, ApprovalDecision, ApprovalPolicyKind, Phase, PhaseKind};
use oort_llm::{ContentPart, Message, Role};
use oort_storage::acp::PermissionPolicy;
use serde_json::{Value, json};

use super::*;
use crate::session_tools::{RENDER_CANVAS, RENDER_WIDGET};
use crate::stickers::SEARCH_STICKERS;

/// Updates that are the agent working (as opposed to state and info changes): while no turn
/// runs, they start an unprompted one.
pub(super) fn starts_turn(update: &SessionUpdate) -> bool {
    matches!(
        update,
        SessionUpdate::AgentMessageChunk(_)
            | SessionUpdate::AgentThoughtChunk(_)
            | SessionUpdate::ToolCall(_)
            | SessionUpdate::ToolCallUpdate(_)
            | SessionUpdate::Plan(_)
    )
}

pub(super) fn needs_turn(state: &AgentState) -> bool {
    state.phase == Phase::Ready
        && state
            .messages()
            .last()
            .is_some_and(|m| m.role == Role::User)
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

/// The reply to an `elicitation/create` from the card's answer, with what the chat keeps of it
/// and whether it was declined.
///
/// The card answers with JSON: `{"action": "accept", "content": {...}}` or
/// `{"action": "decline"}`. Anything else is taken as a plain-text answer to a single-field form
/// (`{"value": text}`), and a denial as a decline.
pub(super) fn elicitation_answer(decision: &ApprovalDecision) -> (ElicitationAction, String, bool) {
    let content = match decision {
        ApprovalDecision::Approve => {
            return (
                ElicitationAction::Accept(ElicitationAcceptAction::new()),
                "accepted".into(),
                false,
            );
        }
        ApprovalDecision::Deny { .. } => {
            return (ElicitationAction::Decline, "declined".into(), true);
        }
        ApprovalDecision::Answer { content } => content,
    };
    let parsed: Option<Value> = serde_json::from_str(content).ok();
    match parsed
        .as_ref()
        .and_then(|v| v.get("action"))
        .and_then(Value::as_str)
    {
        Some("decline") => (ElicitationAction::Decline, "declined".into(), true),
        Some("cancel") => (ElicitationAction::Cancel, "cancelled".into(), true),
        Some(_) => {
            let fields = parsed
                .as_ref()
                .and_then(|v| v.get("content"))
                .cloned()
                .unwrap_or(Value::Null);
            // An empty object (a URL elicitation) is sent as no content at all.
            let map: Option<BTreeMap<String, ElicitationContentValue>> =
                serde_json::from_value(fields.clone())
                    .ok()
                    .filter(|m: &BTreeMap<_, _>| !m.is_empty());
            let shown = match &fields {
                Value::Object(o) if !o.is_empty() => o
                    .iter()
                    .map(|(k, v)| match v {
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
                ElicitationAction::Accept(ElicitationAcceptAction::new().content(map)),
                shown,
                false,
            )
        }
        None => {
            let map = BTreeMap::from([(
                "value".to_string(),
                ElicitationContentValue::String(content.clone()),
            )]);
            (
                ElicitationAction::Accept(ElicitationAcceptAction::new().content(map)),
                content.clone(),
                false,
            )
        }
    }
}

/// Oort's own display and read-only sticker tools (through the internal MCP bridge): they touch
/// nothing outside this chat, so the agent's permission requests for them are allowed without a card
/// unless the session asks for every call.
pub(super) fn is_display_only(name: &str) -> bool {
    name == RENDER_WIDGET || name == RENDER_CANVAS || name == SEARCH_STICKERS
}

/// A permission answered without asking, by the agent's policy and the session's.
pub fn auto_choice(
    agent: PermissionPolicy,
    session: ApprovalPolicyKind,
    kind: Option<&str>,
) -> Option<PermissionChoice> {
    if session == ApprovalPolicyKind::AlwaysAsk {
        return None;
    }
    if session == ApprovalPolicyKind::AutoAll || agent == PermissionPolicy::Delegate {
        return Some(PermissionChoice::AllowOnce);
    }
    let read_only = matches!(kind, Some("read" | "search" | "think" | "fetch"));
    read_only.then_some(PermissionChoice::AllowOnce)
}

pub(super) fn stop_note(stop: &StopReason) -> Option<String> {
    match stop {
        StopReason::MaxTokens => {
            Some("\n\n_(The agent stopped: output token limit reached.)_".into())
        }
        StopReason::MaxTurnRequests => {
            Some("\n\n_(The agent stopped: turn request limit reached.)_".into())
        }
        StopReason::Refusal => Some("\n\n_(The agent refused to continue.)_".into()),
        _ => None,
    }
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

/// A call known only from an update (fields it does not set keep their defaults).
pub(super) fn call_from_update(u: &ToolCallUpdate) -> AcpCall {
    let mut c = AcpCall::new(u.tool_call_id.clone(), "");
    c.update(u.fields.clone());
    c
}

pub(super) fn is_terminal(c: &AcpCall) -> bool {
    matches!(c.status, ToolCallStatus::Completed | ToolCallStatus::Failed)
}

/// The text of a tool call's content: text blocks and diffs; else its raw output.
pub(super) fn render(c: &AcpCall) -> String {
    let out = render_blocks(c);
    clip(if out.is_empty() {
        agent_term::raw_text(c).unwrap_or_default()
    } else {
        out
    })
}

/// A tool call's text and diff blocks (terminals are resolved by [`agent_term::result_text`]).
pub(super) fn render_blocks(c: &AcpCall) -> String {
    let mut out = String::new();
    for item in &c.content {
        let piece = match item {
            ToolCallContent::Content(x) => content_text(&x.content),
            ToolCallContent::Diff(d) => Some(oort_tools::builtin::workspace::unified_diff(
                &d.path.display().to_string(),
                d.old_text.as_deref().unwrap_or(""),
                &d.new_text,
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
pub(super) fn preview(c: &AcpCall, options: &[PermissionOption]) -> Value {
    let diff = c.content.iter().find_map(|x| match x {
        ToolCallContent::Diff(d) => Some(d),
        _ => None,
    });
    let mut v = match diff {
        Some(d) => {
            let path = d.path.display().to_string();
            json!({
                "kind": "diff",
                "path": path,
                "created": d.old_text.is_none(),
                "diff": oort_tools::builtin::workspace::unified_diff(
                    &path,
                    d.old_text.as_deref().unwrap_or(""),
                    &d.new_text,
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
    v["acp_kind"] = json!(wire_name(&c.kind));
    v["acp_options"] = json!(options);
    v
}

/// Names a tool call. Oort's own widgets (through the internal MCP bridge) keep Oort's names
/// so that the chat renders them.
pub(super) fn call_name(c: &AcpCall) -> String {
    let title = c.title.clone();
    let base = title
        .rsplit(['_', '.', '/', ':'])
        .next()
        .unwrap_or_default();
    for (suffix, name) in [
        ("render_widget", RENDER_WIDGET),
        ("render_canvas", RENDER_CANVAS),
        ("search_stickers", SEARCH_STICKERS),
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
        c.name.clone().unwrap_or_else(|| wire_name(&c.kind))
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
pub(super) fn call_args(c: &AcpCall) -> Value {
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

pub(super) fn locations_json(locations: &[oort_acp::protocol::ToolCallLocation]) -> Value {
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
    Permission(PermissionRequest),
    Elicitation(ElicitationRequest),
    FsWrite(FsWriteRequestHandle),
}

/// Answers every queued request as cancelled.
pub(super) fn cancel_all(queued: &mut VecDeque<Asked>) {
    for asked in queued.drain(..) {
        match asked {
            Asked::Permission(p) => p.respond(RequestPermissionOutcome::Cancelled),
            Asked::Elicitation(e) => e.respond(ElicitationAction::Cancel),
            Asked::FsWrite(w) => w.fail("the turn was stopped"),
        }
    }
}

/// Whether `path` looks like a safe absolute local image file path.
pub(super) fn is_local_image_path(path: &str) -> bool {
    const EXTS: [&str; 6] = ["png", "jpg", "jpeg", "webp", "gif", "bmp"];
    let ext = path
        .rsplit_once('.')
        .map(|(_, e)| e.to_ascii_lowercase())
        .unwrap_or_default();
    path.starts_with('/')
        && !path.starts_with("//")
        && !path.starts_with("/api/")
        && !path.contains("/../")
        && EXTS.contains(&ext.as_str())
}

fn decode_local_path(raw: &str) -> Option<String> {
    if raw
        .get(..7)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("file://"))
    {
        url::Url::parse(raw)
            .ok()
            .and_then(|u| u.to_file_path().ok())
            .map(|p| p.to_string_lossy().into_owned())
    } else {
        Some(raw.to_string())
    }
}

/// Unique local image paths referenced by a finished tool call: from its `locations` first, then
/// bare or bracketed lines in its rendered output (such as Codex's `View Image` returning
/// `[/tmp/.../shot.png]`). Shell commands and searches are skipped: their output and locations
/// routinely list image files (`find`, `ls`, `rg --files`) that nobody asked to look at.
pub(super) fn tool_local_image_paths(c: &AcpCall, rendered: &str) -> Vec<String> {
    const MAX_IMAGES: usize = 10;
    if matches!(c.kind, ToolKind::Execute | ToolKind::Search) {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut push = |raw: &str| {
        if out.len() >= MAX_IMAGES {
            return;
        }
        let Some(path) = decode_local_path(raw) else {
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

/// The targets of Markdown links and images (`[..](target)`, `![..](target "title")`) that
/// name a local image file by absolute path or `file://` URL: the byte range of the target in
/// `text` and the path.
pub(super) fn local_image_targets(text: &str) -> Vec<(std::ops::Range<usize>, String)> {
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(i) = text[from..].find("](") {
        let start = from + i + 2;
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
        let Some(path) = decode_local_path(inner) else {
            continue;
        };
        if is_local_image_path(&path) {
            out.push((start..start + len, path));
        }
        from = start + len;
    }
    out
}

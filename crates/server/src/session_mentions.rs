//! Cross-session `@session:<id>` mention parsing, bounded context extraction, hygiene stripping,
//! and project-prioritized session autocomplete (#113).

use std::collections::BTreeSet;
use std::sync::{Arc, LazyLock};

use axum::Router;
use axum::extract::{Json, Query, State};
use axum::routing::get;
use chrono::DateTime;
use oort_agent::{SessionStore, StoredSession};
use oort_llm::{ContentPart, Message, Role};
use regex::Regex;
use serde::{Deserialize, Serialize};

use crate::api::ApiError;
use crate::manager::SessionManager;

/// Maximum number of `@session:` mentions allowed in a single user message.
pub const MAX_SESSION_MENTIONS_PER_MESSAGE: usize = 3;
/// Default per-mention token budget (~4 chars per token).
pub const DEFAULT_SESSION_MENTION_TOKENS: usize = 2_000;
/// Maximum characters for a single rendered `<referenced_session>` body.
pub const MAX_SESSION_MENTION_CHARS: usize = DEFAULT_SESSION_MENTION_TOKENS * 4;
/// Maximum combined characters across all `<referenced_session>` bodies in one message.
pub const MAX_TOTAL_SESSION_MENTION_CHARS: usize = MAX_SESSION_MENTION_CHARS * 2;
/// Number of turns included by `recent_turns`.
pub const RECENT_TURNS_COUNT: usize = 3;

/// Resolution mode for a `@session:<id>[:<mode>]` mention.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionMentionMode {
    #[default]
    Summary,
    LastTurn,
    RecentTurns,
}

impl SessionMentionMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Summary => "summary",
            Self::LastTurn => "last_turn",
            Self::RecentTurns => "recent_turns",
        }
    }

    pub fn parse(s: &str) -> Result<Self, ApiError> {
        match s.trim().to_ascii_lowercase().as_str() {
            "" | "summary" => Ok(Self::Summary),
            "last_turn" | "last-turn" | "last" => Ok(Self::LastTurn),
            "recent_turns" | "recent-turns" | "recent" => Ok(Self::RecentTurns),
            other => Err(ApiError::BadRequest(format!(
                "invalid @session mode `{other}` (expected `summary`, `last_turn`, or `recent_turns`)"
            ))),
        }
    }
}

/// Parsed `@session:<id>[:<mode>]` reference.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionMentionRef {
    pub session_id: String,
    pub mode: SessionMentionMode,
}

impl SessionMentionRef {
    /// Parses `session:<id>` or `session:<id>:<mode>` (with optional leading `@`).
    /// Returns `Ok(None)` if `raw` is not a session mention.
    pub fn parse(raw: &str) -> Result<Option<Self>, ApiError> {
        let trimmed = raw.trim();
        let unprefixed = trimmed.strip_prefix('@').unwrap_or(trimmed);
        let Some(rest) = unprefixed.strip_prefix("session:") else {
            return Ok(None);
        };
        let (id, mode) = match rest.split_once(':') {
            Some((id, mode_str)) => (id.trim(), SessionMentionMode::parse(mode_str)?),
            None => (rest.trim(), SessionMentionMode::Summary),
        };
        if id.is_empty() || id.chars().any(char::is_whitespace) {
            return Err(ApiError::BadRequest(format!(
                "invalid @session mention `{raw}` (expected `session:<session_id>` or `session:<session_id>:<mode>`)"
            )));
        }
        Ok(Some(Self {
            session_id: id.to_string(),
            mode,
        }))
    }
}

/// Context passed into mention rendering so `@session:` references can load target sessions and
/// reject self-references.
#[derive(Clone)]
pub struct SessionMentionContext {
    pub store: Arc<dyn SessionStore>,
    pub current_session_id: Option<String>,
    /// The project whose documents `@doc:<filename>` mentions resolve against (#109).
    pub project_docs: Option<oort_project_docs::ProjectDocsScope>,
    /// Whether the session has the knowledge tools (mentions then point instead of inlining).
    pub project_doc_tools: bool,
}

/// Autocomplete candidate returned by `GET /api/sessions?q=...&project_id=...&limit=...` and
/// embedded in `WorkspaceFileEntry` for Composer `@` pickers.
#[derive(Debug, Clone, Serialize)]
pub struct SessionMentionCandidate {
    pub id: String,
    pub title: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
    pub updated_at: i64,
    pub turn_count: u32,
    pub has_summary: bool,
    pub estimated_tokens_summary: usize,
    pub estimated_tokens_last_turn: usize,
    pub estimated_tokens_recent_turns: usize,
}

// ----- hygiene & truncation ------------------------------------------------------------------

static NESTED_TAG_BLOCKS: LazyLock<Vec<Regex>> = LazyLock::new(|| {
    [
        r"(?s)<referenced_file\b[^>]*>.*?</referenced_file>\s*",
        r"(?s)<referenced_resource\b[^>]*>.*?</referenced_resource>\s*",
        r"(?s)<referenced_session\b[^>]*>.*?</referenced_session>\s*",
        r"(?s)<referenced_project_doc\b[^>]*>.*?</referenced_project_doc>\s*",
        r"(?s)<referenced_library_item\b[^>]*>.*?</referenced_library_item>\s*",
        r"(?s)<attached_context\b[^>]*>.*?</attached_context>\s*",
        r"(?s)<active_skill\b[^>]*>.*?</active_skill>\s*",
        r"(?s)<skill\b[^>]*>.*?</skill>\s*",
        r"(?s)<skill_already_loaded\b[^>]*/>\s*",
        r"(?s)<subagent_result\b[^>]*>.*?</subagent_result>\s*",
        r"(?s)<plan_mode\b[^>]*>.*?</plan_mode>\s*",
        r"(?is)<!DOCTYPE\s+html[^>]*>.*?</html>\s*",
        r"(?is)<html\b[^>]*>.*?</html>\s*",
        r"(?is)<svg\b[^>]*>.*?</svg>\s*",
        r"(?is)<style\b[^>]*>.*?</style>\s*",
        r"(?is)<script\b[^>]*>.*?</script>\s*",
    ]
    .into_iter()
    .map(|pat| Regex::new(pat).expect("valid hygiene regex"))
    .collect()
});

static RECALL_FOOTER_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?m)^\[Compacted messages seq \d+\.\.\d+ \(epoch \d+\)\..*\]\s*$")
        .expect("valid recall footer regex")
});

/// Strips nested mention blocks, skill injections, and raw HTML/SVG widget blobs from text.
pub fn sanitize_excerpt_text(text: &str) -> String {
    let mut out = text.to_string();
    for re in NESTED_TAG_BLOCKS.iter() {
        out = re.replace_all(&out, "").into_owned();
    }
    // Unwrap `<conversation_summary>` if present.
    out = out
        .replace("<conversation_summary>", "")
        .replace("</conversation_summary>", "");
    out = RECALL_FOOTER_RE.replace_all(&out, "").into_owned();
    // Collapse runs of 3+ blank lines.
    while out.contains("\n\n\n") {
        out = out.replace("\n\n\n", "\n\n");
    }
    out.trim().to_string()
}

fn format_widget_or_canvas_call(c: &oort_llm::ToolCall) -> Option<String> {
    if c.name == "render_widget" {
        let kind = c
            .arguments
            .get("widget_type")
            .and_then(|v| v.as_str())
            .unwrap_or("widget");
        let title = c
            .arguments
            .get("title")
            .or_else(|| c.arguments.get("data").and_then(|d| d.get("title")))
            .and_then(|v| v.as_str());
        return Some(match title {
            Some(t) => format!("[rendered {kind}: {t}]"),
            None => format!("[rendered {kind}]"),
        });
    }
    if c.name == "render_canvas" {
        let kind = c
            .arguments
            .get("kind")
            .and_then(|v| v.as_str())
            .unwrap_or("canvas");
        let title = c.arguments.get("title").and_then(|v| v.as_str());
        return Some(match title {
            Some(t) => format!("[rendered {kind} canvas: {t}]"),
            None => format!("[rendered {kind} canvas]"),
        });
    }
    None
}

fn extract_clean_message_text(msg: &Message) -> String {
    let mut parts = Vec::new();
    for part in &msg.content {
        match part {
            ContentPart::Text { text, .. } => {
                let cleaned = sanitize_excerpt_text(text);
                if !cleaned.is_empty() {
                    parts.push(cleaned);
                }
            }
            ContentPart::ToolCall(c) => {
                if let Some(note) = format_widget_or_canvas_call(c) {
                    parts.push(note);
                }
            }
            _ => {}
        }
    }
    parts.join("\n")
}

/// Groups conversation messages into `(user_text, assistant_text)` turns.
fn extract_turns(messages: &[Message]) -> Vec<(String, String)> {
    let mut turns: Vec<(String, String)> = Vec::new();
    for msg in messages {
        let text = extract_clean_message_text(msg);
        if text.is_empty() {
            continue;
        }
        match msg.role {
            Role::User => {
                // Skip raw widget interaction payloads when building high-level digests.
                if text.starts_with("[widget_response") {
                    continue;
                }
                turns.push((text, String::new()));
            }
            Role::Assistant => {
                if let Some(last) = turns.last_mut() {
                    if !last.1.is_empty() {
                        last.1.push_str("\n\n");
                    }
                    last.1.push_str(&text);
                } else {
                    turns.push((String::new(), text));
                }
            }
            Role::System | Role::Tool => {}
        }
    }
    turns
}

fn truncate_chars(s: &str, max_chars: usize) -> String {
    if max_chars == 0 {
        return String::new();
    }
    let mut iter = s.chars();
    let taken: String = iter.by_ref().take(max_chars).collect();
    if iter.next().is_some() {
        format!("{}\n…[truncated]…", taken.trim_end())
    } else {
        taken
    }
}

pub fn estimate_tokens(chars: usize) -> usize {
    chars.div_ceil(4)
}

fn format_iso_date(unix_ms: i64) -> String {
    DateTime::from_timestamp_millis(unix_ms)
        .map(|dt| dt.format("%Y-%m-%d").to_string())
        .unwrap_or_else(|| "unknown".to_string())
}

pub(crate) fn escape_attr(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('"', "&quot;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

// ----- body builders -------------------------------------------------------------------------

/// Builds the bounded text body for `stored` under `mode`, capped at `max_chars`.
pub fn build_session_excerpt(
    stored: &StoredSession,
    mode: SessionMentionMode,
    max_chars: usize,
) -> String {
    let turns = extract_turns(stored.state.messages());
    let raw = match mode {
        SessionMentionMode::Summary => build_summary_body(stored, &turns, max_chars),
        SessionMentionMode::LastTurn => build_last_turn_body(&turns, max_chars),
        SessionMentionMode::RecentTurns => build_recent_turns_body(&turns, max_chars),
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        "[empty session]".to_string()
    } else {
        truncate_chars(trimmed, max_chars)
    }
}

fn build_summary_body(
    stored: &StoredSession,
    turns: &[(String, String)],
    max_chars: usize,
) -> String {
    if let Some(cp) = stored.state.latest_checkpoint() {
        let summary_text = sanitize_excerpt_text(&cp.summary_message.text());
        // Include the final assistant response after compaction if present.
        let tail_messages = stored.state.messages().get(cp.up_to_index..).unwrap_or(&[]);
        let tail_turns = extract_turns(tail_messages);
        let final_assistant = tail_turns
            .iter()
            .rev()
            .find_map(|(_, a)| (!a.is_empty()).then_some(a.as_str()))
            .or_else(|| {
                turns
                    .iter()
                    .rev()
                    .find_map(|(_, a)| (!a.is_empty()).then_some(a.as_str()))
            });
        let mut out = String::new();
        if !summary_text.is_empty() {
            let summary_budget = if final_assistant.is_some() {
                (max_chars * 2) / 3
            } else {
                max_chars
            };
            out.push_str(&truncate_chars(&summary_text, summary_budget));
        }
        if let Some(answer) = final_assistant {
            let remaining = max_chars.saturating_sub(out.chars().count() + 24);
            if remaining > 64 {
                if !out.is_empty() {
                    out.push_str("\n\nLatest response:\n");
                }
                out.push_str(&truncate_chars(answer, remaining));
            }
        }
        return out;
    }

    // No compaction summary: construct a bounded digest of user goals + final assistant turn.
    if turns.is_empty() {
        return String::new();
    }
    let mut sections = Vec::new();
    let goal_budget = max_chars / 3;
    let mut goals = Vec::new();
    if let Some((first_u, _)) = turns.first()
        && !first_u.is_empty()
    {
        goals.push(truncate_chars(first_u, goal_budget / 2 + 120));
    }
    if turns.len() > 1
        && let Some((last_u, _)) = turns.last()
        && !last_u.is_empty()
    {
        goals.push(truncate_chars(last_u, goal_budget / 2 + 120));
    }
    if !goals.is_empty() {
        sections.push(format!("User goals:\n- {}", goals.join("\n- ")));
    }
    if let Some((_, last_a)) = turns.iter().rev().find(|(_, a)| !a.is_empty()) {
        let used: usize = sections.iter().map(|s| s.chars().count()).sum();
        let remaining = max_chars.saturating_sub(used + 32);
        if remaining > 64 {
            sections.push(format!(
                "Final response:\n{}",
                truncate_chars(last_a, remaining)
            ));
        }
    }
    sections.join("\n\n")
}

fn build_last_turn_body(turns: &[(String, String)], max_chars: usize) -> String {
    let Some((user, assistant)) = turns.last() else {
        return String::new();
    };
    let mut parts = Vec::new();
    if !user.is_empty() {
        let user_budget = if assistant.is_empty() {
            max_chars
        } else {
            max_chars / 3
        };
        parts.push(format!("User:\n{}", truncate_chars(user, user_budget)));
    }
    if !assistant.is_empty() {
        let used: usize = parts.iter().map(|p| p.chars().count()).sum();
        let remaining = max_chars.saturating_sub(used + 24);
        parts.push(format!(
            "Assistant:\n{}",
            truncate_chars(assistant, remaining.max(64))
        ));
    }
    parts.join("\n\n")
}

fn build_recent_turns_body(turns: &[(String, String)], max_chars: usize) -> String {
    if turns.is_empty() {
        return String::new();
    }
    let start = turns.len().saturating_sub(RECENT_TURNS_COUNT);
    let slice = &turns[start..];
    let per_turn = (max_chars / slice.len().max(1)).max(256);
    let mut parts = Vec::with_capacity(slice.len());
    for (u, a) in slice {
        let mut block = String::new();
        if !u.is_empty() {
            block.push_str("User:\n");
            block.push_str(&truncate_chars(u, per_turn / 3 + 80));
        }
        if !a.is_empty() {
            if !block.is_empty() {
                block.push_str("\n\n");
            }
            block.push_str("Assistant:\n");
            block.push_str(&truncate_chars(a, (per_turn * 2) / 3));
        }
        if !block.is_empty() {
            parts.push(block);
        }
    }
    parts.join("\n\n---\n\n")
}

/// Renders a single `<referenced_session ...>` block.
pub fn format_session_block(
    stored: &StoredSession,
    mode: SessionMentionMode,
    max_chars: usize,
) -> String {
    let safe_id = escape_attr(&stored.meta.id);
    let raw_title = if stored.meta.title.trim().is_empty() {
        "Untitled session"
    } else {
        stored.meta.title.trim()
    };
    let safe_title = escape_attr(raw_title);
    let updated_at = format_iso_date(stored.meta.updated_at);
    let body = build_session_excerpt(stored, mode, max_chars);
    format!(
        "<referenced_session id=\"{safe_id}\" title=\"{safe_title}\" mode=\"{}\" updated_at=\"{updated_at}\">\n{body}\n</referenced_session>",
        mode.as_str()
    )
}

/// Resolves a batch of `@session:` mentions with self-reference, count, and total-size guardrails.
pub async fn render_session_mentions(
    ctx: &SessionMentionContext,
    refs: &[SessionMentionRef],
) -> Result<Vec<String>, ApiError> {
    if refs.is_empty() {
        return Ok(Vec::new());
    }
    if refs.len() > MAX_SESSION_MENTIONS_PER_MESSAGE {
        return Err(ApiError::BadRequest(format!(
            "at most {MAX_SESSION_MENTIONS_PER_MESSAGE} @session mentions per message"
        )));
    }
    let per_budget = (MAX_TOTAL_SESSION_MENTION_CHARS / refs.len()).min(MAX_SESSION_MENTION_CHARS);
    let mut seen_ids = BTreeSet::new();
    let mut blocks = Vec::with_capacity(refs.len());
    for r in refs {
        if ctx.current_session_id.as_deref() == Some(r.session_id.as_str()) {
            return Err(ApiError::BadRequest(
                "cannot reference the current session with @session".into(),
            ));
        }
        if !seen_ids.insert(r.session_id.clone()) {
            continue;
        }
        crate::manager::private::reject_private(&r.session_id, "mentioning this session")?;
        let stored = ctx.store.load_state(&r.session_id).await.map_err(|e| {
            ApiError::BadRequest(format!("mentioned session `{}`: {e}", r.session_id))
        })?;
        blocks.push(format_session_block(&stored, r.mode, per_budget));
    }
    Ok(blocks)
}

/// Normalizes `@` autocomplete queries by stripping `@`, `session:`, `session`, `s:`, or exact `s`.
pub fn strip_session_query_prefix(query: &str) -> String {
    let raw_q = query.trim().trim_start_matches('@');
    let low = raw_q.to_ascii_lowercase();
    let stripped = if let Some(rest) = low.strip_prefix("session:") {
        rest
    } else if low == "session" || low == "s" {
        ""
    } else if let Some(rest) = low.strip_prefix("s:") {
        rest
    } else {
        low.as_str()
    };
    stripped.trim().to_string()
}

/// Lists candidate sessions for `@session` autocomplete, prioritizing same-project sessions first,
/// then most recently updated non-archived, non-subagent sessions.
pub async fn list_session_mention_candidates(
    store: &dyn SessionStore,
    current_session_id: Option<&str>,
    project_id: Option<&str>,
    query: &str,
    limit: usize,
) -> Result<Vec<SessionMentionCandidate>, ApiError> {
    let limit = limit.clamp(1, 50);
    let needle = strip_session_query_prefix(query);

    let mut metas = store.list_sessions().await?;
    metas.retain(|m| {
        !m.archived
            && !m.is_branch_hidden
            && m.lineage.parent_session_id.is_none()
            && current_session_id != Some(m.id.as_str())
    });

    if !needle.is_empty() {
        metas.retain(|m| {
            m.title.to_ascii_lowercase().contains(&needle)
                || m.id.to_ascii_lowercase().contains(&needle)
        });
    }

    metas.sort_by(|a, b| {
        let a_same = project_id.is_some() && a.lineage.project_id.as_deref() == project_id;
        let b_same = project_id.is_some() && b.lineage.project_id.as_deref() == project_id;
        let title_rank = |t: &str| {
            if needle.is_empty() {
                return 0u8;
            }
            let low = t.to_ascii_lowercase();
            if low.starts_with(&needle) {
                0
            } else if low.contains(&needle) {
                1
            } else {
                2
            }
        };
        b_same
            .cmp(&a_same)
            .then_with(|| title_rank(&a.title).cmp(&title_rank(&b.title)))
            .then_with(|| b.updated_at.cmp(&a.updated_at))
    });
    metas.truncate(limit);

    let mut out = Vec::with_capacity(metas.len());
    for m in metas {
        let (has_summary, est_summary, est_last, est_recent) = match store.load_state(&m.id).await {
            Ok(stored) => {
                let has_sum = !stored.state.checkpoints().is_empty();
                let s_len = build_session_excerpt(
                    &stored,
                    SessionMentionMode::Summary,
                    MAX_SESSION_MENTION_CHARS,
                )
                .chars()
                .count();
                let l_len = build_session_excerpt(
                    &stored,
                    SessionMentionMode::LastTurn,
                    MAX_SESSION_MENTION_CHARS,
                )
                .chars()
                .count();
                let r_len = build_session_excerpt(
                    &stored,
                    SessionMentionMode::RecentTurns,
                    MAX_SESSION_MENTION_CHARS,
                )
                .chars()
                .count();
                (
                    has_sum,
                    estimate_tokens(s_len),
                    estimate_tokens(l_len),
                    estimate_tokens(r_len),
                )
            }
            Err(_) => (false, 0, 0, 0),
        };
        out.push(SessionMentionCandidate {
            id: m.id,
            title: if m.title.trim().is_empty() {
                "Untitled session".to_string()
            } else {
                m.title
            },
            project_id: m.lineage.project_id,
            updated_at: m.updated_at,
            turn_count: m.turn,
            has_summary,
            estimated_tokens_summary: est_summary,
            estimated_tokens_last_turn: est_last,
            estimated_tokens_recent_turns: est_recent,
        });
    }
    Ok(out)
}

/// Extracts all session IDs explicitly referenced via `<referenced_session id="...">` across a
/// session's messages, for scoped deep recall (#113 Phase 3).
pub fn extract_referenced_session_ids(messages: &[Message]) -> BTreeSet<String> {
    static REF_ID_RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"<referenced_session\s+id="([^"]+)""#).expect("valid ref id regex")
    });
    let mut ids = BTreeSet::new();
    for msg in messages {
        if msg.role != Role::User {
            continue;
        }
        for part in &msg.content {
            if let ContentPart::Text { text, .. } = part {
                for caps in REF_ID_RE.captures_iter(text) {
                    if let Some(m) = caps.get(1) {
                        ids.insert(m.as_str().to_string());
                    }
                }
            }
        }
    }
    ids
}

#[derive(Deserialize, Default)]
struct MentionCandidatesParams {
    #[serde(default)]
    q: Option<String>,
    #[serde(default)]
    project_id: Option<String>,
    #[serde(default)]
    exclude: Option<String>,
    #[serde(default)]
    limit: Option<usize>,
}

async fn mention_candidates(
    State(m): State<Arc<SessionManager>>,
    Query(p): Query<MentionCandidatesParams>,
) -> Result<Json<Vec<SessionMentionCandidate>>, ApiError> {
    let q = p.q.unwrap_or_default();
    let limit = p.limit.unwrap_or(10);
    Ok(Json(
        m.list_session_mention_candidates(p.exclude.as_deref(), p.project_id.as_deref(), &q, limit)
            .await?,
    ))
}

/// HTTP routes for cross-session mention autocomplete (#113).
pub fn routes() -> Router<Arc<SessionManager>> {
    Router::new().route("/sessions/mention-candidates", get(mention_candidates))
}

#[cfg(test)]
mod tests {
    use super::*;
    use oort_agent::{
        AgentState, CompactionCheckpoint, Lineage, SessionMeta, SessionStatus, TitleSource,
    };
    use oort_llm::ToolCall;
    use serde_json::json;

    fn dummy_stored(
        id: &str,
        title: &str,
        messages: Vec<Message>,
        checkpoints: Vec<CompactionCheckpoint>,
    ) -> StoredSession {
        let mut parts = AgentState::without_tools(String::new(), messages).into_parts();
        parts.checkpoints = checkpoints;
        let state = AgentState::from_parts(parts).expect("valid state parts");
        let message_count = state.messages().len() as u64;
        StoredSession {
            meta: SessionMeta {
                id: id.to_string(),
                title: title.to_string(),
                title_source: TitleSource::Manual,
                provider: "mock".into(),
                model: "mock".into(),
                config: json!({}),
                approval_policy: Default::default(),
                lineage: Lineage::default(),
                reasoning_effort: Default::default(),
                enabled_server_tools: None,
                session_mode: Default::default(),
                status: SessionStatus::Idle,
                turn: 2,
                message_count,
                pinned: false,
                archived: false,
                is_branch_hidden: false,
                branch_count: 1,
                created_at: 1_796_256_000_000, // 2026-12-03T00:00:00Z
                updated_at: 1_796_256_000_000,
            },
            state,
            message_usage: Default::default(),
        }
    }

    #[test]
    fn parses_session_mention_modes() {
        assert_eq!(
            SessionMentionRef::parse("session:abc123").unwrap(),
            Some(SessionMentionRef {
                session_id: "abc123".into(),
                mode: SessionMentionMode::Summary,
            })
        );
        assert_eq!(
            SessionMentionRef::parse("@session:abc123:last_turn").unwrap(),
            Some(SessionMentionRef {
                session_id: "abc123".into(),
                mode: SessionMentionMode::LastTurn,
            })
        );
        assert_eq!(
            SessionMentionRef::parse("session:abc123:recent_turns").unwrap(),
            Some(SessionMentionRef {
                session_id: "abc123".into(),
                mode: SessionMentionMode::RecentTurns,
            })
        );
        assert_eq!(SessionMentionRef::parse("src/main.rs").unwrap(), None);
        assert!(SessionMentionRef::parse("session:").is_err());
        assert!(SessionMentionRef::parse("session:abc:bogus").is_err());
    }

    #[test]
    fn strips_html_svg_and_nested_mentions() {
        let dirty = concat!(
            "<referenced_file path=\"a.rs\">fn a() {}</referenced_file>\n",
            "Keep this conclusion.\n",
            "<html><body><h1>Huge Widget</h1></body></html>\n",
            "<svg viewBox=\"0 0 10 10\"><circle/></svg>"
        );
        assert_eq!(sanitize_excerpt_text(dirty), "Keep this conclusion.");
    }

    #[test]
    fn summary_prefers_compaction_and_appends_final_response() {
        let msgs = vec![
            Message::user("Design auth middleware"),
            Message::assistant("Initial draft"),
            Message::user("Finalize JWT verification"),
            Message::assistant("Use RS256 with rotating JWKS cache."),
        ];
        let cp = CompactionCheckpoint {
            up_to_index: 2,
            summary_message: Message::user(
                "<conversation_summary>\nDecided on axum middleware layer.\n</conversation_summary>\n[Compacted messages seq 0..1 (epoch 1). Exact details remain archived.]",
            ),
        };
        let stored = dummy_stored("sess_1", "Auth Middleware Design", msgs, vec![cp]);
        let block = format_session_block(&stored, SessionMentionMode::Summary, 2000);
        assert!(block.contains(r#"<referenced_session id="sess_1" title="Auth Middleware Design" mode="summary" updated_at="2026-12-03">"#));
        assert!(block.contains("Decided on axum middleware layer."));
        assert!(block.contains("Use RS256 with rotating JWKS cache."));
        assert!(!block.contains("Compacted messages seq"));
        assert!(block.ends_with("</referenced_session>"));
    }

    #[test]
    fn last_turn_and_widget_call_hygiene() {
        let widget_call = ToolCall::new(
            "c1",
            "render_widget",
            json!({"widget_type": "inline_html", "title": "Auth Flow", "html": "<div>huge</div>"}),
        );
        let msgs = vec![
            Message::user("Earlier question"),
            Message::assistant("Earlier answer"),
            Message::user("Give me the final plan"),
            Message::new(
                Role::Assistant,
                vec![
                    ContentPart::text("Final plan: 3 steps."),
                    ContentPart::ToolCall(widget_call),
                ],
            ),
            Message::tool_result(
                "c1",
                Some("render_widget"),
                "Displayed inline_html widget c1.",
                false,
            ),
        ];
        let stored = dummy_stored("sess_2", "Plan", msgs, vec![]);
        let excerpt = build_session_excerpt(&stored, SessionMentionMode::LastTurn, 2000);
        assert!(!excerpt.contains("Earlier question"));
        assert!(excerpt.contains("Give me the final plan"));
        assert!(excerpt.contains("Final plan: 3 steps."));
        assert!(excerpt.contains("[rendered inline_html: Auth Flow]"));
        assert!(!excerpt.contains("<div>huge</div>"));
    }

    #[test]
    fn strips_session_query_shortcuts() {
        assert_eq!(strip_session_query_prefix("s"), "");
        assert_eq!(strip_session_query_prefix("@s"), "");
        assert_eq!(strip_session_query_prefix("s:auth"), "auth");
        assert_eq!(strip_session_query_prefix("session"), "");
        assert_eq!(strip_session_query_prefix("session:Auth"), "auth");
        assert_eq!(strip_session_query_prefix("src"), "src");
    }

    #[test]
    fn extracts_referenced_session_ids() {
        let msgs = vec![
            Message::user(
                "<referenced_session id=\"s1\" title=\"A\" mode=\"summary\" updated_at=\"2026-12-03\">\nhi\n</referenced_session>\n\nDo it",
            ),
            Message::assistant("Sure"),
        ];
        let ids = extract_referenced_session_ids(&msgs);
        assert!(ids.contains("s1"));
        assert_eq!(ids.len(), 1);
    }
}

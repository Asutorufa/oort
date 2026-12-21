//! Tools that belong to a session rather than to a server: `render_widget` (Intelligent UI),
//! `load_skill` / `search_skills` (progressive, live disclosure of skills) and `present_file`
//! (file delivery).
//!
//! All are read-only and their definitions are deterministic, so they freeze into the
//! session's tool catalog like any other tool. Widget payloads are the tool-call arguments,
//! which already live in the append-only history; skill bodies arrive as tool results.

use std::path::PathBuf;
use std::sync::Arc;

use async_trait::async_trait;
use oort_agent::{
    HistorySearchQuery, HistorySearchScope, LocalTool, LocalToolExecutor, SessionStore, Tool,
    ToolContext, ToolError, ToolOutput,
};
use oort_llm::{ContentPart, ToolDefinition};
use oort_skills::SkillRegistry;
use oort_storage::attachments::{AttachmentStore, NewDeliverable};
use serde_json::{Value, json};

use crate::canvas;
use crate::deliverables::{Delivered, DeliveryOptions, read_workspace_file};
use crate::widgets;

pub const RENDER_WIDGET: &str = "render_widget";
pub const RENDER_CANVAS: &str = "render_canvas";
pub const LOAD_SKILL: &str = "load_skill";
pub const SEARCH_SKILLS: &str = "search_skills";
pub const PRESENT_FILE: &str = "present_file";
pub const SAVE_ATTACHMENT: &str = "save_attachment";
pub const SEARCH_SESSION_HISTORY: &str = "search_session_history";
pub const READ_SESSION_MESSAGES: &str = "read_session_messages";

/// Prefix of the user message a widget interaction sends back.
pub const WIDGET_RESPONSE_PREFIX: &str = "[widget_response";

/// Whether a call is an `approval_diff` widget (always needs a human decision).
pub fn is_approval_widget(name: &str, args: &Value) -> bool {
    name == RENDER_WIDGET
        && args.get("widget_type").and_then(Value::as_str) == Some("approval_diff")
}

// ----- render_widget -------------------------------------------------------------------------

pub struct RenderWidget;

impl Tool for RenderWidget {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition::new(RENDER_WIDGET, widgets::DESCRIPTION, widgets::schema())
    }

    fn is_read_only(&self) -> bool {
        true
    }
}

#[async_trait]
impl LocalTool for RenderWidget {
    async fn run(&self, args: Value, ctx: ToolContext) -> Result<ToolOutput, ToolError> {
        let (kind, data) = widgets::validate(&args).map_err(ToolError::InvalidArguments)?;
        let id = &ctx.call_id;
        let has_row_actions = data
            .get("row_actions")
            .and_then(Value::as_array)
            .is_some_and(|a| !a.is_empty());
        let submits = data.get("submit_label").is_some();
        let waits = format!(
            "The user's choice will arrive as a message starting with `[widget_response id={id}`; \
             end your turn now and wait for it."
        );
        let reusable = "The user may interact with this widget multiple times across turns: answer \
             each payload directly without re-calling render_widget.";
        Ok(ToolOutput::ok(match kind {
            // Reached only after the human approved (see `is_approval_widget`).
            "approval_diff" => format!("The user approved the change (widget {id}). Proceed."),
            "action_chips" => format!(
                "Displayed action_chips widget {id}. Clicking a chip sends its prompt as a user message; do not re-call render_widget for this card."
            ),
            "interactive_form" => format!("Displayed {kind} widget {id}. {waits} {reusable}"),
            "data_table" if has_row_actions => {
                format!("Displayed {kind} widget {id}. {waits} {reusable}")
            }
            "metrics_chart" if submits => {
                format!("Displayed {kind} widget {id}. {waits} {reusable}")
            }
            "quiz" => format!(
                "Displayed quiz widget {id}. Answers are checked in the browser; the score and \
                 every answer arrive in one message starting with `[widget_response id={id}` when \
                 the user finishes. Do not reveal the answers; end your turn now and wait."
            ),
            "interactive_diagram" => format!(
                "Displayed interactive_diagram widget {id}. A question about one of its parts \
                 arrives as a message starting with `[widget_response id={id}`; answer it without \
                 redrawing the diagram."
            ),
            "inline_html" | "inline_svg" => {
                let widget_id = args.get("id").and_then(Value::as_str);
                match widget_id {
                    Some(wid) => format!(
                        "Displayed {kind} widget {id} (id={wid}) inline in the chat thread. Do not re-call render_widget for normal interactions; only re-call with id `{wid}` to fix a bug, or prefer `render_canvas` with `patches` if multi-turn edits are needed."
                    ),
                    None => format!(
                        "Displayed {kind} widget {id} inline in the chat thread. Do not re-call render_widget unless fixing a bug; for iterative edits, prefer `render_canvas` with `patches`."
                    ),
                }
            }
            _ => format!("Displayed {kind} widget {id}."),
        }))
    }
}

// ----- render_canvas -------------------------------------------------------------------------

/// `render_canvas`; `workspace` serves its `path` mode (absent: no workspace, path refused).
#[derive(Default)]
pub struct RenderCanvas {
    pub workspace: Option<Arc<oort_tools::WorkspaceSet>>,
    /// Base preview URL (`{loopback_url}/api/sessions/{session_id}/canvas/preview`), when known.
    pub preview_base: Option<String>,
}

fn preview_url_note(base: Option<&str>, canvas_id: &str) -> String {
    let Some(base) = base else {
        return String::new();
    };
    let mut encoded = String::with_capacity(canvas_id.len());
    for b in canvas_id.as_bytes() {
        match *b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                encoded.push(*b as char);
            }
            other => {
                use std::fmt::Write;
                let _ = write!(&mut encoded, "%{other:02X}");
            }
        }
    }
    format!(" Preview URL: {}/{encoded}", base.trim_end_matches('/'))
}

impl Tool for RenderCanvas {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition::new(RENDER_CANVAS, canvas::DESCRIPTION, canvas::schema())
    }

    fn is_read_only(&self) -> bool {
        true
    }
}

#[async_trait]
impl LocalTool for RenderCanvas {
    async fn run(&self, args: Value, ctx: ToolContext) -> Result<ToolOutput, ToolError> {
        let valid = canvas::validate(&args).map_err(ToolError::InvalidArguments)?;
        // The call id lets an ACP session match the bridge's call to the agent's report of it.
        let call = &ctx.call_id;
        let preview = preview_url_note(self.preview_base.as_deref(), valid.id);
        if let Some(path) = valid.path {
            // Checked now so a wrong path is the model's to fix, not an empty pane.
            let file = crate::canvas_file::read(self.workspace.as_deref(), valid.root, path, None)
                .await
                .map_err(ToolError::InvalidArguments)?;
            let shown = if file.root.is_empty() {
                file.path.clone()
            } else {
                format!("{}/{}", file.root, file.path)
            };
            return Ok(ToolOutput::ok(format!(
                "Displayed workspace file {shown} as canvas \"{}\" (id={}, kind={}, {} bytes, call {call}). \
                 The pane reloads whenever the file changes: keep editing the file with write_file / \
                 edit_file and do not call render_canvas again for it.{preview}",
                valid.title,
                valid.id,
                valid.kind.unwrap_or("html"),
                file.size_bytes
            )));
        }
        let msg = if valid.patch_count > 0 {
            format!(
                "Updated canvas \"{}\" (id={}, call {call}) with {} patch(es).{preview}",
                valid.title, valid.id, valid.patch_count
            )
        } else {
            format!(
                "Displayed canvas \"{}\" (id={}, kind={}, call {call}).{preview}",
                valid.title,
                valid.id,
                valid.kind.unwrap_or("html")
            )
        };
        Ok(ToolOutput::ok(msg))
    }
}

// ----- load_skill / search_skills ----------------------------------------------------------

/// Loads any skill the registry knows *now*, by name. The frozen `<available_skills>` index
/// only lists the skills that existed at creation; skills saved or edited later are found
/// with [`SearchSkills`] and resolved here live, so the prompt prefix never changes.
pub struct LoadSkill {
    registry: Arc<SkillRegistry>,
}

impl Tool for LoadSkill {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition::new(
            LOAD_SKILL,
            "Load the full, current instructions of a skill by name: one listed in \
             <available_skills> or found with search_skills (skills saved during this session \
             are included). Call it when a skill is relevant before acting.",
            json!({
                "type": "object",
                "properties": { "name": { "type": "string", "description": "the skill's name" } },
                "required": ["name"]
            }),
        )
    }

    fn is_read_only(&self) -> bool {
        true
    }
}

#[async_trait]
impl LocalTool for LoadSkill {
    async fn run(&self, args: Value, _ctx: ToolContext) -> Result<ToolOutput, ToolError> {
        let name = args
            .get("name")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|n| !n.is_empty())
            .ok_or_else(|| ToolError::InvalidArguments("missing string argument `name`".into()))?;
        let name = name.strip_prefix('/').unwrap_or(name);
        let skill = self
            .registry
            .by_name(name)
            .await
            .map_err(|e| ToolError::Failed(e.to_string()))?
            .ok_or_else(|| {
                ToolError::Failed(format!(
                    "no skill named `{name}` (it may have been deleted); find skills with \
                     {SEARCH_SKILLS}"
                ))
            })?;
        Ok(ToolOutput::ok(skill.render_body()))
    }
}

const DEFAULT_SKILL_RESULTS: u64 = 10;
const MAX_SKILL_RESULTS: u64 = 25;

/// Lists the skills the registry knows now (including ones saved or edited during the
/// session), filtered by keywords over name, description and tags.
pub struct SearchSkills {
    registry: Arc<SkillRegistry>,
}

impl Tool for SearchSkills {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition::new(
            SEARCH_SKILLS,
            "Search the current skill library (including skills saved or updated during this \
             session, which <available_skills> does not list) by keywords over name, \
             description and tags. Omit `query` to list every skill. Load one with load_skill.",
            json!({
                "type": "object",
                "properties": {
                    "query": { "type": "string", "description": "keywords; omit to list all" },
                    "limit": { "type": "integer", "description": "number of results (default 10, max 25)" }
                }
            }),
        )
    }

    fn is_read_only(&self) -> bool {
        true
    }
}

/// How well a skill matches lowercase `terms` (0 = no match; every term must match).
fn skill_score(terms: &[String], skill: &oort_skills::Skill) -> u32 {
    let name = skill.name.to_lowercase();
    let description = skill.description.to_lowercase();
    let tags: Vec<String> = skill.tags.iter().map(|t| t.to_lowercase()).collect();
    let mut total = 0;
    for term in terms {
        let s = if name == *term {
            20
        } else if name.contains(term.as_str()) {
            10
        } else if tags.iter().any(|t| t == term) {
            6
        } else if description.contains(term.as_str()) {
            3
        } else {
            return 0;
        };
        total += s;
    }
    total.max(1)
}

#[async_trait]
impl LocalTool for SearchSkills {
    async fn run(&self, args: Value, _ctx: ToolContext) -> Result<ToolOutput, ToolError> {
        let query = args
            .get("query")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_lowercase();
        let terms: Vec<String> = query.split_whitespace().map(str::to_string).collect();
        let limit = args
            .get("limit")
            .and_then(Value::as_u64)
            .unwrap_or(DEFAULT_SKILL_RESULTS)
            .clamp(1, MAX_SKILL_RESULTS) as usize;
        let skills = self
            .registry
            .list()
            .await
            .map_err(|e| ToolError::Failed(e.to_string()))?;
        let mut matches: Vec<(u32, &oort_skills::Skill)> = skills
            .iter()
            .map(|s| (skill_score(&terms, s), s))
            .filter(|(score, _)| *score > 0)
            .collect();
        // Stable: equal scores keep name order.
        matches.sort_by_key(|m| std::cmp::Reverse(m.0));
        let total = matches.len();
        let found: Vec<Value> = matches
            .into_iter()
            .take(limit)
            .map(|(_, s)| {
                json!({
                    "name": s.name,
                    "description": s.description,
                    "tags": s.tags,
                    "updated_at": s.updated_at,
                })
            })
            .collect();
        let mut out = json!({ "total_matches": total, "skills": found });
        if total == 0 {
            out["hint"] = json!("no match: try other keywords, or omit `query` to list all skills");
        }
        Ok(ToolOutput::ok(out.to_string()))
    }
}

// ----- present_file --------------------------------------------------------------------------

const PRESENT_FILE_DESCRIPTION: &str = "Deliver a file from the workspace to the user as a \
downloadable card in the chat, with a preview for images, audio, video and PDF. Use it for \
final or shareable deliverables (generated images, PDFs, Office documents, archives, media, \
datasets), after writing the file. The file is copied as it is now: later edits are not seen, \
so present it again after changing it. It is not for inline data cards or charts (use \
render_widget) nor for showing source code you can quote in the reply.";

/// Where a `present_file` call stores what it reads.
#[derive(Clone)]
pub struct DeliveryTarget {
    pub store: Arc<dyn AttachmentStore>,
    pub session_id: String,
    pub options: DeliveryOptions,
    /// Only the main agent delivers: a subagent's cards would not be seen.
    pub depth: u32,
}

pub struct PresentFile {
    pub root: PathBuf,
    /// Absent while only freezing a catalog.
    pub target: Option<DeliveryTarget>,
}

impl Tool for PresentFile {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition::new(
            PRESENT_FILE,
            PRESENT_FILE_DESCRIPTION,
            json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "relative to the workspace root" },
                    "caption": { "type": "string", "description": "one line shown with the file" },
                    "display": {
                        "type": "string",
                        "enum": ["auto", "inline", "card"],
                        "description": "auto (default): preview what can be previewed; card: only a download card"
                    }
                },
                "required": ["path"]
            }),
        )
    }

    /// Nothing outside Oort's own store changes.
    fn is_read_only(&self) -> bool {
        true
    }
}

#[async_trait]
impl LocalTool for PresentFile {
    async fn run(&self, args: Value, _ctx: ToolContext) -> Result<ToolOutput, ToolError> {
        let path = args
            .get("path")
            .and_then(Value::as_str)
            .filter(|p| !p.trim().is_empty())
            .ok_or_else(|| ToolError::InvalidArguments("missing string argument `path`".into()))?;
        let display = match args.get("display").and_then(Value::as_str) {
            None => "auto",
            Some(d @ ("auto" | "inline" | "card")) => d,
            Some(other) => {
                return Err(ToolError::InvalidArguments(format!(
                    "`display` must be auto, inline or card, got `{other}`"
                )));
            }
        };
        let target = self
            .target
            .as_ref()
            .ok_or_else(|| ToolError::Failed("no session to deliver into".into()))?;
        if target.depth > 0 {
            return Err(ToolError::Failed(
                "only the main agent can deliver files; report the path to your parent instead"
                    .into(),
            ));
        }
        let file = read_workspace_file(&self.root, path, target.options).await?;
        let saved = target
            .store
            .save_deliverable(NewDeliverable {
                session_id: target.session_id.clone(),
                bytes: file.bytes,
                filename: file.filename,
                source_path: Some(file.source_path),
            })
            .await
            .map_err(|e| ToolError::Failed(e.to_string()))?;
        let mut delivered = Delivered::from(saved);
        delivered.caption = args
            .get("caption")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|c| !c.is_empty())
            .map(|c| c.chars().take(500).collect());
        delivered.display = Some(display.to_string());
        serde_json::to_string(&delivered)
            .map(ToolOutput::ok)
            .map_err(|e| ToolError::Failed(e.to_string()))
    }
}

// ----- save_attachment -----------------------------------------------------------------------

const SAVE_ATTACHMENT_DESCRIPTION: &str = "Save an image or file attached in this chat \
(identified by its `attachment_id`) into the workspace so you can inspect, edit, convert, \
or upload it with workspace/MCP tools. Give `attachment_id` and a relative `path` inside \
the workspace.";

pub struct SaveAttachment {
    pub root: PathBuf,
    /// Absent while only freezing a catalog.
    pub target: Option<DeliveryTarget>,
}

impl Tool for SaveAttachment {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition::new(
            SAVE_ATTACHMENT,
            SAVE_ATTACHMENT_DESCRIPTION,
            json!({
                "type": "object",
                "properties": {
                    "attachment_id": { "type": "string", "description": "attachment_id of an image or file attached in this chat" },
                    "path": { "type": "string", "description": "destination path relative to the workspace root (e.g. 'uploads/photo.png')" }
                },
                "required": ["attachment_id", "path"]
            }),
        )
    }

    fn is_read_only(&self) -> bool {
        false
    }
}

#[async_trait]
impl LocalTool for SaveAttachment {
    async fn run(&self, args: Value, _ctx: ToolContext) -> Result<ToolOutput, ToolError> {
        let attachment_id = args
            .get("attachment_id")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                ToolError::InvalidArguments("missing string argument `attachment_id`".into())
            })?;
        let raw_path = args
            .get("path")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| ToolError::InvalidArguments("missing string argument `path`".into()))?;
        let target = self
            .target
            .as_ref()
            .ok_or_else(|| ToolError::Failed("no session to read attachments from".into()))?;

        let att = target
            .store
            .get_attachment(attachment_id)
            .await
            .map_err(|e| ToolError::Failed(e.to_string()))?
            .ok_or_else(|| ToolError::Failed(format!("unknown attachment `{attachment_id}`")))?;
        if att.session_id.as_deref() != Some(target.session_id.as_str()) {
            return Err(ToolError::Failed(format!(
                "attachment `{attachment_id}` does not belong to this session"
            )));
        }

        let rel = std::path::Path::new(raw_path);
        if rel.is_absolute()
            || rel.components().any(|c| {
                matches!(
                    c,
                    std::path::Component::ParentDir | std::path::Component::Prefix(_)
                )
            })
        {
            return Err(ToolError::InvalidArguments(
                "`path` must be a relative path inside the workspace".into(),
            ));
        }
        let canonical_root = tokio::fs::canonicalize(&self.root)
            .await
            .map_err(|e| ToolError::Failed(format!("workspace root: {e}")))?;
        let dest = canonical_root.join(rel);
        if let Some(parent) = dest.parent() {
            tokio::fs::create_dir_all(parent)
                .await
                .map_err(|e| ToolError::Failed(format!("create parent directory: {e}")))?;
            let canonical_parent = tokio::fs::canonicalize(parent)
                .await
                .map_err(|e| ToolError::Failed(format!("resolve parent directory: {e}")))?;
            if !canonical_parent.starts_with(&canonical_root) {
                return Err(ToolError::InvalidArguments(
                    "`path` escapes the workspace root".into(),
                ));
            }
        }
        if let Ok(meta) = tokio::fs::symlink_metadata(&dest).await
            && meta.file_type().is_symlink()
        {
            return Err(ToolError::InvalidArguments(
                "refusing to overwrite a symlink".into(),
            ));
        }

        let bytes = target
            .store
            .read_attachment(&att)
            .await
            .map_err(|e| ToolError::Failed(e.to_string()))?;
        tokio::fs::write(&dest, &bytes)
            .await
            .map_err(|e| ToolError::Failed(format!("write `{raw_path}`: {e}")))?;

        let out = json!({
            "path": raw_path,
            "bytes": bytes.len(),
            "mime_type": att.mime_type,
            "attachment_id": att.id,
        });
        Ok(ToolOutput::ok(out.to_string()))
    }
}

// ----- session history search & replay (#95) -------------------------------------------------

const MAX_REPLAY_MESSAGES: u64 = 20;
const TOOL_PREVIEW_CHARS: usize = 240;
const TOOL_ARGS_PREVIEW_CHARS: usize = 500;

/// Live session context for history search and replay tools.
#[derive(Clone)]
pub struct HistoryTarget {
    pub store: Arc<dyn SessionStore>,
    pub session_id: String,
    /// When false and the current session belongs to a Bot (`preset_id`), cross-session listing
    /// and searching are scoped to that Bot's own conversations.
    pub can_read_all_sessions: bool,
}

/// Configuration for registering `search_session_history` and `read_session_messages`.
pub struct HistoryToolsConfig {
    /// Absent while only freezing a catalog.
    pub target: Option<HistoryTarget>,
}

pub struct SearchSessionHistory {
    pub target: Option<HistoryTarget>,
}

impl Tool for SearchSessionHistory {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition::new(
            SEARCH_SESSION_HISTORY,
            "Search stored conversation history (including pre-compaction turns archived in SQLite) \
             by keyword or substring across English, Chinese, and Japanese text, or omit `query` \
             to list recent conversations (for a Bot without `session_control`, cross-session \
             listing and search are scoped to this Bot's own conversations). Returns matching \
             message sequence numbers (`seq`) or conversation summaries; follow up with \
             `read_session_messages` to replay exact turns.",
            json!({
                "type": "object",
                "properties": {
                    "query": {
                        "type": "string",
                        "description": "Optional keyword or substring to search for; omit to list recent conversations."
                    },
                    "scope": {
                        "type": "string",
                        "enum": ["current", "all"],
                        "description": "Search only the current session (default when `query` is given) or across other active conversations (default when `query` is omitted)."
                    },
                    "session_id": {
                        "type": "string",
                        "description": "Optional specific session ID to search (e.g. a session referenced via @session). Overrides `scope`."
                    },
                    "before_compaction_only": {
                        "type": "boolean",
                        "description": "When true, restrict results to messages compacted into an earlier epoch (seq < latest compaction up_to_seq)."
                    },
                    "roles": {
                        "type": "array",
                        "items": { "type": "string", "enum": ["user", "assistant", "tool"] },
                        "description": "Optional role filter."
                    },
                    "limit": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 25,
                        "description": "Maximum number of hits or conversations to return (default 10, max 25)."
                    },
                    "offset": {
                        "type": "integer",
                        "minimum": 0,
                        "description": "Pagination offset when listing conversations without `query` (default 0)."
                    }
                }
            }),
        )
    }

    fn is_read_only(&self) -> bool {
        true
    }
}

#[async_trait]
impl LocalTool for SearchSessionHistory {
    async fn run(&self, args: Value, _ctx: ToolContext) -> Result<ToolOutput, ToolError> {
        let query = args
            .get("query")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|q| !q.is_empty())
            .map(str::to_string);
        let scope = match args.get("scope").and_then(Value::as_str) {
            None => {
                if query.is_none() {
                    HistorySearchScope::All
                } else {
                    HistorySearchScope::Current
                }
            }
            Some("current") => HistorySearchScope::Current,
            Some("all") => HistorySearchScope::All,
            Some(other) => {
                return Err(ToolError::InvalidArguments(format!(
                    "`scope` must be `current` or `all`, got `{other}`"
                )));
            }
        };
        let before_compaction_only = args
            .get("before_compaction_only")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let mut roles = Vec::new();
        if let Some(arr) = args.get("roles").and_then(Value::as_array) {
            for item in arr {
                let r = item.as_str().ok_or_else(|| {
                    ToolError::InvalidArguments("`roles` entries must be strings".into())
                })?;
                if !matches!(r, "user" | "assistant" | "tool") {
                    return Err(ToolError::InvalidArguments(format!(
                        "invalid role `{r}`; expected user, assistant, or tool"
                    )));
                }
                roles.push(r.to_string());
            }
        }
        let limit = args
            .get("limit")
            .and_then(Value::as_u64)
            .map(|n| n.clamp(1, 25) as usize)
            .unwrap_or(10);
        let offset = args.get("offset").and_then(Value::as_u64).unwrap_or(0) as usize;

        let target = self
            .target
            .as_ref()
            .ok_or_else(|| ToolError::Failed("no active session store available".into()))?;

        // When a Bot does not have `session_control`, cross-session listing/search stays within
        // that Bot's own conversations (`preset_id`).
        let bot_preset_id: Option<String> = if !target.can_read_all_sessions {
            target
                .store
                .load_state(&target.session_id)
                .await
                .ok()
                .and_then(|s| {
                    s.meta
                        .config
                        .get("preset_id")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|p| !p.is_empty())
                        .map(str::to_string)
                })
        } else {
            None
        };

        let Some(query) = query else {
            let all = target
                .store
                .list_sessions()
                .await
                .map_err(|e| ToolError::Failed(e.to_string()))?;
            let filtered: Vec<_> = all
                .into_iter()
                .filter(|m| !m.archived)
                .filter(|m| {
                    if scope == HistorySearchScope::Current {
                        return m.id == target.session_id;
                    }
                    match &bot_preset_id {
                        Some(pid) => m.config.get("preset_id").and_then(Value::as_str) == Some(pid),
                        None => true,
                    }
                })
                .collect();
            let total = filtered.len();
            let sessions: Vec<Value> = filtered
                .into_iter()
                .skip(offset)
                .take(limit)
                .map(|m| {
                    json!({
                        "session_id": m.id,
                        "title": m.title,
                        "message_count": m.message_count,
                        "updated_at": m.updated_at,
                        "is_current": m.id == target.session_id,
                    })
                })
                .collect();
            let has_more = offset.saturating_add(sessions.len()) < total;
            let mut payload = json!({
                "scope": if scope == HistorySearchScope::Current {
                    "current"
                } else if bot_preset_id.is_some() {
                    "bot"
                } else {
                    "all"
                },
                "total_sessions": total,
                "offset": offset,
                "has_more": has_more,
                "sessions": sessions,
            });
            if has_more {
                payload["next_offset"] = json!(offset + sessions.len());
            }
            return serde_json::to_string(&payload)
                .map(ToolOutput::ok)
                .map_err(|e| ToolError::Failed(e.to_string()));
        };

        let explicit_session_id = args
            .get("session_id")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let (target_session_id, effective_scope) = match explicit_session_id {
            Some(sid) => (sid, HistorySearchScope::Current),
            None => (target.session_id.clone(), scope),
        };

        let mut hits = target
            .store
            .search_session_history(&HistorySearchQuery {
                session_id: target_session_id,
                query: query.clone(),
                scope: effective_scope,
                before_compaction_only,
                roles,
                limit,
            })
            .await
            .map_err(|e| ToolError::Failed(e.to_string()))?;

        if effective_scope == HistorySearchScope::All
            && let Some(pid) = &bot_preset_id
            && let Ok(all) = target.store.list_sessions().await
        {
            let allowed: std::collections::BTreeSet<String> = all
                .into_iter()
                .filter(|m| !m.archived)
                .filter(|m| m.config.get("preset_id").and_then(Value::as_str) == Some(pid))
                .map(|m| m.id)
                .collect();
            hits.retain(|h| allowed.contains(&h.session_id));
        }

        let payload = json!({
            "query": query,
            "scope": match effective_scope {
                HistorySearchScope::Current => "current",
                HistorySearchScope::All if bot_preset_id.is_some() => "bot",
                HistorySearchScope::All => "all",
            },
            "before_compaction_only": before_compaction_only,
            "total_hits": hits.len(),
            "hits": hits,
        });
        serde_json::to_string(&payload)
            .map(ToolOutput::ok)
            .map_err(|e| ToolError::Failed(e.to_string()))
    }
}

pub struct ReadSessionMessages {
    pub target: Option<HistoryTarget>,
}

impl Tool for ReadSessionMessages {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition::new(
            READ_SESSION_MESSAGES,
            "Replay an exact inclusive range of stored messages `[from_seq, to_seq]` (max 20 \
             messages per call) from the current session or another session discovered via \
             `search_session_history`. Does not mutate session state.",
            json!({
                "type": "object",
                "properties": {
                    "from_seq": {
                        "type": "integer",
                        "minimum": 0,
                        "description": "Starting message sequence index (inclusive)."
                    },
                    "to_seq": {
                        "type": "integer",
                        "minimum": 0,
                        "description": "Ending message sequence index (inclusive; at most 20 messages per call)."
                    },
                    "session_id": {
                        "type": "string",
                        "description": "Optional target session ID (defaults to the current session)."
                    },
                    "include_tool_outputs": {
                        "type": "boolean",
                        "description": "When false (default), tool results are returned as brief previews; set true to include full tool output text (still bounded by OutputLimits)."
                    }
                },
                "required": ["from_seq", "to_seq"]
            }),
        )
    }

    fn is_read_only(&self) -> bool {
        true
    }
}

fn clip_chars(s: &str, max: usize) -> (String, bool) {
    let mut iter = s.chars();
    let taken: String = iter.by_ref().take(max).collect();
    let truncated = iter.next().is_some();
    (taken, truncated)
}

#[async_trait]
impl LocalTool for ReadSessionMessages {
    async fn run(&self, args: Value, _ctx: ToolContext) -> Result<ToolOutput, ToolError> {
        let from_seq = args
            .get("from_seq")
            .and_then(Value::as_u64)
            .ok_or_else(|| ToolError::InvalidArguments("missing integer `from_seq`".into()))?;
        let to_seq = args
            .get("to_seq")
            .and_then(Value::as_u64)
            .ok_or_else(|| ToolError::InvalidArguments("missing integer `to_seq`".into()))?;
        if to_seq < from_seq {
            return Err(ToolError::InvalidArguments(format!(
                "`to_seq` ({to_seq}) must be >= `from_seq` ({from_seq})"
            )));
        }
        if to_seq - from_seq + 1 > MAX_REPLAY_MESSAGES {
            return Err(ToolError::InvalidArguments(format!(
                "requested {} messages; at most {MAX_REPLAY_MESSAGES} messages may be read per call",
                to_seq - from_seq + 1
            )));
        }
        let include_tool_outputs = args
            .get("include_tool_outputs")
            .and_then(Value::as_bool)
            .unwrap_or(false);

        let target = self
            .target
            .as_ref()
            .ok_or_else(|| ToolError::Failed("no active session store available".into()))?;
        let session_id = args
            .get("session_id")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(&target.session_id)
            .to_string();

        let messages = target
            .store
            .read_session_messages(&session_id, from_seq, to_seq)
            .await
            .map_err(|e| ToolError::Failed(e.to_string()))?;

        let rendered: Vec<Value> = messages
            .into_iter()
            .map(|m| {
                let mut blocks = Vec::new();
                for part in &m.message.content {
                    match part {
                        ContentPart::Text { text, .. } => {
                            blocks.push(json!({ "type": "text", "text": text }));
                        }
                        ContentPart::ToolCall(c) => {
                            let args_val = if include_tool_outputs {
                                c.arguments.clone()
                            } else {
                                let raw = serde_json::to_string(&c.arguments).unwrap_or_default();
                                let (clipped, truncated) =
                                    clip_chars(&raw, TOOL_ARGS_PREVIEW_CHARS);
                                if truncated {
                                    Value::String(format!("{clipped}…"))
                                } else {
                                    c.arguments.clone()
                                }
                            };
                            blocks.push(json!({
                                "type": "tool_call",
                                "id": c.id,
                                "name": c.name,
                                "arguments": args_val,
                            }));
                        }
                        ContentPart::ToolResult(r) => {
                            if include_tool_outputs {
                                blocks.push(json!({
                                    "type": "tool_result",
                                    "tool_call_id": r.tool_call_id,
                                    "name": r.name,
                                    "is_error": r.is_error,
                                    "content": r.content,
                                }));
                            } else {
                                let (preview, truncated) =
                                    clip_chars(&r.content, TOOL_PREVIEW_CHARS);
                                blocks.push(json!({
                                    "type": "tool_result",
                                    "tool_call_id": r.tool_call_id,
                                    "name": r.name,
                                    "is_error": r.is_error,
                                    "preview": preview,
                                    "truncated": truncated,
                                }));
                            }
                        }
                        ContentPart::Image { .. } => {
                            blocks.push(json!({ "type": "image" }));
                        }
                        ContentPart::Document { filename, .. } => {
                            blocks.push(json!({ "type": "document", "filename": filename }));
                        }
                        _ => {}
                    }
                }
                json!({
                    "seq": m.seq,
                    "role": m.role,
                    "created_at": m.created_at,
                    "blocks": blocks,
                })
            })
            .collect();

        let payload = json!({
            "session_id": session_id,
            "from_seq": from_seq,
            "to_seq": to_seq,
            "count": rendered.len(),
            "include_tool_outputs": include_tool_outputs,
            "messages": rendered,
        });
        serde_json::to_string(&payload)
            .map(ToolOutput::ok)
            .map_err(|e| ToolError::Failed(e.to_string()))
    }
}

/// The session-scoped tools for a session.
pub fn executor(
    widgets: bool,
    skills: Option<Arc<SkillRegistry>>,
    present_file: Option<PresentFile>,
    history: Option<HistoryToolsConfig>,
    workspace: Option<Arc<oort_tools::WorkspaceSet>>,
    canvas_preview_base: Option<String>,
) -> LocalToolExecutor {
    let mut ex = LocalToolExecutor::new();
    if let Some(tool) = present_file {
        let save_att = SaveAttachment {
            root: tool.root.clone(),
            target: tool.target.clone(),
        };
        ex = ex.with_tool(Arc::new(tool)).with_tool(Arc::new(save_att));
    }
    if let Some(cfg) = history {
        ex = ex
            .with_tool(Arc::new(SearchSessionHistory {
                target: cfg.target.clone(),
            }))
            .with_tool(Arc::new(ReadSessionMessages { target: cfg.target }));
    }
    if widgets {
        ex = ex.with_tool(Arc::new(RenderWidget));
        ex = ex.with_tool(Arc::new(RenderCanvas {
            workspace,
            preview_base: canvas_preview_base,
        }));
    }
    if let Some(registry) = skills {
        ex = ex
            .with_tool(Arc::new(LoadSkill {
                registry: registry.clone(),
            }))
            .with_tool(Arc::new(SearchSkills { registry }));
    }
    ex
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn approval_widgets_need_a_decision() {
        let approval = json!({"widget_type":"approval_diff","data":{"summary":"s","diff":"d"}});
        let chart = json!({"widget_type":"metrics_chart","data":{"series":[]}});
        assert!(is_approval_widget(RENDER_WIDGET, &approval));
        assert!(!is_approval_widget(RENDER_WIDGET, &chart));
    }

    fn skill(name: &str, description: &str, tags: &[&str]) -> oort_skills::Skill {
        oort_skills::Skill {
            id: name.into(),
            name: name.into(),
            description: description.into(),
            body: String::new(),
            allowed_tools: vec![],
            tags: tags.iter().map(|t| t.to_string()).collect(),
            invocation: Default::default(),
            source: oort_skills::SkillSource::Db,
            updated_at: 0,
        }
    }

    #[test]
    fn skill_search_needs_every_term_and_ranks_names_first() {
        let terms = |q: &str| q.split_whitespace().map(str::to_string).collect::<Vec<_>>();
        let deploy = skill("deploy", "Ship a release safely", &["ops"]);
        let review = skill("code-review", "Review a deploy diff", &[]);
        // No query lists everything.
        assert!(skill_score(&terms(""), &deploy) > 0);
        assert!(skill_score(&terms("deploy"), &deploy) > skill_score(&terms("deploy"), &review));
        assert!(skill_score(&terms("ops"), &deploy) > 0);
        assert_eq!(skill_score(&terms("deploy ops"), &review), 0);
        assert_eq!(skill_score(&terms("nothing"), &deploy), 0);
    }

    #[tokio::test]
    async fn bot_history_search_lists_and_filters_only_its_own_conversations() {
        use oort_agent::{
            AgentState, ApprovalPolicyKind, Lineage, NewSession, SessionMode, TitleSource,
        };
        use oort_llm::Message;
        use oort_storage::SqliteSessionStore;
        use tokio_util::sync::CancellationToken;

        let store: Arc<dyn SessionStore> = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
        let mk_session = |title: &str, preset_id: &str| NewSession {
            id: None,
            title: title.into(),
            title_source: TitleSource::Manual,
            provider: "mock".into(),
            model: "mock".into(),
            config: json!({ "preset_id": preset_id }),
            approval_policy: ApprovalPolicyKind::AutoReadonly,
            lineage: Lineage::default(),
            reasoning_effort: Default::default(),
            enabled_server_tools: None,
            session_mode: SessionMode::default(),
        };

        let mk_state = |text: &str| {
            AgentState::from_parts(oort_agent::StateParts {
                system_prompt: "sys".into(),
                tool_snapshot: Some(vec![]),
                messages: vec![Message::user(text)],
                checkpoints: vec![],
                phase: oort_agent::Phase::Idle,
                pending_steers: Default::default(),
                compaction_requested: false,
                turn: 0,
                usage: Default::default(),
                loaded_skills: Default::default(),
            })
            .unwrap()
        };
        let a1 = store
            .create_session(
                mk_session("Bot A chat 1", "bot-a"),
                &mk_state("alpha shared keyword"),
            )
            .await
            .unwrap();
        let a2 = store
            .create_session(
                mk_session("Bot A chat 2", "bot-a"),
                &mk_state("alpha second chat"),
            )
            .await
            .unwrap();
        let b1 = store
            .create_session(
                mk_session("Bot B private", "bot-b"),
                &mk_state("alpha shared keyword from bot B"),
            )
            .await
            .unwrap();

        let tool = SearchSessionHistory {
            target: Some(HistoryTarget {
                store: Arc::clone(&store),
                session_id: a2.clone(),
                can_read_all_sessions: false,
            }),
        };

        // 1. Omitting `query` lists only Bot A's own conversations.
        let listed = tool
            .run(json!({}), ToolContext::new("c1", CancellationToken::new()))
            .await
            .unwrap();
        let v: Value = serde_json::from_str(&listed.content).unwrap();
        assert_eq!(v["scope"], "bot");
        let ids: Vec<&str> = v["sessions"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| s["session_id"].as_str().unwrap())
            .collect();
        assert!(
            ids.contains(&a1.as_str()) && ids.contains(&a2.as_str()),
            "{ids:?}"
        );
        assert!(!ids.contains(&b1.as_str()), "{ids:?}");

        // 2. Searching with `scope: "all"` stays within Bot A's conversations.
        let searched = tool
            .run(
                json!({ "query": "shared keyword", "scope": "all" }),
                ToolContext::new("c2", CancellationToken::new()),
            )
            .await
            .unwrap();
        let sv: Value = serde_json::from_str(&searched.content).unwrap();
        assert_eq!(sv["scope"], "bot");
        let hit_ids: Vec<&str> = sv["hits"]
            .as_array()
            .unwrap()
            .iter()
            .map(|h| h["session_id"].as_str().unwrap())
            .collect();
        assert_eq!(hit_ids, vec![a1.as_str()]);

        // 3. With `can_read_all_sessions = true`, all bots' conversations are visible.
        let admin_tool = SearchSessionHistory {
            target: Some(HistoryTarget {
                store,
                session_id: a2,
                can_read_all_sessions: true,
            }),
        };
        let all_listed = admin_tool
            .run(json!({}), ToolContext::new("c3", CancellationToken::new()))
            .await
            .unwrap();
        let av: Value = serde_json::from_str(&all_listed.content).unwrap();
        assert_eq!(av["scope"], "all");
        assert_eq!(av["total_sessions"], 3);
    }
}

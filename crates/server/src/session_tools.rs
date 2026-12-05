//! Tools that belong to a session rather than to a server: `render_widget` (Intelligent UI),
//! `load_skill` (progressive disclosure of skills) and `present_file` (file delivery).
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
pub const PRESENT_FILE: &str = "present_file";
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

pub struct RenderCanvas;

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
        let msg = if valid.patch_count > 0 {
            format!(
                "Updated canvas \"{}\" (id={}, call {call}) with {} patch(es).",
                valid.title, valid.id, valid.patch_count
            )
        } else {
            format!(
                "Displayed canvas \"{}\" (id={}, kind={}, call {call}).",
                valid.title,
                valid.id,
                valid.kind.unwrap_or("html")
            )
        };
        Ok(ToolOutput::ok(msg))
    }
}

// ----- load_skill ----------------------------------------------------------------------------

/// Loads one of the session's skills. The `name` enum is the session's skill set, sorted, so
/// the definition is as stable as the frozen index.
pub struct LoadSkill {
    names: Vec<String>,
    registry: Arc<SkillRegistry>,
}

impl LoadSkill {
    pub fn new(mut names: Vec<String>, registry: Arc<SkillRegistry>) -> Self {
        names.sort();
        names.dedup();
        Self { names, registry }
    }
}

impl Tool for LoadSkill {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition::new(
            LOAD_SKILL,
            "Load the full instructions of a skill listed in <available_skills>. Call it when a skill is relevant before acting.",
            json!({
                "type": "object",
                "properties": { "name": { "type": "string", "enum": self.names } },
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
            .ok_or_else(|| ToolError::InvalidArguments("missing string argument `name`".into()))?;
        if !self.names.iter().any(|n| n == name) {
            return Err(ToolError::InvalidArguments(format!(
                "`{name}` is not one of this session's skills: {}",
                self.names.join(", ")
            )));
        }
        let skill = self
            .registry
            .by_name(name)
            .await
            .map_err(|e| ToolError::Failed(e.to_string()))?
            .ok_or_else(|| ToolError::Failed(format!("skill `{name}` no longer exists")))?;
        Ok(ToolOutput::ok(skill.render_body()))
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

// ----- session history search & replay (#95) -------------------------------------------------

const MAX_REPLAY_MESSAGES: u64 = 20;
const TOOL_PREVIEW_CHARS: usize = 240;
const TOOL_ARGS_PREVIEW_CHARS: usize = 500;

/// Live session context for history search and replay tools.
#[derive(Clone)]
pub struct HistoryTarget {
    pub store: Arc<dyn SessionStore>,
    pub session_id: String,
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
             by keyword or substring across English, Chinese, and Japanese text. Returns matching \
             message sequence numbers (`seq`), roles, compaction status, and plain-text snippets. \
             Follow up with `read_session_messages` to replay exact turns around a hit.",
            json!({
                "type": "object",
                "properties": {
                    "query": {
                        "type": "string",
                        "description": "Keyword or substring to search for."
                    },
                    "scope": {
                        "type": "string",
                        "enum": ["current", "all"],
                        "description": "Search only the current session (default) or across all active non-archived sessions."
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
                        "description": "Maximum number of hits to return (default 10, max 25)."
                    }
                },
                "required": ["query"]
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
            .ok_or_else(|| ToolError::InvalidArguments("missing non-empty string `query`".into()))?
            .to_string();
        let scope = match args.get("scope").and_then(Value::as_str) {
            None | Some("current") => HistorySearchScope::Current,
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

        let target = self
            .target
            .as_ref()
            .ok_or_else(|| ToolError::Failed("no active session store available".into()))?;

        let hits = target
            .store
            .search_session_history(&HistorySearchQuery {
                session_id: target.session_id.clone(),
                query: query.clone(),
                scope,
                before_compaction_only,
                roles,
                limit,
            })
            .await
            .map_err(|e| ToolError::Failed(e.to_string()))?;

        let payload = json!({
            "query": query,
            "scope": match scope {
                HistorySearchScope::Current => "current",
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
    skills: Vec<String>,
    registry: Arc<SkillRegistry>,
    present_file: Option<PresentFile>,
    history: Option<HistoryToolsConfig>,
) -> LocalToolExecutor {
    let mut ex = LocalToolExecutor::new();
    if let Some(tool) = present_file {
        ex = ex.with_tool(Arc::new(tool));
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
        ex = ex.with_tool(Arc::new(RenderCanvas));
    }
    if !skills.is_empty() {
        ex = ex.with_tool(Arc::new(LoadSkill::new(skills, registry)));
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
}

//! Tools that belong to a session rather than to a server: `render_widget` (Intelligent UI),
//! `load_skill` (progressive disclosure of skills) and `present_file` (file delivery).
//!
//! All are read-only and their definitions are deterministic, so they freeze into the
//! session's tool catalog like any other tool. Widget payloads are the tool-call arguments,
//! which already live in the append-only history; skill bodies arrive as tool results.

use std::path::PathBuf;
use std::sync::Arc;

use async_trait::async_trait;
use oort_agent::{LocalTool, LocalToolExecutor, Tool, ToolContext, ToolError, ToolOutput};
use oort_llm::ToolDefinition;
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
    async fn run(&self, args: Value, _ctx: ToolContext) -> Result<ToolOutput, ToolError> {
        let valid = canvas::validate(&args).map_err(ToolError::InvalidArguments)?;
        let msg = if valid.patch_count > 0 {
            format!(
                "Updated canvas \"{}\" (id={}) with {} patch(es).",
                valid.title, valid.id, valid.patch_count
            )
        } else {
            format!(
                "Displayed canvas \"{}\" (id={}, kind={}).",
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

/// The session-scoped tools for a session.
pub fn executor(
    widgets: bool,
    skills: Vec<String>,
    registry: Arc<SkillRegistry>,
    present_file: Option<PresentFile>,
) -> LocalToolExecutor {
    let mut ex = LocalToolExecutor::new();
    if let Some(tool) = present_file {
        ex = ex.with_tool(Arc::new(tool));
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

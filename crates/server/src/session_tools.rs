//! Tools that belong to a session rather than to a server: `render_widget` (Intelligent UI)
//! and `load_skill` (progressive disclosure of skills).
//!
//! Both are read-only and their definitions are deterministic, so they freeze into the
//! session's tool catalog like any other tool. Widget payloads are the tool-call arguments,
//! which already live in the append-only history; skill bodies arrive as tool results.

use std::sync::Arc;

use async_trait::async_trait;
use oort_agent::{LocalTool, LocalToolExecutor, Tool, ToolContext, ToolError, ToolOutput};
use oort_llm::ToolDefinition;
use oort_skills::SkillRegistry;
use serde_json::{Value, json};

use crate::widgets;

pub const RENDER_WIDGET: &str = "render_widget";
pub const LOAD_SKILL: &str = "load_skill";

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
            _ => format!("Displayed {kind} widget {id}."),
        }))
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

/// The session-scoped tools for a session.
pub fn executor(
    widgets: bool,
    skills: Vec<String>,
    registry: Arc<SkillRegistry>,
) -> LocalToolExecutor {
    let mut ex = LocalToolExecutor::new();
    if widgets {
        ex = ex.with_tool(Arc::new(RenderWidget));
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

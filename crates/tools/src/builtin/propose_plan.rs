//! `propose_plan` (#201): a structured plan the user reviews, edits and approves in the chat.
//!
//! Like `ask_user`, the tool never runs: the application's hook turns every call into a question
//! for the user, and the review becomes the tool result.

use std::collections::BTreeSet;

use async_trait::async_trait;
use oort_agent::{LocalTool, ToolContext, ToolError, ToolOutput};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::tool_def;

/// One step of a proposed plan. Lists left out by the model are empty.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProposedStep {
    pub id: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<String>,
    /// The command or check that proves the step.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verification: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub optional: bool,
}

/// The arguments of `propose_plan`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProposedPlan {
    pub title: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub summary: String,
    pub steps: Vec<ProposedStep>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub risks_and_assumptions: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub out_of_scope: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub verification_commands: Vec<String>,
}

impl ProposedPlan {
    /// The plan in `propose_plan` arguments; the message tells the model what to fix.
    pub fn parse(args: &Value) -> Result<Self, ToolError> {
        let plan: Self = serde_json::from_value(args.clone())
            .map_err(|e| ToolError::InvalidArguments(format!("propose_plan: {e}")))?;
        plan.check()?;
        Ok(plan)
    }

    /// Every step needs a title and an id of its own (notes and skips refer to it).
    pub fn check(&self) -> Result<(), ToolError> {
        let invalid = |m: String| Err(ToolError::InvalidArguments(m));
        if self.steps.is_empty() {
            return invalid("steps must not be empty".into());
        }
        let mut ids = BTreeSet::new();
        for s in &self.steps {
            if s.id.trim().is_empty() || s.title.trim().is_empty() {
                return invalid("every step needs an `id` and a `title`".into());
            }
            if !ids.insert(s.id.as_str()) {
                return invalid(format!("step id `{}` is used twice", s.id));
            }
        }
        Ok(())
    }
}

pub struct ProposePlan;

tool_def!(ProposePlan, super::PROPOSE_PLAN, true,
"Propose an implementation plan and wait for the user's review (the review becomes this tool's result). Use it in Plan Mode once you have explored enough, or in Act Mode before a large, risky or ambiguous change. \
The user may edit, reorder, skip or annotate steps: on `approved`, carry out exactly the returned plan and track it with `update_plan` using the same step ids; on `revision_requested`, explore further if needed and call `propose_plan` again with a revised plan (keep the ids of unchanged steps). \
`update_plan` only reports progress; for small, clear tasks use it alone and do not ask for a review.",
{
    "type": "object",
    "properties": {
        "title": { "type": "string", "description": "Short name of the change" },
        "summary": { "type": "string", "description": "The approach in a few sentences, and why" },
        "steps": {
            "type": "array",
            "description": "Concrete steps in order of execution",
            "items": {
                "type": "object",
                "properties": {
                    "id": { "type": "string", "description": "Stable id, e.g. `step_1`" },
                    "title": { "type": "string" },
                    "description": { "type": "string", "description": "What changes, and how" },
                    "files": { "type": "array", "items": { "type": "string" }, "description": "Workspace paths this step creates or edits" },
                    "verification": { "type": "string", "description": "Command or check that proves this step" },
                    "optional": { "type": "boolean" }
                },
                "required": ["id", "title", "description"]
            }
        },
        "risks_and_assumptions": { "type": "array", "items": { "type": "string" } },
        "out_of_scope": { "type": "array", "items": { "type": "string" } },
        "verification_commands": { "type": "array", "items": { "type": "string" }, "description": "Commands that verify the whole change" }
    },
    "required": ["title", "summary", "steps"]
});

#[async_trait]
impl LocalTool for ProposePlan {
    async fn run(&self, _args: Value, _ctx: ToolContext) -> Result<ToolOutput, ToolError> {
        Err(ToolError::Failed(
            "propose_plan must be reviewed by the user".into(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn plans_need_steps_with_unique_ids() {
        let ok = ProposedPlan::parse(&json!({
            "title": "T", "summary": "S",
            "steps": [{"id": "a", "title": "A", "description": "d"}, {"id": "b", "title": "B", "files": ["x.rs"]}]
        }))
        .unwrap();
        assert_eq!(ok.steps[1].files, ["x.rs"]);
        // What is stored keeps the same bytes whatever the model left out.
        assert_eq!(
            serde_json::to_string(&ok.steps[0]).unwrap(),
            r#"{"id":"a","title":"A","description":"d"}"#
        );
        for bad in [
            json!({"title": "T", "steps": []}),
            json!({"title": "T", "steps": [{"id": "a", "title": ""}]}),
            json!({"title": "T", "steps": [{"id": "a", "title": "A"}, {"id": "a", "title": "B"}]}),
            json!({"text": "propose_plan"}),
        ] {
            assert!(ProposedPlan::parse(&bad).is_err(), "{bad}");
        }
    }
}

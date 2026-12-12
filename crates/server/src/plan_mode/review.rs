//! Reviews of `propose_plan` calls: versions, and the tool result each decision becomes.

use std::collections::{BTreeMap, BTreeSet};

use oort_agent::{ApprovalPolicyKind, PlanStatus, PlanStep};
use oort_llm::{ContentPart, Message, ToolCall, ToolResult};
use oort_tools::{PROPOSE_PLAN, ProposedPlan, ProposedStep};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::api::ApiError;

/// Largest review (edited plan, notes) that may enter the conversation.
const MAX_REVIEW_BYTES: usize = 64 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlanDecision {
    Approve,
    Revise,
    Cancel,
}

/// `POST /api/sessions/{id}/plan-review/{call_id}/resolve`. Fields left out keep the plan as it
/// was proposed.
#[derive(Debug, Clone, Deserialize)]
pub struct ResolvePlanRequest {
    pub decision: PlanDecision,
    /// The steps as the user left them: reordered, edited, added or removed.
    #[serde(default)]
    pub steps: Option<Vec<ProposedStep>>,
    /// Notes by step id.
    #[serde(default)]
    pub step_notes: BTreeMap<String, String>,
    #[serde(default)]
    pub skipped_step_ids: BTreeSet<String>,
    #[serde(default)]
    pub verification_commands: Option<Vec<String>>,
    #[serde(default, alias = "note")]
    pub overall_note: Option<String>,
    /// Approval policy of the execution.
    #[serde(default)]
    pub approval_policy: Option<ApprovalPolicyKind>,
    /// Carry the plan out in a new Git worktree.
    #[serde(default)]
    pub create_worktree: bool,
    /// Start a new epoch from the approved plan, without the exploration before it.
    #[serde(default)]
    pub clear_context: bool,
}

/// Where a `propose_plan` call stands in its chain of revisions.
#[derive(Debug, Clone, Serialize)]
pub struct PlanReview {
    /// 1 for a first proposal, then one more per requested revision.
    pub version: usize,
    /// The version the user sent back, and what they said about it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub previous: Option<PreviousPlan>,
}

#[derive(Debug, Clone, Serialize)]
pub struct PreviousPlan {
    pub call_id: String,
    pub plan: Value,
    pub review: Value,
}

fn verdict(r: &ToolResult) -> Option<Value> {
    if r.name.as_deref() != Some(PROPOSE_PLAN) || r.is_error {
        return None;
    }
    serde_json::from_str::<Value>(&r.content).ok()
}

fn status(v: &Value) -> Option<&str> {
    v.get("status").and_then(Value::as_str)
}

/// The review in a `propose_plan` result, if it approved the plan.
pub(super) fn approved(r: &ToolResult) -> Option<Value> {
    verdict(r).filter(|v| status(v) == Some("approved"))
}

/// The steps an approved plan starts the progress tracker with.
pub fn approved_steps(r: &ToolResult) -> Option<Vec<PlanStep>> {
    let review = approved(r)?;
    let steps = review.pointer("/plan/steps")?.as_array()?;
    let text = |s: &Value, k: &str| s.get(k).and_then(Value::as_str).map(str::to_string);
    Some(
        steps
            .iter()
            .filter_map(|s| {
                Some(PlanStep {
                    id: text(s, "id")?,
                    title: text(s, "title")?,
                    status: match text(s, "status").as_deref() {
                        Some("skipped") => PlanStatus::Skipped,
                        _ => PlanStatus::Pending,
                    },
                })
            })
            .collect(),
    )
}

/// The version of the `propose_plan` call `call_id`, from the reviews before it.
pub fn review(messages: &[Message], call_id: &str) -> PlanReview {
    let mut version = 0;
    let mut previous: Option<PreviousPlan> = None;
    let mut open: Option<&ToolCall> = None;
    for part in messages.iter().flat_map(|m| &m.content) {
        match part {
            ContentPart::ToolCall(c) if c.name == PROPOSE_PLAN => {
                // A call that never reached the user (bad arguments) is no version.
                if ProposedPlan::parse(&c.arguments).is_err() {
                    continue;
                }
                version += 1;
                open = Some(c);
                if c.id == call_id {
                    break;
                }
            }
            ContentPart::ToolResult(r) if open.is_some_and(|c| c.id == r.tool_call_id) => {
                let call = open.take().expect("checked");
                match verdict(r).filter(|v| status(v) == Some("revision_requested")) {
                    Some(review) => {
                        previous = Some(PreviousPlan {
                            call_id: call.id.clone(),
                            plan: call.arguments.clone(),
                            review,
                        });
                    }
                    None => {
                        version = 0;
                        previous = None;
                    }
                }
            }
            _ => {}
        }
    }
    PlanReview {
        version: version.max(1),
        previous,
    }
}

/// The plan as the user left it, with skips and notes, and whether they changed anything.
pub fn proposed_plan(call: &ToolCall, req: &ResolvePlanRequest) -> Result<(Value, bool), ApiError> {
    let bad = |e: oort_agent::ToolError| ApiError::BadRequest(e.to_string());
    let proposed = ProposedPlan::parse(&call.arguments).map_err(bad)?;
    let clean = |s: &str| Some(s.trim().to_string()).filter(|s| !s.is_empty());
    let mut plan = proposed.clone();
    if let Some(steps) = &req.steps {
        plan.steps = steps
            .iter()
            .map(|s| ProposedStep {
                id: s.id.trim().to_string(),
                title: s.title.trim().to_string(),
                description: s.description.trim().to_string(),
                files: s.files.iter().filter_map(|f| clean(f)).collect(),
                verification: s.verification.as_deref().and_then(clean),
                optional: s.optional,
            })
            .collect();
        plan.check().map_err(bad)?;
    }
    if let Some(commands) = &req.verification_commands {
        plan.verification_commands = commands.iter().filter_map(|c| clean(c)).collect();
    }
    let known: BTreeSet<&str> = plan.steps.iter().map(|s| s.id.as_str()).collect();
    if let Some(id) = req
        .step_notes
        .keys()
        .chain(&req.skipped_step_ids)
        .find(|id| !known.contains(id.as_str()))
    {
        return Err(ApiError::BadRequest(format!("the plan has no step `{id}`")));
    }
    let notes: BTreeMap<&str, String> = req
        .step_notes
        .iter()
        .filter_map(|(id, n)| Some((id.as_str(), clean(n)?)))
        .collect();
    let edited = plan != proposed || !notes.is_empty() || !req.skipped_step_ids.is_empty();
    let mut value = serde_json::to_value(&plan).map_err(|e| ApiError::Internal(e.to_string()))?;
    for (step, v) in plan
        .steps
        .iter()
        .zip(value["steps"].as_array_mut().into_iter().flatten())
    {
        let skipped = req.skipped_step_ids.contains(&step.id);
        v["status"] = json!(if skipped { "skipped" } else { "pending" });
        if let Some(note) = notes.get(step.id.as_str()) {
            v["user_note"] = json!(note);
        }
    }
    Ok((value, edited))
}

/// The tool result that tells the model what the user decided. `workspace`: where an approved
/// plan is carried out, when that changed.
pub(crate) fn result(
    call: &ToolCall,
    req: &ResolvePlanRequest,
    version: usize,
    workspace: Option<String>,
) -> Result<String, ApiError> {
    let (plan, edited) = proposed_plan(call, req)?;
    let (status, message) = match req.decision {
        PlanDecision::Approve => (
            "approved",
            if edited {
                "The user approved the plan with changes: `plan` below is the final version and \
                 replaces your draft. You are in Act Mode now. Carry out its steps in order, \
                 follow every `user_note`, leave out the steps marked `skipped`, and track \
                 progress with update_plan using the same step ids."
            } else {
                "The user approved the plan. You are in Act Mode now. Carry out its steps in \
                 order and track progress with update_plan using the same step ids."
            },
        ),
        PlanDecision::Revise => (
            "revision_requested",
            "The user wants changes before anything is edited. Stay read-only, address the notes \
             (look into the code again where they need it), then call propose_plan with the full \
             revised plan. Keep the ids of steps you do not change; drop the steps marked \
             `skipped` unless a note says otherwise.",
        ),
        PlanDecision::Cancel => {
            return Ok(json!({
                "status": "cancelled",
                "version": version,
                "message": "The user cancelled this plan. Do not carry it out; wait for their next message.",
            })
            .to_string());
        }
    };
    let mut out = json!({ "status": status, "version": version, "message": message });
    if let Some(note) = req
        .overall_note
        .as_deref()
        .map(str::trim)
        .filter(|n| !n.is_empty())
    {
        out["user_note"] = json!(note);
    }
    if let Some(w) = workspace {
        out["workspace"] = json!(w);
    }
    out["plan"] = plan;
    let text = out.to_string();
    if text.len() > MAX_REVIEW_BYTES {
        return Err(ApiError::BadRequest(
            "the plan and its notes are too long".into(),
        ));
    }
    Ok(text)
}

/// The result of a plan another session carries out (#200).
pub fn dismissed(version: usize, target: &str) -> String {
    json!({
        "status": "handed_off",
        "version": version,
        "message": format!(
            "The user handed this plan off to {target}, which carries it out. Do not implement it \
             here; wait for the result."
        ),
    })
    .to_string()
}

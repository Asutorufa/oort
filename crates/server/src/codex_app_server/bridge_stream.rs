//! Streaming notifications (text, thinking, tool output) translated the same way for the agent's
//! own thread and for its subagents' threads (#181).

use std::sync::Mutex;

use oort_codex_app_server::protocol::{CodexNotification, PlanStepItem};
use serde_json::json;

use super::bridge_items::translate_auto_approval_review;
use super::driver::TurnSync;
use crate::external_agent::events::{
    ExternalPlanEntry, ExternalPlanStatus, ExternalToolCallUpdate, ExternalToolContent,
    ExternalUpdate,
};

fn translate_plan(entries: Vec<PlanStepItem>) -> Vec<ExternalPlanEntry> {
    entries
        .into_iter()
        .map(|e| {
            let status = match e.status.as_str() {
                "completed" => ExternalPlanStatus::Completed,
                "inProgress" | "in_progress" => ExternalPlanStatus::InProgress,
                _ => ExternalPlanStatus::Pending,
            };
            ExternalPlanEntry {
                content: e.step,
                status,
            }
        })
        .collect()
}

fn terminal_delta(item_id: String, data: String) -> ExternalUpdate {
    let mut meta = serde_json::Map::new();
    meta.insert(
        "terminal_output_delta".into(),
        json!({ "terminal_id": item_id, "data": data }),
    );
    ExternalUpdate::ToolCallUpdate(ExternalToolCallUpdate {
        id: item_id,
        meta: Some(meta),
        ..Default::default()
    })
}

/// Output accumulated per item (`fileChange` and MCP progress arrive as pieces).
fn buffered(sync: &Mutex<TurnSync>, item_id: &str, piece: &str, newline: bool) -> String {
    let mut s = sync.lock().unwrap_or_else(|e| e.into_inner());
    let entry = s.tool_output_buf.entry(item_id.to_string()).or_default();
    if newline && !entry.is_empty() && !entry.ends_with('\n') {
        entry.push('\n');
    }
    entry.push_str(piece);
    entry.clone()
}

/// The update a streaming notification makes, `Ok(None)` when it makes none, or the
/// notification back when it is not a streaming one.
pub(super) fn stream_update(
    notif: CodexNotification,
    sync: &Mutex<TurnSync>,
) -> Result<Option<ExternalUpdate>, Box<CodexNotification>> {
    Ok(match notif {
        CodexNotification::AgentMessageDelta { delta, .. }
        | CodexNotification::PlanDelta { delta, .. } => Some(ExternalUpdate::AgentTextDelta(delta)),
        CodexNotification::ReasoningSummaryTextDelta { delta, .. }
        | CodexNotification::ReasoningTextDelta { delta, .. } => {
            Some(ExternalUpdate::AgentThoughtDelta(delta))
        }
        CodexNotification::CommandExecutionOutputDelta { item_id, delta, .. } => {
            (!delta.is_empty()).then(|| terminal_delta(item_id, delta))
        }
        CodexNotification::TerminalInteraction { item_id, stdin, .. } => {
            (!stdin.is_empty()).then(|| terminal_delta(item_id, stdin))
        }
        CodexNotification::FileChangeOutputDelta { item_id, delta, .. } => {
            let merged = buffered(sync, &item_id, &delta, false);
            Some(ExternalUpdate::ToolCallUpdate(ExternalToolCallUpdate {
                id: item_id,
                content: Some(vec![ExternalToolContent::Text(merged)]),
                ..Default::default()
            }))
        }
        CodexNotification::McpToolCallProgress {
            item_id, message, ..
        } => {
            let merged = buffered(sync, &item_id, &message, true);
            Some(ExternalUpdate::ToolCallUpdate(ExternalToolCallUpdate {
                id: item_id,
                content: Some(vec![ExternalToolContent::Text(merged)]),
                ..Default::default()
            }))
        }
        CodexNotification::AutoApprovalReviewStarted {
            review_id,
            target_item_id,
            review,
            action,
            ..
        } => Some(translate_auto_approval_review(
            review_id,
            target_item_id,
            None,
            review,
            action,
            false,
        )),
        CodexNotification::AutoApprovalReviewCompleted {
            review_id,
            target_item_id,
            decision_source,
            review,
            action,
            ..
        } => Some(translate_auto_approval_review(
            review_id,
            target_item_id,
            decision_source,
            review,
            action,
            true,
        )),
        CodexNotification::TurnPlanUpdated { plan, .. } => {
            Some(ExternalUpdate::Plan(translate_plan(plan)))
        }
        // Per-file diffs are already emitted via `item/completed` `fileChange`.
        CodexNotification::TurnDiffUpdated { .. } => None,
        other => return Err(Box::new(other)),
    })
}

/// The thread a notification is about, if it names one.
pub(super) fn thread_of(notif: &CodexNotification) -> Option<&str> {
    match notif {
        CodexNotification::ThreadStarted { thread } => Some(thread.id.as_str()),
        CodexNotification::ThreadNameUpdated { thread_id, .. }
        | CodexNotification::ThreadGoalUpdated { thread_id, .. }
        | CodexNotification::ThreadGoalCleared { thread_id } => Some(thread_id.as_str()),
        CodexNotification::ThreadTokenUsageUpdated { thread_id, .. }
        | CodexNotification::TurnStarted { thread_id, .. }
        | CodexNotification::TurnCompleted { thread_id, .. }
        | CodexNotification::TurnDiffUpdated { thread_id, .. }
        | CodexNotification::TurnPlanUpdated { thread_id, .. }
        | CodexNotification::ItemStarted { thread_id, .. }
        | CodexNotification::ItemCompleted { thread_id, .. }
        | CodexNotification::AgentMessageDelta { thread_id, .. }
        | CodexNotification::PlanDelta { thread_id, .. }
        | CodexNotification::ReasoningSummaryTextDelta { thread_id, .. }
        | CodexNotification::ReasoningTextDelta { thread_id, .. }
        | CodexNotification::CommandExecutionOutputDelta { thread_id, .. }
        | CodexNotification::FileChangeOutputDelta { thread_id, .. }
        | CodexNotification::McpToolCallProgress { thread_id, .. }
        | CodexNotification::TerminalInteraction { thread_id, .. }
        | CodexNotification::AutoApprovalReviewStarted { thread_id, .. }
        | CodexNotification::AutoApprovalReviewCompleted { thread_id, .. }
        | CodexNotification::ThreadCompacted { thread_id, .. }
        | CodexNotification::ServerRequestResolved { thread_id, .. }
        | CodexNotification::Warning { thread_id, .. }
        | CodexNotification::ModelRerouted { thread_id, .. }
        | CodexNotification::Error { thread_id, .. }
        | CodexNotification::McpServerStartupStatus { thread_id, .. }
        | CodexNotification::HookCompleted { thread_id, .. } => thread_id.as_deref(),
        CodexNotification::AccountRateLimitsUpdated { .. }
        | CodexNotification::SkillsChanged
        | CodexNotification::Ignored { .. }
        | CodexNotification::Unknown { .. } => None,
    }
}

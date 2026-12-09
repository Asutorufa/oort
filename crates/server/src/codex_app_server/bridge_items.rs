//! Translation of `codex app-server` [`ThreadItem`] payloads into [`ExternalUpdate`] events.

use std::path::PathBuf;

use oort_codex_app_server::protocol::ThreadItem;
use serde_json::{Value, json};

use crate::external_agent::events::{
    ExternalToolCallUpdate, ExternalToolContent, ExternalToolKind, ExternalToolLocation,
    ExternalToolStatus, ExternalUpdate,
};

fn map_item_status(status: &str) -> ExternalToolStatus {
    match status {
        "completed" => ExternalToolStatus::Completed,
        "failed" | "declined" | "error" => ExternalToolStatus::Failed,
        "pending" => ExternalToolStatus::Pending,
        _ => ExternalToolStatus::InProgress,
    }
}

pub(crate) fn translate_item(item: ThreadItem, completed: bool) -> Option<ExternalUpdate> {
    let wrap = |u: ExternalToolCallUpdate| {
        if completed {
            ExternalUpdate::ToolCallUpdate(u)
        } else {
            ExternalUpdate::ToolCall(u)
        }
    };
    match item {
        ThreadItem::CommandExecution {
            id,
            command,
            cwd,
            status,
            aggregated_output,
            exit_code,
            duration_ms,
            ..
        } => {
            let content = aggregated_output
                .filter(|s| !s.is_empty())
                .map(|s| vec![ExternalToolContent::Text(s)]);
            Some(wrap(ExternalToolCallUpdate {
                id,
                title: Some(if command.is_empty() {
                    "Run command".into()
                } else {
                    command.clone()
                }),
                name: Some("command_execution".into()),
                kind: Some(ExternalToolKind::Execute),
                status: Some(map_item_status(&status)),
                content,
                locations: None,
                raw_input: Some(json!({ "command": command, "cwd": cwd })),
                raw_output: if completed {
                    Some(json!({ "exitCode": exit_code, "durationMs": duration_ms }))
                } else {
                    None
                },
                meta: None,
            }))
        }
        ThreadItem::FileChange {
            id,
            changes,
            status,
            ..
        } => {
            let paths: Vec<String> = changes.iter().map(|c| c.path.clone()).collect();
            let title = if paths.is_empty() {
                "Edit files".into()
            } else {
                format!("Edit {}", paths.join(", "))
            };
            let locations: Vec<ExternalToolLocation> =
                paths.iter().map(ExternalToolLocation::new).collect();
            let content: Vec<ExternalToolContent> = changes
                .iter()
                .filter_map(|c| {
                    c.diff.as_ref().map(|d| ExternalToolContent::Diff {
                        path: PathBuf::from(&c.path),
                        old_text: None,
                        new_text: d.clone(),
                    })
                })
                .collect();
            Some(wrap(ExternalToolCallUpdate {
                id,
                title: Some(title),
                name: Some("file_change".into()),
                kind: Some(ExternalToolKind::Edit),
                status: Some(map_item_status(&status)),
                content: (!content.is_empty()).then_some(content),
                locations: (!locations.is_empty()).then_some(locations),
                raw_input: Some(json!({ "paths": paths })),
                raw_output: None,
                meta: None,
            }))
        }
        ThreadItem::McpToolCall {
            id,
            server,
            tool,
            status,
            arguments,
            result,
            error,
            ..
        } => {
            // Strip Oort's own internal MCP server prefix so `render_widget` / `render_canvas`
            // / `memory_*` match Oort's existing internal bridge hooks seamlessly.
            let display_name = if server == crate::acp::bridge::SERVER_NAME || server.is_empty() {
                tool.clone()
            } else {
                format!("{server}:{tool}")
            };
            let raw_output = error.or(result);
            Some(wrap(ExternalToolCallUpdate {
                id,
                title: Some(display_name.clone()),
                name: Some(display_name),
                kind: Some(ExternalToolKind::Other),
                status: Some(map_item_status(&status)),
                content: None,
                locations: None,
                raw_input: Some(arguments),
                raw_output,
                meta: None,
            }))
        }
        ThreadItem::CollabToolCall {
            id,
            tool,
            status,
            sender_thread_id,
            receiver_thread_id,
            receiver_thread_ids,
            new_thread_id,
            prompt,
            model,
            reasoning_effort,
            agent_status,
            ..
        } => {
            let title = format!("Subagent: {tool}");
            let mut content_parts = Vec::new();
            if let Some(p) = prompt.as_ref().filter(|p| !p.is_empty()) {
                content_parts.push(ExternalToolContent::Text(p.clone()));
            }
            if completed && let Some(states) = agent_status.as_ref().and_then(Value::as_object) {
                for (tid, st) in states {
                    let st_status = st.get("status").and_then(Value::as_str).unwrap_or("");
                    let st_msg = st.get("message").and_then(Value::as_str).unwrap_or("");
                    if !st_msg.is_empty() {
                        content_parts.push(ExternalToolContent::Text(format!(
                            "[{tid} · {st_status}]\n{st_msg}"
                        )));
                    }
                }
            }
            Some(wrap(ExternalToolCallUpdate {
                id,
                title: Some(title),
                name: Some(format!("codex_subagent:{tool}")),
                kind: Some(ExternalToolKind::Other),
                status: Some(map_item_status(&status)),
                content: (!content_parts.is_empty()).then_some(content_parts),
                locations: None,
                raw_input: Some(json!({
                    "tool": tool,
                    "prompt": prompt,
                    "model": model,
                    "reasoningEffort": reasoning_effort,
                    "senderThreadId": sender_thread_id,
                    "receiverThreadId": receiver_thread_id,
                    "receiverThreadIds": receiver_thread_ids,
                    "newThreadId": new_thread_id,
                })),
                raw_output: agent_status,
                meta: None,
            }))
        }
        ThreadItem::SubAgentActivity {
            id,
            agent_path,
            agent_thread_id,
            kind,
            model,
            reasoning_effort,
            ..
        } => {
            let status = match kind.as_str() {
                "completed" => ExternalToolStatus::Completed,
                "interrupted" => ExternalToolStatus::Failed,
                _ => ExternalToolStatus::InProgress,
            };
            Some(wrap(ExternalToolCallUpdate {
                id,
                title: Some(format!("Subagent ({kind}): {agent_path}")),
                name: Some("codex_subagent:activity".into()),
                kind: Some(ExternalToolKind::Other),
                status: Some(status),
                content: (!agent_path.is_empty())
                    .then(|| vec![ExternalToolContent::Text(format!("{kind}: {agent_path}"))]),
                locations: None,
                raw_input: Some(json!({
                    "tool": kind,
                    "prompt": agent_path,
                    "model": model,
                    "reasoningEffort": reasoning_effort,
                    "agentThreadId": agent_thread_id,
                })),
                raw_output: None,
                meta: None,
            }))
        }
        ThreadItem::DynamicToolCall {
            id,
            tool,
            namespace,
            status,
            arguments,
            content_items,
            ..
        } => {
            let display = match namespace.as_deref() {
                Some(ns) if !ns.is_empty() => format!("{ns}:{tool}"),
                _ => tool,
            };
            Some(wrap(ExternalToolCallUpdate {
                id,
                title: Some(display.clone()),
                name: Some(display),
                kind: Some(ExternalToolKind::Other),
                status: Some(map_item_status(&status)),
                content: None,
                locations: None,
                raw_input: Some(arguments),
                raw_output: content_items,
                meta: None,
            }))
        }
        ThreadItem::ImageGeneration {
            id,
            status,
            revised_prompt,
            saved_path,
            failure,
            ..
        } => Some(wrap(ExternalToolCallUpdate {
            id,
            title: Some(
                revised_prompt
                    .clone()
                    .unwrap_or_else(|| "Generate image".into()),
            ),
            name: Some("image_generation".into()),
            kind: Some(ExternalToolKind::Other),
            status: Some(map_item_status(&status)),
            content: revised_prompt
                .as_ref()
                .map(|p| vec![ExternalToolContent::Text(p.clone())]),
            locations: saved_path
                .as_ref()
                .map(|p| vec![ExternalToolLocation::new(p)]),
            raw_input: Some(json!({ "revisedPrompt": revised_prompt })),
            raw_output: failure,
            meta: None,
        })),
        ThreadItem::EnteredReviewMode { id, review } => Some(wrap(ExternalToolCallUpdate {
            id,
            title: Some(if review.is_empty() {
                "Code review".into()
            } else {
                review.clone()
            }),
            name: Some("review_mode".into()),
            kind: Some(ExternalToolKind::Other),
            status: Some(if completed {
                ExternalToolStatus::Completed
            } else {
                ExternalToolStatus::InProgress
            }),
            content: (!review.is_empty()).then(|| vec![ExternalToolContent::Text(review)]),
            locations: None,
            raw_input: None,
            raw_output: None,
            meta: None,
        })),
        ThreadItem::WebSearch {
            id, query, action, ..
        } => Some(wrap(ExternalToolCallUpdate {
            id,
            title: Some(query.clone().unwrap_or_else(|| "Web search".into())),
            name: Some("web_search".into()),
            kind: Some(ExternalToolKind::Search),
            status: Some(if completed {
                ExternalToolStatus::Completed
            } else {
                ExternalToolStatus::InProgress
            }),
            content: None,
            locations: None,
            raw_input: Some(json!({ "query": query })),
            raw_output: action,
            meta: None,
        })),
        ThreadItem::ImageView { id, path } => Some(wrap(ExternalToolCallUpdate {
            id,
            title: Some(
                path.as_deref()
                    .map(|p| format!("View {p}"))
                    .unwrap_or_else(|| "View image".into()),
            ),
            name: Some("image_view".into()),
            kind: Some(ExternalToolKind::Read),
            status: Some(if completed {
                ExternalToolStatus::Completed
            } else {
                ExternalToolStatus::InProgress
            }),
            content: None,
            locations: path.as_ref().map(|p| vec![ExternalToolLocation::new(p)]),
            raw_input: Some(json!({ "path": path })),
            raw_output: None,
            meta: None,
        })),
        ThreadItem::ExitedReviewMode { review, .. } if completed && !review.trim().is_empty() => {
            Some(ExternalUpdate::AgentTextDelta(review))
        }
        ThreadItem::AgentMessage { .. }
        | ThreadItem::ExitedReviewMode { .. }
        | ThreadItem::UserMessage { .. }
        | ThreadItem::Plan { .. }
        | ThreadItem::Reasoning { .. }
        | ThreadItem::ContextCompaction { .. } => None,
        ThreadItem::Unknown(raw) => {
            tracing::debug!(item = %raw, "ignoring unknown codex app-server item type");
            None
        }
    }
}

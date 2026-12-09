//! Event bridge translating `codex app-server` notifications and server requests into
//! [`ExternalEvent`]s (#176).

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use oort_codex_app_server::CodexEvent;
use oort_codex_app_server::protocol::{
    CodexNotification, CodexServerRequest, PlanStepItem, RateLimitWindow, RateLimitsSnapshot,
    ThreadGoal, ThreadItem, ThreadTokenUsagePayload, TokenUsageBreakdown,
};
use oort_storage::pricing::TokenCounts;
use serde_json::{Value, json};
use tokio::sync::mpsc;

use super::driver::TurnSync;
use crate::external_agent::driver::{
    ExternalStopReason, ExternalTurnOutcome, ExternalTurnUsage, GoalSnapshot, GoalStatus,
};
use crate::external_agent::events::{
    ExternalCredits, ExternalElicitationAction, ExternalElicitationMode,
    ExternalElicitationRequest, ExternalEvent, ExternalPermissionKind, ExternalPermissionOption,
    ExternalPermissionOutcome, ExternalPermissionRequest, ExternalPlanEntry, ExternalPlanStatus,
    ExternalRateLimitWindow, ExternalRateLimits, ExternalSessionInfoUpdate, ExternalToolCallUpdate,
    ExternalToolContent, ExternalToolKind, ExternalToolLocation, ExternalToolStatus,
    ExternalUpdate, ExternalUsageUpdate,
};

pub(crate) fn goal_snapshot_from_codex(g: &ThreadGoal) -> GoalSnapshot {
    let status = match g.status.as_str() {
        "active" => GoalStatus::Active,
        "paused" => GoalStatus::Paused,
        "completed" => GoalStatus::Completed,
        "cancelled" | "canceled" => GoalStatus::Cancelled,
        _ => GoalStatus::Other,
    };
    let progress = match (g.tokens_used, g.token_budget, g.time_used_seconds) {
        (Some(used), Some(budget), Some(secs)) if budget > 0 => {
            Some(format!("{used}/{budget} tokens · {secs}s"))
        }
        (Some(used), Some(budget), None) if budget > 0 => Some(format!("{used}/{budget} tokens")),
        (Some(used), None, Some(secs)) => Some(format!("{used} tokens · {secs}s")),
        (Some(used), None, None) => Some(format!("{used} tokens")),
        (None, _, Some(secs)) => Some(format!("{secs}s")),
        _ => None,
    };
    GoalSnapshot {
        objective: g.objective.clone(),
        status,
        progress,
        meta: serde_json::to_value(g).ok(),
    }
}

/// Codex's merged rate limits in Oort's backend-neutral shape.
pub(crate) fn rate_limits_from_codex(r: &RateLimitsSnapshot) -> ExternalRateLimits {
    let window = |w: &Option<RateLimitWindow>| {
        let w = w.as_ref()?;
        Some(ExternalRateLimitWindow {
            used_percent: w.used_percent?,
            window_minutes: w.window_duration_mins,
            resets_at: w.resets_at,
        })
    };
    ExternalRateLimits {
        primary: window(&r.primary),
        secondary: window(&r.secondary),
        credits: r.credits.as_ref().map(|c| ExternalCredits {
            has_credits: c.has_credits,
            unlimited: c.unlimited,
            balance: c.balance.clone(),
        }),
        plan_type: r.plan_type.clone(),
        limit_name: r.limit_name.clone(),
        reached: r.rate_limit_reached_type.clone(),
    }
}

fn map_item_status(status: &str) -> ExternalToolStatus {
    match status {
        "completed" => ExternalToolStatus::Completed,
        "failed" | "declined" | "error" => ExternalToolStatus::Failed,
        "pending" => ExternalToolStatus::Pending,
        _ => ExternalToolStatus::InProgress,
    }
}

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

/// Context-window gauge for the UI: the latest request's size, not the thread's running total
/// (which grows past the window over a long thread).
fn translate_usage(u: &ThreadTokenUsagePayload) -> ExternalUsageUpdate {
    let used = u
        .last
        .as_ref()
        .or(u.total.as_ref())
        .map_or(0, |t| t.total_tokens);
    let size = u.model_context_window.unwrap_or(0);
    ExternalUsageUpdate {
        raw_json: json!({ "used": used, "size": size }),
        cost_usd: None,
    }
}

fn sub(a: &TokenUsageBreakdown, b: &TokenUsageBreakdown) -> TokenUsageBreakdown {
    TokenUsageBreakdown {
        total_tokens: a.total_tokens.saturating_sub(b.total_tokens),
        input_tokens: a.input_tokens.saturating_sub(b.input_tokens),
        cached_input_tokens: a.cached_input_tokens.saturating_sub(b.cached_input_tokens),
        output_tokens: a.output_tokens.saturating_sub(b.output_tokens),
        reasoning_output_tokens: a
            .reasoning_output_tokens
            .saturating_sub(b.reasoning_output_tokens),
    }
}

/// Normalizes Codex's OpenAI-style counts (input includes cached input, output includes
/// reasoning) into Oort's disjoint [`TokenCounts`].
fn token_counts(t: &TokenUsageBreakdown) -> TokenCounts {
    let cached = t.cached_input_tokens.min(t.input_tokens);
    let thinking = t.reasoning_output_tokens.min(t.output_tokens);
    TokenCounts {
        input: t.input_tokens - cached,
        cached_input: cached,
        output: t.output_tokens - thinking,
        thinking,
        ..Default::default()
    }
}

/// Usage of the whole current turn. `last` only covers the latest model request and a turn makes
/// several, so the turn's share is the thread total minus the total when the turn began.
fn turn_usage(s: &mut TurnSync, u: &ThreadTokenUsagePayload) -> Option<ExternalTurnUsage> {
    let tokens = match &u.total {
        Some(total) => {
            // First report after (re)connecting: what came before this request is the baseline.
            let baseline = s.turn_baseline.get_or_insert_with(|| match &u.last {
                Some(last) => sub(total, last),
                None => TokenUsageBreakdown::default(),
            });
            let turn = sub(total, baseline);
            s.last_total = Some(total.clone());
            token_counts(&turn)
        }
        None => token_counts(u.last.as_ref()?),
    };
    Some(ExternalTurnUsage {
        tokens,
        reported_cost_usd: None,
    })
}

fn translate_item(item: ThreadItem, completed: bool) -> Option<ExternalUpdate> {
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
            receiver_thread_id,
            new_thread_id,
            prompt,
            agent_status,
            ..
        } => {
            let title = format!("Subagent: {tool}");
            Some(wrap(ExternalToolCallUpdate {
                id,
                title: Some(title),
                name: Some(format!("codex_subagent:{tool}")),
                kind: Some(ExternalToolKind::Other),
                status: Some(map_item_status(&status)),
                content: prompt
                    .as_ref()
                    .filter(|p| !p.is_empty())
                    .map(|p| vec![ExternalToolContent::Text(p.clone())]),
                locations: None,
                raw_input: Some(json!({
                    "tool": tool,
                    "prompt": prompt,
                    "receiverThreadId": receiver_thread_id,
                    "newThreadId": new_thread_id,
                })),
                raw_output: agent_status,
                meta: None,
            }))
        }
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

fn standard_approval_options() -> Vec<ExternalPermissionOption> {
    vec![
        ExternalPermissionOption {
            option_id: "accept".into(),
            name: "Allow once".into(),
            kind: ExternalPermissionKind::AllowOnce,
        },
        ExternalPermissionOption {
            option_id: "acceptForSession".into(),
            name: "Allow for session".into(),
            kind: ExternalPermissionKind::AllowAlways,
        },
        ExternalPermissionOption {
            option_id: "decline".into(),
            name: "Decline".into(),
            kind: ExternalPermissionKind::RejectOnce,
        },
    ]
}

fn outcome_to_decision(outcome: ExternalPermissionOutcome) -> &'static str {
    match outcome {
        ExternalPermissionOutcome::Selected(id) => match id.as_str() {
            "accept" => "accept",
            "acceptForSession" => "acceptForSession",
            "decline" => "decline",
            _ => "cancel",
        },
        ExternalPermissionOutcome::Cancelled => "cancel",
    }
}

/// Spawns the background bridge task that translates [`CodexEvent`] into [`ExternalEvent`] and
/// coordinates `turn/completed` resolution with [`CodexAppServerSession`].
pub(crate) fn bridge_codex_events(
    mut rx: mpsc::Receiver<CodexEvent>,
    thread_id: String,
    sync: Arc<Mutex<TurnSync>>,
) -> (
    mpsc::Receiver<ExternalEvent>,
    mpsc::WeakSender<ExternalEvent>,
) {
    let (tx, out_rx) = mpsc::channel::<ExternalEvent>(512);
    // Weak, so the stream still ends when Codex does.
    let notes = tx.downgrade();
    tokio::spawn(async move {
        while let Some(ev) = rx.recv().await {
            match ev {
                CodexEvent::Notification(notif) => {
                    if !matches_thread(&notif, &thread_id) {
                        continue;
                    }
                    match notif {
                        CodexNotification::AgentMessageDelta { delta, .. }
                        | CodexNotification::PlanDelta { delta, .. } => {
                            if tx
                                .send(ExternalEvent::Update(ExternalUpdate::AgentTextDelta(delta)))
                                .await
                                .is_err()
                            {
                                break;
                            }
                        }
                        CodexNotification::ReasoningSummaryTextDelta { delta, .. }
                        | CodexNotification::ReasoningTextDelta { delta, .. } => {
                            if tx
                                .send(ExternalEvent::Update(ExternalUpdate::AgentThoughtDelta(
                                    delta,
                                )))
                                .await
                                .is_err()
                            {
                                break;
                            }
                        }
                        CodexNotification::ItemStarted { item, .. } => {
                            if let Some(u) = translate_item(item, false)
                                && tx.send(ExternalEvent::Update(u)).await.is_err()
                            {
                                break;
                            }
                        }
                        CodexNotification::ItemCompleted { item, .. } => {
                            if let Some(u) = translate_item(item, true)
                                && tx.send(ExternalEvent::Update(u)).await.is_err()
                            {
                                break;
                            }
                        }
                        CodexNotification::CommandExecutionOutputDelta {
                            item_id, delta, ..
                        }
                        | CodexNotification::FileChangeOutputDelta { item_id, delta, .. } => {
                            let merged = {
                                let mut s = sync.lock().unwrap_or_else(|e| e.into_inner());
                                let entry = s.tool_output_buf.entry(item_id.clone()).or_default();
                                entry.push_str(&delta);
                                entry.clone()
                            };
                            let u = ExternalUpdate::ToolCallUpdate(ExternalToolCallUpdate {
                                id: item_id,
                                content: Some(vec![ExternalToolContent::Text(merged)]),
                                ..Default::default()
                            });
                            if tx.send(ExternalEvent::Update(u)).await.is_err() {
                                break;
                            }
                        }
                        CodexNotification::TurnPlanUpdated { plan, .. } => {
                            let entries = translate_plan(plan);
                            if tx
                                .send(ExternalEvent::Update(ExternalUpdate::Plan(entries)))
                                .await
                                .is_err()
                            {
                                break;
                            }
                        }
                        CodexNotification::TurnDiffUpdated { .. } => {
                            // Per-file diffs are already emitted via `item/completed` `fileChange`.
                        }
                        CodexNotification::ThreadTokenUsageUpdated { token_usage, .. } => {
                            let usage_upd = translate_usage(&token_usage);
                            {
                                let mut s = sync.lock().unwrap_or_else(|e| e.into_inner());
                                if let Some(turn) = turn_usage(&mut s, &token_usage) {
                                    s.last_turn_usage = Some(turn);
                                }
                            }
                            if tx
                                .send(ExternalEvent::Update(ExternalUpdate::Usage(usage_upd)))
                                .await
                                .is_err()
                            {
                                break;
                            }
                        }
                        CodexNotification::ThreadNameUpdated { name, .. } => {
                            if let Some(title) = name
                                && tx
                                    .send(ExternalEvent::Update(ExternalUpdate::SessionInfo(
                                        ExternalSessionInfoUpdate {
                                            title: Some(title),
                                            goal: None,
                                        },
                                    )))
                                    .await
                                    .is_err()
                            {
                                break;
                            }
                        }
                        CodexNotification::ThreadGoalUpdated { goal, .. } => {
                            let snap = goal_snapshot_from_codex(&goal);
                            if tx
                                .send(ExternalEvent::Update(ExternalUpdate::SessionInfo(
                                    ExternalSessionInfoUpdate {
                                        title: None,
                                        goal: Some(Some(snap)),
                                    },
                                )))
                                .await
                                .is_err()
                            {
                                break;
                            }
                        }
                        CodexNotification::ThreadGoalCleared { .. } => {
                            if tx
                                .send(ExternalEvent::Update(ExternalUpdate::SessionInfo(
                                    ExternalSessionInfoUpdate {
                                        title: None,
                                        goal: Some(None),
                                    },
                                )))
                                .await
                                .is_err()
                            {
                                break;
                            }
                        }
                        CodexNotification::TurnStarted { turn, .. } => {
                            let mut s = sync.lock().unwrap_or_else(|e| e.into_inner());
                            s.active_turn_id = Some(turn.id);
                        }
                        CodexNotification::TurnCompleted { turn, .. } => {
                            let stop_reason = match turn.status.as_str() {
                                "completed" => ExternalStopReason::EndTurn,
                                "interrupted" => ExternalStopReason::Cancelled,
                                "failed" => ExternalStopReason::Failed(String::new()),
                                other => ExternalStopReason::Other(other.to_string()),
                            };
                            let (done_tx, usage, stop_reason) = {
                                let mut s = sync.lock().unwrap_or_else(|e| e.into_inner());
                                let stop_reason = match stop_reason {
                                    ExternalStopReason::Failed(_) => ExternalStopReason::Failed(
                                        turn.error
                                            .map(|e| e.message)
                                            .or_else(|| s.last_error.take())
                                            .unwrap_or_else(|| "turn failed".into()),
                                    ),
                                    other => other,
                                };
                                s.active_turn_id = None;
                                (s.turn_done.take(), s.last_turn_usage.take(), stop_reason)
                            };
                            if let Some(done_tx) = done_tx {
                                let _ = done_tx.send(ExternalTurnOutcome { stop_reason, usage });
                            }
                        }
                        CodexNotification::Error {
                            message,
                            will_retry,
                            ..
                        } => {
                            tracing::warn!(
                                message,
                                will_retry,
                                "codex app-server error notification"
                            );
                            if !will_retry {
                                let mut s = sync.lock().unwrap_or_else(|e| e.into_inner());
                                s.last_error = Some(message);
                            }
                        }
                        CodexNotification::Warning { message, .. } => {
                            tracing::warn!(message, "codex app-server warning");
                        }
                        CodexNotification::AccountRateLimitsUpdated { rate_limits } => {
                            let merged = {
                                let mut s = sync.lock().unwrap_or_else(|e| e.into_inner());
                                let merged = match s.rate_limits.take() {
                                    Some(mut cur) => {
                                        cur.merge(rate_limits);
                                        cur
                                    }
                                    None => rate_limits,
                                };
                                let out = rate_limits_from_codex(&merged);
                                s.rate_limits = Some(merged);
                                out
                            };
                            if tx
                                .send(ExternalEvent::Update(ExternalUpdate::RateLimits(merged)))
                                .await
                                .is_err()
                            {
                                break;
                            }
                        }
                        CodexNotification::Ignored { .. } => {}
                        CodexNotification::ModelRerouted {
                            from_model,
                            to_model,
                            reason,
                        } => {
                            tracing::info!(?from_model, ?to_model, ?reason, "codex model rerouted");
                        }
                        CodexNotification::ThreadStarted { .. }
                        | CodexNotification::ServerRequestResolved { .. } => {}
                        CodexNotification::Unknown { method, .. } => {
                            tracing::debug!(
                                method,
                                "ignoring unknown codex app-server notification"
                            );
                        }
                    }
                }
                CodexEvent::ServerRequest(handle) => match handle.request.clone() {
                    CodexServerRequest::CommandExecutionApproval {
                        item_id,
                        command,
                        cwd,
                        reason,
                        ..
                    } => {
                        let tool_call = ExternalToolCallUpdate {
                            id: item_id,
                            title: Some(
                                command
                                    .clone()
                                    .or(reason)
                                    .unwrap_or_else(|| "Run command".into()),
                            ),
                            name: Some("command_execution".into()),
                            kind: Some(ExternalToolKind::Execute),
                            status: Some(ExternalToolStatus::Pending),
                            raw_input: Some(json!({ "command": command, "cwd": cwd })),
                            ..Default::default()
                        };
                        let req = ExternalPermissionRequest::new(
                            tool_call,
                            standard_approval_options(),
                            move |outcome| {
                                handle.respond(json!({ "decision": outcome_to_decision(outcome) }));
                            },
                        );
                        if tx.send(ExternalEvent::Permission(req)).await.is_err() {
                            break;
                        }
                    }
                    CodexServerRequest::FileChangeApproval {
                        item_id,
                        reason,
                        grant_root,
                        ..
                    } => {
                        let tool_call = ExternalToolCallUpdate {
                            id: item_id,
                            title: Some(reason.unwrap_or_else(|| "Apply file changes".into())),
                            name: Some("file_change".into()),
                            kind: Some(ExternalToolKind::Edit),
                            status: Some(ExternalToolStatus::Pending),
                            raw_input: Some(json!({ "grantRoot": grant_root })),
                            ..Default::default()
                        };
                        let req = ExternalPermissionRequest::new(
                            tool_call,
                            standard_approval_options(),
                            move |outcome| {
                                handle.respond(json!({ "decision": outcome_to_decision(outcome) }));
                            },
                        );
                        if tx.send(ExternalEvent::Permission(req)).await.is_err() {
                            break;
                        }
                    }
                    CodexServerRequest::PermissionsApproval {
                        item_id,
                        cwd,
                        reason,
                        permissions,
                        ..
                    } => {
                        let tool_call = ExternalToolCallUpdate {
                            id: item_id,
                            title: Some(reason.unwrap_or_else(|| "Grant permissions".into())),
                            name: Some("permissions".into()),
                            kind: Some(ExternalToolKind::Other),
                            status: Some(ExternalToolStatus::Pending),
                            raw_input: Some(json!({ "cwd": cwd, "permissions": permissions })),
                            ..Default::default()
                        };
                        let granted_perms = permissions;
                        let req = ExternalPermissionRequest::new(
                            tool_call,
                            standard_approval_options(),
                            move |outcome| {
                                let resp = match outcome {
                                    ExternalPermissionOutcome::Selected(ref id)
                                        if id == "acceptForSession" =>
                                    {
                                        json!({ "permissions": granted_perms, "scope": "session" })
                                    }
                                    ExternalPermissionOutcome::Selected(ref id)
                                        if id == "accept" =>
                                    {
                                        json!({ "permissions": granted_perms, "scope": "turn" })
                                    }
                                    _ => json!({ "permissions": {} }),
                                };
                                handle.respond(resp);
                            },
                        );
                        if tx.send(ExternalEvent::Permission(req)).await.is_err() {
                            break;
                        }
                    }
                    CodexServerRequest::McpElicitation {
                        mode,
                        message,
                        requested_schema,
                        url,
                        ..
                    } => {
                        let el_mode = if mode == "url" {
                            ExternalElicitationMode::Url {
                                url: url.unwrap_or_default(),
                            }
                        } else {
                            ExternalElicitationMode::Form {
                                requested_schema: requested_schema.unwrap_or_else(|| json!({})),
                            }
                        };
                        let req =
                            ExternalElicitationRequest::new(message, el_mode, move |action| {
                                let resp = match action {
                                    ExternalElicitationAction::Accept { content } => json!({
                                        "action": "accept",
                                        "content": content.unwrap_or_default(),
                                    }),
                                    ExternalElicitationAction::Decline => {
                                        json!({ "action": "decline" })
                                    }
                                    ExternalElicitationAction::Cancel => {
                                        json!({ "action": "cancel" })
                                    }
                                };
                                handle.respond(resp);
                            });
                        if tx.send(ExternalEvent::Elicitation(req)).await.is_err() {
                            break;
                        }
                    }
                    CodexServerRequest::ToolRequestUserInput { questions, .. } => {
                        let schema = synthesize_questions_schema(&questions);
                        let req = ExternalElicitationRequest::new(
                            "Codex requested additional input".into(),
                            ExternalElicitationMode::Form {
                                requested_schema: schema,
                            },
                            move |action| {
                                let resp = match action {
                                    ExternalElicitationAction::Accept { content } => {
                                        let mut answers = serde_json::Map::new();
                                        for (k, v) in content.unwrap_or_default() {
                                            let val = match v {
                                                Value::String(s) => vec![s],
                                                other => vec![other.to_string()],
                                            };
                                            answers.insert(k, json!({ "answers": val }));
                                        }
                                        json!({ "answers": answers })
                                    }
                                    _ => json!({ "answers": {} }),
                                };
                                handle.respond(resp);
                            },
                        );
                        if tx.send(ExternalEvent::Elicitation(req)).await.is_err() {
                            break;
                        }
                    }
                    CodexServerRequest::Unknown { .. } => {}
                },
            }
        }
    });
    (out_rx, notes)
}

fn matches_thread(notif: &CodexNotification, expected: &str) -> bool {
    let tid = match notif {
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
        | CodexNotification::ServerRequestResolved { thread_id, .. }
        | CodexNotification::Warning { thread_id, .. } => thread_id.as_deref(),
        CodexNotification::ModelRerouted { .. }
        | CodexNotification::AccountRateLimitsUpdated { .. }
        | CodexNotification::Ignored { .. }
        | CodexNotification::Error { .. }
        | CodexNotification::Unknown { .. } => None,
    };
    tid.is_none_or(|t| t == expected)
}

fn synthesize_questions_schema(questions: &[Value]) -> Value {
    let mut properties = serde_json::Map::new();
    let mut required = Vec::new();
    for (idx, q) in questions.iter().enumerate() {
        let id = q
            .get("id")
            .and_then(Value::as_str)
            .map(ToString::to_string)
            .unwrap_or_else(|| format!("q_{idx}"));
        let title = q
            .get("question")
            .or_else(|| q.get("header"))
            .and_then(Value::as_str)
            .unwrap_or(&id);
        let mut prop = json!({ "type": "string", "title": title });
        if let Some(opts) = q.get("options").and_then(Value::as_array) {
            let labels: Vec<Value> = opts
                .iter()
                .filter_map(|o| o.get("label").and_then(Value::as_str))
                .map(|s| Value::String(s.to_string()))
                .collect();
            if !labels.is_empty() {
                prop["enum"] = Value::Array(labels);
            }
        }
        properties.insert(id.clone(), prop);
        required.push(Value::String(id));
    }
    json!({
        "type": "object",
        "properties": properties,
        "required": required,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn breakdown(input: u64, cached: u64, output: u64, reasoning: u64) -> TokenUsageBreakdown {
        TokenUsageBreakdown {
            total_tokens: input + output,
            input_tokens: input,
            cached_input_tokens: cached,
            output_tokens: output,
            reasoning_output_tokens: reasoning,
        }
    }

    fn payload(total: TokenUsageBreakdown, last: TokenUsageBreakdown) -> ThreadTokenUsagePayload {
        serde_json::from_value(json!({
            "total": total,
            "last": last,
            "modelContextWindow": 1000,
        }))
        .unwrap()
    }

    #[test]
    fn warnings_for_other_threads_are_skipped() {
        let warn = |tid: Option<&str>| CodexNotification::Warning {
            message: "w".into(),
            thread_id: tid.map(Into::into),
            raw: Value::Null,
        };
        assert!(matches_thread(&warn(Some("thr_a")), "thr_a"));
        assert!(!matches_thread(&warn(Some("thr_b")), "thr_a"));
        assert!(matches_thread(&warn(None), "thr_a"));
    }

    #[test]
    fn turn_usage_sums_every_request_of_the_turn() {
        let mut s = TurnSync::default();
        // A resumed thread: 500 input tokens came before this connection.
        let first = payload(breakdown(600, 0, 50, 0), breakdown(100, 0, 50, 0));
        let second = payload(breakdown(800, 100, 80, 10), breakdown(200, 100, 30, 10));
        turn_usage(&mut s, &first);
        let turn = turn_usage(&mut s, &second).unwrap().tokens;
        // input 300 incl. 100 cached; output 80 incl. 10 reasoning.
        assert_eq!(
            (turn.input, turn.cached_input, turn.output, turn.thinking),
            (200, 100, 70, 10)
        );
        // The context gauge follows the latest request, not the thread total.
        assert_eq!(translate_usage(&second).raw_json["used"], 230);

        // Next turn starts from the last seen total.
        s.turn_baseline = s.last_total.clone();
        let third = payload(breakdown(900, 0, 90, 0), breakdown(100, 0, 10, 0));
        let turn = turn_usage(&mut s, &third).unwrap().tokens;
        assert_eq!((turn.input, turn.output), (100, 10));
    }
}

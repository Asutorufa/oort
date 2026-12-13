//! Event bridge translating `codex app-server` notifications and server requests into
//! [`ExternalEvent`]s (#176).

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use oort_codex_app_server::protocol::{
    CodexNotification, RateLimitWindow, RateLimitsSnapshot, SkillMetadata, SkillsListParams,
    ThreadGoal, ThreadItem, ThreadReadParams, ThreadTokenUsagePayload, TokenUsageBreakdown,
};
use oort_codex_app_server::{CodexClient, CodexEvent};
use oort_storage::pricing::TokenCounts;
use serde_json::json;
use tokio::sync::mpsc;

use super::bridge_children::{Children, wrap};
use super::bridge_items::translate_item;
use super::bridge_requests::{request_key, server_request};
use super::bridge_stream::{stream_update, thread_of};
use super::commands::advertised;
use super::driver::TurnSync;
use crate::external_agent::driver::{
    ExternalStopReason, ExternalTurnOutcome, ExternalTurnUsage, GoalSnapshot, GoalStatus,
};
use crate::external_agent::events::{
    ExternalCredits, ExternalEvent, ExternalNotice, ExternalRateLimitWindow, ExternalRateLimits,
    ExternalSessionInfoUpdate, ExternalSubagentEvent, ExternalUpdate, ExternalUsageUpdate,
};

pub(crate) fn goal_snapshot_from_codex(g: &ThreadGoal) -> GoalSnapshot {
    let status = match g.status.as_str() {
        "active" => GoalStatus::Active,
        "paused" => GoalStatus::Paused,
        // Codex's `ThreadGoalStatus::Complete` is `"complete"` on the wire (#185).
        "complete" | "completed" => GoalStatus::Completed,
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

/// How many notifications of not-yet-known threads are kept (a subagent's output may arrive
/// before the item that names it).
const EARLY_MAX: usize = 1024;

/// Routes notifications to the agent's own stream or to one of its subagents.
pub(crate) struct Router {
    root: String,
    sync: Arc<Mutex<TurnSync>>,
    pub(crate) children: Children,
    /// Notifications of threads not known yet, replayed once they are.
    early: BTreeMap<String, Vec<CodexNotification>>,
    early_len: usize,
}

impl Router {
    pub(crate) fn new(root: String, sync: Arc<Mutex<TurnSync>>) -> Self {
        Self {
            children: Children::new(root.clone()),
            root,
            sync,
            early: BTreeMap::new(),
            early_len: 0,
        }
    }

    /// The updates one notification makes.
    pub(crate) fn notification(&mut self, notif: CodexNotification) -> Vec<ExternalUpdate> {
        // A request is resolved on whichever thread asked it: its card is the session's.
        if let CodexNotification::ServerRequestResolved { request_id, .. } = &notif {
            return request_id
                .as_ref()
                .map(|id| ExternalUpdate::RequestResolved(request_key(id)))
                .into_iter()
                .collect();
        }
        if let Some(t) = thread_of(&notif) {
            let t = t.to_string();
            if self.title_notification(&t, &notif) {
                return Vec::new();
            }
        }
        let mut out = match thread_of(&notif).filter(|t| *t != self.root) {
            Some(t) => {
                let t = t.to_string();
                self.child_notification(&t, notif)
            }
            None => self.root_notification(notif),
        };
        // Threads that became known: what they sent before goes after.
        if !self.early.is_empty() {
            let ready: Vec<String> = self
                .early
                .keys()
                .filter(|t| self.children.contains(t))
                .cloned()
                .collect();
            for t in ready {
                let queued = self.early.remove(&t).unwrap_or_default();
                self.early_len -= queued.len();
                for n in queued {
                    out.extend(self.child_notification(&t, n));
                }
            }
        }
        out
    }

    /// A notification of an ephemeral title thread (#181): its answer goes to the title job,
    /// nothing reaches the session. `false` when `t` is not one.
    fn title_notification(&mut self, t: &str, notif: &CodexNotification) -> bool {
        let mut s = self.sync.lock().unwrap_or_else(|e| e.into_inner());
        if s.title_retired.contains(t) {
            return true;
        }
        let Some(waiting) = s.title_threads.get_mut(t) else {
            return false;
        };
        match notif {
            CodexNotification::ItemCompleted {
                item: ThreadItem::AgentMessage { text, .. },
                ..
            } if !text.trim().is_empty() => {
                if let Some(tx) = waiting.take() {
                    let _ = tx.send(text.clone());
                }
            }
            // Ended (with or without an answer): later notifications are dropped as well.
            CodexNotification::TurnCompleted { .. } => {
                s.title_threads.remove(t);
                s.title_retired.insert(t.to_string());
            }
            _ => {}
        }
        true
    }

    fn root_notification(&mut self, notif: CodexNotification) -> Vec<ExternalUpdate> {
        let root = self.root.clone();
        match notif {
            CodexNotification::ItemStarted {
                item: ThreadItem::ContextCompaction { .. },
                ..
            } => {
                let mut s = self.sync.lock().unwrap_or_else(|e| e.into_inner());
                s.compaction_reported = false;
                vec![ExternalUpdate::CompactionStarted]
            }
            CodexNotification::ItemCompleted {
                item: ThreadItem::ContextCompaction { .. },
                ..
            } => compacted(&self.sync).into_iter().collect(),
            CodexNotification::ItemStarted { item, .. } => self
                .children
                .on_item(&root, &item, false)
                .unwrap_or_else(|| translate_item(item, false).into_iter().collect()),
            CodexNotification::ItemCompleted { item, .. } => self
                .children
                .on_item(&root, &item, true)
                .unwrap_or_else(|| translate_item(item, true).into_iter().collect()),
            n => match stream_update(n, &self.sync) {
                Ok(u) => u.into_iter().collect(),
                Err(n) => root_other(*n, &self.root, &self.sync).into_iter().collect(),
            },
        }
    }

    fn child_notification(&mut self, t: &str, notif: CodexNotification) -> Vec<ExternalUpdate> {
        if let CodexNotification::ThreadStarted { thread } = &notif {
            return self.children.on_thread_started(thread);
        }
        if !self.children.contains(t) {
            // Another thread on this connection, or a subagent named later: kept for a while.
            if self.early_len < EARLY_MAX && keep_early(&notif) {
                self.early.entry(t.to_string()).or_default().push(notif);
                self.early_len += 1;
            }
            return Vec::new();
        }
        match notif {
            CodexNotification::ItemStarted { item, .. } => {
                self.children.on_child_item(t, item, false)
            }
            CodexNotification::ItemCompleted { item, .. } => {
                self.children.on_child_item(t, item, true)
            }
            CodexNotification::TurnStarted { .. } => self.children.on_child_turn_started(t),
            CodexNotification::TurnCompleted { turn, .. } => self.children.on_child_turn_completed(
                t,
                &turn.status,
                turn.error.map(|e| e.message),
            ),
            n => {
                if let CodexNotification::AgentMessageDelta {
                    item_id: Some(id), ..
                } = &n
                {
                    self.children.note_streamed(t, id);
                }
                match stream_update(n, &self.sync) {
                    Ok(Some(u)) => vec![wrap(t, ExternalSubagentEvent::Update(Box::new(u)))],
                    _ => Vec::new(),
                }
            }
        }
    }
}

/// Whether a notification of a thread not known yet is worth keeping for when it is.
fn keep_early(n: &CodexNotification) -> bool {
    matches!(
        n,
        CodexNotification::ItemStarted { .. }
            | CodexNotification::ItemCompleted { .. }
            | CodexNotification::TurnStarted { .. }
            | CodexNotification::TurnCompleted { .. }
            | CodexNotification::AgentMessageDelta { .. }
            | CodexNotification::ReasoningSummaryTextDelta { .. }
            | CodexNotification::ReasoningTextDelta { .. }
            | CodexNotification::CommandExecutionOutputDelta { .. }
            | CodexNotification::FileChangeOutputDelta { .. }
    )
}

/// `Compacted`, unless the latest compaction was reported already.
fn compacted(sync: &Mutex<TurnSync>) -> Option<ExternalUpdate> {
    let mut s = sync.lock().unwrap_or_else(|e| e.into_inner());
    (!std::mem::replace(&mut s.compaction_reported, true)).then_some(ExternalUpdate::Compacted)
}

/// The agent's own notifications that are not streaming output.
fn root_other(
    notif: CodexNotification,
    thread_id: &str,
    sync: &Mutex<TurnSync>,
) -> Option<ExternalUpdate> {
    match notif {
        CodexNotification::ThreadCompacted { .. } => {
            tracing::info!(thread_id = %thread_id, "codex thread compacted");
            compacted(sync)
        }
        CodexNotification::ThreadTokenUsageUpdated { token_usage, .. } => {
            let usage_upd = translate_usage(&token_usage);
            let mut s = sync.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(turn) = turn_usage(&mut s, &token_usage) {
                s.last_turn_usage = Some(turn);
            }
            Some(ExternalUpdate::Usage(usage_upd))
        }
        CodexNotification::ThreadNameUpdated { name, .. } => name.map(|title| {
            ExternalUpdate::SessionInfo(ExternalSessionInfoUpdate {
                title: Some(title),
                goal: None,
            })
        }),
        CodexNotification::ThreadGoalUpdated { goal, .. } => {
            Some(ExternalUpdate::SessionInfo(ExternalSessionInfoUpdate {
                title: None,
                goal: Some(Some(goal_snapshot_from_codex(&goal))),
            }))
        }
        CodexNotification::ThreadGoalCleared { .. } => {
            Some(ExternalUpdate::SessionInfo(ExternalSessionInfoUpdate {
                title: None,
                goal: Some(None),
            }))
        }
        CodexNotification::TurnStarted { turn, .. } => {
            let mut s = sync.lock().unwrap_or_else(|e| e.into_inner());
            s.active_turn_id = Some(turn.id);
            s.compaction_reported = false;
            if s.turn_done.is_some() {
                // The turn Oort prompted: `turn/completed` resolves its `prompt`.
                return None;
            }
            // A turn Codex began by itself (a goal continuation, #183): its boundaries go to the
            // runner, which would otherwise have to guess its end from a quiet period.
            s.last_turn_usage = None;
            s.tool_output_buf.clear();
            s.turn_baseline = s.last_total.clone();
            s.last_error = None;
            Some(ExternalUpdate::TurnStarted)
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
            let outcome = ExternalTurnOutcome { stop_reason, usage };
            match done_tx {
                Some(done_tx) => {
                    let _ = done_tx.send(outcome);
                    None
                }
                // No `prompt` waits for it: the turn was Codex's own.
                None => Some(ExternalUpdate::TurnEnded(outcome)),
            }
        }
        CodexNotification::Error {
            message,
            will_retry,
            ..
        } => {
            tracing::warn!(message, will_retry, "codex app-server error notification");
            if will_retry {
                // Not stuck: Codex tries again (rate limit, network).
                return Some(ExternalUpdate::Notice(ExternalNotice::Retrying(message)));
            }
            let mut s = sync.lock().unwrap_or_else(|e| e.into_inner());
            s.last_error = Some(message);
            None
        }
        CodexNotification::Warning { message, .. } => {
            tracing::warn!(message, "codex app-server warning");
            Some(ExternalUpdate::Notice(ExternalNotice::Warning(message)))
        }
        CodexNotification::McpServerStartupStatus {
            name,
            status,
            error,
            ..
        } => Some(ExternalUpdate::Notice(match status.as_str() {
            "starting" => ExternalNotice::McpStartup { name, done: false },
            "failed" => ExternalNotice::Warning(match error {
                Some(e) if !e.is_empty() => format!("MCP server `{name}` failed to start: {e}"),
                _ => format!("MCP server `{name}` failed to start"),
            }),
            _ => ExternalNotice::McpStartup { name, done: true },
        })),
        CodexNotification::HookCompleted {
            event_name,
            status,
            status_message,
            ..
        } => {
            let hook = event_name.map_or_else(|| "A hook".into(), |e| format!("The `{e}` hook"));
            let what = match status.as_str() {
                "failed" => "failed",
                "blocked" => "blocked the action",
                _ => return None,
            };
            let message = match status_message {
                Some(m) if !m.trim().is_empty() => format!("{hook} {what}: {}", m.trim()),
                _ => format!("{hook} {what}"),
            };
            Some(ExternalUpdate::Notice(if status == "failed" {
                ExternalNotice::Warning(message)
            } else {
                ExternalNotice::Info(message)
            }))
        }
        CodexNotification::AccountRateLimitsUpdated { rate_limits } => {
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
            Some(ExternalUpdate::RateLimits(out))
        }
        CodexNotification::ModelRerouted {
            from_model,
            to_model,
            reason,
            ..
        } => {
            tracing::info!(?from_model, ?to_model, ?reason, "codex model rerouted");
            let to = to_model?;
            let mut message = match from_model {
                Some(from) => format!("Codex switched from {from} to {to}"),
                None => format!("Codex switched to {to}"),
            };
            if let Some(r) = reason.filter(|r| !r.is_empty()) {
                message.push_str(&format!(" ({r})"));
            }
            Some(ExternalUpdate::Notice(ExternalNotice::Info(message)))
        }
        CodexNotification::SkillsChanged => None,
        CodexNotification::Unknown { method, .. } => {
            tracing::debug!(method, "ignoring unknown codex app-server notification");
            None
        }
        _ => None,
    }
}

/// Spawns the background bridge task that translates [`CodexEvent`] into [`ExternalEvent`] and
/// coordinates `turn/completed` resolution with [`CodexAppServerSession`]. With `client`, the
/// rollout file of a subagent that `thread/started` did not name is looked up with `thread/read`.
pub(crate) fn bridge_codex_events(
    mut rx: mpsc::Receiver<CodexEvent>,
    thread_id: String,
    sync: Arc<Mutex<TurnSync>>,
    client: Option<CodexClient>,
    cwd: Option<String>,
) -> (
    mpsc::Receiver<ExternalEvent>,
    mpsc::WeakSender<ExternalEvent>,
) {
    let (tx, out_rx) = mpsc::channel::<ExternalEvent>(512);
    // Weak, so the stream still ends when Codex does.
    let notes = tx.downgrade();
    let (path_tx, mut path_rx) = mpsc::unbounded_channel::<(String, Option<String>)>();
    tokio::spawn(async move {
        let mut router = Router::new(thread_id, Arc::clone(&sync));
        loop {
            let events: Vec<ExternalEvent> = tokio::select! {
                ev = rx.recv() => match ev {
                    None => break,
                    Some(CodexEvent::Notification(CodexNotification::SkillsChanged)) => {
                        if let Some(client) = &client {
                            let client = client.clone();
                            let sync = Arc::clone(&sync);
                            let tx = tx.clone();
                            let cwds: Vec<String> = cwd.iter().cloned().collect();
                            tokio::spawn(async move {
                                match client.skills_list(SkillsListParams { cwds }).await {
                                    Ok(r) => {
                                        let skills: Vec<SkillMetadata> = r
                                            .data
                                            .into_iter()
                                            .flat_map(|e| e.skills)
                                            .collect();
                                        let commands = advertised(&skills);
                                        sync.lock().unwrap_or_else(|e| e.into_inner()).skills = skills;
                                        let _ = tx
                                            .send(ExternalEvent::Update(
                                                ExternalUpdate::AvailableCommands(commands),
                                            ))
                                            .await;
                                    }
                                    Err(e) => {
                                        tracing::debug!(error = %e, "codex skills/list refresh failed");
                                    }
                                }
                            });
                        }
                        Vec::new()
                    }
                    Some(CodexEvent::Notification(n)) => router
                        .notification(n)
                        .into_iter()
                        .map(ExternalEvent::Update)
                        .collect(),
                    Some(CodexEvent::ServerRequest(handle)) => {
                        server_request(handle, &mut router.children).into_iter().collect()
                    }
                },
                Some((child, path)) = path_rx.recv() => router
                    .children
                    .on_path(&child, path)
                    .into_iter()
                    .map(ExternalEvent::Update)
                    .collect(),
            };
            for child in router.children.take_path_requests() {
                let path_tx = path_tx.clone();
                match &client {
                    Some(client) => {
                        let client = client.clone();
                        tokio::spawn(async move {
                            let params = ThreadReadParams {
                                thread_id: child.clone(),
                                include_turns: false,
                            };
                            let path = match client.thread_read(params).await {
                                Ok(r) => r.thread.path,
                                Err(e) => {
                                    tracing::debug!(thread = %child, error = %e, "codex thread/read failed");
                                    None
                                }
                            };
                            let _ = path_tx.send((child, path));
                        });
                    }
                    None => {
                        let _ = path_tx.send((child, None));
                    }
                }
            }
            for ev in events {
                if tx.send(ev).await.is_err() {
                    return;
                }
            }
        }
    });
    (out_rx, notes)
}

#[cfg(test)]
#[path = "bridge_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "bridge_children_tests.rs"]
mod children_tests;

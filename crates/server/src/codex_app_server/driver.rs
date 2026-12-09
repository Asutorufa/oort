//! [`ExternalSession`] implementation and event bridge for OpenAI Codex `codex app-server` (#176).

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use oort_codex_app_server::protocol::{
    CodexNotification, CodexServerRequest, ModelInfo, PlanStepItem, ThreadForkParams, ThreadGoal,
    ThreadGoalSetParams, ThreadItem, ThreadTokenUsagePayload, TurnInterruptParams, TurnStartParams,
    TurnSteerParams, UserInput,
};
use oort_codex_app_server::{CodexClient, CodexError, CodexEvent};
use oort_storage::pricing::TokenCounts;
use serde_json::{Value, json};
use tokio::sync::{mpsc, oneshot};
use tokio_util::sync::CancellationToken;

use crate::external_agent::driver::{
    ExternalCapabilities, ExternalConfigChoice, ExternalConfigKind, ExternalConfigOption,
    ExternalConfigValue, ExternalDriverError, ExternalInputBlock, ExternalModeInfo,
    ExternalModeState, ExternalPromptCapabilities, ExternalSession, ExternalSteerOutcome,
    ExternalStopReason, ExternalTurnOutcome, ExternalTurnUsage, GoalAction, GoalActionKind,
    GoalCapability, GoalSnapshot, GoalStatus,
};
use crate::external_agent::events::{
    ExternalElicitationAction, ExternalElicitationMode, ExternalElicitationRequest, ExternalEvent,
    ExternalPermissionKind, ExternalPermissionOption, ExternalPermissionOutcome,
    ExternalPermissionRequest, ExternalPlanEntry, ExternalPlanStatus, ExternalSessionInfoUpdate,
    ExternalToolCallUpdate, ExternalToolContent, ExternalToolKind, ExternalToolLocation,
    ExternalToolStatus, ExternalUpdate, ExternalUsageUpdate,
};

pub const BACKEND_KIND: &str = "codex_app_server";

/// Shared per-session state synchronized between [`CodexAppServerSession`] and the background
/// event bridge task.
#[derive(Default)]
pub(crate) struct TurnSync {
    pub active_turn_id: Option<String>,
    pub turn_done: Option<oneshot::Sender<ExternalTurnOutcome>>,
    pub last_turn_usage: Option<ExternalTurnUsage>,
    pub tool_output_buf: BTreeMap<String, String>,
}

struct SessionPrefs {
    cwd: String,
    models: Vec<ModelInfo>,
    model: Option<String>,
    effort: Option<String>,
    approval_policy: String,
    sandbox: String,
}

impl SessionPrefs {
    fn config_options(&self) -> Vec<ExternalConfigOption> {
        build_config_options(
            &self.models,
            self.model.as_deref(),
            self.effort.as_deref(),
            &self.approval_policy,
            &self.sandbox,
        )
    }
}

/// Builds Oort-compatible [`ExternalConfigOption`] entries from Codex's `model/list` and session
/// policy settings so Oort's existing composer pickers work unchanged.
pub fn build_config_options(
    models: &[ModelInfo],
    current_model: Option<&str>,
    current_effort: Option<&str>,
    approval_policy: &str,
    sandbox: &str,
) -> Vec<ExternalConfigOption> {
    let mut out = Vec::new();
    let visible: Vec<&ModelInfo> = models.iter().filter(|m| !m.hidden).collect();
    if !visible.is_empty() {
        let selected_model = current_model
            .filter(|id| visible.iter().any(|m| m.effective_id() == *id))
            .map(ToString::to_string)
            .or_else(|| {
                visible
                    .iter()
                    .find(|m| m.is_default)
                    .map(|m| m.effective_id().to_string())
            })
            .unwrap_or_else(|| visible[0].effective_id().to_string());
        let choices = visible
            .iter()
            .map(|m| ExternalConfigChoice {
                value: m.effective_id().to_string(),
                name: m.effective_name().to_string(),
                description: m.description.clone(),
                group: None,
            })
            .collect();
        out.push(ExternalConfigOption {
            id: "model".into(),
            name: "Model".into(),
            description: Some("Codex model used for turns".into()),
            category: Some("model".into()),
            kind: ExternalConfigKind::Select {
                current_value: selected_model.clone(),
                options: choices,
            },
        });

        if let Some(m) = visible.iter().find(|m| m.effective_id() == selected_model)
            && !m.supported_reasoning_efforts.is_empty()
        {
            let selected_effort = current_effort
                .filter(|e| {
                    m.supported_reasoning_efforts
                        .iter()
                        .any(|o| o.reasoning_effort == *e)
                })
                .map(ToString::to_string)
                .or_else(|| m.default_reasoning_effort.clone())
                .unwrap_or_else(|| m.supported_reasoning_efforts[0].reasoning_effort.clone());
            let effort_choices = m
                .supported_reasoning_efforts
                .iter()
                .map(|o| ExternalConfigChoice {
                    value: o.reasoning_effort.clone(),
                    name: o.reasoning_effort.clone(),
                    description: o.description.clone(),
                    group: None,
                })
                .collect();
            out.push(ExternalConfigOption {
                id: "reasoning_effort".into(),
                name: "Reasoning effort".into(),
                description: Some("Depth of reasoning for this model".into()),
                category: Some("thought_level".into()),
                kind: ExternalConfigKind::Select {
                    current_value: selected_effort,
                    options: effort_choices,
                },
            });
        }
    }

    out.push(ExternalConfigOption {
        id: "approval_policy".into(),
        name: "Approval policy".into(),
        description: Some("When Codex requests command or edit approval".into()),
        category: Some("approval".into()),
        kind: ExternalConfigKind::Select {
            current_value: approval_policy.to_string(),
            options: vec![
                ExternalConfigChoice {
                    value: "on-request".into(),
                    name: "On request".into(),
                    description: Some("Ask before running privileged commands or edits".into()),
                    group: None,
                },
                ExternalConfigChoice {
                    value: "untrusted".into(),
                    name: "Untrusted".into(),
                    description: Some("Prompt for untrusted commands".into()),
                    group: None,
                },
                ExternalConfigChoice {
                    value: "never".into(),
                    name: "Never".into(),
                    description: Some("Run without prompting within sandbox policy".into()),
                    group: None,
                },
            ],
        },
    });

    out.push(ExternalConfigOption {
        id: "sandbox".into(),
        name: "Sandbox".into(),
        description: Some("Filesystem & execution sandbox policy".into()),
        category: Some("sandbox".into()),
        kind: ExternalConfigKind::Select {
            current_value: sandbox.to_string(),
            options: vec![
                ExternalConfigChoice {
                    value: "workspace-write".into(),
                    name: "Workspace write".into(),
                    description: Some("Allow writes inside the workspace".into()),
                    group: None,
                },
                ExternalConfigChoice {
                    value: "read-only".into(),
                    name: "Read only".into(),
                    description: Some("Restrict agent to read-only inspection".into()),
                    group: None,
                },
                ExternalConfigChoice {
                    value: "danger-full-access".into(),
                    name: "Full access".into(),
                    description: Some("Disable sandbox restrictions".into()),
                    group: None,
                },
            ],
        },
    });

    out
}

/// Default Oort mode list mapped onto Codex `approvalPolicy` + `sandbox`.
pub fn default_mode_state(current_mode: &str) -> ExternalModeState {
    ExternalModeState::new(
        current_mode,
        vec![
            ExternalModeInfo {
                id: "default".into(),
                name: "Default".into(),
                description: Some("Workspace write with approvals on request".into()),
            },
            ExternalModeInfo {
                id: "read-only".into(),
                name: "Read-only".into(),
                description: Some("Read-only sandbox with approvals on request".into()),
            },
            ExternalModeInfo {
                id: "auto".into(),
                name: "Auto".into(),
                description: Some("Workspace write without interactive prompts".into()),
            },
            ExternalModeInfo {
                id: "full-access".into(),
                name: "Full access".into(),
                description: Some("Unrestricted access without prompts".into()),
            },
        ],
    )
}

pub fn mode_to_codex_policies(mode: &str) -> (&'static str, &'static str) {
    match mode {
        "read-only" | "plan" => ("on-request", "read-only"),
        "auto" => ("never", "workspace-write"),
        "full-access" | "danger-full-access" => ("never", "danger-full-access"),
        _ => ("on-request", "workspace-write"),
    }
}

pub fn sandbox_policy_json(sandbox: &str, cwd: &str) -> Value {
    match sandbox {
        "read-only" => json!({ "type": "readOnly" }),
        "danger-full-access" => json!({ "type": "dangerFullAccess" }),
        _ => json!({
            "type": "workspaceWrite",
            "writableRoots": [cwd],
            "networkAccess": false
        }),
    }
}

pub fn codex_capabilities(models: &[ModelInfo]) -> ExternalCapabilities {
    let supports_image = models
        .iter()
        .any(|m| m.input_modalities.iter().any(|x| x == "image"));
    ExternalCapabilities {
        steering: true,
        load_session: true,
        fork_session: true,
        close_session: true,
        prompt: ExternalPromptCapabilities {
            image: supports_image,
            embedded_context: true,
            audio: false,
        },
        goal: Some(GoalCapability {
            version: 1,
            control_method: Some("thread/goal/set".into()),
            actions: vec![
                GoalActionKind::Set,
                GoalActionKind::Pause,
                GoalActionKind::Resume,
                GoalActionKind::Clear,
            ],
        }),
    }
}

fn map_codex_err(e: CodexError) -> ExternalDriverError {
    match e {
        CodexError::Closed => ExternalDriverError::Closed,
        CodexError::Io(io) => ExternalDriverError::Transport(io.to_string()),
        CodexError::Spawn { command, source } => {
            ExternalDriverError::Transport(format!("spawn `{command}`: {source}"))
        }
        CodexError::Timeout { operation } => {
            ExternalDriverError::Transport(format!("timed out waiting for `{operation}`"))
        }
        other => ExternalDriverError::Backend(other.to_string()),
    }
}

fn input_blocks_to_codex(blocks: Vec<ExternalInputBlock>) -> Vec<UserInput> {
    let mut out = Vec::with_capacity(blocks.len());
    for b in blocks {
        match b {
            ExternalInputBlock::Text(text) => out.push(UserInput::Text { text }),
            ExternalInputBlock::Image {
                data_base64,
                mime_type,
            } => out.push(UserInput::Image {
                url: format!("data:{mime_type};base64,{data_base64}"),
            }),
            ExternalInputBlock::TextResource { uri, text, .. } => out.push(UserInput::Text {
                text: format!("[{uri}]\n{text}"),
            }),
            ExternalInputBlock::Audio { mime_type, .. } => out.push(UserInput::Text {
                text: format!("[audio attachment: {mime_type}]"),
            }),
            ExternalInputBlock::BlobResource { uri, mime_type, .. } => out.push(UserInput::Text {
                text: format!(
                    "[binary attachment: {uri} ({})]",
                    mime_type.as_deref().unwrap_or("application/octet-stream")
                ),
            }),
        }
    }
    out
}

pub fn goal_snapshot_from_codex(g: &ThreadGoal) -> GoalSnapshot {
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

/// Live `codex app-server` session implementing [`ExternalSession`].
pub struct CodexAppServerSession {
    agent_id: String,
    agent_name: String,
    thread_id: String,
    client: CodexClient,
    caps: ExternalCapabilities,
    prefs: Mutex<SessionPrefs>,
    sync: Arc<Mutex<TurnSync>>,
}

impl CodexAppServerSession {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        agent_id: String,
        agent_name: String,
        thread_id: String,
        cwd: String,
        client: CodexClient,
        models: Vec<ModelInfo>,
        initial_model: Option<String>,
        initial_effort: Option<String>,
        approval_policy: String,
        sandbox: String,
        sync: Arc<Mutex<TurnSync>>,
    ) -> Self {
        let caps = codex_capabilities(&models);
        Self {
            agent_id,
            agent_name,
            thread_id,
            client,
            caps,
            prefs: Mutex::new(SessionPrefs {
                cwd,
                models,
                model: initial_model,
                effort: initial_effort,
                approval_policy,
                sandbox,
            }),
            sync,
        }
    }

    pub fn initial_config(&self) -> Vec<ExternalConfigOption> {
        self.prefs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .config_options()
    }
}

#[async_trait]
impl ExternalSession for CodexAppServerSession {
    fn backend_kind(&self) -> &'static str {
        BACKEND_KIND
    }

    fn agent_id(&self) -> &str {
        &self.agent_id
    }

    fn agent_name(&self) -> &str {
        &self.agent_name
    }

    fn remote_session_id(&self) -> &str {
        &self.thread_id
    }

    fn capabilities(&self) -> ExternalCapabilities {
        self.caps.clone()
    }

    fn is_closed(&self) -> bool {
        self.client.is_closed()
    }

    fn closed_token(&self) -> CancellationToken {
        self.client.closed_token()
    }

    async fn prompt(
        &self,
        blocks: Vec<ExternalInputBlock>,
    ) -> Result<ExternalTurnOutcome, ExternalDriverError> {
        let (cwd, model, effort, approval_policy, sandbox) = {
            let p = self.prefs.lock().unwrap_or_else(|e| e.into_inner());
            (
                p.cwd.clone(),
                p.model.clone(),
                p.effort.clone(),
                p.approval_policy.clone(),
                p.sandbox.clone(),
            )
        };
        let (done_tx, done_rx) = oneshot::channel();
        {
            let mut s = self.sync.lock().unwrap_or_else(|e| e.into_inner());
            s.turn_done = Some(done_tx);
            s.last_turn_usage = None;
            s.tool_output_buf.clear();
        }
        let resp = self
            .client
            .turn_start(TurnStartParams {
                thread_id: self.thread_id.clone(),
                input: input_blocks_to_codex(blocks),
                cwd: Some(cwd.clone()),
                approval_policy: Some(approval_policy),
                sandbox_policy: Some(sandbox_policy_json(&sandbox, &cwd)),
                model,
                effort,
                summary: None,
            })
            .await
            .map_err(|e| {
                let mut s = self.sync.lock().unwrap_or_else(|e| e.into_inner());
                s.turn_done = None;
                s.active_turn_id = None;
                map_codex_err(e)
            })?;
        {
            let mut s = self.sync.lock().unwrap_or_else(|e| e.into_inner());
            s.active_turn_id = Some(resp.turn.id.clone());
        }
        let closed = self.client.closed_token();
        tokio::select! {
            res = done_rx => res.map_err(|_| ExternalDriverError::Closed),
            _ = closed.cancelled() => {
                let mut s = self.sync.lock().unwrap_or_else(|e| e.into_inner());
                s.active_turn_id = None;
                s.turn_done = None;
                Err(ExternalDriverError::Closed)
            }
        }
    }

    async fn steer(
        &self,
        blocks: Vec<ExternalInputBlock>,
    ) -> Result<ExternalSteerOutcome, ExternalDriverError> {
        let turn_id = self
            .sync
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .active_turn_id
            .clone();
        let Some(expected_turn_id) = turn_id else {
            return Ok(ExternalSteerOutcome::PromptRequired);
        };
        match self
            .client
            .turn_steer(TurnSteerParams {
                thread_id: self.thread_id.clone(),
                input: input_blocks_to_codex(blocks),
                expected_turn_id,
            })
            .await
        {
            Ok(_) => Ok(ExternalSteerOutcome::Injected),
            Err(CodexError::Closed) => Err(ExternalDriverError::Closed),
            Err(e) => {
                tracing::debug!(error = %e, "codex turn/steer failed");
                Ok(ExternalSteerOutcome::Failed)
            }
        }
    }

    async fn cancel(&self) -> Result<(), ExternalDriverError> {
        let turn_id = self
            .sync
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .active_turn_id
            .clone();
        if let Some(turn_id) = turn_id {
            self.client
                .turn_interrupt(TurnInterruptParams {
                    thread_id: self.thread_id.clone(),
                    turn_id,
                })
                .await
                .map_err(map_codex_err)?;
        }
        Ok(())
    }

    async fn set_mode(&self, mode: &str) -> Result<(), ExternalDriverError> {
        let (approval, sandbox) = mode_to_codex_policies(mode);
        let mut p = self.prefs.lock().unwrap_or_else(|e| e.into_inner());
        p.approval_policy = approval.to_string();
        p.sandbox = sandbox.to_string();
        Ok(())
    }

    async fn set_config_option(
        &self,
        config_id: &str,
        value: ExternalConfigValue,
    ) -> Result<Vec<ExternalConfigOption>, ExternalDriverError> {
        let ExternalConfigValue::Id(val) = value else {
            return Err(ExternalDriverError::Backend(format!(
                "config option `{config_id}` expects a string value"
            )));
        };
        let mut p = self.prefs.lock().unwrap_or_else(|e| e.into_inner());
        match config_id {
            "model" => {
                p.model = Some(val.clone());
                // Reset effort to the new model's default if current effort isn't supported.
                if let Some(m) = p.models.iter().find(|m| m.effective_id() == val) {
                    let keep = p.effort.as_deref().is_some_and(|cur| {
                        m.supported_reasoning_efforts
                            .iter()
                            .any(|o| o.reasoning_effort == cur)
                    });
                    if !keep {
                        p.effort = m.default_reasoning_effort.clone().or_else(|| {
                            m.supported_reasoning_efforts
                                .first()
                                .map(|o| o.reasoning_effort.clone())
                        });
                    }
                }
            }
            "reasoning_effort" => p.effort = Some(val),
            "approval_policy" => p.approval_policy = val,
            "sandbox" => p.sandbox = val,
            other => {
                return Err(ExternalDriverError::Unsupported(format!(
                    "unknown codex config option `{other}`"
                )));
            }
        }
        Ok(p.config_options())
    }

    async fn fork_session(&self, _cwd: &str) -> Result<String, ExternalDriverError> {
        let resp = self
            .client
            .thread_fork(ThreadForkParams {
                thread_id: self.thread_id.clone(),
                last_turn_id: None,
                ephemeral: None,
                exclude_turns: Some(true),
            })
            .await
            .map_err(map_codex_err)?;
        Ok(resp.thread.id)
    }

    async fn control_goal(
        &self,
        action: GoalAction,
    ) -> Result<Option<GoalSnapshot>, ExternalDriverError> {
        match action {
            GoalAction::Set { objective } => {
                let resp = self
                    .client
                    .thread_goal_set(ThreadGoalSetParams {
                        thread_id: self.thread_id.clone(),
                        objective: Some(objective),
                        status: Some("active".into()),
                        token_budget: None,
                    })
                    .await
                    .map_err(map_codex_err)?;
                Ok(resp.goal.as_ref().map(goal_snapshot_from_codex))
            }
            GoalAction::Pause => {
                let resp = self
                    .client
                    .thread_goal_set(ThreadGoalSetParams {
                        thread_id: self.thread_id.clone(),
                        objective: None,
                        status: Some("paused".into()),
                        token_budget: None,
                    })
                    .await
                    .map_err(map_codex_err)?;
                Ok(resp.goal.as_ref().map(goal_snapshot_from_codex))
            }
            GoalAction::Resume => {
                let resp = self
                    .client
                    .thread_goal_set(ThreadGoalSetParams {
                        thread_id: self.thread_id.clone(),
                        objective: None,
                        status: Some("active".into()),
                        token_budget: None,
                    })
                    .await
                    .map_err(map_codex_err)?;
                Ok(resp.goal.as_ref().map(goal_snapshot_from_codex))
            }
            GoalAction::Clear => {
                self.client
                    .thread_goal_clear(&self.thread_id)
                    .await
                    .map_err(map_codex_err)?;
                Ok(None)
            }
        }
    }

    async fn close(&self, force: bool) {
        if !force && !self.client.is_closed() {
            let _ = tokio::time::timeout(
                std::time::Duration::from_secs(2),
                self.client.thread_unsubscribe(&self.thread_id),
            )
            .await;
        }
        self.client.shutdown().await;
    }
}

// ----- Event Bridge -----------------------------------------------------------------------------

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

fn translate_usage(u: &ThreadTokenUsagePayload) -> (ExternalUsageUpdate, ExternalTurnUsage) {
    let total = u.total.as_ref().or(u.last.as_ref());
    let used = total.map_or(0, |t| t.total_tokens);
    let size = u.model_context_window.unwrap_or(0);
    let raw_json = json!({
        "used": used,
        "size": size,
    });
    let turn_src = u.last.as_ref().or(u.total.as_ref());
    let tokens = turn_src
        .map(|t| TokenCounts {
            input: t.input_tokens,
            output: t.output_tokens,
            cached_input: t.cached_input_tokens,
            thinking: t.reasoning_output_tokens,
            ..Default::default()
        })
        .unwrap_or_default();
    (
        ExternalUsageUpdate {
            raw_json,
            cost_usd: None,
        },
        ExternalTurnUsage {
            tokens,
            reported_cost_usd: None,
        },
    )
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
        ThreadItem::AgentMessage { .. }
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
) -> mpsc::Receiver<ExternalEvent> {
    let (tx, out_rx) = mpsc::channel::<ExternalEvent>(512);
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
                            let (usage_upd, turn_usage) = translate_usage(&token_usage);
                            {
                                let mut s = sync.lock().unwrap_or_else(|e| e.into_inner());
                                s.last_turn_usage = Some(turn_usage);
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
                                "failed" => ExternalStopReason::Other(
                                    turn.error
                                        .map(|e| e.message)
                                        .unwrap_or_else(|| "turn failed".into()),
                                ),
                                other => ExternalStopReason::Other(other.to_string()),
                            };
                            let (done_tx, usage) = {
                                let mut s = sync.lock().unwrap_or_else(|e| e.into_inner());
                                s.active_turn_id = None;
                                (s.turn_done.take(), s.last_turn_usage.take())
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
                        }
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
    out_rx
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
        | CodexNotification::ServerRequestResolved { thread_id, .. } => thread_id.as_deref(),
        CodexNotification::ModelRerouted { .. }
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

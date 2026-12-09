//! [`ExternalSession`] implementation for OpenAI Codex `codex app-server` (#176).
//!
//! Composer options and modes live in [`super::config`]; the notification/request translation
//! lives in [`super::bridge`].

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use oort_codex_app_server::protocol::{
    ModelInfo, ThreadForkParams, ThreadGoalSetParams, TokenUsageBreakdown, TurnInterruptParams,
    TurnStartParams, TurnSteerParams, UserInput,
};
use oort_codex_app_server::{CodexClient, CodexError};
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;

use super::bridge::goal_snapshot_from_codex;
use super::config::{
    build_config_options, codex_capabilities, mode_to_codex_policies, sandbox_policy_json,
};
use crate::external_agent::driver::{
    ExternalCapabilities, ExternalConfigOption, ExternalConfigValue, ExternalDriverError,
    ExternalInputBlock, ExternalSession, ExternalSteerOutcome, ExternalTurnOutcome,
    ExternalTurnUsage, GoalAction, GoalSnapshot,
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
    /// Thread-cumulative usage from the latest `thread/tokenUsage/updated`.
    pub last_total: Option<TokenUsageBreakdown>,
    /// Thread-cumulative usage when the current turn started (`None` until known).
    pub turn_baseline: Option<TokenUsageBreakdown>,
    /// Latest non-retried `error` notification of the current turn, used when a failed
    /// `turn/completed` carries no error of its own.
    pub last_error: Option<String>,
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
            s.turn_baseline = s.last_total.clone();
            s.last_error = None;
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
            // `turn/completed` may already have arrived (and taken `turn_done`) before this
            // response: don't resurrect a finished turn for steer/cancel.
            if s.turn_done.is_some() {
                s.active_turn_id = Some(resp.turn.id.clone());
            }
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

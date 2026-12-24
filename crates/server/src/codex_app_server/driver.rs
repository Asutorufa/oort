//! [`ExternalSession`] implementation for OpenAI Codex `codex app-server` (#176).
//!
//! Composer options and modes live in [`super::config`]; the notification/request translation
//! lives in [`super::bridge`].

use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use oort_codex_app_server::protocol::{
    ModelInfo, RateLimitsSnapshot, ReviewStartParams, SkillMetadata, ThreadForkParams,
    ThreadGoalSetParams, TokenUsageBreakdown, TurnInterruptParams, TurnStartParams,
    TurnSteerParams, UserInput,
};
use oort_codex_app_server::{CodexClient, CodexError};
use serde_json::{Value, json};
use tokio::sync::{mpsc, oneshot};
use tokio_util::sync::CancellationToken;

use super::bridge::goal_snapshot_from_codex;
use super::commands::{self, SlashCommand};
use super::config::{
    build_config_options, codex_capabilities, mode_to_codex_policies, sandbox_policy_json,
};
use crate::external_agent::driver::{
    ExternalCapabilities, ExternalConfigOption, ExternalConfigValue, ExternalDriverError,
    ExternalInputBlock, ExternalSession, ExternalSteerOutcome, ExternalStopReason,
    ExternalTurnOutcome, ExternalTurnUsage, GoalAction, GoalSnapshot,
};
use crate::external_agent::events::{ExternalEvent, ExternalSessionInfoUpdate, ExternalUpdate};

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
    /// Account rate limits merged from `account/rateLimits/*` (updates are sparse).
    pub rate_limits: Option<RateLimitsSnapshot>,
    /// Ephemeral title threads (#181) → where their answer goes (taken once it came). The
    /// bridge shows nothing of them.
    pub title_threads: BTreeMap<String, Option<oneshot::Sender<String>>>,
    /// Title threads that are done: what they still send is dropped too.
    pub title_retired: BTreeSet<String>,
    /// `Compacted` was already said for the latest compaction: Codex may report one with both
    /// its `contextCompaction` item and `thread/compacted` (#183).
    pub compaction_reported: bool,
    /// Live skills list from `skills/list`, refreshed when `skills/changed` arrives.
    pub skills: Vec<SkillMetadata>,
}

struct SessionPrefs {
    cwd: String,
    models: Vec<ModelInfo>,
    model: Option<String>,
    effort: Option<String>,
    approval_policy: String,
    sandbox: String,
    /// Turns run in Codex's Plan collaboration mode.
    plan_mode: bool,
    /// Plan mode was used, so leaving it must be said explicitly: Codex keeps a thread's mode.
    plan_used: bool,
}

impl SessionPrefs {
    /// The `collaborationMode` for the next turn, once Plan mode is involved.
    fn collaboration_mode(&mut self) -> Result<Option<Value>, ExternalDriverError> {
        if !self.plan_mode && !self.plan_used {
            return Ok(None);
        }
        let model = self
            .model
            .clone()
            .or_else(|| {
                self.models
                    .iter()
                    .find(|m| m.is_default)
                    .or(self.models.first())
                    .map(|m| m.effective_id().to_string())
            })
            .ok_or_else(|| {
                ExternalDriverError::Backend("Plan mode needs a model; pick one first".into())
            })?;
        self.plan_used = true;
        Ok(Some(json!({
            "mode": if self.plan_mode { "plan" } else { "default" },
            "settings": {
                "model": model,
                "reasoning_effort": self.effort,
                "developer_instructions": null,
            },
        })))
    }

    fn config_options(&self) -> Vec<ExternalConfigOption> {
        build_config_options(
            &self.models,
            self.model.as_deref(),
            self.effort.as_deref(),
            &self.approval_policy,
            &self.sandbox,
            Some(self.plan_mode),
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
    /// The sender of the session's event stream, for commands answered without a turn.
    notes: mpsc::WeakSender<ExternalEvent>,
    /// A title is still to be generated (a new thread, or one Codex has no name for).
    title_wanted: AtomicBool,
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
        notes: mpsc::WeakSender<ExternalEvent>,
        title_wanted: bool,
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
                plan_mode: false,
                plan_used: false,
            }),
            sync,
            notes,
            title_wanted: AtomicBool::new(title_wanted),
        }
    }

    pub fn initial_config(&self) -> Vec<ExternalConfigOption> {
        self.prefs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .config_options()
    }

    /// Sends an update through the session's event stream, as if Codex had.
    async fn note(&self, update: ExternalUpdate) {
        if let Some(tx) = self.notes.upgrade() {
            let _ = tx.send(ExternalEvent::Update(update)).await;
        }
    }

    /// `turn/start` with the session's preferences, `skill` leading the input when set.
    async fn start_turn(
        &self,
        blocks: Vec<ExternalInputBlock>,
        skill: Option<UserInput>,
    ) -> Result<ExternalTurnOutcome, ExternalDriverError> {
        let params = {
            let mut p = self.prefs.lock().unwrap_or_else(|e| e.into_inner());
            let collaboration_mode = p.collaboration_mode()?;
            let mut input: Vec<UserInput> = skill.into_iter().collect();
            input.extend(input_blocks_to_codex(blocks));
            TurnStartParams {
                thread_id: self.thread_id.clone(),
                input,
                cwd: Some(p.cwd.clone()),
                approval_policy: Some(p.approval_policy.clone()),
                sandbox_policy: Some(sandbox_policy_json(&p.sandbox, &p.cwd)),
                model: p.model.clone(),
                effort: p.effort.clone(),
                summary: None,
                collaboration_mode,
                output_schema: None,
            }
        };
        self.run_turn(async {
            let resp = self.client.turn_start(params).await?;
            Ok(Some(resp.turn.id))
        })
        .await
    }

    /// Runs one Codex turn: `start` issues the request (returning the turn id when its response
    /// has one) and the outcome arrives with `turn/completed`.
    async fn run_turn(
        &self,
        start: impl Future<Output = Result<Option<String>, CodexError>>,
    ) -> Result<ExternalTurnOutcome, ExternalDriverError> {
        let (done_tx, done_rx) = oneshot::channel();
        {
            let mut s = self.sync.lock().unwrap_or_else(|e| e.into_inner());
            s.turn_done = Some(done_tx);
            s.last_turn_usage = None;
            s.tool_output_buf.clear();
            s.turn_baseline = s.last_total.clone();
            s.last_error = None;
        }
        let turn_id = start.await.map_err(|e| {
            let mut s = self.sync.lock().unwrap_or_else(|e| e.into_inner());
            s.turn_done = None;
            s.active_turn_id = None;
            map_codex_err(e)
        })?;
        {
            let mut s = self.sync.lock().unwrap_or_else(|e| e.into_inner());
            // `turn/completed` may already have arrived (and taken `turn_done`) before this
            // response: don't resurrect a finished turn for steer/cancel.
            if let Some(turn_id) = turn_id
                && s.turn_done.is_some()
            {
                s.active_turn_id = Some(turn_id);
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

    fn turn_active(&self) -> Option<bool> {
        Some(
            self.sync
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .active_turn_id
                .is_some(),
        )
    }

    fn is_closed(&self) -> bool {
        self.client.is_closed()
    }

    fn closed_token(&self) -> CancellationToken {
        self.client.closed_token()
    }

    async fn prompt(
        &self,
        mut blocks: Vec<ExternalInputBlock>,
    ) -> Result<ExternalTurnOutcome, ExternalDriverError> {
        let skills = self
            .sync
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .skills
            .clone();
        let Some(cmd) = commands::take(&mut blocks, &skills) else {
            return self.start_turn(blocks, None).await;
        };
        match cmd {
            SlashCommand::Review(target) => {
                let params = ReviewStartParams {
                    thread_id: self.thread_id.clone(),
                    target,
                    delivery: Some("inline".into()),
                };
                self.run_turn(async {
                    let resp = self.client.review_start(params).await?;
                    Ok(Some(resp.turn.id))
                })
                .await
            }
            SlashCommand::Compact => {
                let compacted = self
                    .run_turn(async {
                        self.client.thread_compact_start(&self.thread_id).await?;
                        Ok(None)
                    })
                    .await?;
                // Messages sent along with it (after one that failed, say) are still to be
                // answered.
                let more = blocks
                    .iter()
                    .any(|b| !matches!(b, ExternalInputBlock::Text(t) if t.trim().is_empty()));
                if !more || compacted.stop_reason != ExternalStopReason::EndTurn {
                    return Ok(compacted);
                }
                let mut outcome = self.prompt(blocks).await?;
                outcome.add_usage(compacted.usage);
                Ok(outcome)
            }
            SlashCommand::Plan => {
                let options = {
                    let mut p = self.prefs.lock().unwrap_or_else(|e| e.into_inner());
                    p.plan_mode = true;
                    p.config_options()
                };
                self.note(ExternalUpdate::ConfigOptions(options)).await;
                if blocks.is_empty() {
                    self.note(ExternalUpdate::AgentTextDelta(
                        "Plan mode is on: Codex plans before changing anything. Switch back with \
                         the Collaboration option."
                            .into(),
                    ))
                    .await;
                    return Ok(ExternalTurnOutcome::new(ExternalStopReason::EndTurn));
                }
                self.start_turn(blocks, None).await
            }
            SlashCommand::Goal(action) => {
                let text = match action {
                    None => {
                        let resp = self
                            .client
                            .thread_goal_get(&self.thread_id)
                            .await
                            .map_err(map_codex_err)?;
                        match resp.goal {
                            Some(g) => format!("Goal ({}): {}", g.status, g.objective),
                            None => "No goal is set. Set one with `/goal <objective>`.".into(),
                        }
                    }
                    Some(action) => {
                        let reply = match &action {
                            GoalAction::Set { objective } => format!("Goal set: {objective}"),
                            GoalAction::Pause => "Goal paused.".into(),
                            GoalAction::Resume => "Goal resumed.".into(),
                            GoalAction::Clear => "Goal cleared.".into(),
                        };
                        let goal = self.control_goal(action).await?;
                        self.note(ExternalUpdate::SessionInfo(ExternalSessionInfoUpdate {
                            title: None,
                            goal: Some(goal),
                        }))
                        .await;
                        reply
                    }
                };
                self.note(ExternalUpdate::AgentTextDelta(text)).await;
                Ok(ExternalTurnOutcome::new(ExternalStopReason::EndTurn))
            }
            SlashCommand::Skill { name, path } => {
                self.start_turn(blocks, Some(UserInput::Skill { name, path }))
                    .await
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
            "collaboration_mode" => p.plan_mode = val == "plan",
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

    /// The probe's flags, so the session list and fork stay available once connected.
    fn raw_capabilities(&self) -> Value {
        super::config::capabilities_json(self.caps.prompt.image)
    }

    async fn generate_title(&self, opening: &str) -> Result<Option<String>, ExternalDriverError> {
        if !self.title_wanted.swap(false, Ordering::SeqCst) {
            return Ok(None);
        }
        let (small, current, cwd) = {
            let p = self.prefs.lock().unwrap_or_else(|e| e.into_inner());
            let current = p.model.clone().or_else(|| {
                p.models
                    .iter()
                    .find(|m| m.is_default)
                    .map(|m| m.effective_id().to_string())
            });
            (
                super::title::title_model(&p.models, current.as_deref()),
                current,
                p.cwd.clone(),
            )
        };
        Ok(super::title::generate(&self.client, &self.sync, small, current, &cwd, opening).await)
    }

    async fn set_title(&self, title: &str) -> Result<(), ExternalDriverError> {
        self.client
            .thread_name_set(&self.thread_id, title)
            .await
            .map(|_| ())
            .map_err(map_codex_err)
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

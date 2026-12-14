//! The loop: `step()` advances [`Phase`] by one transition; `run_loop()` drives it.
//!
//! ```text
//!            ┌──────── steer / interrupt / hook-appended msgs ───────┐
//!            ▼                                                       │
//!  Idle ──► Ready ──LLM──► (tool calls?) ──yes──► ToolsPending ──hooks──► AwaitingApproval
//!   ▲         │                 │no                    │approved              │ human decision
//!   │         │ interrupt       ▼                      ▼                      │
//!   │         └─► Ready   pending steers? ──yes──► Ready ◄── execute tools ◄──┘
//!   └──────────────────────────no
//! ```

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use oort_llm::{ChatRequest, ChatResponse, Message, ToolCall, ToolResult};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::compact::Compactor;
use crate::context::{ContextManager, DefaultContextManager};
use crate::error::AgentError;
use crate::hook::{BeforeLlm, HookAction, HookChain, LoopHook};
use crate::io::{AgentEvent, ApprovalDecision, EventSink, Inbox, InterruptPoint, PhaseKind};
use crate::metrics::{LlmCallStats, RequestSummary};
use crate::model::ModelClient;
use crate::output::OutputGuard;
use crate::state::{AgentState, Phase, ToolDecision};
use crate::tool::{FrozenToolset, Resolution, ToolExecutor};

/// Model-visible text for calls that never produced a real result because of an interrupt.
pub const INTERRUPTED_TOOL_RESULT: &str =
    "Tool execution was interrupted by the user before it completed. No result is available.";

/// What the caller should do after a [`Agent::step`].
#[derive(Debug, Clone, PartialEq)]
pub enum StepOutcome {
    /// More work is ready; call `step` again.
    Continue,
    /// Paused: these calls need `LoopInput::Approval`. The state can be persisted and resumed.
    NeedsApproval(Vec<ToolCall>),
    /// The model finished; waiting for new user input.
    Completed,
    /// A hook stopped the session.
    Halted(String),
}

/// Where the blocks of one LLM call belong: its turn number and its message seq.
#[derive(Debug, Clone, Copy)]
pub(super) struct BlockIds {
    step: u32,
    seq: usize,
}

impl BlockIds {
    pub(super) fn text(self) -> String {
        format!("{}:text", self.seq)
    }

    pub(super) fn thinking(self) -> String {
        format!("{}:thinking", self.seq)
    }

    pub(super) fn tool(self) -> String {
        format!("{}:tool", self.seq)
    }
}

/// Arguments of one call of the stream, for tools whose arguments are relayed as they arrive.
#[derive(Default)]
pub(super) struct ArgsDraft {
    id: String,
    name: String,
    /// Not yet relayed (the id or name may come after the first fragment).
    pending: String,
}

/// Timing of one streamed LLM call.
#[derive(Debug, Clone, Copy)]
pub(super) struct StreamTiming {
    ttft_ms: Option<u64>,
    latency_ms: u64,
    thinking_ms: Option<u64>,
}

/// The full text of a result that was shortened, kept until the turn's results are committed
/// (the per-turn budget may shorten it further).
pub(super) struct Oversized {
    original: String,
    output_id: Option<String>,
}

/// The results of one batch of tool calls, in call order.
pub(super) struct Batch {
    results: Vec<Option<ToolResult>>,
    oversized: Vec<Option<Oversized>>,
    /// Byte cap of each single result.
    call_budget: usize,
}

/// The agent engine. Stateless across sessions: all session data lives in [`AgentState`].
pub struct Agent {
    pub(super) model: Arc<dyn ModelClient>,
    pub(super) executor: Arc<dyn ToolExecutor>,
    pub(super) tools: FrozenToolset,
    pub(super) context: Arc<dyn ContextManager>,
    pub(super) compactor: Option<Arc<dyn Compactor>>,
    pub(super) hooks: HookChain,
    pub(super) events: EventSink,
    pub(super) session_cancel: CancellationToken,
    pub(super) output_guard: OutputGuard,
    pub(super) streamed_args: BTreeSet<String>,
    pub(super) prompter: Option<crate::prompter::SharedPrompter>,
}

/// Builder for [`Agent`].
pub struct AgentBuilder {
    model: Arc<dyn ModelClient>,
    executor: Arc<dyn ToolExecutor>,
    context: Arc<dyn ContextManager>,
    compactor: Option<Arc<dyn Compactor>>,
    hooks: HookChain,
    events: EventSink,
    session_cancel: CancellationToken,
    output_guard: OutputGuard,
    streamed_args: BTreeSet<String>,
    prompter: Option<crate::prompter::SharedPrompter>,
}

impl AgentBuilder {
    /// Lets running tools ask the user questions (MCP elicitation). Without one they are
    /// declined.
    pub fn user_prompter(mut self, prompter: crate::prompter::SharedPrompter) -> Self {
        self.prompter = Some(prompter);
        self
    }

    /// Tools whose argument text is relayed as [`AgentEvent::ToolArgsDelta`] while the model
    /// writes it (UI tools that can render a partial call). History is unaffected.
    pub fn stream_tool_arguments<I: IntoIterator<Item = S>, S: Into<String>>(
        mut self,
        names: I,
    ) -> Self {
        self.streamed_args = names.into_iter().map(Into::into).collect();
        self
    }

    /// Output budgets and cache. The default truncates at [`crate::OutputLimits::default`]
    /// without caching.
    pub fn output_guard(mut self, guard: OutputGuard) -> Self {
        self.output_guard = guard;
        self
    }

    pub fn context_manager(mut self, context: Arc<dyn ContextManager>) -> Self {
        self.context = context;
        self
    }

    pub fn compactor(mut self, compactor: Arc<dyn Compactor>) -> Self {
        self.compactor = Some(compactor);
        self
    }

    pub fn hook(mut self, hook: Arc<dyn LoopHook>) -> Self {
        self.hooks.push(hook);
        self
    }

    pub fn events(mut self, tx: mpsc::Sender<AgentEvent>) -> Self {
        self.events = EventSink::new(tx);
        self
    }

    pub fn session_cancel(mut self, token: CancellationToken) -> Self {
        self.session_cancel = token;
        self
    }

    /// Freezes the tool catalog (sorted by name) and builds the agent.
    pub fn build(self) -> Result<Agent, AgentError> {
        Ok(Agent {
            tools: FrozenToolset::freeze(self.executor.as_ref())?,
            model: self.model,
            executor: self.executor,
            context: self.context,
            compactor: self.compactor,
            hooks: self.hooks,
            events: self.events,
            session_cancel: self.session_cancel,
            output_guard: self.output_guard,
            streamed_args: self.streamed_args,
            prompter: self.prompter,
        })
    }
}

impl Agent {
    pub fn builder(model: Arc<dyn ModelClient>, executor: Arc<dyn ToolExecutor>) -> AgentBuilder {
        AgentBuilder {
            model,
            executor,
            context: Arc::new(DefaultContextManager::default()),
            compactor: None,
            hooks: HookChain::default(),
            events: EventSink::none(),
            session_cancel: CancellationToken::new(),
            output_guard: OutputGuard::default(),
            streamed_args: BTreeSet::new(),
            prompter: None,
        }
    }

    pub fn session_cancel(&self) -> &CancellationToken {
        &self.session_cancel
    }

    pub fn tools(&self) -> &FrozenToolset {
        &self.tools
    }

    /// The request the next LLM call would send (useful for inspection and tests).
    pub fn preview_request(&self, state: &AgentState) -> ChatRequest {
        self.context.build_request(state, &self.tools)
    }

    /// Creates a session state with this agent's tool catalog frozen into it.
    pub fn new_state(&self, system_prompt: impl Into<String>, initial: Vec<Message>) -> AgentState {
        AgentState::with_tools(system_prompt, initial, &self.tools)
    }

    /// Drives `step` for the lifetime of the session. Waits on the inbox while idle or awaiting
    /// approval. Returns `Ok` on `Shutdown`, closed inbox, or halt; `Err` on fatal errors
    /// (the state stays consistent and can be resumed).
    pub async fn run_loop(
        &self,
        state: &mut AgentState,
        inbox: &mut Inbox,
    ) -> Result<(), AgentError> {
        loop {
            let outcome = self.step(state, inbox).await?;
            if inbox.shutdown_requested() {
                return Ok(());
            }
            match outcome {
                StepOutcome::Continue => {}
                StepOutcome::Halted(_) => return Ok(()),
                StepOutcome::Completed => {
                    // Inputs absorbed mid-step still need a step to act on them.
                    if inbox.has_pending()
                        || state.compaction_requested
                        || !state.pending_steers.is_empty()
                    {
                        continue;
                    }
                    let got_input = tokio::select! {
                        _ = self.session_cancel.cancelled() => return Err(AgentError::Cancelled),
                        got = inbox.wait_input() => got,
                    };
                    // Input that arrives between turns starts the next one: it is not queued.
                    inbox.unannounced_steers();
                    if !got_input || inbox.shutdown_requested() {
                        return Ok(());
                    }
                }
                StepOutcome::NeedsApproval(_) => {
                    // Only re-enter immediately for new inbox items; already-absorbed
                    // pending_steers cannot resolve human approvals and would spin here.
                    if inbox.has_pending() {
                        continue;
                    }
                    let got_input = tokio::select! {
                        _ = self.session_cancel.cancelled() => return Err(AgentError::Cancelled),
                        got = inbox.wait_input() => got,
                    };
                    if !got_input || inbox.shutdown_requested() {
                        return Ok(());
                    }
                    // When only user-input prompts (`ask_user`) are waiting, a steer
                    // dismisses them and runs immediately instead of queuing.
                    let steers = inbox.unannounced_steers();
                    if !only_awaiting_user_input(&state.phase) {
                        for text in steers {
                            self.events.emit(AgentEvent::SteerQueued { text }).await;
                        }
                    }
                }
            }
        }
    }

    /// Waits for one input mid-step and announces the steers it buffered.
    pub(super) async fn pump(&self, inbox: &mut Inbox) {
        inbox.pump().await;
        for text in inbox.unannounced_steers() {
            self.events.emit(AgentEvent::SteerQueued { text }).await;
        }
    }

    /// Advances the state machine by one transition.
    pub async fn step(
        &self,
        state: &mut AgentState,
        inbox: &mut Inbox,
    ) -> Result<StepOutcome, AgentError> {
        state.bind_tools(self.tools.definitions())?;
        if self.session_cancel.is_cancelled() {
            return Err(AgentError::Cancelled);
        }
        // Inputs that arrived between steps are plain buffered inputs: nothing to cancel yet.
        inbox.drain_ready();
        if matches!(state.phase, Phase::AwaitingApproval { .. })
            && !only_awaiting_user_input(&state.phase)
        {
            for text in inbox.unannounced_steers() {
                self.events.emit(AgentEvent::SteerQueued { text }).await;
            }
        }
        absorb_controls(state, inbox);
        let turn_cancel = self.session_cancel.child_token();
        inbox.begin_turn(turn_cancel.clone());

        let prev_phase = std::mem::discriminant(&state.phase);
        let outcome = match state.phase.clone() {
            Phase::Ready => self.step_ready(state, inbox, &turn_cancel).await,
            Phase::ToolsPending { calls } => {
                self.step_tools_pending(state, inbox, calls, &turn_cancel)
                    .await
            }
            Phase::AwaitingApproval { calls, decisions } => {
                self.step_awaiting_approval(state, inbox, calls, decisions, &turn_cancel)
                    .await
            }
            Phase::Idle => self.step_idle(state, inbox, &turn_cancel).await,
            Phase::Halted { reason } => Ok(StepOutcome::Halted(reason)),
        };
        // Whatever happened (including errors), buffered steers/compaction requests are moved
        // into the serializable state so they survive a persist/resume.
        absorb_controls(state, inbox);
        let persisted = self.hooks.after_step(state).await;
        match (outcome, persisted) {
            (Ok(o), Ok(())) => {
                // Emit quiescent/terminal events only after `after_step` has committed the
                // updated messages and phase, so any snapshot fetch triggered by these events
                // is guaranteed to observe the committed state.
                if prev_phase != std::mem::discriminant(&state.phase) {
                    match &o {
                        StepOutcome::Completed => {
                            self.events.emit(AgentEvent::Completed).await;
                        }
                        StepOutcome::NeedsApproval(calls) => {
                            self.events
                                .emit(AgentEvent::ApprovalRequired {
                                    calls: calls.clone(),
                                })
                                .await;
                        }
                        StepOutcome::Halted(reason) => {
                            self.events
                                .emit(AgentEvent::Halted {
                                    reason: reason.clone(),
                                })
                                .await;
                        }
                        StepOutcome::Continue => {}
                    }
                }
                Ok(o)
            }
            (Ok(_), Err(e)) => Err(e),
            (Err(e), Ok(())) => Err(e),
            (Err(e), Err(hook_err)) => {
                tracing::error!(error = %hook_err, "after_step hook failed after a step error");
                Err(e)
            }
        }
    }

    // ----- phases -----------------------------------------------------------------------

    pub(super) async fn step_ready(
        &self,
        state: &mut AgentState,
        inbox: &mut Inbox,
        turn_cancel: &CancellationToken,
    ) -> Result<StepOutcome, AgentError> {
        self.apply_reset(state, inbox).await;
        // Epoch compaction happens only here, before a request is built.
        if self.maybe_compact(state, inbox, turn_cancel).await? {
            self.flush_user_inputs(state, inbox).await;
            return Ok(StepOutcome::Continue);
        }
        self.flush_user_inputs(state, inbox).await;

        let mut ctx = BeforeLlm::new(state);
        let action = self.hooks.before_llm(&mut ctx).await;
        for msg in ctx.into_appended() {
            state.push_message(msg);
        }
        match action {
            HookAction::Continue => {}
            HookAction::Halt(reason) => return Ok(self.halt(state, reason).await),
            HookAction::EndTurn(reason) => {
                tracing::info!(%reason, "turn ended by a hook");
                self.set_phase(state, Phase::Idle).await;
                return Ok(StepOutcome::Completed);
            }
        }

        state.turn += 1;
        self.events
            .emit(AgentEvent::TurnStarted { turn: state.turn })
            .await;
        let request = self.context.build_request(state, &self.tools);
        let summary = RequestSummary::of(&request);
        // Nothing is appended while streaming, so the reply will land at this seq.
        let blocks = BlockIds {
            step: state.turn,
            seq: state.messages().len(),
        };

        let Some((response, timing)) = self
            .stream_turn(request, blocks, inbox, turn_cancel)
            .await?
        else {
            // Interrupted mid-stream: the partial assistant output is discarded (never committed).
            if self.session_cancel.is_cancelled() {
                return Err(AgentError::Cancelled);
            }
            self.events
                .emit(AgentEvent::Interrupted {
                    during: InterruptPoint::LlmStream,
                })
                .await;
            self.flush_user_inputs(state, inbox).await;
            return Ok(StepOutcome::Continue);
        };

        self.commit_response(state, inbox, response, summary, timing)
            .await
    }

    pub(super) async fn commit_response(
        &self,
        state: &mut AgentState,
        inbox: &mut Inbox,
        response: ChatResponse,
        request: RequestSummary,
        timing: StreamTiming,
    ) -> Result<StepOutcome, AgentError> {
        state.usage.llm_calls += 1;
        if let Some(usage) = &response.usage {
            state.usage.record(usage);
            self.events
                .emit(AgentEvent::Usage {
                    usage: usage.clone(),
                })
                .await;
        }
        let message = response.clone().into_assistant_message();
        state.push_message(message.clone());
        self.events
            .emit(AgentEvent::AssistantMessage { message })
            .await;
        let stats = LlmCallStats {
            turn: state.turn,
            seq: state.messages().len() - 1,
            ttft_ms: timing.ttft_ms,
            latency_ms: timing.latency_ms,
            thinking_ms: timing.thinking_ms,
            usage: response.usage.clone(),
            request,
        };
        self.hooks.on_llm_call(&stats).await;
        self.events
            .emit(AgentEvent::LlmCall {
                stats: Box::new(stats),
            })
            .await;

        let calls = response.tool_calls.clone();
        let action = self.hooks.after_llm(state, &response).await;
        absorb_controls(state, inbox);

        if let HookAction::Halt(reason) = action {
            // Keep the protocol valid: every tool call gets a result even when halting.
            for call in &calls {
                let r = ToolResult::error(
                    &call.id,
                    Some(&call.name),
                    format!("Not executed: {reason}"),
                );
                self.commit_result(state, r).await;
            }
            return Ok(self.halt(state, reason).await);
        }
        if !calls.is_empty() {
            self.set_phase(state, Phase::ToolsPending { calls }).await;
            return Ok(StepOutcome::Continue);
        }
        // The model wants to stop, but queued steers keep the loop going.
        if self.flush_user_inputs(state, inbox).await {
            self.set_phase(state, Phase::Ready).await;
            return Ok(StepOutcome::Continue);
        }
        self.set_phase(state, Phase::Idle).await;
        Ok(StepOutcome::Completed)
    }

    pub(super) async fn step_tools_pending(
        &self,
        state: &mut AgentState,
        inbox: &mut Inbox,
        calls: Vec<ToolCall>,
        turn_cancel: &CancellationToken,
    ) -> Result<StepOutcome, AgentError> {
        if !inbox.interrupts.is_empty() {
            return Ok(self
                .abort_tools(state, inbox, &calls, InterruptPoint::ToolExecution)
                .await);
        }
        // Lazily connected backends connect now, so their calls resolve to what they run.
        self.executor.prepare(&calls).await;
        let mut decisions = BTreeMap::new();
        for call in &calls {
            // Hooks judge what a proxy call would actually run.
            let decision = match self.executor.resolve(call) {
                Some(Resolution::Reject(error)) => ToolDecision::Rejected { error },
                Some(Resolution::Proxy { call, read_only }) => {
                    self.hooks.before_tool(state, &call, read_only).await
                }
                None => {
                    let read_only = self.tools.is_read_only(&call.name);
                    self.hooks.before_tool(state, call, read_only).await
                }
            };
            decisions.insert(call.id.clone(), decision);
        }
        let pending = unresolved(&calls, &decisions);
        if !pending.is_empty() {
            self.set_phase(state, Phase::AwaitingApproval { calls, decisions })
                .await;
            return Ok(StepOutcome::NeedsApproval(pending));
        }
        self.execute_tools(state, inbox, calls, decisions, turn_cancel)
            .await
    }

    pub(super) async fn step_awaiting_approval(
        &self,
        state: &mut AgentState,
        inbox: &mut Inbox,
        calls: Vec<ToolCall>,
        mut decisions: BTreeMap<String, ToolDecision>,
        turn_cancel: &CancellationToken,
    ) -> Result<StepOutcome, AgentError> {
        let mut decided = false;
        for (call_id, decision) in std::mem::take(&mut inbox.approvals) {
            let Some(slot) = decisions.get_mut(&call_id) else {
                continue;
            };
            *slot = match (&*slot, decision) {
                (ToolDecision::NeedHumanApproval { .. }, ApprovalDecision::Approve) => {
                    ToolDecision::Approve
                }
                (ToolDecision::NeedUserInput { .. }, ApprovalDecision::Answer { content }) => {
                    ToolDecision::Answered { content }
                }
                (ToolDecision::NeedUserInput { .. }, ApprovalDecision::Dismiss { content }) => {
                    inbox.end_turn = true;
                    ToolDecision::Answered { content }
                }
                (
                    ToolDecision::NeedHumanApproval { .. } | ToolDecision::NeedUserInput { .. },
                    ApprovalDecision::Deny { reason },
                ) => ToolDecision::Deny { reason },
                // Mismatched decisions (approve an input, answer an approval) are ignored.
                _ => continue,
            };
            decided = true;
        }
        if !inbox.interrupts.is_empty() {
            return Ok(self
                .abort_tools(state, inbox, &calls, InterruptPoint::Approval)
                .await);
        }
        // If only user-input prompts (e.g. `ask_user`) remain unresolved and the user sent
        // a direct message, treat them as skipped so the new message is not blocked.
        let has_human_approval = decisions
            .values()
            .any(|d| matches!(d, ToolDecision::NeedHumanApproval { .. }));
        if !has_human_approval && !state.pending_steers.is_empty() {
            for slot in decisions.values_mut() {
                if matches!(slot, ToolDecision::NeedUserInput { .. }) {
                    *slot = ToolDecision::Deny {
                        reason: "Skipped: user replied directly".into(),
                    };
                }
            }
        }
        let pending = unresolved(&calls, &decisions);
        if !pending.is_empty() {
            let phase = Phase::AwaitingApproval { calls, decisions };
            if decided {
                // Announced, so that hosts drop the answered call from what is pending.
                self.set_phase(state, phase).await;
            } else {
                state.phase = phase;
            }
            return Ok(StepOutcome::NeedsApproval(pending));
        }
        // Leave AwaitingApproval and persist before running tools so snapshots,
        // approval cards, and tray status stop showing NeedsApproval while tools run.
        state.phase = Phase::ToolsPending {
            calls: calls.clone(),
        };
        self.hooks.after_step(state).await?;
        let kind = PhaseKind::ToolsPending;
        self.events
            .emit(AgentEvent::PhaseChanged { phase: kind })
            .await;
        self.execute_tools(state, inbox, calls, decisions, turn_cancel)
            .await
    }

    pub(super) async fn step_idle(
        &self,
        state: &mut AgentState,
        inbox: &mut Inbox,
        turn_cancel: &CancellationToken,
    ) -> Result<StepOutcome, AgentError> {
        if state.compaction_requested {
            self.maybe_compact(state, inbox, turn_cancel).await?;
        }
        if self.flush_user_inputs(state, inbox).await {
            self.set_phase(state, Phase::Ready).await;
            return Ok(StepOutcome::Continue);
        }
        Ok(StepOutcome::Completed)
    }
}

mod compact;
mod stream;
mod tools;

use compact::*;
use tools::*;

fn only_awaiting_user_input(phase: &Phase) -> bool {
    let Phase::AwaitingApproval { decisions, .. } = phase else {
        return false;
    };
    let mut has_input = false;
    for d in decisions.values() {
        match d {
            ToolDecision::NeedHumanApproval { .. } => return false,
            ToolDecision::NeedUserInput { .. } => has_input = true,
            _ => {}
        }
    }
    has_input
}

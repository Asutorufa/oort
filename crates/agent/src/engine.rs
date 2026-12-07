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
use std::time::Duration;

use futures_util::StreamExt;
use oort_llm::{
    ChatRequest, ChatResponse, ContentPart, Message, Role, StreamEvent, ToolCall, ToolResult,
};
use tokio::sync::mpsc;
use tokio::task::JoinSet;
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

use crate::compact::{CompactionInput, Compactor};
use crate::context::{ContextManager, DefaultContextManager};
use crate::error::AgentError;
use crate::hook::{BeforeLlm, HookAction, HookChain, LoopHook};
use crate::io::{AgentEvent, ApprovalDecision, EventSink, Inbox, InterruptPoint, PhaseKind};
use crate::metrics::{LlmCallStats, RequestSummary};
use crate::model::ModelClient;
use crate::output::{OutputGuard, READ_TOOL_OUTPUT};
use crate::state::{AgentState, CompactionCheckpoint, Phase, ToolDecision};
use crate::stream::TurnAccumulator;
use crate::tool::{
    CoalescedOutput, FrozenToolset, INVALID_ARGUMENTS_KEY, Resolution, ToolContext, ToolExecutor,
};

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
struct BlockIds {
    step: u32,
    seq: usize,
}

impl BlockIds {
    fn text(self) -> String {
        format!("{}:text", self.seq)
    }

    fn thinking(self) -> String {
        format!("{}:thinking", self.seq)
    }

    fn tool(self) -> String {
        format!("{}:tool", self.seq)
    }
}

/// Arguments of one call of the stream, for tools whose arguments are relayed as they arrive.
#[derive(Default)]
struct ArgsDraft {
    id: String,
    name: String,
    /// Not yet relayed (the id or name may come after the first fragment).
    pending: String,
}

/// Timing of one streamed LLM call.
#[derive(Debug, Clone, Copy)]
struct StreamTiming {
    ttft_ms: Option<u64>,
    latency_ms: u64,
    thinking_ms: Option<u64>,
}

/// The full text of a result that was shortened, kept until the turn's results are committed
/// (the per-turn budget may shorten it further).
struct Oversized {
    original: String,
    output_id: Option<String>,
}

/// The results of one batch of tool calls, in call order.
struct Batch {
    results: Vec<Option<ToolResult>>,
    oversized: Vec<Option<Oversized>>,
    /// Byte cap of each single result.
    call_budget: usize,
}

/// The agent engine. Stateless across sessions: all session data lives in [`AgentState`].
pub struct Agent {
    model: Arc<dyn ModelClient>,
    executor: Arc<dyn ToolExecutor>,
    tools: FrozenToolset,
    context: Arc<dyn ContextManager>,
    compactor: Option<Arc<dyn Compactor>>,
    hooks: HookChain,
    events: EventSink,
    session_cancel: CancellationToken,
    output_guard: OutputGuard,
    streamed_args: BTreeSet<String>,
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
}

impl AgentBuilder {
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
    async fn pump(&self, inbox: &mut Inbox) {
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

    async fn step_ready(
        &self,
        state: &mut AgentState,
        inbox: &mut Inbox,
        turn_cancel: &CancellationToken,
    ) -> Result<StepOutcome, AgentError> {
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
        if let HookAction::Halt(reason) = action {
            return Ok(self.halt(state, reason).await);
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

    async fn commit_response(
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

    async fn step_tools_pending(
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

    async fn step_awaiting_approval(
        &self,
        state: &mut AgentState,
        inbox: &mut Inbox,
        calls: Vec<ToolCall>,
        mut decisions: BTreeMap<String, ToolDecision>,
        turn_cancel: &CancellationToken,
    ) -> Result<StepOutcome, AgentError> {
        let mut decided = false;
        for (call_id, decision) in inbox.approvals.drain(..) {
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

    async fn step_idle(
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

    // ----- LLM streaming ----------------------------------------------------------------

    /// Streams one turn. Returns `Ok(None)` if `turn_cancel` fired (partial output discarded).
    async fn stream_turn(
        &self,
        request: ChatRequest,
        blocks: BlockIds,
        inbox: &mut Inbox,
        turn_cancel: &CancellationToken,
    ) -> Result<Option<(ChatResponse, StreamTiming)>, AgentError> {
        let started = Instant::now();
        let mut first_content: Option<Duration> = None;
        let open = self.model.stream(request);
        tokio::pin!(open);
        let mut stream = loop {
            tokio::select! {
                biased;
                _ = turn_cancel.cancelled() => return Ok(None),
                _ = self.pump(inbox) => {}
                r = &mut open => break r?,
            }
        };

        let mut acc = TurnAccumulator::default();
        let mut thinking_since: Option<Instant> = None;
        let mut thinking_ms: Option<u64> = None;
        let mut drafts: BTreeMap<usize, ArgsDraft> = BTreeMap::new();
        loop {
            tokio::select! {
                biased;
                _ = turn_cancel.cancelled() => return Ok(None),
                _ = self.pump(inbox) => {}
                item = stream.next() => match item {
                    None => break,
                    Some(Err(e)) => return Err(e.into()),
                    Some(Ok(event)) => {
                        if first_content.is_none() && matches!(
                            event,
                            StreamEvent::TextDelta(_)
                                | StreamEvent::ThinkingDelta(_)
                                | StreamEvent::ToolCallStart { .. }
                                | StreamEvent::ServerToolUse { .. }
                        ) {
                            first_content = Some(started.elapsed());
                        }
                        if matches!(
                            event,
                            StreamEvent::TextDelta(_)
                                | StreamEvent::ToolCallStart { .. }
                                | StreamEvent::ServerToolUse { .. }
                                | StreamEvent::Done { .. }
                        ) {
                            self.end_thinking(blocks, &mut thinking_since, &mut thinking_ms).await;
                        }
                        match &event {
                            StreamEvent::TextDelta(d) => {
                                self.events.emit(AgentEvent::TextDelta {
                                    step_index: blocks.step,
                                    block_id: blocks.text(),
                                    delta: d.clone(),
                                }).await
                            }
                            StreamEvent::ThinkingDelta(d) => {
                                thinking_since.get_or_insert_with(Instant::now);
                                self.events.emit(AgentEvent::ThinkingDelta {
                                    step_index: blocks.step,
                                    block_id: blocks.thinking(),
                                    delta: d.clone(),
                                }).await
                            }
                            StreamEvent::ServerToolUse { id, name, action, input, .. } => {
                                self.events.emit(AgentEvent::ServerToolUse {
                                    block_id: blocks.text(),
                                    id: id.clone(),
                                    name: name.clone(),
                                    action: action.clone(),
                                    input: input.clone(),
                                }).await
                            }
                            StreamEvent::ServerToolResult { tool_use_id, name, summary, is_error, .. } => {
                                self.events.emit(AgentEvent::ServerToolResult {
                                    block_id: blocks.text(),
                                    tool_use_id: tool_use_id.clone(),
                                    name: name.clone(),
                                    summary: summary.clone(),
                                    is_error: *is_error,
                                }).await
                            }
                            StreamEvent::Citation(citation) => {
                                self.events.emit(AgentEvent::Citation {
                                    block_id: blocks.text(),
                                    citation: citation.clone(),
                                }).await
                            }
                            StreamEvent::ToolCallStart { index, id, name } => {
                                let draft = drafts.entry(*index).or_default();
                                if !id.is_empty() {
                                    draft.id = id.clone();
                                }
                                if !name.is_empty() {
                                    draft.name = name.clone();
                                }
                                self.relay_args(blocks, draft).await;
                            }
                            StreamEvent::ToolCallDelta { index, arguments_delta } if !self.streamed_args.is_empty() => {
                                let draft = drafts.entry(*index).or_default();
                                // Calls of other tools are not buffered once their name is known.
                                if draft.name.is_empty() || self.streamed_args.contains(&draft.name) {
                                    draft.pending.push_str(arguments_delta);
                                    self.relay_args(blocks, draft).await;
                                }
                            }
                            _ => {}
                        }
                        acc.push(&event);
                    }
                },
            }
        }
        self.end_thinking(blocks, &mut thinking_since, &mut thinking_ms)
            .await;
        let timing = StreamTiming {
            ttft_ms: first_content.map(|d| d.as_millis() as u64),
            latency_ms: started.elapsed().as_millis() as u64,
            thinking_ms,
        };
        Ok(Some((acc.finish(), timing)))
    }

    async fn relay_args(&self, blocks: BlockIds, draft: &mut ArgsDraft) {
        if draft.id.is_empty()
            || draft.pending.is_empty()
            || !self.streamed_args.contains(&draft.name)
        {
            return;
        }
        self.events
            .emit(AgentEvent::ToolArgsDelta {
                block_id: blocks.tool(),
                call_id: draft.id.clone(),
                name: draft.name.clone(),
                delta: std::mem::take(&mut draft.pending),
            })
            .await;
    }

    /// Closes the open reasoning span, if any. A provider that resumes reasoning within the
    /// same call opens another span of the same block; the durations add up.
    async fn end_thinking(
        &self,
        blocks: BlockIds,
        since: &mut Option<Instant>,
        total_ms: &mut Option<u64>,
    ) {
        let Some(since) = since.take() else {
            return;
        };
        let duration_ms = total_ms.unwrap_or(0) + since.elapsed().as_millis() as u64;
        *total_ms = Some(duration_ms);
        self.events
            .emit(AgentEvent::ThinkingEnd {
                block_id: blocks.thinking(),
                duration_ms,
            })
            .await;
    }

    // ----- tools -----------------------------------------------------------------------

    /// Runs approved calls (read-only runs concurrently, others sequentially), then commits
    /// exactly one result per call in the original order. Interrupted/unstarted calls get
    /// synthetic error results so every `tool_call_id` is answered before any user message.
    async fn execute_tools(
        &self,
        state: &mut AgentState,
        inbox: &mut Inbox,
        calls: Vec<ToolCall>,
        decisions: BTreeMap<String, ToolDecision>,
        turn_cancel: &CancellationToken,
    ) -> Result<StepOutcome, AgentError> {
        let mut batch = Batch {
            results: vec![None; calls.len()],
            oversized: calls.iter().map(|_| None).collect(),
            call_budget: self.output_guard.call_budget(state.last_context_usage()),
        };
        let results = &mut batch.results;
        for (i, call) in calls.iter().enumerate() {
            if let Some(ToolDecision::Deny { reason }) = decisions.get(&call.id) {
                results[i] = Some(ToolResult::error(
                    &call.id,
                    Some(&call.name),
                    format!("Tool call denied: {reason}"),
                ));
            } else if let Some(ToolDecision::Answered { content }) = decisions.get(&call.id) {
                // The user's answer is the result; the tool itself never runs.
                results[i] = Some(ToolResult::ok(&call.id, Some(&call.name), content.clone()));
            } else if let Some(ToolDecision::Rejected { error }) = decisions.get(&call.id) {
                results[i] = Some(ToolResult::error(&call.id, Some(&call.name), error.clone()));
            } else if let Some(raw) = call.arguments.get(INVALID_ARGUMENTS_KEY) {
                results[i] = Some(ToolResult::error(
                    &call.id,
                    Some(&call.name),
                    format!("Invalid JSON arguments: {raw}. Retry with a valid JSON object."),
                ));
            }
        }

        for group in self.schedule(&calls, &batch.results) {
            if turn_cancel.is_cancelled() {
                break;
            }
            self.run_group(state, inbox, &calls, &group, &mut batch, turn_cancel)
                .await;
        }
        self.fit_turn_budget(&calls, &mut batch).await;

        let interrupted = turn_cancel.is_cancelled();
        for (call, result) in calls.iter().zip(batch.results) {
            let result = result.unwrap_or_else(|| {
                ToolResult::error(&call.id, Some(&call.name), INTERRUPTED_TOOL_RESULT)
            });
            self.commit_result(state, result).await;
        }
        self.set_phase(state, Phase::Ready).await;
        if self.session_cancel.is_cancelled() {
            return Err(AgentError::Cancelled);
        }
        if interrupted {
            self.events
                .emit(AgentEvent::Interrupted {
                    during: InterruptPoint::ToolExecution,
                })
                .await;
        }
        // Safe checkpoint: all results are in, so interrupts/steers may follow.
        self.flush_user_inputs(state, inbox).await;
        Ok(StepOutcome::Continue)
    }

    /// Groups runnable call indices: consecutive read-only calls share a group.
    fn schedule(&self, calls: &[ToolCall], results: &[Option<ToolResult>]) -> Vec<Vec<usize>> {
        let mut groups: Vec<(bool, Vec<usize>)> = Vec::new();
        for (i, call) in calls.iter().enumerate() {
            if results[i].is_some() {
                continue;
            }
            let ro = match self.executor.resolve(call) {
                Some(Resolution::Proxy { read_only, .. }) => read_only,
                _ => self.tools.is_read_only(&call.name),
            };
            match groups.last_mut() {
                Some((true, g)) if ro => g.push(i),
                _ => groups.push((ro, vec![i])),
            }
        }
        groups.into_iter().map(|(_, g)| g).collect()
    }

    async fn run_group(
        &self,
        state: &AgentState,
        inbox: &mut Inbox,
        calls: &[ToolCall],
        group: &[usize],
        batch: &mut Batch,
        turn_cancel: &CancellationToken,
    ) {
        let mut set = JoinSet::new();
        let mut index_of = BTreeMap::new();
        for &i in group {
            let call = calls[i].clone();
            self.events
                .emit(AgentEvent::ToolStarted { call: call.clone() })
                .await;
            let executor = Arc::clone(&self.executor);
            let ev_sink = self.events.clone();
            let ev_call_id = call.id.clone();
            // Live output is coalesced (≈120 ms / 4 KiB) so noisy builds do not flood clients.
            let output = CoalescedOutput::new(move |stream, delta| {
                ev_sink.try_emit(AgentEvent::ToolOutputDelta {
                    call_id: ev_call_id.clone(),
                    stream: stream.to_string(),
                    delta: delta.to_string(),
                });
            });
            let ctx = ToolContext::new(call.id.clone(), turn_cancel.child_token())
                .with_output(output.sink());
            let handle = set.spawn(async move {
                let res = executor.execute(&call, ctx).await;
                output.flush();
                res
            });
            index_of.insert(handle.id(), i);
        }

        while !set.is_empty() {
            let joined = tokio::select! {
                biased;
                _ = turn_cancel.cancelled() => {
                    set.abort_all();
                    // Keep results of tasks that already finished; aborted ones stay `None`.
                    while let Some(j) = set.join_next_with_id().await {
                        if let Ok(j) = j {
                            self.record_result(state, calls, &index_of, batch, Ok(j)).await;
                        }
                    }
                    return;
                }
                _ = self.pump(inbox) => continue,
                Some(j) = set.join_next_with_id() => j,
            };
            self.record_result(state, calls, &index_of, batch, joined)
                .await;
        }
    }

    async fn record_result(
        &self,
        state: &AgentState,
        calls: &[ToolCall],
        index_of: &BTreeMap<tokio::task::Id, usize>,
        batch: &mut Batch,
        joined: Result<
            (
                tokio::task::Id,
                Result<crate::tool::ToolOutput, crate::tool::ToolError>,
            ),
            tokio::task::JoinError,
        >,
    ) {
        let (id, outcome) = match joined {
            Ok((id, out)) => (id, Ok(out)),
            Err(e) if e.is_panic() => (e.id(), Err(())),
            Err(_) => return, // cancelled → synthetic result later
        };
        let Some(&i) = index_of.get(&id) else { return };
        let call = &calls[i];
        let mut result = match outcome {
            Ok(Ok(out)) => ToolResult {
                tool_call_id: call.id.clone(),
                name: Some(call.name.clone()),
                content: out.content,
                is_error: out.is_error,
                ui_call: None,
            },
            Ok(Err(err)) => ToolResult::error(&call.id, Some(&call.name), err.to_string()),
            Err(()) => ToolResult::error(
                &call.id,
                Some(&call.name),
                "Tool panicked during execution.",
            ),
        };
        self.hooks.after_tool(state, call, &mut result).await;
        // After the hooks, so that nothing they add escapes the cap.
        if let Some(capped) = self
            .output_guard
            .apply(
                &call.name,
                &result.content,
                batch.call_budget,
                None,
                self.can_read_outputs(),
            )
            .await
        {
            batch.oversized[i] = Some(Oversized {
                original: std::mem::replace(&mut result.content, capped.content),
                output_id: capped.output_id,
            });
        }
        self.events
            .emit(AgentEvent::ToolFinished {
                result: result.clone(),
            })
            .await;
        batch.results[i] = Some(result);
    }

    fn can_read_outputs(&self) -> bool {
        self.tools
            .definitions()
            .iter()
            .any(|d| d.name == READ_TOOL_OUTPUT)
    }

    /// Shortens the largest results further if together they exceed the per-turn budget, and
    /// reports every result that was shortened.
    async fn fit_turn_budget(&self, calls: &[ToolCall], batch: &mut Batch) {
        let sizes: Vec<usize> = batch
            .results
            .iter()
            .map(|r| r.as_ref().map_or(0, |r| r.content.len()))
            .collect();
        let budgets = self.output_guard.allocate(&sizes);
        for (i, call) in calls.iter().enumerate() {
            let Some(result) = &mut batch.results[i] else {
                continue;
            };
            let mut oversized = batch.oversized[i].take();
            if result.content.len() > budgets[i] {
                let original = oversized
                    .as_ref()
                    .map_or(result.content.as_str(), |o| o.original.as_str());
                let output_id = oversized.as_ref().and_then(|o| o.output_id.clone());
                if let Some(capped) = self
                    .output_guard
                    .apply(
                        &call.name,
                        original,
                        budgets[i],
                        output_id,
                        self.can_read_outputs(),
                    )
                    .await
                {
                    let previous = std::mem::replace(&mut result.content, capped.content);
                    oversized = Some(Oversized {
                        original: oversized.map_or(previous, |o| o.original),
                        output_id: capped.output_id,
                    });
                }
            }
            if let Some(o) = oversized {
                tracing::info!(
                    tool = %call.name,
                    original_bytes = o.original.len(),
                    sent_bytes = result.content.len(),
                    output_id = o.output_id.as_deref(),
                    "tool output truncated"
                );
                self.events
                    .emit(AgentEvent::ToolOutputTruncated {
                        call_id: call.id.clone(),
                        name: call.name.clone(),
                        original_bytes: o.original.len(),
                        sent_bytes: result.content.len(),
                        output_id: o.output_id,
                    })
                    .await;
            }
        }
    }

    async fn abort_tools(
        &self,
        state: &mut AgentState,
        inbox: &mut Inbox,
        calls: &[ToolCall],
        during: InterruptPoint,
    ) -> StepOutcome {
        for call in calls {
            let r = ToolResult::error(&call.id, Some(&call.name), INTERRUPTED_TOOL_RESULT);
            self.commit_result(state, r).await;
        }
        self.set_phase(state, Phase::Ready).await;
        self.events.emit(AgentEvent::Interrupted { during }).await;
        self.flush_user_inputs(state, inbox).await;
        StepOutcome::Continue
    }

    async fn commit_result(&self, state: &mut AgentState, result: ToolResult) {
        state.push_message(Message::new(
            Role::Tool,
            vec![ContentPart::ToolResult(result)],
        ));
    }

    // ----- compaction ------------------------------------------------------------------

    /// Runs an epoch compaction if due. Returns `true` if it was interrupted.
    async fn maybe_compact(
        &self,
        state: &mut AgentState,
        inbox: &mut Inbox,
        turn_cancel: &CancellationToken,
    ) -> Result<bool, AgentError> {
        let forced = std::mem::take(&mut state.compaction_requested);
        let Some(compactor) = &self.compactor else {
            if forced {
                tracing::warn!("compaction requested but no compactor configured");
                self.events.emit(AgentEvent::CompactionSkipped).await;
            }
            return Ok(false);
        };
        let Some(up_to_index) = self.context.plan_compaction(state, forced) else {
            if forced {
                self.events.emit(AgentEvent::CompactionSkipped).await;
            }
            return Ok(false);
        };
        self.events.emit(AgentEvent::CompactionStarted).await;

        let summary = {
            let from = state.latest_checkpoint().map_or(0, |c| c.up_to_index);
            let input = CompactionInput {
                system_prompt: state.system_prompt(),
                previous: state.latest_checkpoint(),
                span: &state.messages()[from..up_to_index],
            };
            let fut = compactor.summarize(input, turn_cancel.clone());
            tokio::pin!(fut);
            loop {
                tokio::select! {
                    biased;
                    _ = turn_cancel.cancelled() => break None,
                    _ = self.pump(inbox) => {}
                    r = &mut fut => break Some(r),
                }
            }
        };
        let summary_message = match summary {
            Some(Ok(m)) => m,
            Some(Err(AgentError::Cancelled)) | None => {
                if self.session_cancel.is_cancelled() {
                    return Err(AgentError::Cancelled);
                }
                state.compaction_requested = forced; // retry later
                self.events
                    .emit(AgentEvent::Interrupted {
                        during: InterruptPoint::Compaction,
                    })
                    .await;
                return Ok(true);
            }
            Some(Err(e)) => return Err(e),
        };

        // Loaded skill bodies may be summarized away: the next invocation loads them again.
        state.loaded_skills.clear();
        let next_epoch = state.checkpoints().len() + 1;
        let summary_message =
            crate::compact::append_recall_hint(summary_message, up_to_index, next_epoch);
        state.push_checkpoint(CompactionCheckpoint {
            up_to_index,
            summary_message,
        });
        // The old epoch's usage no longer describes the context; wait for a fresh measurement.
        state.usage.last = None;
        self.events
            .emit(AgentEvent::Compacted {
                up_to_index,
                epoch: state.checkpoints().len(),
            })
            .await;
        Ok(false)
    }

    // ----- helpers ---------------------------------------------------------------------

    /// Appends buffered interrupt messages, then queued steers, to the tail.
    /// Must only be called at a safe checkpoint (no unresolved tool calls).
    async fn flush_user_inputs(&self, state: &mut AgentState, inbox: &mut Inbox) -> bool {
        absorb_controls(state, inbox);
        let interrupts = std::mem::take(&mut inbox.interrupts);
        let had_interrupts = !interrupts.is_empty();
        // Explicitly invoked skills are deduplicated here, when the message enters the
        // history (queued steers are not history yet): a body already loaded in this epoch
        // becomes a short marker.
        for mut m in interrupts {
            crate::skill_inject::dedupe(&mut m, &mut state.loaded_skills);
            state.push_message(m);
        }
        let steers = state.pending_steers.len();
        while let Some(mut m) = state.pending_steers.pop_front() {
            crate::skill_inject::dedupe(&mut m, &mut state.loaded_skills);
            state.push_message(m);
        }
        if steers > 0 {
            self.events
                .emit(AgentEvent::SteerApplied { count: steers })
                .await;
        }
        had_interrupts || steers > 0
    }

    async fn set_phase(&self, state: &mut AgentState, phase: Phase) {
        let kind = match &phase {
            Phase::Ready => PhaseKind::Ready,
            Phase::ToolsPending { .. } => PhaseKind::ToolsPending,
            Phase::AwaitingApproval { .. } => PhaseKind::AwaitingApproval,
            Phase::Idle => PhaseKind::Idle,
            Phase::Halted { .. } => PhaseKind::Halted,
        };
        state.phase = phase;
        self.events
            .emit(AgentEvent::PhaseChanged { phase: kind })
            .await;
    }

    async fn halt(&self, state: &mut AgentState, reason: String) -> StepOutcome {
        self.set_phase(
            state,
            Phase::Halted {
                reason: reason.clone(),
            },
        )
        .await;
        StepOutcome::Halted(reason)
    }
}

/// Moves buffered steers into the (serialized) state queue and records compaction requests.
fn absorb_controls(state: &mut AgentState, inbox: &mut Inbox) {
    state.pending_steers.extend(inbox.take_steers());
    if std::mem::take(&mut inbox.compact) {
        state.compaction_requested = true;
    }
}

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

fn unresolved(calls: &[ToolCall], decisions: &BTreeMap<String, ToolDecision>) -> Vec<ToolCall> {
    calls
        .iter()
        .filter(|c| decisions.get(&c.id).is_some_and(ToolDecision::is_pending))
        .cloned()
        .collect()
}

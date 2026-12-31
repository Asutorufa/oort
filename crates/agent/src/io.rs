//! Bidirectional channel boundary: [`LoopInput`] in (via [`Inbox`]), [`AgentEvent`] out (via [`EventSink`]).

use crate::metrics::LlmCallStats;
use oort_llm::{Message, ToolCall, ToolResult, Usage};
use serde::{Deserialize, Serialize};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

/// Human decision for a call in `Phase::AwaitingApproval`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "decision", rename_all = "snake_case")]
pub enum ApprovalDecision {
    Approve,
    Deny {
        reason: String,
    },
    /// Answers a call waiting for user input (`ToolDecision::NeedUserInput`).
    Answer {
        content: String,
    },
    /// Like [`ApprovalDecision::Answer`], but the turn ends there: the answer is recorded and
    /// the session waits for the user instead of calling the model again.
    Dismiss {
        content: String,
    },
}

/// External input delivered to a running loop.
#[derive(Debug, Clone, PartialEq)]
pub enum LoopInput {
    /// Soft insert: appended at the next safe checkpoint without cancelling anything.
    Steer(Message),
    /// Hard interrupt: cancels the current turn (`turn_cancel`), then appends this message.
    Interrupt(Message),
    /// Resolves a pending approval.
    Approval {
        call_id: String,
        decision: ApprovalDecision,
    },
    /// Requests an epoch compaction before the next LLM call.
    Compact,
    /// Starts a new epoch at the next LLM call without asking a model for a summary: `message`
    /// is appended, and everything before it is represented by `summary`.
    Reset { summary: Message, message: Message },
    /// Gracefully stops `run_loop` after the current step.
    Shutdown,
}

/// Which part of a compaction summary a [`AgentEvent::CompactionDelta`] carries.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CompactionDeltaKind {
    /// Reasoning before (or between) the summary text.
    Thinking,
    /// The summary itself.
    Text,
}

/// Where a hard interrupt landed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InterruptPoint {
    LlmStream,
    ToolExecution,
    Approval,
    Compaction,
    Idle,
}

/// Lightweight phase label for UIs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PhaseKind {
    Ready,
    ToolsPending,
    AwaitingApproval,
    Idle,
    Halted,
}

/// What a session is currently waiting on before the next visible step.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WaitingKind {
    /// Starting or connecting to an MCP server on demand.
    StartingMcp,
    /// Connecting to or starting an external ACP agent.
    ConnectingAcp,
    /// Running the automated tool approval security reviewer.
    ReviewingApproval,
    /// An external agent retrying a failed request (rate limit, network); `target` says why.
    Retrying,
}

/// How much a [`SessionNotice`] matters.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NoticeLevel {
    Info,
    Warning,
}

/// Something the user should know that changes nothing in the history (an external agent's
/// warning, a model reroute, a failed MCP server or hook). It is kept beside the messages and
/// shown between them; the model never sees it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionNotice {
    pub id: String,
    /// The `seq` of the message it is shown after; `-1` before the first.
    pub after_seq: i64,
    /// What sort of record it is, which says what `meta` holds.
    pub kind: String,
    pub level: NoticeLevel,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub meta: Option<serde_json::Value>,
    /// Unix milliseconds.
    pub created_at: i64,
}

impl SessionNotice {
    /// The words of an external agent.
    pub const NOTICE: &str = "notice";
    /// The provider refused a thinking level; `meta` is `{asked, sent}`, each `default`, `off`,
    /// `on` or a level.
    pub const THINKING_ADJUSTED: &str = "thinking_adjusted";
}

/// Transient startup, connection, or review activity shown in the message thread.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WaitingInfo {
    pub kind: WaitingKind,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
}

/// Output event stream for UIs, loggers, and daemons.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum AgentEvent {
    TurnStarted {
        turn: u32,
    },
    /// Answer text of one LLM call. `step_index` is the call's turn number; `block_id` is
    /// `<message seq>:text`, the position the block will have in history, so deltas of
    /// different steps are never joined.
    TextDelta {
        step_index: u32,
        block_id: String,
        delta: String,
    },
    /// Reasoning of one LLM call (`block_id` is `<message seq>:thinking`).
    ThinkingDelta {
        step_index: u32,
        block_id: String,
        delta: String,
    },
    /// The model moved on from reasoning (to text, a tool call, or the end of the stream).
    ThinkingEnd {
        block_id: String,
        duration_ms: u64,
    },
    /// The provider refused the chosen thinking level, and another one was used. Each is
    /// `default`, `off`, `on` or a level. The host records it as a [`SessionNotice`].
    ThinkingAdjusted {
        asked: String,
        sent: String,
        /// The `seq` of the message the refused request ended with; `-1` without one.
        after_seq: i64,
    },
    /// A provider-hosted server tool invocation observed during streaming.
    ServerToolUse {
        block_id: String,
        id: String,
        name: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        action: Option<String>,
        input: serde_json::Value,
    },
    /// A provider-hosted server tool result observed during streaming.
    ServerToolResult {
        block_id: String,
        tool_use_id: String,
        name: String,
        summary: String,
        is_error: bool,
    },
    /// A citation observed during streaming.
    Citation {
        block_id: String,
        citation: oort_llm::Citation,
    },
    /// Raw JSON argument text of a tool call the model is still writing (only for the tools
    /// named by [`crate::AgentBuilder::stream_tool_arguments`]). `block_id` is
    /// `<message seq>:tool`; the committed `AssistantMessage` holds the canonical arguments.
    ToolArgsDelta {
        block_id: String,
        call_id: String,
        name: String,
        delta: String,
    },
    /// The model is writing a call of any other tool: its name and, as they become known, what
    /// it acts on (`path`, `command`, `query`, `url`, …) and how many argument bytes it has
    /// written. A few dozen bytes, sent when the call starts, once for the target and at most
    /// every 500 ms after; the argument text itself is never relayed (the committed
    /// `AssistantMessage` carries it).
    ToolCallDraft {
        block_id: String,
        call_id: String,
        name: String,
        /// `(argument key, value)`, e.g. `("path", "src/a.rs")`.
        #[serde(skip_serializing_if = "Option::is_none")]
        target: Option<(String, String)>,
        args_bytes: u64,
    },
    /// A complete assistant message was committed to history.
    AssistantMessage {
        message: Message,
    },
    ToolStarted {
        call: ToolCall,
    },
    /// Incremental stdout/stderr emitted while a long-running tool is executing.
    ToolOutputDelta {
        call_id: String,
        stream: String,
        delta: String,
    },
    ToolFinished {
        result: ToolResult,
    },
    /// A result was shortened to fit the output budget (`output_id`: where the full output
    /// is cached, if it could be).
    ToolOutputTruncated {
        call_id: String,
        name: String,
        original_bytes: usize,
        sent_bytes: usize,
        #[serde(skip_serializing_if = "Option::is_none")]
        output_id: Option<String>,
    },
    ApprovalRequired {
        calls: Vec<ToolCall>,
    },
    /// Records how a tool call was evaluated by static rules or an optional reviewer.
    ApprovalEvaluated {
        call_id: String,
        tool_name: String,
        target: String,
        decision: String,
        source: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        matched_rule_id: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
        latency_ms: u64,
    },
    /// A message the user sent mid-turn waits for the next break (or the next turn).
    SteerQueued {
        text: String,
    },
    SteerApplied {
        count: usize,
    },
    /// A message sent mid-turn was taken into the running turn by the agent (an ACP agent's
    /// `_session/steering`), and is now in the history.
    SteerInjected {
        text: String,
    },
    Interrupted {
        during: InterruptPoint,
    },
    /// The summary is being written (it can take a while).
    CompactionStarted,
    /// Live output of the model writing the summary, batched like tool output. A preview only:
    /// it never enters the history, and an external agent's own compaction sends none.
    CompactionDelta {
        kind: CompactionDeltaKind,
        delta: String,
    },
    /// A requested compaction did nothing: no older turn to summarize, or no compactor.
    CompactionSkipped,
    Compacted {
        up_to_index: usize,
        epoch: usize,
    },
    Usage {
        usage: Usage,
    },
    /// An event of a subagent run by this session's tool call `tool_call_id`.
    Subagent {
        tool_call_id: String,
        sub_session_id: String,
        profile: String,
        /// The child's event (named `inner`: `event` is this enum's serde tag).
        inner: Box<AgentEvent>,
    },
    /// The agent's task plan changed (`update_plan`).
    PlanUpdated {
        steps: Vec<PlanStep>,
    },
    /// The session's title was generated (published by the host once it is stored).
    TitleUpdated {
        session_id: String,
        title: String,
    },
    /// An external (ACP, #118) agent's session state changed: its mode, modes and slash
    /// commands (`agent_name`, `modes`, `commands`, …).
    AcpStateUpdated {
        state: serde_json::Value,
    },
    /// Timing and request summary of a completed LLM call.
    LlmCall {
        stats: Box<LlmCallStats>,
    },
    /// A transient startup, connection, or review step in progress (`None` clears it).
    Waiting {
        #[serde(skip_serializing_if = "Option::is_none")]
        info: Option<WaitingInfo>,
    },
    PhaseChanged {
        phase: PhaseKind,
    },
    /// A [`SessionNotice`] was recorded.
    Notice(SessionNotice),
    /// A running tool call asks the user something (an MCP server's `elicitation/create`).
    /// Answered through the host's elicitation endpoint with `request_id`; nothing of it
    /// enters the history.
    ElicitationRequested {
        call_id: String,
        request_id: String,
        request: crate::prompter::ElicitationRequest,
    },
    /// The question `request_id` was answered, withdrawn or timed out.
    ElicitationResolved {
        request_id: String,
    },
    Completed,
    Halted {
        reason: String,
    },
}

/// One step of an agent's task plan.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanStep {
    pub id: String,
    pub title: String,
    pub status: PlanStatus,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlanStatus {
    Pending,
    InProgress,
    Done,
    Skipped,
}

/// Event sender. Sending never fails the loop: a detached UI must not kill the agent.
#[derive(Debug, Clone, Default)]
pub struct EventSink {
    tx: Option<mpsc::Sender<AgentEvent>>,
}

impl EventSink {
    pub fn new(tx: mpsc::Sender<AgentEvent>) -> Self {
        Self { tx: Some(tx) }
    }

    /// Discards all events.
    pub fn none() -> Self {
        Self { tx: None }
    }

    /// Sends an event (with back-pressure); a closed receiver is ignored.
    pub async fn emit(&self, event: AgentEvent) {
        if let Some(tx) = &self.tx {
            let _ = tx.send(event).await;
        }
    }

    /// Best-effort non-blocking send for high-frequency streaming tool output.
    pub fn try_emit(&self, event: AgentEvent) {
        if let Some(tx) = &self.tx {
            let _ = tx.try_send(event);
        }
    }
}

/// Receiving side of [`LoopInput`]s, plus a buffer of inputs that arrived mid-step.
///
/// Inputs are absorbed into the buffer as they arrive; the engine applies them at safe
/// checkpoints. `Interrupt` additionally cancels the current turn token immediately.
#[derive(Debug, Default)]
pub struct Inbox {
    rx: Option<mpsc::Receiver<LoopInput>>,
    turn_cancel: Option<CancellationToken>,
    pub(crate) steers: Vec<Message>,
    /// How many of `steers` were already announced as queued.
    announced: usize,
    pub(crate) interrupts: Vec<Message>,
    pub(crate) approvals: Vec<(String, ApprovalDecision)>,
    pub(crate) compact: bool,
    /// `(summary, message)` of a pending [`LoopInput::Reset`].
    pub(crate) reset: Option<(Message, Message)>,
    /// Set by [`ApprovalDecision::Dismiss`]: stop once the pending calls are answered.
    pub(crate) end_turn: bool,
    shutdown: bool,
}

impl Inbox {
    pub fn new(rx: mpsc::Receiver<LoopInput>) -> Self {
        Self {
            rx: Some(rx),
            ..Default::default()
        }
    }

    /// Creates a connected `(Sender, Inbox)` pair.
    pub fn channel(capacity: usize) -> (mpsc::Sender<LoopInput>, Self) {
        let (tx, rx) = mpsc::channel(capacity);
        (tx, Self::new(rx))
    }

    /// An inbox with no sender (for driving `step` manually).
    pub fn detached() -> Self {
        Self::default()
    }

    /// `true` once every sender is dropped.
    pub fn is_closed(&self) -> bool {
        self.rx.is_none()
    }

    pub fn shutdown_requested(&self) -> bool {
        self.shutdown
    }

    /// `true` if inputs are buffered but not yet applied by the engine.
    pub fn has_pending(&self) -> bool {
        !self.steers.is_empty()
            || !self.interrupts.is_empty()
            || !self.approvals.is_empty()
            || self.compact
    }

    pub(crate) fn begin_turn(&mut self, turn_cancel: CancellationToken) {
        self.turn_cancel = Some(turn_cancel);
    }

    fn absorb(&mut self, input: LoopInput) {
        match input {
            LoopInput::Steer(m) => self.steers.push(m),
            LoopInput::Interrupt(m) => {
                self.interrupts.push(m);
                if let Some(token) = &self.turn_cancel {
                    token.cancel();
                }
            }
            LoopInput::Approval { call_id, decision } => self.approvals.push((call_id, decision)),
            LoopInput::Compact => self.compact = true,
            LoopInput::Reset { summary, message } => self.reset = Some((summary, message)),
            LoopInput::Shutdown => self.shutdown = true,
        }
    }

    /// The text of steers buffered since the last call (announced once each).
    pub(crate) fn unannounced_steers(&mut self) -> Vec<String> {
        let new = self.steers[self.announced.min(self.steers.len())..]
            .iter()
            .map(Message::text)
            .collect();
        self.announced = self.steers.len();
        new
    }

    /// Takes the buffered steers.
    pub(crate) fn take_steers(&mut self) -> Vec<Message> {
        self.announced = 0;
        std::mem::take(&mut self.steers)
    }

    /// Absorbs every input that is already queued, without waiting.
    pub(crate) fn drain_ready(&mut self) {
        while let Some(rx) = &mut self.rx {
            match rx.try_recv() {
                Ok(input) => self.absorb(input),
                Err(mpsc::error::TryRecvError::Empty) => break,
                Err(mpsc::error::TryRecvError::Disconnected) => self.rx = None,
            }
        }
    }

    /// Waits for one input and absorbs it. Never resolves once closed, so it is safe
    /// to use as a `select!` branch alongside real work.
    pub(crate) async fn pump(&mut self) {
        if !self.wait_input().await {
            std::future::pending::<()>().await;
        }
    }

    /// Waits for one input and absorbs it; returns `false` if the channel is closed.
    pub(crate) async fn wait_input(&mut self) -> bool {
        let Some(rx) = &mut self.rx else {
            return false;
        };
        match rx.recv().await {
            Some(input) => {
                self.absorb(input);
                true
            }
            None => {
                self.rx = None;
                false
            }
        }
    }
}

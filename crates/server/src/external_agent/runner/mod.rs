//! Backend-agnostic external-agent session runner (#118, #176): drives one Oort session with
//! any external agent backend implementing [`ExternalSession`], speaking the same
//! `LoopInput` / `AgentEvent` contract as the native loop.
//!
//! ```text
//!  LoopInput::Steer ──► prompt / steer ──► ExternalUpdate ─┬─► AgentEvent (hub → SSE)
//!  LoopInput::Interrupt / stop ──► cancel                  └─► SQLite messages (append-only)
//!  ExternalEvent::Permission ◄──► LoopInput::Approval (approval card, needs_approval)
//!  ExternalEvent::Elicitation ◄──► LoopInput::Approval (an `ask_user` card answered with JSON)
//!  ExternalEvent::FsRead ──► the session workspace (read-only, scoped to it)
//!  ExternalEvent::FsWrite ◄──► the approval policy (a diff card when it asks)
//! ```
//!
//! # Step segmentation
//! The history keeps the native shape, so transcripts render, page, search and export the same:
//! - a `ToolCall` commits an assistant message (the thinking and text so far + the call) and
//!   the phase becomes `ToolsPending` (a stored session is never half-written);
//! - its terminal `ToolCallUpdate` commits a `tool` message with the result;
//! - text that arrives after that starts a new assistant step (`<seq>:text` block ids);
//! - at the end of the turn, open calls get a synthetic "interrupted" result and the remaining
//!   text is committed.

use std::collections::{BTreeMap, VecDeque};
use std::sync::Arc;
use std::time::{Duration, Instant};

use oort_agent::{
    AgentEvent, AgentState, ApprovalPolicyKind, Lineage, LoopInput, Phase, PhaseKind, PlanStep,
    SessionJournal, SessionStore, TitleSource, ToolDecision,
};
use oort_llm::{ContentPart, Message, Role, ToolCall, ToolResult};
use serde_json::json;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use super::agent_term::{self, AgentTerm};
use super::driver::{
    ExternalDriverError, ExternalInputBlock, ExternalSession, ExternalSteerOutcome,
    ExternalStopReason, ExternalTurnOutcome,
};
use super::events::{
    ExternalElicitationAction, ExternalElicitationMode, ExternalElicitationRequest, ExternalEvent,
    ExternalFsWriteRequest, ExternalNotice, ExternalPermissionChoice, ExternalPermissionOption,
    ExternalPermissionOutcome, ExternalPermissionRequest, ExternalPlanStatus, ExternalToolCall,
    ExternalToolCallUpdate, ExternalToolContent, ExternalToolKind, ExternalToolLocation,
    ExternalToolStatus, ExternalUpdate, permission_option_named, pick_permission_option,
};
use super::runtime::{ExternalRuntime, LiveConn};
use crate::approval::ApprovalHandle;
use crate::hub::Hub;
use crate::registry::Registry;

/// How long a cancelled turn may take to wind down before Oort stops waiting for it.
pub(super) const CANCEL_GRACE: Duration = Duration::from_secs(15);
/// The runner exits after this long without input (the connection has its own TTL).
pub(super) const RUNNER_IDLE: Duration = Duration::from_secs(15 * 60);
/// An unprompted turn (the agent working by itself) ends after this long without a word from
/// the agent while nothing is open.
pub(super) const AUTONOMOUS_QUIET: Duration = Duration::from_secs(3);
/// While a goal is active, a turn that ended is followed by the agent's next one: the Oort turn
/// stays open (no "completed") until that starts, for at most this long (#183).
pub(super) const GOAL_CONTINUE: Duration = Duration::from_secs(10);
/// After a turn ends, updates still arriving are part of it until the agent is quiet this long…
pub(super) const DRAIN_QUIET: Duration = Duration::from_millis(150);
/// …for at most this long.
pub(super) const DRAIN_MAX: Duration = Duration::from_secs(1);
/// Largest tool result kept in the history.
pub(super) const MAX_RESULT_CHARS: usize = 200_000;
/// Base interval before retrying a queued mid-turn steer (e.g. while `turn/start` or compaction settles).
pub(super) const STEER_RETRY_BASE: Duration = Duration::from_millis(250);
/// Max consecutive `PromptRequired` polls while waiting for an active turn id (~5s).
pub(super) const STEER_MAX_WAITS: u8 = 20;
/// Max consecutive transient `Failed`/error retries for a queued mid-turn steer.
pub(super) const STEER_MAX_FAILURES: u8 = 6;

pub struct Runner {
    pub session_id: String,
    pub store: Arc<dyn SessionStore>,
    pub registry: Arc<Registry>,
    pub runtime: Arc<ExternalRuntime>,
    pub terminals: Arc<crate::terminal::TerminalManager>,
    pub events: mpsc::Sender<AgentEvent>,
    pub cancel: CancellationToken,
    pub approval: Arc<ApprovalHandle>,
    pub hub: Arc<Hub>,
    pub lineage: Lineage,
    pub title_source: TitleSource,
    /// Read-only child sessions mirroring the subagents the agent spawned (#181).
    pub shadows: Arc<shadows::Shadows>,
}

/// The `prompt` future a turn waits for.
pub(super) type PromptFuture = std::pin::Pin<
    Box<dyn Future<Output = Result<ExternalTurnOutcome, ExternalDriverError>> + Send>,
>;

/// How a turn begins.
pub(super) enum Start {
    /// Oort prompts the agent with the user's new messages.
    Prompt,
    /// The agent works by itself (e.g. a goal auto-turn), with no prompt request.
    Unprompted(Arc<LiveConn>),
}

/// An elicitation request that outlived the turn that asked it (for example `codex-acp`'s
/// `request_user_input_async`, which ends `prompt` without waiting for an answer).
pub(super) struct PendingElicitation {
    pub(super) call: ToolCall,
    pub(super) request: ExternalElicitationRequest,
    pub(super) reason: String,
}

impl PendingElicitation {
    fn phase(&self) -> Phase {
        Phase::AwaitingApproval {
            calls: vec![self.call.clone()],
            decisions: BTreeMap::from([(
                self.call.id.clone(),
                ToolDecision::NeedUserInput {
                    reason: self.reason.clone(),
                },
            )]),
        }
    }
}

pub(super) enum IdleWake {
    Cancel,
    Input(Option<LoopInput>),
    Event(Option<Box<ExternalEvent>>),
    Timeout,
}

/// Why [`Runner::run`] stopped with an error.
pub type RunError = String;

impl Runner {
    pub async fn run(
        self,
        state: AgentState,
        inbox: mpsc::Receiver<LoopInput>,
    ) -> Result<(), RunError> {
        let result = self.run_loop(state, inbox).await;
        // Subagents still working when the session stops are shown as interrupted.
        self.shadows.close().await;
        result
    }

    async fn run_loop(
        &self,
        mut state: AgentState,
        mut inbox: mpsc::Receiver<LoopInput>,
    ) -> Result<(), RunError> {
        let mut journal = SessionJournal::new(&state);
        self.recover(&mut state, &mut journal).await?;
        // What the agent sent on its own between turns: it starts an unprompted turn.
        let mut backlog: VecDeque<ExternalEvent> = VecDeque::new();
        // An async elicitation kept answerable after its turn returned.
        let mut pending_elicit: Option<PendingElicitation> = None;
        loop {
            if self.cancel.is_cancelled() {
                if let Some(pe) = pending_elicit.take() {
                    self.resolve_pending_elicitation(
                        pe,
                        ExternalElicitationAction::Cancel,
                        oort_agent::INTERRUPTED_TOOL_RESULT.into(),
                        true,
                        &mut state,
                        &mut journal,
                    )
                    .await?;
                }
                return Ok(());
            }
            let start = if needs_turn(&state) {
                Some(Start::Prompt)
            } else if backlog.is_empty() {
                None
            } else {
                match self.runtime.get(&self.session_id).await {
                    Some(conn) => Some(Start::Unprompted(conn)),
                    None => {
                        // The agent is gone: dropping its requests answers them `cancelled`.
                        backlog.clear();
                        None
                    }
                }
            };
            if let Some(start) = start {
                if let Err(e) = self
                    .turn(
                        &mut state,
                        &mut journal,
                        &mut inbox,
                        &mut backlog,
                        &mut pending_elicit,
                        start,
                    )
                    .await
                {
                    if let Some(pe) = pending_elicit.take() {
                        let _ = self
                            .resolve_pending_elicitation(
                                pe,
                                ExternalElicitationAction::Cancel,
                                oort_agent::INTERRUPTED_TOOL_RESULT.into(),
                                true,
                                &mut state,
                                &mut journal,
                            )
                            .await;
                    }
                    // Messages sent while the turn failed are kept for the retry, not lost with
                    // this loop's inbox.
                    let mut kept = false;
                    while let Ok(input) = inbox.try_recv() {
                        if let LoopInput::Steer(m) | LoopInput::Interrupt(m) = input {
                            state.append_external(m);
                            kept = true;
                        }
                    }
                    if kept {
                        self.commit(&mut journal, &state).await?;
                    }
                    return Err(e);
                }
                continue;
            }
            if !state.pending_steers.is_empty() {
                if let Some(pe) = pending_elicit.take() {
                    self.resolve_pending_elicitation(
                        pe,
                        ExternalElicitationAction::Cancel,
                        "cancelled".into(),
                        true,
                        &mut state,
                        &mut journal,
                    )
                    .await?;
                }
                let count = state.pending_steers.len();
                while let Some(m) = state.pending_steers.pop_front() {
                    state.append_external(m);
                }
                state.phase = Phase::Ready;
                self.commit(&mut journal, &state).await?;
                self.emit(AgentEvent::SteerApplied { count }).await;
                continue;
            }
            if pending_elicit.is_none() && state.phase != Phase::Idle {
                state.phase = Phase::Idle;
                self.commit(&mut journal, &state).await?;
            }
            // Between turns the agent may still work by itself (e.g. a goal auto-turn), so its
            // connection is listened to as well as the inbox.
            let conn = self.runtime.get(&self.session_id).await;
            let wake = {
                let mut events = match &conn {
                    Some(c) => Some(c.events.lock().await),
                    None => None,
                };
                let next_event = async {
                    match events.as_mut() {
                        Some(rx) => rx.recv().await,
                        None => std::future::pending().await,
                    }
                };
                tokio::select! {
                    biased;
                    _ = self.cancel.cancelled() => IdleWake::Cancel,
                    input = inbox.recv() => IdleWake::Input(input),
                    ev = next_event => IdleWake::Event(ev.map(Box::new)),
                    // A connected agent may still start work of its own: keep listening.
                    _ = tokio::time::sleep(RUNNER_IDLE) => IdleWake::Timeout,
                }
            };
            let event = match wake {
                IdleWake::Cancel => {
                    if let Some(pe) = pending_elicit.take() {
                        self.resolve_pending_elicitation(
                            pe,
                            ExternalElicitationAction::Cancel,
                            oort_agent::INTERRUPTED_TOOL_RESULT.into(),
                            true,
                            &mut state,
                            &mut journal,
                        )
                        .await?;
                    }
                    return Ok(());
                }
                IdleWake::Input(input) => {
                    match input {
                        None | Some(LoopInput::Shutdown) => {
                            if let Some(pe) = pending_elicit.take() {
                                self.resolve_pending_elicitation(
                                    pe,
                                    ExternalElicitationAction::Cancel,
                                    oort_agent::INTERRUPTED_TOOL_RESULT.into(),
                                    true,
                                    &mut state,
                                    &mut journal,
                                )
                                .await?;
                            }
                            return Ok(());
                        }
                        Some(LoopInput::Steer(m) | LoopInput::Interrupt(m)) => {
                            if let Some(pe) = pending_elicit.take() {
                                self.resolve_pending_elicitation(
                                    pe,
                                    ExternalElicitationAction::Cancel,
                                    "cancelled".into(),
                                    true,
                                    &mut state,
                                    &mut journal,
                                )
                                .await?;
                            }
                            state.append_external(m);
                            state.phase = Phase::Ready;
                            self.commit(&mut journal, &state).await?;
                        }
                        Some(LoopInput::Compact | LoopInput::Reset { .. }) => {
                            self.emit(AgentEvent::CompactionSkipped).await
                        }
                        Some(LoopInput::Approval { call_id, decision }) => {
                            if pending_elicit
                                .as_ref()
                                .is_some_and(|p| p.call.id == call_id)
                            {
                                let pe = pending_elicit.take().expect("checked");
                                let (action, shown, declined) =
                                    elicitation_answer(&decision, &pe.call);
                                self.resolve_pending_elicitation(
                                    pe,
                                    action,
                                    shown,
                                    declined,
                                    &mut state,
                                    &mut journal,
                                )
                                .await?;
                                if let Some(c) = &conn {
                                    c.touch();
                                }
                            }
                        }
                    }
                    continue;
                }
                IdleWake::Timeout => {
                    if conn.is_some() {
                        continue;
                    }
                    if let Some(pe) = pending_elicit.take() {
                        self.resolve_pending_elicitation(
                            pe,
                            ExternalElicitationAction::Cancel,
                            oort_agent::INTERRUPTED_TOOL_RESULT.into(),
                            true,
                            &mut state,
                            &mut journal,
                        )
                        .await?;
                    }
                    return Ok(());
                }
                IdleWake::Event(ev) => ev.map(|e| *e),
            };
            let Some(conn) = conn else { continue };
            let Some(event) = event else {
                // The connection ended. Unless Oort closed it (idle TTL, a restart), the agent
                // exited while idle: the next prompt starts it again (or waits for Retry when its
                // `auto_restart` is off).
                if let Some(pe) = pending_elicit.take() {
                    self.resolve_pending_elicitation(
                        pe,
                        ExternalElicitationAction::Cancel,
                        oort_agent::INTERRUPTED_TOOL_RESULT.into(),
                        true,
                        &mut state,
                        &mut journal,
                    )
                    .await?;
                }
                if self.runtime.holds(&self.session_id, &conn).await {
                    self.runtime.mark_exited(&self.session_id);
                    self.runtime.evict(&self.session_id).await;
                }
                continue;
            };
            conn.touch();
            match event {
                ExternalEvent::Update(ExternalUpdate::RequestResolved(key)) => {
                    // A request the agent stopped waiting for is not asked any more.
                    backlog.retain(|ev| event_key(ev) != Some(key.as_str()));
                    if pending_elicit
                        .as_ref()
                        .is_some_and(|p| p.request.key.as_deref() == Some(key.as_str()))
                    {
                        let pe = pending_elicit.take().expect("checked");
                        self.resolve_pending_elicitation(
                            pe,
                            ExternalElicitationAction::Cancel,
                            RESOLVED_BY_AGENT.into(),
                            true,
                            &mut state,
                            &mut journal,
                        )
                        .await?;
                    }
                }
                ExternalEvent::Update(u) => {
                    // Behind work already waiting, an update keeps its place in line.
                    if starts_turn(&u) || !backlog.is_empty() {
                        backlog.push_back(ExternalEvent::Update(u));
                    } else {
                        // State and info updates change no history.
                        let mut tb = TurnState::new(state.turn);
                        self.apply(&conn, u, &mut state, &mut journal, &mut tb)
                            .await?;
                    }
                }
                ExternalEvent::ElicitationComplete => {}
                asked @ (ExternalEvent::Permission(_) | ExternalEvent::Elicitation(_)) => {
                    backlog.push_back(asked);
                }
                ExternalEvent::TerminalCreate(req) => self.handle_terminal_create(req),
                ExternalEvent::TerminalOutput(req) => self.handle_terminal_output(req),
                ExternalEvent::TerminalWaitForExit(req) => self.handle_terminal_wait_for_exit(req),
                ExternalEvent::TerminalKill(req) => self.handle_terminal_kill(req),
                ExternalEvent::TerminalRelease(req) => self.handle_terminal_release(req),
                ExternalEvent::FsRead(req) => self.handle_fs_read(req),
                // A write may need the user: it starts an unprompted turn, like a permission.
                ExternalEvent::FsWrite(req) => backlog.push_back(ExternalEvent::FsWrite(req)),
            }
        }
    }

    /// A session stored mid-turn (the server stopped, the agent died): open calls are closed
    /// with an "interrupted" result. A pending permission request is gone with its connection.
    pub(super) async fn recover(
        &self,
        state: &mut AgentState,
        journal: &mut SessionJournal,
    ) -> Result<(), RunError> {
        let calls = match &state.phase {
            Phase::ToolsPending { calls } | Phase::AwaitingApproval { calls, .. } => calls.clone(),
            _ => return Ok(()),
        };
        for c in &calls {
            state.append_external(Message::new(
                Role::Tool,
                vec![ContentPart::ToolResult(ToolResult::error(
                    &c.id,
                    Some(&c.name),
                    oort_agent::INTERRUPTED_TOOL_RESULT,
                ))],
            ));
        }
        state.phase = Phase::Idle;
        self.commit(journal, state).await
    }
}

mod actions;
mod helpers;
pub mod shadows;
mod steers;
#[cfg(test)]
mod tests;
mod turn_loop;
mod turn_state;

pub use helpers::auto_choice;
use helpers::*;
use steers::SteerRetry;
use turn_state::TurnState;

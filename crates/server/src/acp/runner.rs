//! `AcpSessionRunner`: drives one Oort session with an external ACP agent, speaking the same
//! `LoopInput` / `AgentEvent` contract as the native loop.
//!
//! ```text
//!  LoopInput::Steer ──► session/prompt ──► session/update ─┬─► AgentEvent (hub → SSE)
//!  LoopInput::Interrupt / stop ──► session/cancel          └─► SQLite messages (append-only)
//!  session/request_permission ◄──► LoopInput::Approval (approval card, needs_approval)
//!  elicitation/create ◄──► LoopInput::Approval (an `ask_user` card answered with JSON)
//!  fs/read_text_file ──► the session workspace (read-only, scoped to it)
//!  fs/write_text_file ◄──► the approval policy (a diff card when it asks)
//! ```
//!
//! # Step segmentation
//! The history keeps the native shape, so transcripts render, page, search and export the same:
//! - a `tool_call` commits an assistant message (the thinking and text so far + the call) and
//!   the phase becomes `ToolsPending` (a stored session is never half-written);
//! - its terminal `tool_call_update` commits a `tool` message with the result;
//! - text that arrives after that starts a new assistant step (`<seq>:text` block ids);
//! - at the end of the turn, open calls get a synthetic "interrupted" result and the remaining
//!   text is committed.

use std::collections::{BTreeMap, VecDeque};
use std::sync::Arc;
use std::time::{Duration, Instant};

use base64::Engine;
use oort_acp::client::FsWriteRequestHandle;
use oort_acp::protocol::{
    CreateTerminalResponse, ElicitationAcceptAction, ElicitationAction, ElicitationContentValue,
    ElicitationMode, KillTerminalResponse, PermissionChoice, PermissionOption, PlanEntryStatus,
    PromptResponse, ReleaseTerminalResponse, RequestPermissionOutcome, SessionUpdate, StopReason,
    TerminalExitStatus, TerminalId, TerminalOutputResponse, ToolCall as AcpCall, ToolCallContent,
    ToolCallStatus, ToolCallUpdate, WaitForTerminalExitResponse, WriteTextFileRequest,
    WriteTextFileResponse, content_image, content_text, option_named, pick_option, text_block,
    wire_name,
};
use oort_acp::{AcpError, AcpEvent, ElicitationRequest, PermissionRequest, SteerOutcome};
use oort_agent::{
    AgentEvent, AgentState, ApprovalDecision, ApprovalPolicyKind, InterruptPoint, Lineage,
    LoopInput, Phase, PhaseKind, PlanStatus, PlanStep, SessionJournal, SessionStore, TitleSource,
    ToolDecision, WaitingInfo, WaitingKind,
};
use oort_llm::{ContentPart, ImageSource, Message, Role, ToolCall, ToolResult};
use oort_storage::acp::PermissionPolicy;
use serde_json::{Value, json};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use super::agent_term::{self, AgentTerm};
use super::runtime::{AcpRuntime, LiveConn};
use crate::approval::ApprovalHandle;
use crate::hub::Hub;
use crate::registry::Registry;
use crate::session_tools::{RENDER_CANVAS, RENDER_WIDGET};

/// How long a cancelled turn may take to wind down before Oort stops waiting for it.
const CANCEL_GRACE: Duration = Duration::from_secs(15);
/// The runner exits after this long without input (the connection has its own TTL).
const RUNNER_IDLE: Duration = Duration::from_secs(15 * 60);
/// An unprompted turn (the agent working by itself) ends after this long without a word from
/// the agent while nothing is open.
const AUTONOMOUS_QUIET: Duration = Duration::from_secs(3);
/// After a turn ends, updates still arriving are part of it until the agent is quiet this long…
const DRAIN_QUIET: Duration = Duration::from_millis(150);
/// …for at most this long.
const DRAIN_MAX: Duration = Duration::from_secs(1);
/// Largest tool result kept in the history.
const MAX_RESULT_CHARS: usize = 200_000;

pub struct Runner {
    pub session_id: String,
    pub store: Arc<dyn SessionStore>,
    pub registry: Arc<Registry>,
    pub runtime: Arc<AcpRuntime>,
    pub terminals: Arc<crate::terminal::TerminalManager>,
    pub events: mpsc::Sender<AgentEvent>,
    pub cancel: CancellationToken,
    pub approval: Arc<ApprovalHandle>,
    pub hub: Arc<Hub>,
    pub lineage: Lineage,
    pub title_source: TitleSource,
}

/// The `session/prompt` a turn waits for.
type PromptFuture =
    std::pin::Pin<Box<dyn Future<Output = Result<PromptResponse, AcpError>> + Send>>;

/// How a turn begins.
enum Start {
    /// Oort prompts the agent with the user's new messages.
    Prompt,
    /// The agent works by itself (e.g. a goal auto-turn), with no `session/prompt`.
    Unprompted(Arc<LiveConn>),
}

/// An `elicitation/create` that outlived the turn that asked it (for example `codex-acp`'s
/// `request_user_input_async`, which ends `session/prompt` without waiting for an answer).
struct PendingElicitation {
    call: ToolCall,
    request: ElicitationRequest,
    reason: String,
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

enum IdleWake {
    Cancel,
    Input(Option<LoopInput>),
    Event(Option<Box<AcpEvent>>),
    Timeout,
}

/// Why [`Runner::run`] stopped with an error.
pub type RunError = String;

impl Runner {
    fn resolve_acp_terminal_cwd(
        &self,
        requested: Option<&std::path::Path>,
    ) -> Result<std::path::PathBuf, String> {
        let root = self
            .lineage
            .worktree
            .as_ref()
            .map(|w| std::path::PathBuf::from(&w.path))
            .or_else(|| {
                self.lineage
                    .workspace_root
                    .as_ref()
                    .map(std::path::PathBuf::from)
            });
        match (requested, root) {
            (Some(req_cwd), Some(ws)) => {
                let candidate = if req_cwd.is_absolute() {
                    req_cwd.to_path_buf()
                } else {
                    ws.join(req_cwd)
                };
                let canon_ws = ws.canonicalize().unwrap_or(ws);
                let canon_dir = candidate
                    .canonicalize()
                    .map_err(|e| format!("invalid cwd {}: {e}", candidate.display()))?;
                if !canon_dir.starts_with(&canon_ws) {
                    return Err(format!(
                        "cwd {} is outside workspace {}",
                        canon_dir.display(),
                        canon_ws.display()
                    ));
                }
                if !canon_dir.is_dir() {
                    return Err(format!("cwd {} is not a directory", canon_dir.display()));
                }
                Ok(canon_dir)
            }
            (None, Some(ws)) => {
                if !ws.is_dir() {
                    return Err(format!("workspace {} is not a directory", ws.display()));
                }
                Ok(ws)
            }
            (Some(req_cwd), None) => {
                if !req_cwd.is_dir() {
                    return Err(format!("cwd {} is not a directory", req_cwd.display()));
                }
                Ok(req_cwd.to_path_buf())
            }
            (None, None) => Ok(std::env::temp_dir()),
        }
    }

    fn handle_terminal_create(&self, req: oort_acp::client::TerminalCreateRequestHandle) {
        let cwd = match self.resolve_acp_terminal_cwd(req.request.cwd.as_deref()) {
            Ok(d) => d,
            Err(e) => {
                req.fail(e);
                return;
            }
        };
        let command_display = if req.request.args.is_empty() {
            req.request.command.clone()
        } else {
            format!("{} {}", req.request.command, req.request.args.join(" "))
        };
        let base_spec = oort_tools::oort_sandbox::CommandSpec {
            program: req.request.command.clone(),
            args: req.request.args.clone(),
            cwd: cwd.clone(),
            env: req
                .request
                .env
                .iter()
                .map(|e| (e.name.clone(), e.value.clone()))
                .collect(),
        };
        let active_sb = self.registry.sandbox.current();
        let ws_set = self
            .lineage
            .worktree
            .as_ref()
            .map(|w| std::path::PathBuf::from(&w.path))
            .or_else(|| {
                self.lineage
                    .workspace_root
                    .as_ref()
                    .map(std::path::PathBuf::from)
            })
            .map(oort_tools::WorkspaceSet::single_local);
        let prepared = oort_tools::sandboxing::prepare(&active_sb, ws_set.as_ref(), false, false);
        let wrapped = match oort_tools::sandboxing::wrap_spec(base_spec, prepared.as_ref()) {
            Ok(w) => w,
            Err(e) => {
                req.fail(e.to_string());
                return;
            }
        };
        let wrapped_spec = wrapped.spec.clone();
        let spec = oort_tools::CommandPtySpec {
            session_id: self.session_id.clone(),
            root: String::new(),
            tool_call_id: None,
            command_display,
            program: wrapped_spec.program,
            args: wrapped_spec.args,
            cwd: wrapped_spec.cwd,
            env: wrapped_spec.env.into_iter().collect(),
            cols: 120,
            rows: 36,
            sandbox_driver: oort_tools::sandboxing::driver_name(prepared.as_ref()),
            output_byte_limit: req.request.output_byte_limit.map(|n| n as usize),
            origin: oort_tools::CommandOrigin::Acp,
        };
        match self.terminals.spawn_command(spec) {
            Ok(term) => {
                let term_id = term.info().term_id;
                let mgr = Arc::clone(&self.terminals);
                let tid = term_id.clone();
                tokio::spawn(async move {
                    let _ = mgr.wait_for_exit(&tid).await;
                    drop(wrapped);
                });
                req.respond(CreateTerminalResponse::new(TerminalId::new(term_id)));
            }
            Err(e) => {
                drop(wrapped);
                req.fail(e.to_string());
            }
        }
    }

    fn acp_exit_status(st: oort_tools::CommandExitStatus) -> TerminalExitStatus {
        let mut out = TerminalExitStatus::new();
        if let Some(code) = st.exit_code
            && code >= 0
        {
            out = out.exit_code(code as u32);
        }
        if let Some(sig) = st.signal {
            out = out.signal(sig);
        }
        out
    }

    fn handle_terminal_output(&self, req: oort_acp::client::TerminalOutputRequestHandle) {
        let tid = req.request.terminal_id.0.to_string();
        let Some(term) = self.terminals.get(&tid) else {
            req.fail(format!("unknown terminal `{tid}`"));
            return;
        };
        if term.info().session_id != self.session_id {
            req.fail(format!("terminal `{tid}` does not belong to this session"));
            return;
        }
        let (output, truncated, exit) = term.command_output(None);
        let mut resp = TerminalOutputResponse::new(output, truncated);
        if let Some(st) = exit {
            resp = resp.exit_status(Self::acp_exit_status(st));
        }
        req.respond(resp);
    }

    fn handle_terminal_wait_for_exit(
        &self,
        req: oort_acp::client::TerminalWaitForExitRequestHandle,
    ) {
        let tid = req.request.terminal_id.0.to_string();
        let Some(term) = self.terminals.get(&tid) else {
            req.fail(format!("unknown terminal `{tid}`"));
            return;
        };
        if term.info().session_id != self.session_id {
            req.fail(format!("terminal `{tid}` does not belong to this session"));
            return;
        }
        let terminals = Arc::clone(&self.terminals);
        tokio::spawn(async move {
            match terminals.wait_for_exit(&tid).await {
                Some(st) => {
                    req.respond(WaitForTerminalExitResponse::new(Self::acp_exit_status(st)));
                }
                None => req.fail(format!("terminal `{tid}` closed")),
            }
        });
    }

    fn handle_terminal_kill(&self, req: oort_acp::client::TerminalKillRequestHandle) {
        let tid = req.request.terminal_id.0.to_string();
        let Some(term) = self.terminals.get(&tid) else {
            req.fail(format!("unknown terminal `{tid}`"));
            return;
        };
        if term.info().session_id != self.session_id {
            req.fail(format!("terminal `{tid}` does not belong to this session"));
            return;
        }
        let _ = self.terminals.kill_command(&tid, false);
        req.respond(KillTerminalResponse::new());
    }

    fn handle_terminal_release(&self, req: oort_acp::client::TerminalReleaseRequestHandle) {
        let tid = req.request.terminal_id.0.to_string();
        let Some(term) = self.terminals.get(&tid) else {
            req.fail(format!("unknown terminal `{tid}`"));
            return;
        };
        if term.info().session_id != self.session_id {
            req.fail(format!("terminal `{tid}` does not belong to this session"));
            return;
        }
        let _ = self.terminals.release(&tid, true);
        req.respond(ReleaseTerminalResponse::new());
    }

    async fn emit(&self, event: AgentEvent) {
        let _ = self.events.send(event).await;
    }

    async fn commit(
        &self,
        journal: &mut SessionJournal,
        state: &AgentState,
    ) -> Result<(), RunError> {
        if let Some(delta) = journal.delta(state) {
            self.store
                .commit_step(&self.session_id, &delta)
                .await
                .map_err(|e| e.to_string())?;
            journal.mark_committed(state);
        }
        Ok(())
    }

    /// Resolves a session-level pending elicitation (answered, declined, or cancelled),
    /// committing its `ToolResult` and returning the session phase to `Idle`.
    async fn resolve_pending_elicitation(
        &self,
        pending: PendingElicitation,
        action: ElicitationAction,
        shown: String,
        declined: bool,
        state: &mut AgentState,
        journal: &mut SessionJournal,
    ) -> Result<(), RunError> {
        pending.request.respond(action);
        let result = ToolResult {
            tool_call_id: pending.call.id.clone(),
            name: Some(pending.call.name.clone()),
            content: shown,
            is_error: declined,
            ui_call: None,
        };
        state.append_external(Message::new(
            Role::Tool,
            vec![ContentPart::ToolResult(result.clone())],
        ));
        state.phase = Phase::Idle;
        self.commit(journal, state).await?;
        self.emit(AgentEvent::ToolFinished { result }).await;
        self.emit(AgentEvent::PhaseChanged {
            phase: PhaseKind::Idle,
        })
        .await;
        Ok(())
    }

    pub async fn run(
        self,
        mut state: AgentState,
        mut inbox: mpsc::Receiver<LoopInput>,
    ) -> Result<(), RunError> {
        let mut journal = SessionJournal::new(&state);
        self.recover(&mut state, &mut journal).await?;
        // What the agent sent on its own between turns: it starts an unprompted turn.
        let mut backlog: VecDeque<AcpEvent> = VecDeque::new();
        // An async `elicitation/create` kept answerable after its turn returned.
        let mut pending_elicit: Option<PendingElicitation> = None;
        loop {
            if self.cancel.is_cancelled() {
                if let Some(pe) = pending_elicit.take() {
                    self.resolve_pending_elicitation(
                        pe,
                        ElicitationAction::Cancel,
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
                                ElicitationAction::Cancel,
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
            if let Some(m) = state.pending_steers.pop_front() {
                if let Some(pe) = pending_elicit.take() {
                    self.resolve_pending_elicitation(
                        pe,
                        ElicitationAction::Cancel,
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
                self.emit(AgentEvent::SteerApplied { count: 1 }).await;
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
                            ElicitationAction::Cancel,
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
                                    ElicitationAction::Cancel,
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
                                    ElicitationAction::Cancel,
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
                        Some(LoopInput::Compact) => self.emit(AgentEvent::CompactionSkipped).await,
                        Some(LoopInput::Approval { call_id, decision }) => {
                            if pending_elicit
                                .as_ref()
                                .is_some_and(|p| p.call.id == call_id)
                            {
                                let pe = pending_elicit.take().expect("checked");
                                let (action, shown, declined) = elicitation_answer(&decision);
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
                            ElicitationAction::Cancel,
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
                        ElicitationAction::Cancel,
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
                AcpEvent::Update(n) if *n.session_id.0 == *conn.acp_session_id => {
                    if starts_turn(&n.update) {
                        backlog.push_back(AcpEvent::Update(n));
                    } else {
                        // State and info updates change no history.
                        let mut tb = TurnState::new(state.turn);
                        self.apply(&conn, n.update, &mut state, &mut journal, &mut tb)
                            .await?;
                    }
                }
                AcpEvent::Update(_) | AcpEvent::ElicitationComplete(_) => {}
                asked @ (AcpEvent::Permission(_) | AcpEvent::Elicitation(_)) => {
                    backlog.push_back(asked);
                }
                AcpEvent::TerminalCreate(req) => self.handle_terminal_create(req),
                AcpEvent::TerminalOutput(req) => self.handle_terminal_output(req),
                AcpEvent::TerminalWaitForExit(req) => self.handle_terminal_wait_for_exit(req),
                AcpEvent::TerminalKill(req) => self.handle_terminal_kill(req),
                AcpEvent::TerminalRelease(req) => self.handle_terminal_release(req),
                AcpEvent::FsRead(req) => self.handle_fs_read(req),
                // A write may need the user: it starts an unprompted turn, like a permission.
                AcpEvent::FsWrite(req) => backlog.push_back(AcpEvent::FsWrite(req)),
            }
        }
    }

    /// A session stored mid-turn (the server stopped, the agent died): open calls are closed
    /// with an "interrupted" result. A pending permission request is gone with its connection.
    async fn recover(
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

    #[allow(clippy::too_many_arguments)]
    async fn turn(
        &self,
        state: &mut AgentState,
        journal: &mut SessionJournal,
        inbox: &mut mpsc::Receiver<LoopInput>,
        backlog: &mut VecDeque<AcpEvent>,
        pending_elicit: &mut Option<PendingElicitation>,
        start: Start,
    ) -> Result<(), RunError> {
        let (conn, blocks) = match start {
            Start::Prompt => {
                let messages = state.messages();
                let start = messages
                    .iter()
                    .rposition(|m| m.role != Role::User)
                    .map_or(0, |i| i + 1);
                let earlier = messages[..start].to_vec();
                let prompt_msgs = messages[start..].to_vec();
                let binding = self
                    .registry
                    .acp_agents
                    .acp_binding(&self.session_id)
                    .await
                    .map_err(|e| e.to_string())?;
                state.turn += 1;
                self.emit(AgentEvent::TurnStarted { turn: state.turn })
                    .await;
                self.emit(AgentEvent::PhaseChanged {
                    phase: PhaseKind::Ready,
                })
                .await;
                let cwd = crate::registry::effective_workspace_root(&self.lineage);
                let needs_connect = self.runtime.get(&self.session_id).await.is_none();
                if needs_connect {
                    let agent_name = match binding.acp_agent_id.as_deref() {
                        Some(aid) => self
                            .registry
                            .acp_agents
                            .get_acp_agent(aid)
                            .await
                            .map(|a| a.name)
                            .unwrap_or_else(|_| aid.to_string()),
                        None => String::new(),
                    };
                    self.emit(AgentEvent::Waiting {
                        info: Some(WaitingInfo {
                            kind: WaitingKind::ConnectingAcp,
                            target: (!agent_name.is_empty()).then_some(agent_name),
                        }),
                    })
                    .await;
                }
                let opened = self
                    .runtime
                    .connect(
                        &self.registry,
                        &self.session_id,
                        &binding,
                        cwd,
                        !earlier.is_empty(),
                    )
                    .await;
                if needs_connect {
                    self.emit(AgentEvent::Waiting { info: None }).await;
                }
                let opened = match opened {
                    Ok(o) => o,
                    // Nothing was said yet: the phase stays `Ready`, so a retry sends the prompt
                    // again.
                    Err(e) => return Err(e.to_string()),
                };
                let conn = opened.conn;
                self.publish_state(&conn).await;
                let mut blocks = Vec::new();
                if opened.needs_handoff {
                    blocks.push(text_block(handoff(&earlier)));
                }
                let caps = &conn.init.agent_capabilities.prompt_capabilities;
                for m in &prompt_msgs {
                    blocks.extend(self.to_blocks(m, caps).await);
                }
                if blocks.is_empty() {
                    blocks.push(text_block(""));
                }
                (conn, Some(blocks))
            }
            Start::Unprompted(conn) => {
                state.turn += 1;
                state.phase = Phase::Ready;
                self.commit(journal, state).await?;
                self.emit(AgentEvent::TurnStarted { turn: state.turn })
                    .await;
                self.emit(AgentEvent::PhaseChanged {
                    phase: PhaseKind::Ready,
                })
                .await;
                (conn, None)
            }
        };
        // Keep idle eviction from closing the agent while this turn is running.
        let _busy = conn.acquire_busy();
        let turn = state.turn;
        let agent = self
            .registry
            .acp_agents
            .get_acp_agent(&conn.agent_id)
            .await
            .map_err(|e| e.to_string())?;
        let prompt_caps = &conn.init.agent_capabilities.prompt_capabilities;
        let steering = oort_acp::steering_supported(&conn.init);

        let mut tb = TurnState::new(turn);
        // A local agent's Markdown may point at image files on this machine, which a browser
        // cannot open: they are copied into attachments when the text is committed.
        tb.local_files = matches!(
            agent.transport,
            oort_storage::acp::AcpTransport::Stdio { .. }
        ) && agent
            .options
            .sandbox_driver
            .as_deref()
            .is_none_or(|d| d == "bwrap");
        let client = conn.client.clone();
        let sid = conn.acp_session_id.clone();
        // An unprompted turn has no `session/prompt` to wait for: it ends once the agent has
        // been quiet for a while with nothing open.
        let unprompted = blocks.is_none();
        let mut prompt: Option<PromptFuture> = blocks.map(|blocks| {
            let (client, sid) = (client.clone(), sid.clone());
            Box::pin(async move { client.prompt(&sid, blocks).await }) as PromptFuture
        });
        let mut events = conn.events.lock().await;
        let mut early = std::mem::take(backlog);
        let mut pending: Option<(String, PermissionRequest)> = None;
        let mut eliciting: Option<(ToolCall, ElicitationRequest)> = None;
        let mut writing: Option<(ToolCall, FsWriteRequestHandle)> = None;
        // Requests that need the user and arrived while another card was up, shown in order.
        let mut queued: VecDeque<Asked> = VecDeque::new();
        let mut cancel_at: Option<Instant> = None;
        let mut quiet_at = tokio::time::Instant::now() + AUTONOMOUS_QUIET;
        let closed = client.closed();

        let result: Result<PromptResponse, AcpError> = loop {
            self.land_steers(&mut tb, state, journal).await?;
            let deadline = cancel_at.map(|t| tokio::time::Instant::from_std(t + CANCEL_GRACE));
            let quiet = unprompted
                && pending.is_none()
                && eliciting.is_none()
                && writing.is_none()
                && queued.is_empty()
                && (tb.open.is_empty() || cancel_at.is_some());
            let event = match early.pop_front() {
                Some(ev) => ev,
                None => tokio::select! {
                    r = async { prompt.as_mut().expect("checked").await }, if prompt.is_some() => break r,
                    ev = events.recv() => match ev {
                        None => break Err(AcpError::Closed),
                        Some(ev) => ev,
                    },
                    input = inbox.recv(), if cancel_at.is_none() => {
                        match input {
                            Some(LoopInput::Steer(m)) => {
                                let injected = steering && {
                                    let blocks = self.to_blocks(&m, prompt_caps).await;
                                    match client.steer(&sid, blocks).await {
                                        Ok(SteerOutcome::Injected | SteerOutcome::StartedNewTurn) => true,
                                        Ok(_) => false,
                                        Err(e) => {
                                            tracing::debug!(session = %self.session_id, error = %e, "steering failed; queued");
                                            false
                                        }
                                    }
                                };
                                if injected {
                                    tb.steered.push(m);
                                } else {
                                    let text = m.text();
                                    state.pending_steers.push_back(m);
                                    self.commit(journal, state).await?;
                                    self.emit(AgentEvent::SteerQueued { text }).await;
                                }
                            }
                            Some(LoopInput::Interrupt(m)) => {
                                state.pending_steers.push_front(m);
                                self.commit(journal, state).await?;
                                cancel_at = Some(Instant::now());
                                if let Some((_, e)) = eliciting.take() { e.respond(ElicitationAction::Cancel); }
                                if let Some((_, w)) = writing.take() { w.fail("the turn was stopped"); }
                                cancel_all(&mut queued);
                                self.stop(&client, &sid, &mut pending, state, journal, &tb).await?;
                            }
                            Some(LoopInput::Approval { call_id, decision }) => {
                                if eliciting.as_ref().is_some_and(|(c, _)| c.id == call_id) {
                                    let (call, e) = eliciting.take().expect("checked");
                                    let (action, shown, declined) = elicitation_answer(&decision);
                                    e.respond(action);
                                    tb.answer_call(self, &call, shown, declined, state, journal).await?;
                                    self.emit(AgentEvent::PhaseChanged { phase: phase_kind(&state.phase) }).await;
                                } else if pending_elicit.as_ref().is_some_and(|p| p.call.id == call_id) {
                                    let pe = pending_elicit.take().expect("checked");
                                    let (action, shown, declined) = elicitation_answer(&decision);
                                    pe.request.respond(action);
                                    tb.answer_call(self, &pe.call, shown, declined, state, journal).await?;
                                    self.emit(AgentEvent::PhaseChanged { phase: phase_kind(&state.phase) }).await;
                                } else if writing.as_ref().is_some_and(|(c, _)| c.id == call_id) {
                                    let (call, w) = writing.take().expect("checked");
                                    let allow = match &decision {
                                        ApprovalDecision::Approve => true,
                                        ApprovalDecision::Deny { .. } => false,
                                        ApprovalDecision::Answer { content } => content.starts_with("allow"),
                                    };
                                    self.runtime.clear_preview(&self.session_id);
                                    let path = w.request.path.display().to_string();
                                    let (shown, failed) = if allow {
                                        match self.fs_write(&w.request).await {
                                            Ok(n) => {
                                                w.respond(WriteTextFileResponse::new());
                                                (format!("Wrote {n} bytes to {path}"), false)
                                            }
                                            Err(e) => {
                                                w.fail(e.clone());
                                                (e, true)
                                            }
                                        }
                                    } else {
                                        w.fail("the user denied the write");
                                        (format!("Denied writing {path}"), true)
                                    };
                                    tb.answer_call(self, &call, shown, failed, state, journal).await?;
                                    self.emit(AgentEvent::PhaseChanged { phase: phase_kind(&state.phase) }).await;
                                } else if pending.as_ref().is_some_and(|(id, _)| *id == call_id) {
                                    let (_, p) = pending.take().expect("checked");
                                    let outcome = match &decision {
                                        ApprovalDecision::Approve => pick_option(&p.request.options, PermissionChoice::AllowOnce),
                                        ApprovalDecision::Deny { .. } => pick_option(&p.request.options, PermissionChoice::RejectOnce),
                                        ApprovalDecision::Answer { content } => {
                                            match option_named(&p.request.options, content) {
                                                Some(o) => o,
                                                // Unknown answers fail closed: only an explicit allow allows.
                                                None if content.starts_with("allow") => pick_option(&p.request.options, PermissionChoice::AllowOnce),
                                                None => pick_option(&p.request.options, PermissionChoice::RejectOnce),
                                            }
                                        }
                                    };
                                    p.respond(outcome);
                                    self.runtime.clear_preview(&self.session_id);
                                    state.phase = tb.phase();
                                    self.commit(journal, state).await?;
                                    self.emit(AgentEvent::PhaseChanged { phase: phase_kind(&state.phase) }).await;
                                }
                                if pending.is_none() && eliciting.is_none() && writing.is_none()
                                    && let Some(next) = queued.pop_front()
                                {
                                    self.ask(next, &conn.agent_name, &mut tb, state, journal, &mut pending, &mut eliciting, &mut writing).await?;
                                }
                                // The agent goes on once answered: the quiet period starts over.
                                quiet_at = tokio::time::Instant::now() + AUTONOMOUS_QUIET;
                            }
                            Some(LoopInput::Compact) => self.emit(AgentEvent::CompactionSkipped).await,
                            Some(LoopInput::Shutdown) | None => {
                                cancel_at = Some(Instant::now());
                                if let Some((_, e)) = eliciting.take() { e.respond(ElicitationAction::Cancel); }
                                if let Some((_, w)) = writing.take() { w.fail("the turn was stopped"); }
                                cancel_all(&mut queued);
                                self.stop(&client, &sid, &mut pending, state, journal, &tb).await?;
                            }
                        }
                        continue;
                    }
                    _ = self.cancel.cancelled(), if cancel_at.is_none() => {
                        cancel_at = Some(Instant::now());
                        if let Some((_, e)) = eliciting.take() { e.respond(ElicitationAction::Cancel); }
                        if let Some((_, w)) = writing.take() { w.fail("the turn was stopped"); }
                        cancel_all(&mut queued);
                        self.stop(&client, &sid, &mut pending, state, journal, &tb).await?;
                        continue;
                    }
                    _ = closed.cancelled() => break Err(AcpError::Closed),
                    _ = tokio::time::sleep_until(deadline.unwrap_or_else(tokio::time::Instant::now)), if deadline.is_some() => {
                        break Ok(PromptResponse::new(StopReason::Cancelled));
                    }
                    _ = tokio::time::sleep_until(quiet_at), if quiet => {
                        break Ok(PromptResponse::new(if cancel_at.is_some() { StopReason::Cancelled } else { StopReason::EndTurn }));
                    }
                },
            };
            conn.touch();
            quiet_at = tokio::time::Instant::now() + AUTONOMOUS_QUIET;
            match event {
                AcpEvent::Update(n) => {
                    if *n.session_id.0 == *sid {
                        self.apply(&conn, n.update, state, journal, &mut tb).await?;
                    }
                }
                AcpEvent::Elicitation(e) => {
                    if cancel_at.is_some() {
                        e.respond(ElicitationAction::Cancel);
                    } else if pending.is_some() || eliciting.is_some() || writing.is_some() {
                        queued.push_back(Asked::Elicitation(e));
                    } else {
                        self.ask(
                            Asked::Elicitation(e),
                            &conn.agent_name,
                            &mut tb,
                            state,
                            journal,
                            &mut pending,
                            &mut eliciting,
                            &mut writing,
                        )
                        .await?;
                    }
                }
                // A URL elicitation finished in the browser; the agent goes on by itself.
                AcpEvent::ElicitationComplete(_) => {}
                AcpEvent::Permission(p) => {
                    if cancel_at.is_some() {
                        p.respond(RequestPermissionOutcome::Cancelled);
                        continue;
                    }
                    let kind = p.request.tool_call.fields.kind.as_ref().map(wire_name);
                    let display_only = is_display_only(&call_name(&tb.view(&p.request.tool_call)));
                    let choice =
                        if display_only && self.approval.get() != ApprovalPolicyKind::AlwaysAsk {
                            // Oort's own widgets and canvases only draw in this chat.
                            Some(PermissionChoice::AllowOnce)
                        } else {
                            auto_choice(
                                agent.options.permission_policy,
                                self.approval.get(),
                                kind.as_deref(),
                            )
                        };
                    match choice {
                        Some(choice) => {
                            let outcome = pick_option(&p.request.options, choice);
                            p.respond(outcome);
                        }
                        None if pending.is_some() || eliciting.is_some() || writing.is_some() => {
                            queued.push_back(Asked::Permission(p))
                        }
                        None => {
                            self.ask(
                                Asked::Permission(p),
                                &conn.agent_name,
                                &mut tb,
                                state,
                                journal,
                                &mut pending,
                                &mut eliciting,
                                &mut writing,
                            )
                            .await?;
                        }
                    }
                }
                AcpEvent::FsRead(req) => self.handle_fs_read(req),
                AcpEvent::FsWrite(w) => {
                    if cancel_at.is_some() {
                        w.fail("the turn was stopped");
                        continue;
                    }
                    let choice = auto_choice(
                        agent.options.permission_policy,
                        self.approval.get(),
                        Some("edit"),
                    );
                    match choice {
                        Some(_) => self.fs_write_now(w).await,
                        None if pending.is_some() || eliciting.is_some() || writing.is_some() => {
                            queued.push_back(Asked::FsWrite(w))
                        }
                        None => {
                            self.ask(
                                Asked::FsWrite(w),
                                &conn.agent_name,
                                &mut tb,
                                state,
                                journal,
                                &mut pending,
                                &mut eliciting,
                                &mut writing,
                            )
                            .await?;
                        }
                    }
                }
                AcpEvent::TerminalCreate(req) => {
                    self.handle_terminal_create(req);
                }
                AcpEvent::TerminalOutput(req) => {
                    self.handle_terminal_output(req);
                }
                AcpEvent::TerminalWaitForExit(req) => {
                    self.handle_terminal_wait_for_exit(req);
                }
                AcpEvent::TerminalKill(req) => {
                    self.handle_terminal_kill(req);
                }
                AcpEvent::TerminalRelease(req) => {
                    self.handle_terminal_release(req);
                }
            }
        };
        let stopped = cancel_at.is_some()
            || matches!(&result, Ok(r) if r.stop_reason == StopReason::Cancelled);
        // Updates sent before the response may still be on their way: they are taken until the
        // agent is quiet (for a short while at most), so none starts an unprompted turn. A
        // request the agent sent after it (work of its own) is kept for that turn.
        let drain_until = tokio::time::Instant::now() + DRAIN_MAX;
        while let Ok(Some(ev)) = tokio::time::timeout_at(
            (tokio::time::Instant::now() + DRAIN_QUIET).min(drain_until),
            events.recv(),
        )
        .await
        {
            match ev {
                AcpEvent::Update(n) if *n.session_id.0 == *sid => {
                    self.apply(&conn, n.update, state, journal, &mut tb).await?;
                }
                AcpEvent::Update(_) | AcpEvent::ElicitationComplete(_) => {}
                asked @ (AcpEvent::Permission(_) | AcpEvent::Elicitation(_))
                    if result.is_ok() && !stopped =>
                {
                    backlog.push_back(asked);
                }
                AcpEvent::Permission(p) => p.respond(RequestPermissionOutcome::Cancelled),
                AcpEvent::Elicitation(e) => e.respond(ElicitationAction::Cancel),
                AcpEvent::TerminalCreate(req) => self.handle_terminal_create(req),
                AcpEvent::TerminalOutput(req) => self.handle_terminal_output(req),
                AcpEvent::TerminalWaitForExit(req) => self.handle_terminal_wait_for_exit(req),
                AcpEvent::TerminalKill(req) => self.handle_terminal_kill(req),
                AcpEvent::TerminalRelease(req) => self.handle_terminal_release(req),
                AcpEvent::FsRead(req) => self.handle_fs_read(req),
                AcpEvent::FsWrite(w) if result.is_ok() && !stopped => {
                    backlog.push_back(AcpEvent::FsWrite(w));
                }
                AcpEvent::FsWrite(w) => w.fail("the turn ended"),
            }
        }
        drop(events);
        // The turn's tokens (`PromptResponse.usage`) and the cost it reported along the way are
        // one ledger row (#144).
        let usage = result.as_ref().ok().and_then(|r| r.usage.as_ref());
        super::usage::book_turn(
            &self.registry,
            &self.session_id,
            Some(&conn.agent_id),
            usage,
            std::mem::take(&mut tb.cost),
        )
        .await;
        let keep_elicit = result.is_ok() && !stopped && !client.is_closed();
        if keep_elicit {
            for asked in queued.drain(..) {
                match asked {
                    Asked::Elicitation(e) => backlog.push_back(AcpEvent::Elicitation(e)),
                    Asked::Permission(p) => p.respond(RequestPermissionOutcome::Cancelled),
                    Asked::FsWrite(w) => w.fail("the turn ended"),
                }
            }
        } else {
            cancel_all(&mut queued);
        }
        if let Some((_, p)) = pending.take() {
            p.respond(RequestPermissionOutcome::Cancelled);
        }
        if let Some((call, e)) = eliciting.take() {
            if keep_elicit {
                // Keep an unanswered elicitation alive across turns (e.g. `codex-acp`'s
                // `request_user_input_async`, which ends `session/prompt` without waiting for
                // the user's answer). Remove it from `tb.open` so `tb.finish` does not mark it
                // interrupted.
                tb.open.retain(|c| c.id != call.id);
                if let Some(prev) = pending_elicit.replace(PendingElicitation {
                    call,
                    request: e,
                    reason: format!("{} asks for input", conn.agent_name),
                }) {
                    self.resolve_pending_elicitation(
                        prev,
                        ElicitationAction::Cancel,
                        "cancelled".into(),
                        true,
                        state,
                        journal,
                    )
                    .await?;
                }
            } else {
                e.respond(ElicitationAction::Cancel);
            }
        } else if !keep_elicit && let Some(prev) = pending_elicit.take() {
            self.resolve_pending_elicitation(
                prev,
                ElicitationAction::Cancel,
                oort_agent::INTERRUPTED_TOOL_RESULT.into(),
                true,
                state,
                journal,
            )
            .await?;
        }
        if let Some((_, w)) = writing.take() {
            w.fail("the turn ended");
        }
        self.runtime.clear_preview(&self.session_id);
        conn.touch();
        if result.is_err() && client.is_closed() {
            // A dead agent is not reused; the next prompt starts it again (or waits for Retry
            // when the agent's `auto_restart` is off).
            self.runtime.mark_exited(&self.session_id);
            self.runtime.evict(&self.session_id).await;
            backlog.clear();
        } else {
            self.runtime.schedule_eviction(self.session_id.clone());
        }
        tb.finish(self, state, journal).await?;
        self.land_steers(&mut tb, state, journal).await?;
        match result {
            Ok(resp) => {
                if let Some(note) = stop_note(&resp.stop_reason) {
                    self.emit(AgentEvent::TextDelta {
                        step_index: turn,
                        block_id: format!("{}:text", state.messages().len()),
                        delta: note.clone(),
                    })
                    .await;
                    tb.text.push_str(&note);
                    tb.flush(self, state, journal, vec![]).await?;
                }
                if stopped {
                    self.emit(AgentEvent::Interrupted {
                        during: InterruptPoint::LlmStream,
                    })
                    .await;
                }
            }
            Err(e) => {
                if tb.committed_any {
                    state.phase = Phase::Idle;
                }
                self.commit(journal, state).await?;
                return Err(format!("ACP agent `{}`: {e}", conn.agent_name));
            }
        }
        if let Some(pe) = pending_elicit.as_ref() {
            state.phase = pe.phase();
            self.commit(journal, state).await?;
            self.emit(AgentEvent::PhaseChanged {
                phase: PhaseKind::AwaitingApproval,
            })
            .await;
            self.emit(AgentEvent::Completed).await;
        } else {
            state.phase = Phase::Idle;
            self.commit(journal, state).await?;
            if !stopped || state.pending_steers.is_empty() {
                self.emit(AgentEvent::PhaseChanged {
                    phase: PhaseKind::Idle,
                })
                .await;
                self.emit(AgentEvent::Completed).await;
            }
        }
        self.title(state).await;
        Ok(())
    }

    /// Records input the agent took mid-turn (`_session/steering`) as user messages, once no
    /// tool call is open: the history keeps a call next to its result.
    async fn land_steers(
        &self,
        tb: &mut TurnState,
        state: &mut AgentState,
        journal: &mut SessionJournal,
    ) -> Result<(), RunError> {
        if tb.steered.is_empty() || !tb.open.is_empty() {
            return Ok(());
        }
        tb.flush(self, state, journal, vec![]).await?;
        let steered = std::mem::take(&mut tb.steered);
        let texts: Vec<String> = steered.iter().map(Message::text).collect();
        for m in steered {
            state.append_external(m);
        }
        state.phase = tb.phase();
        self.commit(journal, state).await?;
        for text in texts {
            self.emit(AgentEvent::SteerInjected { text }).await;
        }
        Ok(())
    }

    /// Shows a request that needs the user as a card: a permission as an approval of its tool
    /// call, an elicitation as an `ask_user` call. The turn waits in `AwaitingApproval`.
    #[allow(clippy::too_many_arguments)]
    async fn ask(
        &self,
        asked: Asked,
        agent_name: &str,
        tb: &mut TurnState,
        state: &mut AgentState,
        journal: &mut SessionJournal,
        pending: &mut Option<(String, PermissionRequest)>,
        eliciting: &mut Option<(ToolCall, ElicitationRequest)>,
        writing: &mut Option<(ToolCall, FsWriteRequestHandle)>,
    ) -> Result<(), RunError> {
        // The request moves through by value: a reference held across an await would need
        // `Sync`, which the responders are not.
        let (call, decision, asked) = match asked {
            Asked::Permission(p) => {
                let call = tb
                    .ensure_call(self, &p.request.tool_call, state, journal)
                    .await?;
                let shown = tb.view(&p.request.tool_call);
                self.runtime.set_preview(
                    &self.session_id,
                    &call.id,
                    preview(&shown, &p.request.options),
                );
                let reason = format!("{agent_name} asks for permission");
                (
                    call,
                    ToolDecision::NeedHumanApproval { reason },
                    Asked::Permission(p),
                )
            }
            Asked::Elicitation(e) => {
                let call = tb.elicitation_call(&e);
                tb.flush(self, state, journal, vec![call.clone()]).await?;
                self.emit(AgentEvent::ToolStarted { call: call.clone() })
                    .await;
                let reason = format!("{agent_name} asks for input");
                (
                    call,
                    ToolDecision::NeedUserInput { reason },
                    Asked::Elicitation(e),
                )
            }
            Asked::FsWrite(w) => {
                let call = tb.fs_write_call(&w.request);
                tb.flush(self, state, journal, vec![call.clone()]).await?;
                self.emit(AgentEvent::ToolStarted { call: call.clone() })
                    .await;
                let preview = self.fs_write_preview(&w.request).await;
                self.runtime
                    .set_preview(&self.session_id, &call.id, preview);
                let reason = format!("{agent_name} asks to write a file");
                (
                    call,
                    ToolDecision::NeedHumanApproval { reason },
                    Asked::FsWrite(w),
                )
            }
        };
        let mut decision = Some(decision);
        let decisions = tb
            .open
            .iter()
            .map(|c| {
                let d = match (c.id == call.id).then(|| decision.take()).flatten() {
                    Some(d) => d,
                    None => ToolDecision::Approve,
                };
                (c.id.clone(), d)
            })
            .collect();
        state.phase = Phase::AwaitingApproval {
            calls: tb.open.clone(),
            decisions,
        };
        self.commit(journal, state).await?;
        self.emit(AgentEvent::ApprovalRequired {
            calls: vec![call.clone()],
        })
        .await;
        self.emit(AgentEvent::PhaseChanged {
            phase: PhaseKind::AwaitingApproval,
        })
        .await;
        match asked {
            Asked::Permission(p) => *pending = Some((call.id, p)),
            Asked::Elicitation(e) => *eliciting = Some((call, e)),
            Asked::FsWrite(w) => *writing = Some((call, w)),
        }
        Ok(())
    }

    /// `session/cancel`; a pending permission is answered `cancelled`.
    async fn stop(
        &self,
        client: &oort_acp::AcpClient,
        sid: &str,
        pending: &mut Option<(String, PermissionRequest)>,
        state: &mut AgentState,
        journal: &mut SessionJournal,
        tb: &TurnState,
    ) -> Result<(), RunError> {
        let _ = client.cancel(sid).await;
        if let Some((_, p)) = pending.take() {
            p.respond(RequestPermissionOutcome::Cancelled);
            self.runtime.clear_preview(&self.session_id);
            state.phase = tb.phase();
            self.commit(journal, state).await?;
        }
        Ok(())
    }

    async fn publish_state(&self, conn: &LiveConn) {
        let s = conn.snapshot();
        self.emit(AgentEvent::AcpStateUpdated {
            state: json!({
                "agent_id": conn.agent_id,
                "agent_name": conn.agent_name,
                "acp_session_id": conn.acp_session_id,
                "modes": s.modes,
                "commands": s.commands,
            }),
        })
        .await;
    }

    async fn apply(
        &self,
        conn: &LiveConn,
        update: SessionUpdate,
        state: &mut AgentState,
        journal: &mut SessionJournal,
        tb: &mut TurnState,
    ) -> Result<(), RunError> {
        match update {
            SessionUpdate::AgentThoughtChunk(c) => {
                if let Some(t) = content_text(&c.content) {
                    tb.thought(self, state, &t).await;
                }
            }
            SessionUpdate::AgentMessageChunk(c) => {
                if let Some(t) = content_text(&c.content) {
                    tb.say(self, state, &t).await;
                } else if let Some((mime, data)) = content_image(&c.content)
                    && let Some(part) = self.store_image(&mime, &data).await
                {
                    tb.end_thinking(self).await;
                    tb.images.push(part);
                }
            }
            SessionUpdate::ToolCall(c) => {
                tb.tool_call(self, ToolCallUpdate::from(c), state, journal)
                    .await?
            }
            SessionUpdate::ToolCallUpdate(u) => tb.tool_update(self, u, state, journal).await?,
            SessionUpdate::Plan(p) => {
                let steps: Vec<PlanStep> = p
                    .entries
                    .iter()
                    .enumerate()
                    .map(|(i, e)| PlanStep {
                        id: format!("{}", i + 1),
                        title: e.content.clone(),
                        status: match e.status {
                            PlanEntryStatus::Completed => PlanStatus::Done,
                            PlanEntryStatus::InProgress => PlanStatus::InProgress,
                            _ => PlanStatus::Pending,
                        },
                    })
                    .collect();
                tb.plan = Some(steps.clone());
                self.emit(AgentEvent::PlanUpdated { steps }).await;
            }
            u @ (SessionUpdate::CurrentModeUpdate(_)
            | SessionUpdate::AvailableCommandsUpdate(_)
            | SessionUpdate::ConfigOptionUpdate(_))
                if conn.apply(&u) =>
            {
                if let SessionUpdate::AvailableCommandsUpdate(c) = &u {
                    super::runtime::remember_commands(
                        &self.registry,
                        &conn.agent_id,
                        &c.available_commands,
                    )
                    .await;
                }
                if let SessionUpdate::CurrentModeUpdate(m) = &u {
                    let _ = self
                        .registry
                        .acp_agents
                        .set_acp_mode(&self.session_id, Some(&m.current_mode_id.0))
                        .await;
                }
                self.publish_state(conn).await;
            }
            u @ (SessionUpdate::UsageUpdate(_) | SessionUpdate::SessionInfoUpdate(_)) => {
                let change = super::runtime::record_info(
                    &self.registry,
                    &self.session_id,
                    &u,
                    Some(&mut tb.cost),
                )
                .await;
                if let Some(title) = change.title {
                    crate::title::publish(&self.hub, &self.session_id, &title);
                }
                if change.usage {
                    self.publish_state(conn).await;
                }
            }
            // User echoes, notices, …
            _ => {}
        }
        Ok(())
    }

    /// Keeps an image the agent sent in the attachment store (history holds references only).
    async fn store_image(&self, mime: &str, data: &str) -> Option<ContentPart> {
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(data.trim())
            .ok()?;
        let ext = match mime {
            "image/jpeg" | "image/jpg" => "jpg",
            "image/webp" => "webp",
            "image/gif" => "gif",
            _ => "png",
        };
        let saved = self
            .registry
            .attachments
            .save_deliverable(oort_storage::attachments::NewDeliverable {
                session_id: self.session_id.clone(),
                bytes,
                filename: format!("agent-image.{ext}"),
                source_path: None,
            })
            .await;
        match saved {
            Ok(a) if a.mime_type.starts_with("image/") => Some(ContentPart::Image {
                source: ImageSource::Attachment {
                    attachment_id: a.id,
                    media_type: a.mime_type,
                    filename: a.filename,
                    width: a.width,
                    height: a.height,
                },
            }),
            Ok(_) => None,
            Err(e) => {
                tracing::warn!(session = %self.session_id, error = %e, "agent image not stored");
                None
            }
        }
    }

    /// Rewrites Markdown links and images that point at local image files (`/abs/x.png`,
    /// `file:///abs/x.png`) to attachments holding a copy, so the chat can show them.
    async fn localize_files(&self, text: &str) -> String {
        let targets = local_image_targets(text);
        if targets.is_empty() {
            return text.to_string();
        }
        let mut out = String::with_capacity(text.len());
        let mut at = 0;
        let mut stored: BTreeMap<String, Option<String>> = BTreeMap::new();
        for (range, path) in targets {
            if !stored.contains_key(&path) {
                let id = self.store_local_image(&path).await;
                stored.insert(path.clone(), id);
            }
            if let Some(Some(id)) = stored.get(&path) {
                out.push_str(&text[at..range.start]);
                out.push_str(&format!("/api/attachments/{id}"));
                at = range.end;
            }
        }
        out.push_str(&text[at..]);
        out
    }

    async fn store_local_image(&self, path: &str) -> Option<String> {
        const MAX: u64 = 20 * 1024 * 1024;
        let meta = tokio::fs::metadata(path).await.ok()?;
        if !meta.is_file() || meta.len() > MAX {
            return None;
        }
        let bytes = tokio::fs::read(path).await.ok()?;
        let filename = std::path::Path::new(path)
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "agent-image".into());
        match self
            .registry
            .attachments
            .save_deliverable(oort_storage::attachments::NewDeliverable {
                session_id: self.session_id.clone(),
                bytes,
                filename,
                source_path: None,
            })
            .await
        {
            Ok(a) if a.mime_type.starts_with("image/") => Some(a.id),
            Ok(_) => None,
            Err(e) => {
                tracing::warn!(session = %self.session_id, error = %e, "local agent image not stored");
                None
            }
        }
    }

    /// Stores the images of a finished tool call and returns their attachment references.
    async fn tool_images(&self, c: &AcpCall) -> Vec<String> {
        let mut refs = Vec::new();
        for item in &c.content {
            let ToolCallContent::Content(x) = item else {
                continue;
            };
            let Some((mime, data)) = content_image(&x.content) else {
                continue;
            };
            let Some(ContentPart::Image {
                source: ImageSource::Attachment { attachment_id, .. },
            }) = self.store_image(&mime, &data).await
            else {
                continue;
            };
            if let Ok(Some(a)) = self
                .registry
                .attachments
                .get_attachment(&attachment_id)
                .await
                && let Ok(json) = serde_json::to_string(&crate::deliverables::Delivered::from(a))
            {
                refs.push(format!(
                    "{}{json}{}",
                    crate::deliverables::REFERENCE_OPEN,
                    crate::deliverables::REFERENCE_CLOSE
                ));
            }
        }
        refs
    }

    /// An attachment's bytes and MIME type.
    pub(super) async fn attachment(&self, id: &str) -> Option<(Vec<u8>, String)> {
        let a = self.registry.attachments.get_attachment(id).await.ok()??;
        let bytes = self.registry.attachments.read_attachment(&a).await.ok()?;
        Some((bytes, a.mime_type))
    }

    /// A readable title from the first message (no LLM call: the agent is not ours to use).
    async fn title(&self, state: &AgentState) {
        if self.title_source != TitleSource::Default {
            return;
        }
        let Some((user, _)) = crate::title::opening(state) else {
            return;
        };
        let user = self.registry.stickers.title_user(user).await;
        if let Some(t) = crate::title::fallback(&user)
            && matches!(
                self.store.set_provisional_title(&self.session_id, &t).await,
                Ok(true)
            )
        {
            crate::title::publish(&self.hub, &self.session_id, &t);
        }
    }
}

/// Updates that are the agent working (as opposed to state and info changes): while no turn
/// runs, they start an unprompted one.
fn starts_turn(update: &SessionUpdate) -> bool {
    matches!(
        update,
        SessionUpdate::AgentMessageChunk(_)
            | SessionUpdate::AgentThoughtChunk(_)
            | SessionUpdate::ToolCall(_)
            | SessionUpdate::ToolCallUpdate(_)
            | SessionUpdate::Plan(_)
    )
}

fn needs_turn(state: &AgentState) -> bool {
    state.phase == Phase::Ready
        && state
            .messages()
            .last()
            .is_some_and(|m| m.role == Role::User)
}

fn phase_kind(p: &Phase) -> PhaseKind {
    match p {
        Phase::Ready => PhaseKind::Ready,
        Phase::ToolsPending { .. } => PhaseKind::ToolsPending,
        Phase::AwaitingApproval { .. } => PhaseKind::AwaitingApproval,
        Phase::Idle => PhaseKind::Idle,
        Phase::Halted { .. } => PhaseKind::Halted,
    }
}

/// The reply to an `elicitation/create` from the card's answer, with what the chat keeps of it
/// and whether it was declined.
///
/// The card answers with JSON: `{"action": "accept", "content": {...}}` or
/// `{"action": "decline"}`. Anything else is taken as a plain-text answer to a single-field form
/// (`{"value": text}`), and a denial as a decline.
fn elicitation_answer(decision: &ApprovalDecision) -> (ElicitationAction, String, bool) {
    let content = match decision {
        ApprovalDecision::Approve => {
            return (
                ElicitationAction::Accept(ElicitationAcceptAction::new()),
                "accepted".into(),
                false,
            );
        }
        ApprovalDecision::Deny { .. } => {
            return (ElicitationAction::Decline, "declined".into(), true);
        }
        ApprovalDecision::Answer { content } => content,
    };
    let parsed: Option<Value> = serde_json::from_str(content).ok();
    match parsed
        .as_ref()
        .and_then(|v| v.get("action"))
        .and_then(Value::as_str)
    {
        Some("decline") => (ElicitationAction::Decline, "declined".into(), true),
        Some("cancel") => (ElicitationAction::Cancel, "cancelled".into(), true),
        Some(_) => {
            let fields = parsed
                .as_ref()
                .and_then(|v| v.get("content"))
                .cloned()
                .unwrap_or(Value::Null);
            // An empty object (a URL elicitation) is sent as no content at all.
            let map: Option<BTreeMap<String, ElicitationContentValue>> =
                serde_json::from_value(fields.clone())
                    .ok()
                    .filter(|m: &BTreeMap<_, _>| !m.is_empty());
            let shown = match &fields {
                Value::Object(o) if !o.is_empty() => o
                    .iter()
                    .map(|(k, v)| match v {
                        Value::String(s) => format!("{k}: {s}"),
                        Value::Array(a) => format!(
                            "{k}: {}",
                            a.iter()
                                .filter_map(Value::as_str)
                                .collect::<Vec<_>>()
                                .join(", ")
                        ),
                        other => format!("{k}: {other}"),
                    })
                    .collect::<Vec<_>>()
                    .join("\n"),
                _ => "accepted".into(),
            };
            (
                ElicitationAction::Accept(ElicitationAcceptAction::new().content(map)),
                shown,
                false,
            )
        }
        None => {
            let map = BTreeMap::from([(
                "value".to_string(),
                ElicitationContentValue::String(content.clone()),
            )]);
            (
                ElicitationAction::Accept(ElicitationAcceptAction::new().content(map)),
                content.clone(),
                false,
            )
        }
    }
}

/// Oort's own display tools (through the internal MCP bridge): they draw in the chat and touch
/// nothing else, so the agent's permission requests for them are allowed without a card unless
/// the session asks for every call.
fn is_display_only(name: &str) -> bool {
    name == RENDER_WIDGET || name == RENDER_CANVAS
}

/// A permission answered without asking, by the agent's policy and the session's.
pub fn auto_choice(
    agent: PermissionPolicy,
    session: ApprovalPolicyKind,
    kind: Option<&str>,
) -> Option<PermissionChoice> {
    if session == ApprovalPolicyKind::AlwaysAsk {
        return None;
    }
    if session == ApprovalPolicyKind::AutoAll || agent == PermissionPolicy::Delegate {
        return Some(PermissionChoice::AllowOnce);
    }
    let read_only = matches!(kind, Some("read" | "search" | "think" | "fetch"));
    read_only.then_some(PermissionChoice::AllowOnce)
}

fn stop_note(stop: &StopReason) -> Option<String> {
    match stop {
        StopReason::MaxTokens => {
            Some("\n\n_(The agent stopped: output token limit reached.)_".into())
        }
        StopReason::MaxTurnRequests => {
            Some("\n\n_(The agent stopped: turn request limit reached.)_".into())
        }
        StopReason::Refusal => Some("\n\n_(The agent refused to continue.)_".into()),
        _ => None,
    }
}

/// The earlier conversation, for an agent that starts without it.
fn handoff(earlier: &[Message]) -> String {
    const MAX: usize = 12_000;
    let mut lines = Vec::new();
    for m in earlier {
        let who = match m.role {
            Role::User => "User",
            Role::Assistant => "Assistant",
            _ => continue,
        };
        let mut text = m.text();
        for p in &m.content {
            if let ContentPart::ToolCall(c) = p {
                text.push_str(&format!("\n[tool: {}]", c.name));
            }
        }
        let text = text.trim();
        if text.is_empty() {
            continue;
        }
        let short: String = text.chars().take(2000).collect();
        lines.push(format!("{who}: {short}"));
    }
    let mut body = lines.join("\n\n");
    if body.len() > MAX {
        let cut = body.len() - MAX;
        let cut = (cut..body.len())
            .find(|i| body.is_char_boundary(*i))
            .unwrap_or(0);
        body = format!("…{}", &body[cut..]);
    }
    format!(
        "<conversation_history>\nThis conversation continues from an earlier session that could \
         not be restored. The transcript so far:\n\n{body}\n</conversation_history>\n"
    )
}

/// Streams an agent-owned terminal chunk into the call's card.
async fn stream_chunk(r: &Runner, call_id: &str, chunk: Option<String>) {
    if let Some(delta) = chunk {
        r.emit(AgentEvent::ToolOutputDelta {
            call_id: call_id.to_string(),
            stream: "stdout".into(),
            delta,
        })
        .await;
    }
}

/// A call known only from an update (fields it does not set keep their defaults).
fn call_from_update(u: &ToolCallUpdate) -> AcpCall {
    let mut c = AcpCall::new(u.tool_call_id.clone(), "");
    c.update(u.fields.clone());
    c
}

fn is_terminal(c: &AcpCall) -> bool {
    matches!(c.status, ToolCallStatus::Completed | ToolCallStatus::Failed)
}

/// The text of a tool call's content: text blocks and diffs; else its raw output.
fn render(c: &AcpCall) -> String {
    let out = render_blocks(c);
    clip(if out.is_empty() {
        agent_term::raw_text(c).unwrap_or_default()
    } else {
        out
    })
}

/// A tool call's text and diff blocks (terminals are resolved by [`agent_term::result_text`]).
fn render_blocks(c: &AcpCall) -> String {
    let mut out = String::new();
    for item in &c.content {
        let piece = match item {
            ToolCallContent::Content(x) => content_text(&x.content),
            ToolCallContent::Diff(d) => Some(oort_tools::builtin::workspace::unified_diff(
                &d.path.display().to_string(),
                d.old_text.as_deref().unwrap_or(""),
                &d.new_text,
            )),
            _ => None,
        };
        if let Some(p) = piece {
            if !out.is_empty() {
                out.push('\n');
            }
            out.push_str(&p);
        }
    }
    out
}

fn clip(mut out: String) -> String {
    if out.chars().count() > MAX_RESULT_CHARS {
        out = out.chars().take(MAX_RESULT_CHARS).collect::<String>() + "\n…(truncated)";
    }
    out
}

/// What the approval card shows for a permission request.
fn preview(c: &AcpCall, options: &[PermissionOption]) -> Value {
    let diff = c.content.iter().find_map(|x| match x {
        ToolCallContent::Diff(d) => Some(d),
        _ => None,
    });
    let mut v = match diff {
        Some(d) => {
            let path = d.path.display().to_string();
            json!({
                "kind": "diff",
                "path": path,
                "created": d.old_text.is_none(),
                "diff": oort_tools::builtin::workspace::unified_diff(
                    &path,
                    d.old_text.as_deref().unwrap_or(""),
                    &d.new_text,
                ),
            })
        }
        None => {
            let command =
                c.raw_input
                    .as_ref()
                    .and_then(|r| r.get("command"))
                    .map(|cmd| match cmd {
                        Value::String(s) => s.clone(),
                        Value::Array(a) => a
                            .iter()
                            .filter_map(Value::as_str)
                            .collect::<Vec<_>>()
                            .join(" "),
                        other => other.to_string(),
                    });
            match command {
                Some(command) => json!({ "kind": "command", "command": command }),
                None => json!({ "kind": "acp" }),
            }
        }
    };
    v["title"] = json!((!c.title.is_empty()).then_some(&c.title));
    if !c.locations.is_empty() {
        v["locations"] = locations_json(&c.locations);
    }
    v["acp_kind"] = json!(wire_name(&c.kind));
    v["acp_options"] = json!(options);
    v
}

/// Names a tool call. Oort's own widgets (through the internal MCP bridge) keep Oort's names
/// so that the chat renders them.
fn call_name(c: &AcpCall) -> String {
    let title = c.title.clone();
    let base = title
        .rsplit(['_', '.', '/', ':'])
        .next()
        .unwrap_or_default();
    for (suffix, name) in [
        ("render_widget", RENDER_WIDGET),
        ("render_canvas", RENDER_CANVAS),
    ] {
        let full = title.trim();
        if (full.ends_with(suffix) || base == suffix)
            && c.raw_input.as_ref().is_some_and(Value::is_object)
            && (full.contains("oort") || full == suffix)
        {
            return name.to_string();
        }
    }
    let label = if title.trim().is_empty() {
        c.name.clone().unwrap_or_else(|| wire_name(&c.kind))
    } else {
        title.trim().to_string()
    };
    label.chars().take(120).collect()
}

/// The first internal MCP bridge call id (`oort_mcp_` and 32 hex digits) in a result's text.
fn bridge_call_id(text: &str) -> Option<&str> {
    const PREFIX: &str = "oort_mcp_";
    const HEX: usize = 32;
    text.match_indices(PREFIX).find_map(|(at, _)| {
        let end = at + PREFIX.len() + HEX;
        let id = text.get(at..end)?;
        let hex = id[PREFIX.len()..].bytes().all(|b| b.is_ascii_hexdigit());
        let bounded = !text[end..]
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_');
        (hex && bounded).then_some(id)
    })
}

/// The call's arguments: its raw input, plus the files it touches (`locations`) under
/// `acp_locations`, where the chat finds them to link the call to the workspace viewer.
fn call_args(c: &AcpCall) -> Value {
    let mut args = match &c.raw_input {
        Some(v @ Value::Object(_)) => v.clone(),
        Some(Value::Null) | None => json!({}),
        Some(other) => json!({ "input": other }),
    };
    if !c.locations.is_empty()
        && let Some(o) = args.as_object_mut()
    {
        o.insert("acp_locations".into(), locations_json(&c.locations));
    }
    args
}

pub(super) fn locations_json(locations: &[oort_acp::protocol::ToolCallLocation]) -> Value {
    Value::Array(
        locations
            .iter()
            .take(50)
            .map(|l| {
                let mut v = json!({ "path": l.path.display().to_string() });
                if let Some(line) = l.line {
                    v["line"] = json!(line);
                }
                v
            })
            .collect(),
    )
}

/// The turn in progress: buffered text, open calls, what each call has shown so far.
struct TurnState {
    turn: u32,
    thinking: String,
    thinking_since: Option<Instant>,
    thinking_block: Option<String>,
    thinking_ended: bool,
    text: String,
    /// Images the agent sent in its message (stored attachments), committed with the text.
    images: Vec<ContentPart>,
    /// Whether paths in the agent's text are on this machine (a local, unsandboxed agent).
    local_files: bool,
    /// Committed calls without a result.
    open: Vec<ToolCall>,
    /// ACP tool call id → (Oort call id, merged state, characters already streamed).
    calls: BTreeMap<String, (String, AcpCall, usize)>,
    /// ACP tool call id → agent-owned terminal output from `_meta` (#133).
    terms: BTreeMap<String, AgentTerm>,
    plan: Option<Vec<PlanStep>>,
    committed_any: bool,
    /// Input the agent took mid-turn, recorded once no call is open.
    steered: Vec<Message>,
    /// USD the agent's reported cost grew by during the turn (`usage_update`), booked with the
    /// turn's tokens when it ends (#144).
    cost: f64,
}

impl TurnState {
    fn new(turn: u32) -> Self {
        Self {
            turn,
            thinking: String::new(),
            thinking_since: None,
            thinking_block: None,
            thinking_ended: false,
            text: String::new(),
            images: Vec::new(),
            local_files: false,
            open: Vec::new(),
            calls: BTreeMap::new(),
            terms: BTreeMap::new(),
            plan: None,
            committed_any: false,
            steered: Vec::new(),
            cost: 0.0,
        }
    }

    fn phase(&self) -> Phase {
        if self.open.is_empty() {
            Phase::Ready
        } else {
            Phase::ToolsPending {
                calls: self.open.clone(),
            }
        }
    }

    async fn thought(&mut self, r: &Runner, state: &AgentState, delta: &str) {
        let block = format!("{}:thinking", state.messages().len());
        if self.thinking_block.as_deref() != Some(block.as_str()) {
            self.thinking_block = Some(block.clone());
            self.thinking_since = Some(Instant::now());
            self.thinking_ended = false;
        }
        self.thinking.push_str(delta);
        r.emit(AgentEvent::ThinkingDelta {
            step_index: self.turn,
            block_id: block,
            delta: delta.to_string(),
        })
        .await;
    }

    async fn end_thinking(&mut self, r: &Runner) {
        if self.thinking.is_empty() || self.thinking_ended {
            return;
        }
        self.thinking_ended = true;
        if let Some(block) = &self.thinking_block {
            r.emit(AgentEvent::ThinkingEnd {
                block_id: block.clone(),
                duration_ms: self
                    .thinking_since
                    .map_or(0, |t| t.elapsed().as_millis() as u64),
            })
            .await;
        }
    }

    async fn say(&mut self, r: &Runner, state: &AgentState, delta: &str) {
        self.end_thinking(r).await;
        self.text.push_str(delta);
        r.emit(AgentEvent::TextDelta {
            step_index: self.turn,
            block_id: format!("{}:text", state.messages().len()),
            delta: delta.to_string(),
        })
        .await;
    }

    /// Commits the buffered thinking and text, with `calls`, as one assistant message.
    async fn flush(
        &mut self,
        r: &Runner,
        state: &mut AgentState,
        journal: &mut SessionJournal,
        calls: Vec<ToolCall>,
    ) -> Result<(), RunError> {
        if self.thinking.is_empty()
            && self.text.is_empty()
            && self.images.is_empty()
            && calls.is_empty()
        {
            return Ok(());
        }
        self.end_thinking(r).await;
        let mut parts = Vec::new();
        if !self.thinking.is_empty() {
            parts.push(ContentPart::Thinking {
                thinking: std::mem::take(&mut self.thinking),
                signature: None,
            });
        }
        if !self.text.is_empty() {
            let mut text = std::mem::take(&mut self.text);
            if self.local_files {
                text = r.localize_files(&text).await;
            }
            parts.push(ContentPart::text(text));
        }
        parts.append(&mut self.images);
        parts.extend(calls.iter().cloned().map(ContentPart::ToolCall));
        let message = Message::assistant_parts(parts);
        state.append_external(message.clone());
        self.open.extend(calls);
        state.phase = self.phase();
        r.commit(journal, state).await?;
        self.thinking_block = None;
        self.committed_any = true;
        r.emit(AgentEvent::AssistantMessage { message }).await;
        Ok(())
    }

    fn oort_id(&self, acp_id: &str) -> String {
        let clean: String = acp_id
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                    c
                } else {
                    '_'
                }
            })
            .take(80)
            .collect();
        format!("acp{}_{clean}", self.turn)
    }

    /// The Oort call for an ACP call, committing it first if the agent had not announced it.
    async fn ensure_call(
        &mut self,
        r: &Runner,
        u: &ToolCallUpdate,
        state: &mut AgentState,
        journal: &mut SessionJournal,
    ) -> Result<ToolCall, RunError> {
        let key = u.tool_call_id.0.to_string();
        if !self.calls.contains_key(&key) {
            let mut start = u.clone();
            start.fields.status = Some(ToolCallStatus::Pending);
            self.tool_call(r, start, state, journal).await?;
        }
        let (id, info, _) = &self.calls[&key];
        Ok(self
            .open
            .iter()
            .find(|c| c.id == *id)
            .cloned()
            .unwrap_or_else(|| ToolCall::new(id, call_name(info), call_args(info))))
    }

    /// The call as it would look with `u` applied (for the approval card).
    fn view(&self, u: &ToolCallUpdate) -> AcpCall {
        match self.calls.get(&*u.tool_call_id.0) {
            Some((_, known, _)) => {
                let mut c = known.clone();
                c.update(u.fields.clone());
                c
            }
            None => call_from_update(u),
        }
    }

    async fn tool_call(
        &mut self,
        r: &Runner,
        u: ToolCallUpdate,
        state: &mut AgentState,
        journal: &mut SessionJournal,
    ) -> Result<(), RunError> {
        if self.calls.contains_key(&*u.tool_call_id.0) {
            self.update_known(r, u, state, journal).await
        } else {
            self.start_call(r, u, state, journal).await
        }
    }

    async fn tool_update(
        &mut self,
        r: &Runner,
        u: ToolCallUpdate,
        state: &mut AgentState,
        journal: &mut SessionJournal,
    ) -> Result<(), RunError> {
        // An update for a call that was never announced starts it.
        self.tool_call(r, u, state, journal).await
    }

    async fn start_call(
        &mut self,
        r: &Runner,
        u: ToolCallUpdate,
        state: &mut AgentState,
        journal: &mut SessionJournal,
    ) -> Result<(), RunError> {
        let key = u.tool_call_id.0.to_string();
        let info = call_from_update(&u);
        let id = self.oort_id(&key);
        let call = ToolCall::new(&id, call_name(&info), call_args(&info));
        let terminal = is_terminal(&info);
        let chunk = self
            .terms
            .entry(key.clone())
            .or_default()
            .absorb(u.meta.as_ref());
        agent_term::bind_managed(&r.terminals, &r.session_id, &info, &id);
        self.calls.insert(key.clone(), (id.clone(), info, 0));
        self.flush(r, state, journal, vec![call.clone()]).await?;
        r.emit(AgentEvent::ToolStarted { call }).await;
        stream_chunk(r, &id, chunk).await;
        if terminal {
            self.finish_call(r, &key, state, journal).await?;
        }
        Ok(())
    }

    async fn update_known(
        &mut self,
        r: &Runner,
        u: ToolCallUpdate,
        state: &mut AgentState,
        journal: &mut SessionJournal,
    ) -> Result<(), RunError> {
        let acp_id = u.tool_call_id.0.to_string();
        let Some(entry) = self.calls.get_mut(&acp_id) else {
            return Ok(());
        };
        let chunk = self
            .terms
            .entry(acp_id.clone())
            .or_default()
            .absorb(u.meta.as_ref());
        entry.1.update(u.fields);
        agent_term::bind_managed(&r.terminals, &r.session_id, &entry.1, &entry.0);
        stream_chunk(r, &entry.0, chunk).await;
        if is_terminal(&entry.1) {
            return self.finish_call(r, &acp_id, state, journal).await;
        }
        let shown = render(&entry.1);
        let delta = if shown.len() >= entry.2 && shown.is_char_boundary(entry.2) {
            shown[entry.2..].to_string()
        } else {
            format!("\n{shown}")
        };
        entry.2 = shown.len();
        if !delta.is_empty() {
            r.emit(AgentEvent::ToolOutputDelta {
                call_id: entry.0.clone(),
                stream: "stdout".into(),
                delta,
            })
            .await;
        }
        Ok(())
    }

    async fn finish_call(
        &mut self,
        r: &Runner,
        acp_id: &str,
        state: &mut AgentState,
        journal: &mut SessionJournal,
    ) -> Result<(), RunError> {
        let Some((id, info, _)) = self.calls.get(acp_id).cloned() else {
            return Ok(());
        };
        let Some(call) = self.open.iter().find(|c| c.id == id).cloned() else {
            return Ok(());
        };
        // Text said while the call ran belongs before its result (its block id says so).
        self.flush(r, state, journal, vec![]).await?;
        let failed = info.status == ToolCallStatus::Failed;
        let mut content = clip(agent_term::result_text(
            render_blocks(&info),
            self.terms.get(acp_id),
            &r.terminals,
            &r.session_id,
            &info,
        ));
        // Images in the result are kept as files and referenced, like MCP tool results.
        for line in r.tool_images(&info).await {
            if !content.is_empty() {
                content.push('\n');
            }
            content.push_str(&line);
        }
        if content.is_empty() {
            content = if failed {
                "failed".into()
            } else {
                "completed".into()
            };
        }
        // A display call made through the internal MCP bridge: its result names the bridge's
        // call id, under which the bridge kept the canonical arguments the chat renders.
        let ui_call = if failed {
            None
        } else {
            bridge_call_id(&content).and_then(|c| r.runtime.take_ui_call(&r.session_id, c))
        };
        let result = ToolResult {
            tool_call_id: id.clone(),
            name: Some(call.name.clone()),
            content,
            is_error: failed,
            ui_call,
        };
        state.append_external(Message::new(
            Role::Tool,
            vec![ContentPart::ToolResult(result.clone())],
        ));
        self.open.retain(|c| c.id != id);
        state.phase = self.phase();
        r.commit(journal, state).await?;
        self.committed_any = true;
        r.emit(AgentEvent::ToolFinished { result }).await;
        Ok(())
    }

    /// The call that shows an `fs/write_text_file` waiting for approval.
    fn fs_write_call(&mut self, w: &WriteTextFileRequest) -> ToolCall {
        let n = self.calls.len() + self.open.len();
        let id = format!("acp{}_fswrite_{n}", self.turn);
        let path = w.path.display().to_string();
        let preview: String = w.content.chars().take(4000).collect();
        ToolCall::new(
            &id,
            "fs/write_text_file",
            json!({
                "path": path,
                "content": preview,
                "bytes": w.content.len(),
                "acp_locations": [{ "path": path }],
            }),
        )
    }

    /// The `ask_user` call that shows an `elicitation/create` request. Its arguments carry the
    /// request (`elicitation`), which the card renders as a form or a link.
    fn elicitation_call(&mut self, e: &ElicitationRequest) -> ToolCall {
        let n = self.calls.len() + self.open.len();
        let id = format!("acp{}_elicit_{n}", self.turn);
        let elicitation = match &e.request.mode {
            ElicitationMode::Form(f) => json!({
                "mode": "form",
                "schema": serde_json::to_value(&f.requested_schema).unwrap_or_default(),
            }),
            ElicitationMode::Url(u) => json!({ "mode": "url", "url": u.url }),
            other => {
                json!({ "mode": serde_json::to_value(other).ok().and_then(|v| v.get("mode").cloned()) })
            }
        };
        ToolCall::new(
            &id,
            "ask_user",
            json!({ "question": e.request.message, "kind": "text", "elicitation": elicitation }),
        )
    }

    /// Commits the user's answer to an elicitation as the `ask_user` call's result.
    async fn answer_call(
        &mut self,
        r: &Runner,
        call: &ToolCall,
        shown: String,
        declined: bool,
        state: &mut AgentState,
        journal: &mut SessionJournal,
    ) -> Result<(), RunError> {
        let result = ToolResult {
            tool_call_id: call.id.clone(),
            name: Some(call.name.clone()),
            content: shown,
            is_error: declined,
            ui_call: None,
        };
        state.append_external(Message::new(
            Role::Tool,
            vec![ContentPart::ToolResult(result.clone())],
        ));
        self.open.retain(|c| c.id != call.id);
        state.phase = self.phase();
        r.commit(journal, state).await?;
        self.committed_any = true;
        r.emit(AgentEvent::ToolFinished { result }).await;
        Ok(())
    }

    /// Ends the turn: open calls are interrupted, the plan and the remaining text committed.
    async fn finish(
        &mut self,
        r: &Runner,
        state: &mut AgentState,
        journal: &mut SessionJournal,
    ) -> Result<(), RunError> {
        // Bridge calls whose result never came back are not rendered after the turn.
        r.runtime.clear_ui_calls(&r.session_id);
        if !self.open.is_empty() {
            self.flush(r, state, journal, vec![]).await?;
            for call in std::mem::take(&mut self.open) {
                let result = ToolResult::error(
                    &call.id,
                    Some(&call.name),
                    oort_agent::INTERRUPTED_TOOL_RESULT,
                );
                state.append_external(Message::new(
                    Role::Tool,
                    vec![ContentPart::ToolResult(result.clone())],
                ));
                r.emit(AgentEvent::ToolFinished { result }).await;
            }
            state.phase = Phase::Ready;
            r.commit(journal, state).await?;
        }
        // The plan is kept as an `update_plan` call, where the plan tracker finds it.
        if let Some(steps) = self.plan.take() {
            let id = format!("acp{}_plan", self.turn);
            let call = ToolCall::new(&id, "update_plan", json!({ "steps": steps }));
            self.flush(r, state, journal, vec![call.clone()]).await?;
            let result = ToolResult::ok(&id, Some("update_plan"), "Plan updated.");
            state.append_external(Message::new(
                Role::Tool,
                vec![ContentPart::ToolResult(result.clone())],
            ));
            self.open.retain(|c| c.id != id);
            state.phase = Phase::Ready;
            r.commit(journal, state).await?;
            r.emit(AgentEvent::ToolFinished { result }).await;
        }
        self.flush(r, state, journal, vec![]).await
    }
}

/// An agent request waiting for the user.
enum Asked {
    Permission(PermissionRequest),
    Elicitation(ElicitationRequest),
    FsWrite(FsWriteRequestHandle),
}

/// Answers every queued request as cancelled.
fn cancel_all(queued: &mut VecDeque<Asked>) {
    for asked in queued.drain(..) {
        match asked {
            Asked::Permission(p) => p.respond(RequestPermissionOutcome::Cancelled),
            Asked::Elicitation(e) => e.respond(ElicitationAction::Cancel),
            Asked::FsWrite(w) => w.fail("the turn was stopped"),
        }
    }
}

/// The targets of Markdown links and images (`[..](target)`, `![..](target "title")`) that
/// name a local image file by absolute path or `file://` URL: the byte range of the target in
/// `text` and the path.
fn local_image_targets(text: &str) -> Vec<(std::ops::Range<usize>, String)> {
    const EXTS: [&str; 5] = ["png", "jpg", "jpeg", "webp", "gif"];
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(i) = text[from..].find("](") {
        let start = from + i + 2;
        from = start;
        let rest = &text[start..];
        let (inner, len) = if let Some(r) = rest.strip_prefix('<') {
            match r.find('>') {
                Some(e) => (&r[..e], e + 2),
                None => continue,
            }
        } else {
            // Balanced parentheses belong to the destination (CommonMark).
            let mut depth = 0usize;
            let end = rest
                .char_indices()
                .find(|&(_, c)| match c {
                    '(' => {
                        depth += 1;
                        false
                    }
                    ')' if depth == 0 => true,
                    ')' => {
                        depth -= 1;
                        false
                    }
                    c => c.is_whitespace(),
                })
                .map_or(rest.len(), |(i, _)| i);
            (&rest[..end], end)
        };
        // `file://` URLs are percent-decoded (non-ASCII names, `file://localhost/…`).
        let path = if inner.len() >= 7 && inner[..7].eq_ignore_ascii_case("file://") {
            match url::Url::parse(inner)
                .ok()
                .and_then(|u| u.to_file_path().ok())
            {
                Some(p) => p.to_string_lossy().into_owned(),
                None => continue,
            }
        } else {
            inner.to_string()
        };
        let ext = path
            .rsplit_once('.')
            .map(|(_, e)| e.to_ascii_lowercase())
            .unwrap_or_default();
        if path.starts_with('/')
            && !path.starts_with("//")
            && !path.starts_with("/api/")
            && !path.contains("/../")
            && EXTS.contains(&ext.as_str())
        {
            out.push((start..start + len, path));
        }
        from = start + len;
    }
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn empty_elicitation_content_is_left_out() {
        use oort_agent::ApprovalDecision;
        let answer = |content: &str| {
            let (action, _, declined) = super::elicitation_answer(&ApprovalDecision::Answer {
                content: content.into(),
            });
            assert!(!declined);
            serde_json::to_value(action).unwrap()
        };
        let empty = answer(r#"{"action":"accept","content":{}}"#);
        assert!(empty.get("content").is_none_or(|c| c.is_null()), "{empty}");
        let filled = answer(r#"{"action":"accept","content":{"color":"red"}}"#);
        assert_eq!(filled["content"]["color"], "red", "{filled}");
    }

    #[test]
    fn finds_local_image_targets() {
        let text = "![a](/home/me/x.png) and [saved](file:///tmp/y%20z.JPG \"t\") \
                    ![b](</p a/c.webp>) [w](https://e.com/x.png) ![d](/api/attachments/1) \
                    [doc](/home/me/n.txt) ![e](/w/run(1)/e.gif) \
                    ![j](file:///home/me/%E7%94%BB%E5%83%8F%20%E6%83%91%E6%98%9F.png) \
                    ![l](file://localhost/srv/%E6%96%87%E4%BB%B6.gif) ![日本](/home/me/青い惑星.jpg)";
        let found: Vec<_> = super::local_image_targets(text)
            .into_iter()
            .map(|(r, p)| (text[r].to_string(), p))
            .collect();
        assert_eq!(
            found,
            [
                ("/home/me/x.png".to_string(), "/home/me/x.png".to_string()),
                ("file:///tmp/y%20z.JPG".into(), "/tmp/y z.JPG".into()),
                ("</p a/c.webp>".into(), "/p a/c.webp".into()),
                ("/w/run(1)/e.gif".into(), "/w/run(1)/e.gif".into()),
                (
                    "file:///home/me/%E7%94%BB%E5%83%8F%20%E6%83%91%E6%98%9F.png".into(),
                    "/home/me/画像 惑星.png".into(),
                ),
                (
                    "file://localhost/srv/%E6%96%87%E4%BB%B6.gif".into(),
                    "/srv/文件.gif".into(),
                ),
                (
                    "/home/me/青い惑星.jpg".into(),
                    "/home/me/青い惑星.jpg".into()
                ),
            ]
        );
    }

    use super::*;

    #[test]
    fn auto_choices_follow_both_policies() {
        use ApprovalPolicyKind::*;
        use PermissionPolicy::*;
        assert_eq!(auto_choice(Ask, AlwaysAsk, Some("read")), None);
        assert_eq!(auto_choice(Delegate, AlwaysAsk, Some("execute")), None);
        assert_eq!(
            auto_choice(Delegate, AutoReadonly, Some("execute")),
            Some(PermissionChoice::AllowOnce)
        );
        assert_eq!(
            auto_choice(Ask, AutoReadonly, Some("read")),
            Some(PermissionChoice::AllowOnce)
        );
        assert_eq!(auto_choice(Ask, AutoReadonly, Some("edit")), None);
        assert_eq!(
            auto_choice(Ask, AutoAll, Some("delete")),
            Some(PermissionChoice::AllowOnce)
        );
    }

    #[test]
    fn oort_display_tools_need_no_permission() {
        let named = |title: &str| {
            call_name(&AcpCall::new("1", title).raw_input(json!({"widget_type": "markdown"})))
        };
        assert!(is_display_only(&named("Run mcp_oort_render_widget")));
        assert!(is_display_only(&named("mcp__oort__render_canvas")));
        assert!(!is_display_only(&named("mcp__oort__memory_save")));
        assert!(!is_display_only(&named("mcp__other__render_widget")));
    }

    #[test]
    fn widget_calls_keep_oort_names() {
        let c =
            AcpCall::new("1", "mcp__oort__render_widget").raw_input(json!({"type": "markdown"}));
        assert_eq!(call_name(&c), RENDER_WIDGET);
        assert_eq!(
            call_name(&AcpCall::new("1", "Run cargo test")),
            "Run cargo test"
        );
    }

    #[test]
    fn finds_bridge_call_ids() {
        let id = "oort_mcp_0193b2c4d5e6f708192a3b4c5d6e7f80";
        assert_eq!(
            bridge_call_id(&format!("Displayed inline_html widget {id} (id=w).")),
            Some(id)
        );
        assert_eq!(
            bridge_call_id(&format!("Updated canvas \"x\" (id=c, call {id}).")),
            Some(id)
        );
        assert_eq!(bridge_call_id("oort_mcp_short"), None);
        assert_eq!(bridge_call_id(&format!("{id}0")), None);
        assert_eq!(bridge_call_id("Displayed markdown widget."), None);
    }

    #[test]
    fn renders_text_and_diffs() {
        let content: Vec<ToolCallContent> = serde_json::from_value(json!([
            {"type": "content", "content": {"type": "text", "text": "ok"}},
            {"type": "diff", "path": "a.rs", "oldText": "a\n", "newText": "b\n"}
        ]))
        .unwrap();
        let r = render(&AcpCall::new("1", "edit").content(content));
        assert!(r.starts_with("ok\n"));
        assert!(r.contains("-a") && r.contains("+b"), "{r}");
    }
}

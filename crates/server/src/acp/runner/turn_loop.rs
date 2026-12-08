use std::collections::VecDeque;
use std::time::Instant;

use oort_acp::protocol::StopReason;
use oort_acp::{AcpError, AcpEvent, SteerOutcome};
use oort_agent::{
    AgentEvent, AgentState, ApprovalDecision, InterruptPoint, LoopInput, Phase, PhaseKind,
    WaitingInfo, WaitingKind,
};
use oort_llm::Role;
use tokio::sync::mpsc;

use super::*;
use crate::acp::usage;

impl Runner {
    #[allow(clippy::too_many_arguments)]
    pub(super) async fn turn(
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
                if earlier.is_empty() || opened.needs_handoff {
                    let searchable = self
                        .registry
                        .acp_agents
                        .get_acp_agent(&conn.agent_id)
                        .await
                        .is_ok_and(|a| a.options.expose_oort_internal_mcp);
                    if let Some(section) = crate::acp::bridge::sticker_prompt_for(
                        self.store.as_ref(),
                        &self.registry.stickers,
                        &self.session_id,
                        searchable,
                    )
                    .await
                    {
                        blocks.push(text_block(section));
                    }
                }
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
                state.phase = match pending_elicit.as_ref() {
                    Some(pe) => pe.phase(),
                    None => Phase::Ready,
                };
                self.commit(journal, state).await?;
                self.emit(AgentEvent::TurnStarted { turn: state.turn })
                    .await;
                self.emit(AgentEvent::PhaseChanged {
                    phase: phase_kind(&state.phase),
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
        if let Some(pe) = pending_elicit.as_ref() {
            tb.set_awaiting(
                pe.call.clone(),
                ToolDecision::NeedUserInput {
                    reason: pe.reason.clone(),
                },
            );
        }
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
            // An unanswered elicitation can be handed off to `pending_elicit` once the agent goes
            // quiet, so an unprompted turn does not block queued user messages forever.
            let no_other_open = match &eliciting {
                Some((call, _)) => tb.open.iter().all(|c| c.id == call.id),
                None => tb.open.is_empty(),
            };
            let quiet = unprompted
                && pending.is_none()
                && writing.is_none()
                && queued.is_empty()
                && (no_other_open || cancel_at.is_some());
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
                                if let Some((c, e)) = eliciting.take() {
                                    tb.clear_awaiting(&c.id);
                                    e.respond(ElicitationAction::Cancel);
                                }
                                if let Some((c, w)) = writing.take() {
                                    tb.clear_awaiting(&c.id);
                                    w.fail("the turn was stopped");
                                }
                                cancel_all(&mut queued);
                                self.stop(&client, &sid, &mut pending, state, journal, &mut tb).await?;
                            }
                            Some(LoopInput::Approval { call_id, decision }) => {
                                if eliciting.as_ref().is_some_and(|(c, _)| c.id == call_id) {
                                    let (call, e) = eliciting.take().expect("checked");
                                    let (action, shown, declined) = elicitation_answer(&decision);
                                    e.respond(action);
                                    tb.clear_awaiting(&call.id);
                                    tb.answer_call(self, &call, shown, declined, state, journal).await?;
                                    self.emit(AgentEvent::PhaseChanged { phase: phase_kind(&state.phase) }).await;
                                } else if pending_elicit.as_ref().is_some_and(|p| p.call.id == call_id) {
                                    let pe = pending_elicit.take().expect("checked");
                                    let (action, shown, declined) = elicitation_answer(&decision);
                                    pe.request.respond(action);
                                    tb.clear_awaiting(&pe.call.id);
                                    tb.answer_call(self, &pe.call, shown, declined, state, journal).await?;
                                    self.emit(AgentEvent::PhaseChanged { phase: phase_kind(&state.phase) }).await;
                                } else if writing.as_ref().is_some_and(|(c, _)| c.id == call_id) {
                                    let (call, w) = writing.take().expect("checked");
                                    tb.clear_awaiting(&call.id);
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
                                    tb.clear_awaiting(&call_id);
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
                                if let Some((c, e)) = eliciting.take() {
                                    tb.clear_awaiting(&c.id);
                                    e.respond(ElicitationAction::Cancel);
                                }
                                if let Some((c, w)) = writing.take() {
                                    tb.clear_awaiting(&c.id);
                                    w.fail("the turn was stopped");
                                }
                                cancel_all(&mut queued);
                                self.stop(&client, &sid, &mut pending, state, journal, &mut tb).await?;
                            }
                        }
                        continue;
                    }
                    _ = self.cancel.cancelled(), if cancel_at.is_none() => {
                        cancel_at = Some(Instant::now());
                        if let Some((c, e)) = eliciting.take() {
                            tb.clear_awaiting(&c.id);
                            e.respond(ElicitationAction::Cancel);
                        }
                        if let Some((c, w)) = writing.take() {
                            tb.clear_awaiting(&c.id);
                            w.fail("the turn was stopped");
                        }
                        cancel_all(&mut queued);
                        self.stop(&client, &sid, &mut pending, state, journal, &mut tb).await?;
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
            || self.cancel.is_cancelled()
            || matches!(&result, Ok(r) if r.stop_reason == StopReason::Cancelled);
        let result = if stopped && matches!(result, Err(AcpError::Closed | AcpError::Transport(_)))
        {
            Ok(PromptResponse::new(StopReason::Cancelled))
        } else {
            result
        };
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
        usage::book_turn(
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
        if let Some((call_id, p)) = pending.take() {
            tb.clear_awaiting(&call_id);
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
                    tb.clear_awaiting(&prev.call.id);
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
                tb.clear_awaiting(&call.id);
                e.respond(ElicitationAction::Cancel);
            }
        } else if !keep_elicit && let Some(prev) = pending_elicit.take() {
            tb.clear_awaiting(&prev.call.id);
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
        if let Some((call, w)) = writing.take() {
            tb.clear_awaiting(&call.id);
            w.fail("the turn ended");
        }
        self.runtime.clear_preview(&self.session_id);
        conn.touch();
        if client.is_closed() {
            // A dead agent is not reused; only mark it as unexpectedly exited if it was not
            // already evicted by an explicit disconnect.
            if self.runtime.holds(&self.session_id, &conn).await {
                if !stopped {
                    self.runtime.mark_exited(&self.session_id);
                }
                self.runtime.evict(&self.session_id).await;
            }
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
}

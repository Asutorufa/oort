use std::sync::Arc;

use base64::Engine;
use oort_acp::client::FsWriteRequestHandle;
use oort_acp::protocol::{
    CreateTerminalResponse, ElicitationAction, KillTerminalResponse, RequestPermissionOutcome,
    TerminalExitStatus, TerminalId, TerminalOutputResponse, ToolCall as AcpCall,
    WaitForTerminalExitResponse, content_image, content_text,
};
use oort_acp::{ElicitationRequest, PermissionRequest};
use oort_agent::{AgentEvent, AgentState, Phase, PlanStatus, PlanStep, TitleSource};
use oort_llm::{ContentPart, ImageSource, Message, Role};
use serde_json::json;

use super::*;
use crate::acp::runtime::{self, LiveConn};

impl Runner {
    pub(super) fn resolve_acp_terminal_cwd(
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

    pub(super) fn handle_terminal_create(
        &self,
        req: oort_acp::client::TerminalCreateRequestHandle,
    ) {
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

    pub(super) fn acp_exit_status(st: oort_tools::CommandExitStatus) -> TerminalExitStatus {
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

    pub(super) fn handle_terminal_output(
        &self,
        req: oort_acp::client::TerminalOutputRequestHandle,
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
        let (output, truncated, exit) = term.command_output(None);
        let mut resp = TerminalOutputResponse::new(output, truncated);
        if let Some(st) = exit {
            resp = resp.exit_status(Self::acp_exit_status(st));
        }
        req.respond(resp);
    }

    pub(super) fn handle_terminal_wait_for_exit(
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

    pub(super) fn handle_terminal_kill(&self, req: oort_acp::client::TerminalKillRequestHandle) {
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

    pub(super) fn handle_terminal_release(
        &self,
        req: oort_acp::client::TerminalReleaseRequestHandle,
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
        let _ = self.terminals.release(&tid, true);
        req.respond(ReleaseTerminalResponse::new());
    }

    pub(super) async fn emit(&self, event: AgentEvent) {
        let _ = self.events.send(event).await;
    }

    pub(super) async fn commit(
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
    pub(super) async fn resolve_pending_elicitation(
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

    /// Records input the agent took mid-turn (`_session/steering`) as user messages, once no
    /// tool call is open: the history keeps a call next to its result.
    pub(super) async fn land_steers(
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
    pub(super) async fn ask(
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
    pub(super) async fn stop(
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

    pub(super) async fn publish_state(&self, conn: &LiveConn) {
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

    pub(super) async fn apply(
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
                    runtime::remember_commands(
                        &self.registry,
                        &conn.agent_id,
                        &c.available_commands,
                    )
                    .await;
                }
                if let SessionUpdate::ConfigOptionUpdate(_) = &u {
                    runtime::remember_config(
                        &self.registry,
                        &conn.agent_id,
                        &conn.snapshot().config,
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
                let change =
                    runtime::record_info(&self.registry, &self.session_id, &u, Some(&mut tb.cost))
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
    pub(super) async fn store_image(&self, mime: &str, data: &str) -> Option<ContentPart> {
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
    pub(super) async fn localize_files(&self, text: &str) -> String {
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

    pub(super) async fn store_local_image(&self, path: &str) -> Option<String> {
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
                source_path: Some(path.to_string()),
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

    /// Stores the images of a finished tool call (inline base64 blocks and, for local stdio
    /// agents, local image paths in `locations` or output) and returns their attachment references.
    pub(super) async fn tool_images(
        &self,
        c: &AcpCall,
        local_files: bool,
        rendered: &str,
    ) -> Vec<String> {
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
            if let Some(line) = self.attachment_reference(&attachment_id).await {
                refs.push(line);
            }
        }
        if local_files {
            for path in tool_local_image_paths(c, rendered) {
                let Some(attachment_id) = self.store_local_image(&path).await else {
                    continue;
                };
                if let Some(line) = self.attachment_reference(&attachment_id).await {
                    refs.push(line);
                }
            }
        }
        refs
    }

    async fn attachment_reference(&self, attachment_id: &str) -> Option<String> {
        let a = self
            .registry
            .attachments
            .get_attachment(attachment_id)
            .await
            .ok()??;
        let json = serde_json::to_string(&crate::deliverables::Delivered::from(a)).ok()?;
        Some(format!(
            "{}{json}{}",
            crate::deliverables::REFERENCE_OPEN,
            crate::deliverables::REFERENCE_CLOSE
        ))
    }

    /// An attachment's bytes and MIME type.
    pub(in crate::acp) async fn attachment(&self, id: &str) -> Option<(Vec<u8>, String)> {
        let a = self.registry.attachments.get_attachment(id).await.ok()??;
        let bytes = self.registry.attachments.read_attachment(&a).await.ok()?;
        Some((bytes, a.mime_type))
    }

    /// A readable title from the first message (no LLM call: the agent is not ours to use).
    pub(super) async fn title(&self, state: &AgentState) {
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

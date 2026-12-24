//! User input: attachments, `/command` and skill expansion, and skill subagent delegation.

use std::pin::Pin;
use std::sync::Arc;

use oort_agent::{LoopInput, SessionStatus};
use oort_llm::Message;
use oort_storage::attachments::Attachment;
use oort_storage::proactive::MessageTag;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::api::InvokedSkill;
use crate::api::{ApiError, Envelope, InputRequest};
use crate::attachments::{check_ids, user_message};
use crate::subagent::{ContextMode, EventFn, SubagentRuntime, SubagentTask, run_subagent};
use oort_agent::SkillExecutionMode;

use super::refresh::wait_for_exit;
use super::{SessionManager, session_settings};

/// What a user's input turns into.
enum Prepared {
    Compact,
    Message(Message),
    Deferred,
}

/// Result of interpreting user input with explicit skills / a leading `/command`.
enum Expanded {
    Compact,
    Text(String),
    /// Handed to a skill subagent; its report is sent to the session when it finishes.
    Deferred,
}

impl SessionManager {
    pub async fn input(&self, id: &str, input: InputRequest) -> Result<(), ApiError> {
        self.retries.lock().await.remove(id);
        self.private.touch(id);
        let input = match input {
            InputRequest::Steer {
                text,
                attachment_ids,
                invoked_skills,
                mentioned_files,
            } => match self
                .user_input(id, text, attachment_ids, invoked_skills, mentioned_files)
                .await?
            {
                Prepared::Compact => LoopInput::Compact,
                Prepared::Message(m) => LoopInput::Steer(m),
                Prepared::Deferred => return Ok(()),
            },
            InputRequest::Interrupt {
                text,
                attachment_ids,
                invoked_skills,
                mentioned_files,
            } => match self
                .user_input(id, text, attachment_ids, invoked_skills, mentioned_files)
                .await?
            {
                Prepared::Compact => LoopInput::Compact,
                Prepared::Message(m) => LoopInput::Interrupt(m),
                Prepared::Deferred => return Ok(()),
            },
            InputRequest::Approval { call_id, decision } => {
                LoopInput::Approval { call_id, decision }
            }
            InputRequest::Compact => LoopInput::Compact,
        };
        self.send(id, input).await
    }

    /// Delivers `input` to the session's loop, starting it if needed.
    pub(crate) async fn send(&self, id: &str, input: LoopInput) -> Result<(), ApiError> {
        let inbox = self.ensure_active(id).await?;
        match inbox.send(input).await {
            Ok(()) => Ok(()),
            Err(mpsc::error::SendError(input)) => {
                // The loop may have exited right between `ensure_active` and `send`; re-activate once.
                let inbox = self.ensure_active(id).await?;
                inbox
                    .send(input)
                    .await
                    .map_err(|_| ApiError::Conflict("session loop is not running".into()))
            }
        }
    }

    /// Stores `message` at the end of an idle session without running it (#280). Fails with
    /// `Conflict`, before anything is changed, while the session is in use.
    pub(crate) async fn append_idle(&self, id: &str, message: &Message) -> Result<(), ApiError> {
        self.append(id, message, None, None).await
    }

    /// [`SessionManager::append_idle`] with a mark of what the message is (#293). With `at`, only
    /// as the message of that seq: a `Conflict` when others came first.
    pub(crate) async fn append_tagged(
        &self,
        id: &str,
        message: &Message,
        tag: &MessageTag,
        at: Option<usize>,
    ) -> Result<(), ApiError> {
        super::private::reject_private(id, "outreach")?;
        self.append(id, message, Some(tag), at).await
    }

    async fn append(
        &self,
        id: &str,
        message: &Message,
        tag: Option<&MessageTag>,
        at: Option<usize>,
    ) -> Result<(), ApiError> {
        let busy = || ApiError::Conflict("the session is busy".into());
        let idle = async || {
            let stored = self.store.load_state(id).await?;
            match stored.meta.status {
                SessionStatus::Idle => Ok(stored),
                // Not a `Conflict`: waiting does not help.
                SessionStatus::Halted => Err(ApiError::BadRequest("session is halted".into())),
                SessionStatus::Running | SessionStatus::NeedsApproval => Err(busy()),
            }
        };
        // A loop waiting for input holds the history in memory: it ends, and the next input
        // starts one from the stored history.
        let finished = {
            let active = self.active.lock().await;
            idle().await?;
            match active.get(id) {
                // Input it has not taken yet must not be lost.
                Some(a) if a.inbox.capacity() < a.inbox.max_capacity() => return Err(busy()),
                Some(a) => {
                    a.cancel.cancel();
                    Some(a.finished.clone())
                }
                None => None,
            }
        };
        if let Some(f) = finished {
            wait_for_exit(f).await?;
        }
        {
            // Held while writing, so that no loop starts from the history without the message.
            let active = self.active.lock().await;
            if active.contains_key(id) {
                return Err(busy());
            }
            let len = idle().await?.state.messages().len();
            if at.is_some_and(|at| at != len) {
                return Err(ApiError::Conflict(
                    "the conversation went on in the meantime".into(),
                ));
            }
            let seq = len as u64;
            match tag {
                Some(tag) => {
                    let store = &self.registry.proactive;
                    store.append_tagged_message(id, seq, message, tag).await?;
                }
                None => self.store.append_message(id, seq, message, None).await?,
            }
        }
        self.notify_updated(id).await;
        Ok(())
    }

    /// Checks the attachments of a new session's first message (none may be in use yet).
    pub(super) async fn unsent_attachments(
        &self,
        ids: &[String],
    ) -> Result<Vec<Attachment>, ApiError> {
        let mut out = Vec::with_capacity(ids.len());
        for id in ids {
            let found = self.registry.attachments.get_attachment(id).await?;
            match found {
                Some(a) if a.session_id.is_none() => out.push(a),
                _ => return Err(ApiError::BadRequest(format!("unknown attachment {id}"))),
            }
        }
        Ok(out)
    }

    /// One user message from its text, skills and images; binds the images to the session.
    async fn user_input(
        &self,
        id: &str,
        text: String,
        attachment_ids: Vec<String>,
        invoked: Vec<InvokedSkill>,
        mentioned_files: Vec<String>,
    ) -> Result<Prepared, ApiError> {
        check_ids(&attachment_ids)?;
        if text.trim().is_empty()
            && attachment_ids.is_empty()
            && invoked.is_empty()
            && mentioned_files.is_empty()
        {
            return Err(ApiError::BadRequest("the message is empty".into()));
        }
        let stored = self.store.load_state(id).await?;
        let local_roots = self.local_roots_for_lineage(&stored.meta.lineage).await;
        let session_ctx = crate::session_mentions::SessionMentionContext {
            store: self.store.clone(),
            current_session_id: Some(id.to_string()),
            project_docs: stored.meta.lineage.project_id.clone().map(|project_id| {
                oort_project_docs::ProjectDocsScope {
                    store: self.registry.project_docs.clone(),
                    project_id,
                }
            }),
            project_doc_tools: stored.state.tool_snapshot().is_some_and(|t| {
                t.iter()
                    .any(|d| d.name == oort_project_docs::tools::SEARCH_PROJECT_DOCS)
            }),
        };
        let mention_blocks = crate::mentions::render_mentions_multi_root_with_sessions(
            &local_roots,
            &mentioned_files,
            Some(self.registry.as_ref()),
            Some(&session_ctx),
        )
        .await?;
        let text = if mention_blocks.is_empty() {
            text
        } else if text.trim().is_empty() {
            mention_blocks.join("\n\n")
        } else {
            format!("{}\n\n{text}", mention_blocks.join("\n\n"))
        };
        let expanded = self
            .prepare_user_input(id, &text, &attachment_ids, invoked)
            .await?;
        let text = match expanded {
            Expanded::Compact if attachment_ids.is_empty() => return Ok(Prepared::Compact),
            Expanded::Compact => {
                return Err(ApiError::BadRequest("/compact takes no images".into()));
            }
            Expanded::Deferred => return Ok(Prepared::Deferred),
            Expanded::Text(t) => t,
        };
        let attachments = self
            .registry
            .attachments
            .claim_attachments(id, &attachment_ids)
            .await
            .map_err(|e| match e {
                oort_agent::StoreError::Conflict(m) => ApiError::BadRequest(m),
                other => other.into(),
            })?;
        // An external agent learns its mode through its own protocol.
        let text = if self.acp_binding(id).await.is_acp() {
            text
        } else {
            crate::plan_mode::announce(&stored.state, stored.meta.session_mode, text)
        };
        Ok(Prepared::Message(user_message(&attachments, text)))
    }

    /// Explicit skills (`invoked_skills`, or a leading `/name args`) are appended to *this*
    /// user message as `<active_skill>` blocks — never to the system prompt or older
    /// messages; the engine replaces repeats within an epoch by a short marker. Skills in
    /// `subagent` mode run in an isolated subagent whose report is sent back later.
    /// `/compact` is a command. Other text is unchanged.
    async fn prepare_user_input(
        &self,
        id: &str,
        text: &str,
        attachment_ids: &[String],
        mut invoked: Vec<InvokedSkill>,
    ) -> Result<Expanded, ApiError> {
        // External ACP agents own their own slash commands and compaction; forward the raw text.
        if self.acp_binding(id).await.is_acp() {
            return Ok(Expanded::Text(text.to_string()));
        }
        let mut rest = text.to_string();
        let trimmed = text.trim_start();
        if let Some(cmd) = trimmed.strip_prefix('/') {
            let (name, args) = cmd
                .split_once(char::is_whitespace)
                .map(|(n, r)| (n, r.trim()))
                .unwrap_or((cmd, ""));
            if name == "compact" {
                return Ok(Expanded::Compact);
            }
            if oort_skills::valid_command(name) {
                invoked.insert(
                    0,
                    InvokedSkill {
                        name: name.to_string(),
                        arguments: Some(args.to_string()).filter(|a| !a.is_empty()),
                    },
                );
                rest.clear();
            }
        }
        if invoked.is_empty() {
            return Ok(Expanded::Text(text.to_string()));
        }
        let mut blocks = Vec::new();
        let mut delegated = Vec::new();
        for inv in &invoked {
            let skill = self
                .registry
                .skills
                .by_name(&inv.name)
                .await?
                .ok_or_else(|| {
                    ApiError::BadRequest(format!("unknown command or skill /{}", inv.name))
                })?;
            if !skill.invocation.user_invocable {
                return Err(ApiError::BadRequest(format!(
                    "/{} cannot be invoked directly",
                    skill.name
                )));
            }
            match skill.invocation.execution_mode {
                SkillExecutionMode::Inline => {
                    blocks.push(skill.invocation_block(inv.arguments.as_deref()))
                }
                SkillExecutionMode::Subagent => delegated.push((skill, inv.arguments.clone())),
            }
        }
        let rest = rest.trim().to_string();
        if !delegated.is_empty() {
            // Bound now, so a bad id fails this request rather than the background report.
            self.registry
                .attachments
                .claim_attachments(id, attachment_ids)
                .await?;
            self.delegate_skills(id, delegated, blocks, rest, attachment_ids.to_vec())
                .await?;
            return Ok(Expanded::Deferred);
        }
        let ask = if rest.is_empty() {
            "Follow the skill above.".to_string()
        } else {
            rest
        };
        blocks.push(ask);
        Ok(Expanded::Text(blocks.join("\n\n")))
    }

    /// Runs `subagent`-mode skills in isolated children (progress is relayed to this session's
    /// stream), then sends their reports — plus any inline skills and the user's text — to the
    /// session as one ordinary user message.
    async fn delegate_skills(
        &self,
        id: &str,
        skills: Vec<(oort_skills::Skill, Option<String>)>,
        inline_blocks: Vec<String>,
        user_text: String,
        attachment_ids: Vec<String>,
    ) -> Result<(), ApiError> {
        let stored = self.store.load_state(id).await?;
        let cfg = session_settings(&stored.meta)?;
        let hub = self.hub(id).await;
        let cancel = CancellationToken::new();
        self.skill_runs
            .lock()
            .await
            .entry(id.to_string())
            .or_default()
            .push(cancel.clone());
        let (dummy_tx, _dummy_rx) = mpsc::channel(1);
        let runtime = SubagentRuntime {
            session_id: id.to_string(),
            cfg,
            lineage: stored.meta.lineage.clone(),
            store: self.store.clone(),
            events: dummy_tx,
        };
        let registry = self.registry.clone();
        let me = self.me.clone();
        let session_id = id.to_string();
        tokio::spawn(async move {
            let mut reports = Vec::new();
            let mut runs = Vec::new();
            for (skill, args) in skills {
                let call_id = format!("skill:{}", crate::new_id());
                let task = SubagentTask {
                    task: format!(
                        "{}\n\n{}",
                        skill.invocation_block(args.as_deref()),
                        if user_text.is_empty() {
                            "Follow the skill above."
                        } else {
                            &user_text
                        }
                    ),
                    context: None,
                    profile: skill
                        .invocation
                        .subagent_profile
                        .clone()
                        .unwrap_or_else(|| "explorer".into()),
                    mode: ContextMode::Fresh,
                    tools: None,
                };
                let hub = hub.clone();
                let emit: EventFn =
                    Arc::new(move |event| hub.publish(|seq| Envelope::Agent { seq, event }));
                let (registry, runtime, cancel) =
                    (registry.clone(), runtime.clone(), cancel.clone());
                runs.push((
                    skill.name.clone(),
                    tokio::spawn(async move {
                        run_subagent(&registry, &runtime, &call_id, task, cancel, emit).await
                    }),
                ));
            }
            for (name, run) in runs {
                let report = match run.await {
                    Ok(Ok(o)) => format!(
                        "<subagent_result skill=\"{name}\" session=\"{}\" ending=\"{}\">\n{}\n</subagent_result>",
                        o.sub_session_id, o.ending, o.summary
                    ),
                    Ok(Err(e)) => format!(
                        "<subagent_result skill=\"{name}\" error=\"true\">\n{e}\n</subagent_result>"
                    ),
                    Err(e) => format!(
                        "<subagent_result skill=\"{name}\" error=\"true\">\n{e}\n</subagent_result>"
                    ),
                };
                reports.push(report);
            }
            if cancel.is_cancelled() {
                return;
            }
            let mut parts = inline_blocks;
            parts.extend(reports);
            if !user_text.is_empty() {
                parts.push(user_text);
            }
            if let Some(me) = me.upgrade()
                && let Err(e) = me
                    .deliver_report(
                        &session_id,
                        InputRequest::Steer {
                            text: parts.join("\n\n"),
                            attachment_ids,
                            invoked_skills: vec![],
                            mentioned_files: vec![],
                        },
                    )
                    .await
            {
                tracing::warn!(session = %session_id, error = %e, "could not deliver skill subagent report");
            }
        });
        Ok(())
    }

    /// [`SessionManager::input`] for the task `delegate_skills` spawns. Boxed with an explicit
    /// `Send` for the same reason as `auto_retry`: `input` can reach `delegate_skills` again.
    fn deliver_report<'a>(
        &'a self,
        id: &'a str,
        report: InputRequest,
    ) -> Pin<Box<dyn Future<Output = Result<(), ApiError>> + Send + 'a>> {
        Box::pin(self.input(id, report))
    }
}

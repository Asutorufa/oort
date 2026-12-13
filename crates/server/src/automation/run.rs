//! One unattended run: a prompt goes into a session and its end is awaited.

use oort_agent::{AgentEvent, ApprovalDecision, LoopInput, SessionStatus, StoredSession};
use oort_llm::Message;
use oort_storage::automation::AutomationStart;
use tokio::sync::broadcast::error::RecvError;

use super::guard::{Guarded, Limits};
use crate::api::{ApiError, Envelope, InputRequest, PatchSessionRequest};
use crate::manager::SessionManager;

pub struct RunRequest {
    pub start: AutomationStart,
    pub limits: Limits,
    pub prompt: String,
    /// Switches the session to this model of its provider.
    pub model: Option<String>,
    /// The prompt is the user's own: a leading `/skill` works as in the chat. Never set for text
    /// that an outside event contributed to.
    pub trusted: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RunResult {
    pub session_id: String,
    /// `ok`, `error` or `cancelled`.
    pub status: &'static str,
    pub cost_usd: Option<f64>,
    pub error: Option<String>,
    /// The last answer.
    pub text: String,
}

enum End {
    Ok,
    Error(String),
    Cancelled(String),
}

impl SessionManager {
    /// Fails with `Conflict`, before anything is changed, while the session is busy.
    pub(crate) async fn run_unattended(&self, req: RunRequest) -> Result<RunResult, ApiError> {
        let id = req.start.session_id.clone();
        let reg = self.registry();
        let busy = || ApiError::Conflict("the session is busy".into());
        // First, so the limits never touch a turn of the user's.
        let meta = self.store().load_state(&id).await?.meta;
        match meta.status {
            SessionStatus::Running | SessionStatus::NeedsApproval => return Err(busy()),
            _ => {}
        }
        let guarded = reg
            .unattended
            .begin(&id, req.limits)
            .await
            .ok_or_else(busy)?;
        if let Some(model) = req.model.filter(|m| *m != meta.model) {
            let patch = PatchSessionRequest {
                model: Some(model),
                ..Default::default()
            };
            self.patch(&id, patch).await?;
        }
        reg.automation.begin_session_automation(&req.start).await?;
        self.notify_updated(&id).await;
        let mut rx = self.hub(&id).await.subscribe(None).rx;
        let sent = if req.trusted {
            let input = InputRequest::Steer {
                text: req.prompt,
                attachment_ids: vec![],
                invoked_skills: vec![],
                mentioned_files: vec![],
            };
            self.input(&id, input).await
        } else {
            self.send(&id, LoopInput::Steer(Message::user(req.prompt)))
                .await
        };
        let end = match sent {
            Ok(()) => self.wait_for_end(&id, &mut rx, &guarded).await,
            Err(e) => End::Error(e.to_string()),
        };
        let end = match (end, guarded.guard.stopped()) {
            (End::Ok, Some(reason)) => End::Error(reason),
            (end, _) => end,
        };
        let (status, error) = match end {
            End::Ok => ("ok", None),
            End::Error(e) => ("error", Some(e)),
            End::Cancelled(e) => ("cancelled", Some(e)),
        };
        let cost = guarded.cost().await;
        let result = RunResult {
            session_id: id.clone(),
            status,
            cost_usd: (cost > 0.0).then_some(cost),
            error,
            text: match self.store().load_state(&id).await {
                Ok(StoredSession { state, .. }) => crate::plugins::last_answer(&state),
                Err(_) => String::new(),
            },
        };
        reg.automation
            .finish_session_automation(
                &id,
                result.status,
                i64::from(guarded.guard.turns()),
                result.cost_usd,
                result.error.as_deref(),
            )
            .await?;
        drop(guarded);
        self.notify_updated(&id).await;
        Ok(result)
    }

    async fn wait_for_end(
        &self,
        id: &str,
        rx: &mut tokio::sync::broadcast::Receiver<Envelope>,
        _guarded: &Guarded,
    ) -> End {
        let closing = self.closing();
        let cancelled = oort_agent::AgentError::Cancelled.to_string();
        loop {
            let env = tokio::select! {
                _ = closing.cancelled() => return End::Cancelled("the server stopped".into()),
                r = rx.recv() => r,
            };
            match env {
                Ok(Envelope::Agent { event, .. }) => match event {
                    AgentEvent::Completed => return End::Ok,
                    AgentEvent::Halted { reason } => return End::Error(reason),
                    // Oort's own loop never gets here (see `Guards::judge`); external agents ask
                    // on their own terms.
                    AgentEvent::ApprovalRequired { calls } => {
                        for call in calls {
                            let decision = ApprovalDecision::Deny {
                                reason: "nobody is here to approve this unattended run's calls"
                                    .into(),
                            };
                            let answer = LoopInput::Approval {
                                call_id: call.id,
                                decision,
                            };
                            if let Err(e) = self.send(id, answer).await {
                                return End::Error(e.to_string());
                            }
                        }
                    }
                    _ => {}
                },
                Ok(Envelope::LoopExited { error, .. }) => match error {
                    Some(e) if e == cancelled => return End::Cancelled("stopped".into()),
                    // The same run goes on after an automatic retry.
                    Some(_) if self.retry_pending(id).await => {}
                    Some(e) => return End::Error(e),
                    None => return End::Cancelled("stopped".into()),
                },
                Ok(Envelope::Deleted { .. }) => {
                    return End::Cancelled("the session was deleted".into());
                }
                Ok(_) => {}
                // Too far behind: the end may have been among the missed events.
                Err(RecvError::Lagged(_)) => match self.store().load_state(id).await {
                    Ok(s) if s.meta.status == SessionStatus::Running => {}
                    Ok(_) => return End::Ok,
                    Err(e) => return End::Error(e.to_string()),
                },
                Err(RecvError::Closed) => return End::Cancelled("the session was closed".into()),
            }
        }
    }
}

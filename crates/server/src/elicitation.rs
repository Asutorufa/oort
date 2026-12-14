//! Questions that running tools ask the user (an MCP server's `elicitation/create`).
//!
//! The session's prompter announces each question as [`AgentEvent::ElicitationRequested`]
//! (kept in the live turn, so a client that connects later still shows it) and waits for
//! `POST /api/sessions/:id/elicitations/:request_id`. Nothing of it enters the history: the
//! answer goes back to the tool, whose result the model sees.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use axum::Router;
use axum::extract::{Json, Path, State};
use axum::http::StatusCode;
use axum::routing::post;
use oort_agent::{
    AgentEvent, ElicitationRequest, ElicitationResponse, SharedPrompter, UserPrompter,
};
use tokio::sync::{mpsc, oneshot};
use tokio_util::sync::CancellationToken;

use crate::api::ApiError;
use crate::manager::SessionManager;

/// How long a question waits for an answer before it is cancelled.
pub const ANSWER_TIMEOUT: Duration = Duration::from_secs(15 * 60);

struct Pending {
    session_id: String,
    tx: oneshot::Sender<ElicitationResponse>,
}

/// Open questions of every session, by request id.
#[derive(Default)]
pub struct Elicitations {
    pending: Mutex<BTreeMap<String, Pending>>,
}

impl Elicitations {
    fn pending(&self) -> std::sync::MutexGuard<'_, BTreeMap<String, Pending>> {
        self.pending.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The prompter of session `session_id`, announcing questions on `events`.
    pub fn prompter(
        self: &Arc<Self>,
        session_id: &str,
        events: mpsc::Sender<AgentEvent>,
    ) -> SharedPrompter {
        Arc::new(SessionPrompter {
            hub: Arc::clone(self),
            session_id: session_id.to_string(),
            events,
        })
    }

    /// Delivers the answer to `request_id` of `session_id`.
    pub fn answer(
        &self,
        session_id: &str,
        request_id: &str,
        response: ElicitationResponse,
    ) -> Result<(), ApiError> {
        let mut pending = self.pending();
        match pending.get(request_id) {
            Some(p) if p.session_id == session_id => {}
            _ => {
                return Err(ApiError::NotFound(format!(
                    "no open question `{request_id}` in this session"
                )));
            }
        }
        let p = pending.remove(request_id).expect("checked above");
        // The tool may have finished meanwhile: then nobody waits any more.
        let _ = p.tx.send(response);
        Ok(())
    }

    /// Open questions of a session.
    pub fn open(&self, session_id: &str) -> usize {
        self.pending()
            .values()
            .filter(|p| p.session_id == session_id)
            .count()
    }
}

struct SessionPrompter {
    hub: Arc<Elicitations>,
    session_id: String,
    events: mpsc::Sender<AgentEvent>,
}

#[async_trait]
impl UserPrompter for SessionPrompter {
    async fn elicit(
        &self,
        call_id: &str,
        request: ElicitationRequest,
        cancel: &CancellationToken,
    ) -> ElicitationResponse {
        let request_id = crate::new_id();
        let (tx, rx) = oneshot::channel();
        self.hub.pending().insert(
            request_id.clone(),
            Pending {
                session_id: self.session_id.clone(),
                tx,
            },
        );
        let _ = self
            .events
            .send(AgentEvent::ElicitationRequested {
                call_id: call_id.to_string(),
                request_id: request_id.clone(),
                request,
            })
            .await;
        let answer = tokio::select! {
            r = rx => r.unwrap_or(ElicitationResponse::Cancel),
            _ = cancel.cancelled() => ElicitationResponse::Cancel,
            _ = tokio::time::sleep(ANSWER_TIMEOUT) => {
                tracing::info!(session = %self.session_id, %request_id, "MCP question timed out");
                ElicitationResponse::Cancel
            }
        };
        self.hub.pending().remove(&request_id);
        let _ = self
            .events
            .send(AgentEvent::ElicitationResolved { request_id })
            .await;
        answer
    }
}

pub fn routes() -> Router<Arc<SessionManager>> {
    Router::new().route(
        "/sessions/{id}/elicitations/{request_id}",
        post(answer_elicitation),
    )
}

async fn answer_elicitation(
    State(m): State<Arc<SessionManager>>,
    Path((id, request_id)): Path<(String, String)>,
    Json(response): Json<ElicitationResponse>,
) -> Result<StatusCode, ApiError> {
    m.registry()
        .elicitations
        .answer(&id, &request_id, response)?;
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use super::*;
    use oort_agent::ElicitationKind;
    use serde_json::json;

    fn question() -> ElicitationRequest {
        ElicitationRequest {
            source: "mock".into(),
            message: "Name?".into(),
            kind: ElicitationKind::Form {
                schema: json!({ "type": "object" }),
            },
        }
    }

    #[tokio::test]
    async fn questions_are_announced_answered_and_resolved() {
        let hub = Arc::new(Elicitations::default());
        let (tx, mut rx) = mpsc::channel(8);
        let prompter = hub.prompter("s1", tx);
        let cancel = CancellationToken::new();
        let ask = tokio::spawn(async move { prompter.elicit("c1", question(), &cancel).await });
        let Some(AgentEvent::ElicitationRequested {
            call_id,
            request_id,
            request,
        }) = rx.recv().await
        else {
            panic!("no question announced");
        };
        assert_eq!(
            (call_id.as_str(), request.message.as_str()),
            ("c1", "Name?")
        );
        assert_eq!(hub.open("s1"), 1);
        // Another session cannot answer it.
        assert!(
            hub.answer("s2", &request_id, ElicitationResponse::Decline)
                .is_err()
        );
        let accept = ElicitationResponse::Accept {
            content: Some([("name".to_string(), json!("Ada"))].into()),
        };
        hub.answer("s1", &request_id, accept.clone()).unwrap();
        assert_eq!(ask.await.unwrap(), accept);
        assert!(matches!(
            rx.recv().await,
            Some(AgentEvent::ElicitationResolved { request_id: r }) if r == request_id
        ));
        assert_eq!(hub.open("s1"), 0);
    }

    #[tokio::test]
    async fn a_cancelled_call_withdraws_its_question() {
        let hub = Arc::new(Elicitations::default());
        let (tx, _rx) = mpsc::channel(8);
        let prompter = hub.prompter("s1", tx);
        let cancel = CancellationToken::new();
        cancel.cancel();
        assert_eq!(
            prompter.elicit("c1", question(), &cancel).await,
            ElicitationResponse::Cancel
        );
        assert_eq!(hub.open("s1"), 0);
    }
}

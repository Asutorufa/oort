//! ACP agent sign-in and session discovery (#126):
//!
//! - `POST /api/acp/agents/{id}/authenticate` — `authenticate`, then `Test` again
//! - `POST /api/acp/agents/{id}/logout`       — `logout`
//! - `GET  /api/acp/agents/{id}/sessions`     — the agent's own sessions (`session/list`)
//! - `POST /api/acp/agents/{id}/sessions/import` — adopt one as an Oort chat (optionally
//!   `session/fork`ed first); its history is replayed with `session/load`

use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::extract::{Json, Path, Query, State};
use axum::routing::{get, post};
use oort_storage::acp::{AcpAgentRecord, ExternalAgentProtocol};
use serde::{Deserialize, Serialize};

use super::api::{ProbeReport, probe, stored_probe};
use super::config;
use crate::api::ApiError;
use crate::manager::SessionManager;

type AppState = Arc<SessionManager>;
type ApiResult<T> = Result<Json<T>, ApiError>;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/acp/agents/{id}/authenticate", post(authenticate_agent))
        .route("/acp/agents/{id}/logout", post(logout_agent))
        .route("/acp/agents/{id}/sessions", get(list_agent_sessions))
        .route(
            "/acp/agents/{id}/sessions/import",
            post(import_agent_session),
        )
}

/// Connects to `rec` (offering what it is configured to) and runs `initialize`, for a request
/// that needs the agent once: authenticate, list or fork sessions, replay one.
pub async fn connect_agent(
    registry: &crate::registry::Registry,
    rec: &AcpAgentRecord,
    cwd: &str,
) -> Result<oort_acp::Connected, ApiError> {
    let spec = config::transport_spec(registry, rec, Some(cwd)).await?;
    oort_acp::connect_with(
        &spec,
        Duration::from_secs(rec.options.startup_timeout_secs),
        config::offer(rec),
    )
    .await
    .map_err(|e| ApiError::BadGateway(format!("ACP agent `{}`: {e}", rec.name)))
}

/// `session/load`s `sid` and turns the history the agent replays into Oort messages: user and
/// agent text, and a line per tool call. Requests the agent makes meanwhile are refused.
pub async fn replay_history(
    client: &oort_acp::AcpClient,
    events: &mut tokio::sync::mpsc::Receiver<oort_acp::AcpEvent>,
    sid: &str,
    cwd: &str,
) -> Result<Vec<oort_llm::Message>, oort_acp::AcpError> {
    let mut history = Replay::default();
    let load = client.load_session(sid, cwd, vec![]);
    tokio::pin!(load);
    loop {
        tokio::select! {
            r = &mut load => { r?; break; }
            ev = events.recv() => match ev {
                Some(ev) => history.take(sid, ev),
                None => return Err(oort_acp::AcpError::Closed),
            },
        }
    }
    // Updates sent right before the answer may still be on their way.
    while let Ok(Some(ev)) = tokio::time::timeout(Duration::from_millis(300), events.recv()).await {
        history.take(sid, ev);
    }
    Ok(history.finish())
}

/// Builds messages from replayed `session/update`s.
#[derive(Default)]
struct Replay {
    messages: Vec<oort_llm::Message>,
    role: Option<oort_llm::Role>,
    text: String,
}

impl Replay {
    fn take(&mut self, sid: &str, ev: oort_acp::AcpEvent) {
        use oort_acp::protocol::{SessionUpdate, content_text};
        use oort_llm::Role;
        let oort_acp::AcpEvent::Update(n) = ev else {
            // Dropping a request answers it (cancelled / an error).
            return;
        };
        if *n.session_id.0 != *sid {
            return;
        }
        match n.update {
            SessionUpdate::UserMessageChunk(c) => {
                if let Some(t) = content_text(&c.content) {
                    self.push(Role::User, &t);
                }
            }
            SessionUpdate::AgentMessageChunk(c) => {
                if let Some(t) = content_text(&c.content) {
                    self.push(Role::Assistant, &t);
                }
            }
            SessionUpdate::ToolCall(c) if !c.title.trim().is_empty() => {
                let line = format!("\n\n`{}`\n\n", c.title.trim());
                self.push(Role::Assistant, &line);
            }
            _ => {}
        }
    }

    fn push(&mut self, role: oort_llm::Role, text: &str) {
        if self.role != Some(role) {
            self.flush();
            self.role = Some(role);
        }
        self.text.push_str(text);
    }

    fn flush(&mut self) {
        use oort_llm::{ContentPart, Message, Role};
        let text = std::mem::take(&mut self.text);
        let text = text.trim();
        if text.is_empty() {
            return;
        }
        self.messages.push(match self.role {
            Some(Role::User) => Message::user(text),
            _ => Message::assistant_parts(vec![ContentPart::text(text.to_string())]),
        });
    }

    fn finish(mut self) -> Vec<oort_llm::Message> {
        self.flush();
        // A history that ends with the user's words would start a turn as soon as the chat
        // opens: the import itself is the agent's last word.
        if self
            .messages
            .last()
            .is_some_and(|m| m.role == oort_llm::Role::User)
        {
            self.messages.push(oort_llm::Message::assistant_parts(vec![
                oort_llm::ContentPart::text("(imported from the agent's session history)"),
            ]));
        }
        self.messages
    }
}

#[derive(Debug, Deserialize)]
struct AuthenticateBody {
    method_id: String,
}

#[derive(Debug, Serialize)]
struct AuthResult {
    ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
    /// A new `Test` after authenticating.
    #[serde(skip_serializing_if = "Option::is_none")]
    probe: Option<ProbeReport>,
}

fn probe_cwd(rec: &AcpAgentRecord) -> String {
    config::working_dir(rec, None).unwrap_or_else(|| {
        std::env::current_dir()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|_| "/".into())
    })
}

async fn authenticate_agent(
    State(m): State<AppState>,
    Path(id): Path<String>,
    Json(body): Json<AuthenticateBody>,
) -> ApiResult<AuthResult> {
    let rec = m.registry().acp_agents.get_acp_agent(&id).await?;
    let method = body.method_id.trim();
    if method.is_empty() {
        return Err(ApiError::BadRequest("`method_id` is required".into()));
    }
    if rec.options.protocol == ExternalAgentProtocol::CodexAppServer {
        return Err(ApiError::BadRequest(
            "Codex app-server agents sign in with `codex login` on the agent's host".into(),
        ));
    }
    let connected = connect_agent(m.registry(), &rec, &probe_cwd(&rec)).await?;
    let known = connected.init.auth_methods.iter().any(|a| match a {
        oort_acp::protocol::AuthMethod::Agent(a) => *a.id.0 == *method,
        _ => false,
    });
    let result = if known {
        connected.client.authenticate(method).await
    } else {
        Err(oort_acp::AcpError::Protocol(format!(
            "`{method}` is not an authentication method the agent handles"
        )))
    };
    connected.client.shutdown().await;
    if let Err(e) = result {
        return Ok(Json(AuthResult {
            ok: false,
            error: Some(e.to_string()),
            probe: None,
        }));
    }
    // Live chats on this agent reconnect with the new credentials.
    let report = probe(&m, &rec).await;
    if report.ok {
        let stored = stored_probe(&report, rec.probe.as_ref());
        m.registry().acp_agents.set_acp_probe(&id, &stored).await?;
    }
    Ok(Json(AuthResult {
        ok: true,
        error: None,
        probe: Some(report),
    }))
}

async fn logout_agent(State(m): State<AppState>, Path(id): Path<String>) -> ApiResult<AuthResult> {
    let rec = m.registry().acp_agents.get_acp_agent(&id).await?;
    if rec.options.protocol == ExternalAgentProtocol::CodexAppServer {
        let res = crate::codex_app_server::discovery::logout(m.registry(), &rec).await;
        return Ok(Json(AuthResult {
            ok: res.is_ok(),
            error: res.err().map(|e| e.to_string()),
            probe: None,
        }));
    }
    let connected = connect_agent(m.registry(), &rec, &probe_cwd(&rec)).await?;
    let result = if connected.init.agent_capabilities.auth.logout.is_some() {
        connected.client.logout().await
    } else {
        Err(oort_acp::AcpError::Protocol(
            "the agent does not support logout".into(),
        ))
    };
    connected.client.shutdown().await;
    Ok(Json(AuthResult {
        ok: result.is_ok(),
        error: result.err().map(|e| e.to_string()),
        probe: None,
    }))
}

#[derive(Debug, Deserialize)]
struct ListQuery {
    #[serde(default)]
    cwd: Option<String>,
}

#[derive(Debug, Serialize)]
struct ListedSession {
    session_id: String,
    cwd: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    updated_at: Option<String>,
    /// The Oort chat already bound to it.
    #[serde(skip_serializing_if = "Option::is_none")]
    oort_session_id: Option<String>,
}

#[derive(Debug, Serialize)]
struct ListedSessions {
    agent_id: String,
    agent_name: String,
    sessions: Vec<ListedSession>,
    can_fork: bool,
    can_load: bool,
}

/// At most this many `session/list` pages are followed.
const LIST_PAGES: usize = 10;

async fn list_agent_sessions(
    State(m): State<AppState>,
    Path(id): Path<String>,
    Query(q): Query<ListQuery>,
) -> ApiResult<ListedSessions> {
    let rec = m.registry().acp_agents.get_acp_agent(&id).await?;
    let cwd_filter = q.cwd.filter(|c| !c.trim().is_empty());
    if rec.options.protocol == ExternalAgentProtocol::CodexAppServer {
        let threads = crate::codex_app_server::discovery::list_threads(
            m.registry(),
            &rec,
            cwd_filter.as_deref(),
        )
        .await?;
        let known = m.registry().acp_agents.acp_sessions_of(&id).await?;
        return Ok(Json(ListedSessions {
            agent_id: rec.id.clone(),
            agent_name: rec.name.clone(),
            sessions: threads
                .into_iter()
                .map(|t| ListedSession {
                    oort_session_id: known.get(&t.thread_id).cloned(),
                    session_id: t.thread_id,
                    cwd: t.cwd,
                    title: t.title,
                    updated_at: t.updated_at,
                })
                .collect(),
            can_fork: true,
            can_load: true,
        }));
    }
    let cwd = cwd_filter.clone().unwrap_or_else(|| probe_cwd(&rec));
    let connected = connect_agent(m.registry(), &rec, &cwd).await?;
    let caps = connected.init.agent_capabilities.clone();
    let result = async {
        if caps.session_capabilities.list.is_none() {
            return Err(ApiError::Conflict(format!(
                "ACP agent `{}` does not support session/list",
                rec.name
            )));
        }
        let mut all = Vec::new();
        let mut cursor = None;
        for _ in 0..LIST_PAGES {
            let page = connected
                .client
                .list_sessions(cwd_filter.as_deref(), cursor.take())
                .await
                .map_err(|e| ApiError::BadGateway(format!("session/list: {e}")))?;
            all.extend(page.sessions);
            match page.next_cursor {
                Some(c) if !c.is_empty() => cursor = Some(c),
                _ => break,
            }
        }
        Ok(all)
    }
    .await;
    connected.client.shutdown().await;
    let listed = result?;
    let known = m.registry().acp_agents.acp_sessions_of(&id).await?;
    Ok(Json(ListedSessions {
        agent_id: rec.id.clone(),
        agent_name: rec.name.clone(),
        sessions: listed
            .into_iter()
            .map(|s| {
                let sid = s.session_id.0.to_string();
                ListedSession {
                    oort_session_id: known.get(&sid).cloned(),
                    session_id: sid,
                    cwd: s.cwd.display().to_string(),
                    title: s.title,
                    updated_at: s.updated_at,
                }
            })
            .collect(),
        can_fork: caps.session_capabilities.fork.is_some(),
        can_load: caps.load_session || caps.session_capabilities.resume.is_some(),
    }))
}

async fn import_agent_session(
    State(m): State<AppState>,
    Path(id): Path<String>,
    Json(req): Json<crate::manager::ImportAcpSession>,
) -> ApiResult<crate::api::SessionDetail> {
    let new_id = m.import_acp_session(&id, req).await?;
    Ok(Json(m.detail(&new_id).await?))
}

//! Terminal endpoints over [`oort_terminal`] (#107, #127).
//!
//! - `GET    /api/terminal/config`
//! - `GET    /api/terminal/sessions?session_id=…`
//! - `POST   /api/terminal/sessions` `{ session_id, root?, cols?, rows? }`
//! - `DELETE /api/terminal/sessions/{term_id}`
//! - `GET    /api/terminal/sessions/{term_id}/buffer` (recent output as plain text)
//! - `POST   /api/terminal/sessions/{term_id}/takeover` `{ locked?: bool }`
//! - `POST   /api/terminal/sessions/{term_id}/kill`
//! - `POST   /api/terminal/sessions/{term_id}/release`
//! - `GET    /api/terminal/ws?term_id=…` (or `?session_id=…&root=…` to open one): binary frames
//!   carry raw PTY bytes both ways (stdin ignored while `interactive_lock == true`); text frames
//!   carry JSON control messages (`resize`, `ping`/`pong`, `hello`, `lock`, `exit`).

use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::extract::ws::{Message, WebSocket};
use axum::extract::{Json, Path, Query, State, WebSocketUpgrade};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use futures_util::{SinkExt, StreamExt};
use oort_terminal::{
    OpenRequest, Terminal, TerminalConfigView, TerminalInfo, TerminalManager, TerminalTarget,
    plain_text,
};
use oort_tools::RemoteRoot;
use serde::{Deserialize, Serialize};
use tokio::sync::broadcast;
use tokio_util::sync::CancellationToken;

use crate::api::ApiError;
use crate::manager::SessionManager;

type AppState = Arc<SessionManager>;
type ApiResult<T> = Result<Json<T>, ApiError>;

// ----- HTTP ----------------------------------------------------------------------------------

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/terminal/config", get(get_config))
        .route("/terminal/sessions", get(list).post(create))
        .route(
            "/terminal/sessions/{term_id}",
            axum::routing::delete(delete_terminal),
        )
        .route("/terminal/sessions/{term_id}/buffer", get(buffer))
        .route("/terminal/sessions/{term_id}/takeover", post(takeover))
        .route("/terminal/sessions/{term_id}/kill", post(kill_terminal))
        .route(
            "/terminal/sessions/{term_id}/release",
            post(release_terminal),
        )
        .route("/terminal/ws", get(ws))
}

async fn get_config(State(m): State<AppState>) -> Json<TerminalConfigView> {
    Json(m.terminals().config())
}

#[derive(Debug, Deserialize)]
struct ListQuery {
    session_id: Option<String>,
}

async fn list(State(m): State<AppState>, Query(q): Query<ListQuery>) -> Json<Vec<TerminalInfo>> {
    Json(m.terminals().list(q.session_id.as_deref()))
}

#[derive(Debug, Default, Deserialize)]
struct CreateRequest {
    session_id: String,
    /// Root alias (default: the primary root).
    #[serde(default, alias = "root_id")]
    root: Option<String>,
    #[serde(default)]
    cols: u16,
    #[serde(default)]
    rows: u16,
}

async fn create(
    State(m): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<CreateRequest>,
) -> ApiResult<TerminalInfo> {
    check_origin(&m, &headers)?;
    let t = open_for_session(&m, &req).await?;
    Ok(Json(t.info()))
}

async fn open_for_session(
    m: &Arc<SessionManager>,
    req: &CreateRequest,
) -> Result<Arc<Terminal>, ApiError> {
    let roots = m.session_local_roots(&req.session_id).await?;
    let want = req.root.as_deref().map(str::trim).filter(|r| !r.is_empty());
    let root = match want {
        Some(alias) => roots.iter().find(|r| r.alias == alias).ok_or_else(|| {
            ApiError::BadRequest(format!("this chat has no workspace root `{alias}`"))
        })?,
        None => roots
            .iter()
            .find(|r| r.is_primary)
            .or_else(|| roots.first())
            .ok_or_else(|| {
                ApiError::BadRequest("this chat has no workspace to open a terminal in".into())
            })?,
    };
    let target = match &root.remote {
        Some(RemoteRoot::Ssh(b)) => TerminalTarget::Ssh {
            target: b.target().clone(),
            dir: b.root().to_string(),
        },
        Some(RemoteRoot::Node(b)) => TerminalTarget::Node {
            node: b.node().clone(),
            dir: b.root().to_string(),
        },
        None => {
            if !root.path.is_dir() {
                return Err(ApiError::BadRequest(format!(
                    "{} is not a directory",
                    root.path.display()
                )));
            }
            TerminalTarget::Local {
                dir: root.path.clone(),
            }
        }
    };
    let request = OpenRequest {
        session_id: req.session_id.clone(),
        root: if roots.len() > 1 {
            root.alias.clone()
        } else {
            String::new()
        },
        target,
        cols: req.cols,
        rows: req.rows,
    };
    Ok(m.terminals().open(request).await?)
}

async fn delete_terminal(
    State(m): State<AppState>,
    headers: HeaderMap,
    Path(term_id): Path<String>,
) -> Result<StatusCode, ApiError> {
    check_origin(&m, &headers)?;
    if m.terminals().close(&term_id) {
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(ApiError::NotFound(format!("terminal `{term_id}`")))
    }
}

#[derive(Debug, Default, Deserialize)]
struct TakeoverRequest {
    /// Set `false` to take over (unlock stdin), `true` to re-lock; omit to toggle.
    #[serde(default)]
    locked: Option<bool>,
}

async fn takeover(
    State(m): State<AppState>,
    headers: HeaderMap,
    Path(term_id): Path<String>,
    body: Option<Json<TakeoverRequest>>,
) -> ApiResult<TerminalInfo> {
    check_origin(&m, &headers)?;
    let locked = body.and_then(|Json(r)| r.locked);
    let info = m
        .terminals()
        .set_interactive_lock(&term_id, locked)
        .ok_or_else(|| ApiError::NotFound(format!("terminal `{term_id}`")))?;
    Ok(Json(info))
}

async fn kill_terminal(
    State(m): State<AppState>,
    headers: HeaderMap,
    Path(term_id): Path<String>,
) -> ApiResult<TerminalInfo> {
    check_origin(&m, &headers)?;
    let info = m
        .terminals()
        .kill_command(&term_id, true)
        .ok_or_else(|| ApiError::NotFound(format!("terminal `{term_id}`")))?;
    Ok(Json(info))
}

async fn release_terminal(
    State(m): State<AppState>,
    headers: HeaderMap,
    Path(term_id): Path<String>,
) -> ApiResult<TerminalInfo> {
    check_origin(&m, &headers)?;
    let info = m
        .terminals()
        .release(&term_id, false)
        .ok_or_else(|| ApiError::NotFound(format!("terminal `{term_id}`")))?;
    Ok(Json(info))
}

#[derive(Debug, Serialize)]
struct BufferView {
    term_id: String,
    /// Recent output with escape sequences removed.
    text: String,
    bytes: usize,
}

async fn buffer(State(m): State<AppState>, Path(term_id): Path<String>) -> ApiResult<BufferView> {
    let t = m
        .terminals()
        .get(&term_id)
        .ok_or_else(|| ApiError::NotFound(format!("terminal `{term_id}`")))?;
    let raw = t.scrollback();
    Ok(Json(BufferView {
        term_id,
        text: plain_text(&raw),
        bytes: raw.len(),
    }))
}

/// Rejects cross-site requests (Cross-Site WebSocket Hijacking). A browser request passes when
/// the browser itself reports it as same-origin (`Sec-Fetch-Site`, which pages can't set and
/// proxies don't change), or when its `Origin` names this server: the way it was reached or
/// its configured public URL.
fn check_origin(m: &SessionManager, headers: &HeaderMap) -> Result<(), ApiError> {
    let Some(origin) = headers.get("origin").and_then(|v| v.to_str().ok()) else {
        // Not a browser request (curl, tests): nothing a page could forge.
        return Ok(());
    };
    if same_origin_fetch(headers)
        || origin_allowed(origin, headers, m.terminals().public_url().as_deref())
    {
        return Ok(());
    }
    let host = headers
        .get("x-forwarded-host")
        .or_else(|| headers.get("host"))
        .and_then(|v| v.to_str().ok())
        .unwrap_or("-");
    tracing::warn!(%origin, %host, "terminal request refused: origin doesn't match this server");
    Err(ApiError::Forbidden(format!(
        "origin {origin} may not open terminals on this server (it reached the server as \
         `{host}`; behind a proxy that rewrites Host, start the server with --public-url {origin})"
    )))
}

/// The browser says the request comes from a page of this very origin. Browsers that don't
/// send `Sec-Fetch-Site` fall back to the `Origin` check.
fn same_origin_fetch(headers: &HeaderMap) -> bool {
    headers
        .get("sec-fetch-site")
        .is_some_and(|v| v == "same-origin")
}

pub fn origin_allowed(origin: &str, headers: &HeaderMap, public_url: Option<&str>) -> bool {
    let Ok(o) = url::Url::parse(origin) else {
        return false;
    };
    let Some(o_host) = o.host_str() else {
        return false;
    };
    let o_port = o.port_or_known_default();
    let same = |authority: &str| {
        let Ok(u) = url::Url::parse(&format!("{}://{authority}", o.scheme())) else {
            return false;
        };
        u.host_str().is_some_and(|h| h.eq_ignore_ascii_case(o_host))
            && u.port_or_known_default() == o_port
    };
    for name in ["x-forwarded-host", "host"] {
        if let Some(h) = headers.get(name).and_then(|v| v.to_str().ok())
            && h.split(',').map(str::trim).any(same)
        {
            return true;
        }
    }
    if let Some(public) = public_url
        && let Ok(p) = url::Url::parse(public)
    {
        return p.scheme() == o.scheme()
            && p.host_str().is_some_and(|h| h.eq_ignore_ascii_case(o_host))
            && p.port_or_known_default() == o_port;
    }
    false
}

#[derive(Debug, Default, Deserialize)]
struct WsQuery {
    term_id: Option<String>,
    session_id: Option<String>,
    #[serde(default, alias = "root_id")]
    root: Option<String>,
    #[serde(default)]
    cols: u16,
    #[serde(default)]
    rows: u16,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Control {
    Resize {
        cols: u16,
        rows: u16,
    },
    Ping,
    /// Text typed through the UI (quick keys), same as a binary frame.
    Input {
        data: String,
    },
    /// Toggle read-only interactive lock over WS.
    Takeover {
        locked: bool,
    },
}

async fn ws(
    State(m): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<WsQuery>,
    upgrade: WebSocketUpgrade,
) -> Response {
    if let Err(e) = check_origin(&m, &headers) {
        return e.into_response();
    }
    let term = match (&q.term_id, &q.session_id) {
        (Some(id), _) => match m.terminals().get(id) {
            Some(t) => t,
            None => return ApiError::NotFound(format!("terminal `{id}`")).into_response(),
        },
        (None, Some(session_id)) => {
            let req = CreateRequest {
                session_id: session_id.clone(),
                root: q.root.clone(),
                cols: q.cols,
                rows: q.rows,
            };
            match open_for_session(&m, &req).await {
                Ok(t) => t,
                Err(e) => return e.into_response(),
            }
        }
        (None, None) => {
            return ApiError::BadRequest("term_id or session_id is required".into())
                .into_response();
        }
    };
    let closing = m.closing();
    let mgr = Arc::clone(m.terminals());
    upgrade.on_upgrade(move |socket| attach(socket, term, mgr, closing))
}

async fn attach(
    socket: WebSocket,
    term: Arc<Terminal>,
    mgr: Arc<TerminalManager>,
    closing: CancellationToken,
) {
    let mut view = term.attach();
    let backlog = std::mem::take(&mut view.backlog);
    let (mut tx, mut inbound) = socket.split();

    let hello = serde_json::json!({ "type": "hello", "terminal": term.info() });
    let mut ok = tx
        .send(Message::Text(hello.to_string().into()))
        .await
        .is_ok();
    if ok && !backlog.is_empty() {
        ok = tx.send(Message::Binary(backlog.into())).await.is_ok();
    }

    while ok {
        tokio::select! {
            _ = closing.cancelled() => break,
            out = view.output.recv() => match out {
                Ok(bytes) => ok = tx.send(Message::Binary(bytes)).await.is_ok(),
                // A slow client misses some output; the screen catches up with what follows.
                Err(broadcast::error::RecvError::Lagged(_)) => {}
                Err(broadcast::error::RecvError::Closed) => break,
            },
            ctrl = view.control.recv() => match ctrl {
                Ok(frame) => ok = tx.send(Message::Text(frame.into())).await.is_ok(),
                Err(broadcast::error::RecvError::Lagged(_)) => {}
                Err(broadcast::error::RecvError::Closed) => {}
            },
            _ = term.exited() => {
                // Let the reader thread hand over the last bytes the process wrote.
                tokio::time::sleep(Duration::from_millis(50)).await;
                while let Ok(bytes) = view.output.try_recv() {
                    if tx.send(Message::Binary(bytes)).await.is_err() {
                        break;
                    }
                }
                let info = term.info();
                let msg = serde_json::json!({
                    "type": "exit", "code": info.exit_code, "signal": info.signal,
                });
                let _ = tx.send(Message::Text(msg.to_string().into())).await;
                break;
            }
            msg = inbound.next() => match msg {
                Some(Ok(Message::Binary(b))) => {
                    if !term.is_locked() && term.write(&b).is_err() {
                        break;
                    }
                }
                Some(Ok(Message::Text(text))) => match serde_json::from_str::<Control>(&text) {
                    Ok(Control::Resize { cols, rows }) => term.resize(cols, rows),
                    Ok(Control::Ping) => {
                        ok = tx
                            .send(Message::Text(r#"{"type":"pong"}"#.into()))
                            .await
                            .is_ok();
                    }
                    Ok(Control::Input { data }) => {
                        if !term.is_locked() && term.write(data.as_bytes()).is_err() {
                            break;
                        }
                    }
                    Ok(Control::Takeover { locked }) => {
                        let _ = mgr.set_interactive_lock(term.id(), Some(locked));
                    }
                    Err(_) => {}
                },
                Some(Ok(Message::Ping(p))) => ok = tx.send(Message::Pong(p)).await.is_ok(),
                Some(Ok(Message::Close(_))) | None | Some(Err(_)) => break,
                Some(Ok(_)) => {}
            },
        }
    }
    let _ = tx.close().await;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn origin_must_match_host_or_public_url() {
        let mut h = HeaderMap::new();
        h.insert("host", "127.0.0.1:3000".parse().unwrap());
        assert!(origin_allowed("http://127.0.0.1:3000", &h, None));
        assert!(!origin_allowed("http://evil.example", &h, None));
        assert!(!origin_allowed("http://127.0.0.1:4000", &h, None));
        assert!(origin_allowed(
            "https://oort.example",
            &h,
            Some("https://oort.example/")
        ));
        assert!(!origin_allowed("null", &h, None));
    }
}

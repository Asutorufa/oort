use axum::Router;
use axum::extract::ws::WebSocket;
use axum::extract::{Json, Path, Query, State, WebSocketUpgrade};
use axum::http::{HeaderMap, StatusCode};
use axum::response::IntoResponse;
use axum::routing::{get, post};
use futures_util::{SinkExt, StreamExt};
use serde::{Deserialize, Serialize};

use super::*;
use crate::api::ApiError;
use crate::manager::SessionManager;

type AppState = Arc<SessionManager>;
type ApiResult<T> = Result<Json<T>, ApiError>;

/// Terminal output as plain text: escape sequences dropped, carriage-return overwrites and
/// backspaces applied, so it reads like the screen did.
pub fn plain_text(raw: &[u8]) -> String {
    normalize_pty_output(raw)
}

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

pub(super) async fn get_config(State(m): State<AppState>) -> Json<TerminalConfigView> {
    Json(m.terminals().config())
}

#[derive(Debug, Deserialize)]
pub(super) struct ListQuery {
    session_id: Option<String>,
}

pub(super) async fn list(
    State(m): State<AppState>,
    Query(q): Query<ListQuery>,
) -> Json<Vec<TerminalInfo>> {
    Json(m.terminals().list(q.session_id.as_deref()))
}

#[derive(Debug, Default, Deserialize)]
pub(super) struct CreateRequest {
    session_id: String,
    /// Root alias (default: the primary root).
    #[serde(default, alias = "root_id")]
    root: Option<String>,
    #[serde(default)]
    cols: u16,
    #[serde(default)]
    rows: u16,
}

pub(super) async fn create(
    State(m): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<CreateRequest>,
) -> ApiResult<TerminalInfo> {
    check_origin(&m, &headers)?;
    let t = open_for_session(&m, &req).await?;
    Ok(Json(t.info()))
}

pub(super) async fn open_for_session(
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
    let target = match &root.ssh {
        Some(b) => TerminalTarget::Ssh {
            target: b.target().clone(),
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
    m.terminals().open(OpenRequest {
        session_id: req.session_id.clone(),
        root: if roots.len() > 1 {
            root.alias.clone()
        } else {
            String::new()
        },
        target,
        cols: req.cols,
        rows: req.rows,
    })
}

pub(super) async fn delete_terminal(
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
pub(super) struct TakeoverRequest {
    /// Set `false` to take over (unlock stdin), `true` to re-lock; omit to toggle.
    #[serde(default)]
    locked: Option<bool>,
}

pub(super) async fn takeover(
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

pub(super) async fn kill_terminal(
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

pub(super) async fn release_terminal(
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
pub(super) struct BufferView {
    term_id: String,
    /// Recent output with escape sequences removed.
    text: String,
    bytes: usize,
}

pub(super) async fn buffer(
    State(m): State<AppState>,
    Path(term_id): Path<String>,
) -> ApiResult<BufferView> {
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
pub(super) fn check_origin(m: &SessionManager, headers: &HeaderMap) -> Result<(), ApiError> {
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
pub(super) fn same_origin_fetch(headers: &HeaderMap) -> bool {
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
pub(super) struct WsQuery {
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
pub(super) enum Control {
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

pub(super) async fn ws(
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

pub(super) async fn attach(
    socket: WebSocket,
    term: Arc<Terminal>,
    mgr: Arc<TerminalManager>,
    closing: CancellationToken,
) {
    // Subscribe before taking the scrollback so nothing falls between the two.
    let mut rx = term.out.subscribe();
    let mut ctrl_rx = term.ctrl.subscribe();
    let backlog = term.scrollback();
    term.st().attached += 1;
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
            out = rx.recv() => match out {
                Ok(bytes) => ok = tx.send(Message::Binary(bytes)).await.is_ok(),
                // A slow client misses some output; the screen catches up with what follows.
                Err(broadcast::error::RecvError::Lagged(_)) => {}
                Err(broadcast::error::RecvError::Closed) => break,
            },
            ctrl = ctrl_rx.recv() => match ctrl {
                Ok(frame) => ok = tx.send(Message::Text(frame.into())).await.is_ok(),
                Err(broadcast::error::RecvError::Lagged(_)) => {}
                Err(broadcast::error::RecvError::Closed) => {}
            },
            _ = term.done.cancelled() => {
                // Let the reader thread hand over the last bytes the process wrote.
                tokio::time::sleep(Duration::from_millis(50)).await;
                while let Ok(bytes) = rx.try_recv() {
                    if tx.send(Message::Binary(bytes)).await.is_err() {
                        break;
                    }
                }
                let (code, signal) = {
                    let st = term.st();
                    (st.exit_code, st.signal.clone())
                };
                let msg = serde_json::json!({ "type": "exit", "code": code, "signal": signal });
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
                        let _ = mgr.set_interactive_lock(&term.id, Some(locked));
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
    let mut st = term.st();
    st.attached = st.attached.saturating_sub(1);
    st.last_active = Instant::now();
}

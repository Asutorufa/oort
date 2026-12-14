//! Streamable HTTP transport (MCP 2025-03-26+): every message is a POST to one endpoint; the
//! server answers with `application/json` or a `text/event-stream` carrying the response.
//!
//! - A response stream that breaks before its response is resumed with a `GET` carrying
//!   `Last-Event-ID` (when the server gave its events ids).
//! - Once the session is initialized, a standalone `GET` stream is kept open for messages the
//!   server sends on its own (list changes, elicitation, …) while no request is in flight. A
//!   `405` (or any other client error) means the server offers none; a dropped stream is
//!   reopened with `Last-Event-ID`.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;

use async_trait::async_trait;
use futures_util::StreamExt;
use reqwest::Method;
use reqwest::header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE, HeaderMap, HeaderName, HeaderValue};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::Mutex;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

use super::{HandlerSlot, McpTransport, ServerHandler, TransportError};
use crate::protocol::{self, Incoming, RpcError};

const SESSION_HEADER: &str = "mcp-session-id";
const VERSION_HEADER: &str = "mcp-protocol-version";
const LAST_EVENT_ID: &str = "last-event-id";
const SESSION_EXPIRED: &str = "MCP session expired";
/// Attempts to resume one broken response stream.
const MAX_RESUMES: u32 = 3;
/// Consecutive failures after which the standalone stream is given up.
const MAX_LISTEN_FAILURES: u32 = 8;

/// Supplies bearer tokens. Implement this to plug in OAuth (refresh in `token`, drop the cached
/// token in `invalidate`); a 401 triggers one `invalidate` + retry.
#[async_trait]
pub trait TokenProvider: Send + Sync {
    async fn token(&self) -> Result<String, TransportError>;
    /// The server rejected `failed_token` (the one this request sent). Concurrent requests that
    /// failed with the same token call this each: only a token that is still current should be
    /// replaced, so they share one refresh.
    async fn invalidate(&self, _failed_token: &str) {}
}

/// A fixed bearer token.
pub struct StaticToken(pub String);

#[async_trait]
impl TokenProvider for StaticToken {
    async fn token(&self) -> Result<String, TransportError> {
        Ok(self.0.clone())
    }
}

/// Remote server endpoint.
#[derive(Clone, Default, Serialize, Deserialize)]
pub struct HttpServerConfig {
    pub url: String,
    /// Extra headers sent with every request (sorted for deterministic behavior).
    #[serde(default)]
    pub headers: BTreeMap<String, String>,
    #[serde(skip)]
    pub token: Option<Arc<dyn TokenProvider>>,
}

impl std::fmt::Debug for HttpServerConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HttpServerConfig")
            .field("url", &self.url)
            .field("headers", &self.headers.keys().collect::<Vec<_>>())
            .field("token", &self.token.is_some())
            .finish()
    }
}

pub struct StreamableHttpTransport {
    inner: Arc<Inner>,
}

struct Inner {
    http: reqwest::Client,
    cfg: HttpServerConfig,
    headers: HeaderMap,
    session_id: Mutex<Option<String>>,
    protocol_version: Mutex<Option<String>>,
    handler: HandlerSlot,
    closed: CancellationToken,
    listener: StdMutex<Option<JoinHandle<()>>>,
}

impl StreamableHttpTransport {
    pub fn new(cfg: HttpServerConfig) -> Result<Self, TransportError> {
        let mut headers = HeaderMap::new();
        for (k, v) in &cfg.headers {
            let name = HeaderName::try_from(k.as_str())
                .map_err(|e| TransportError::Protocol(format!("header {k}: {e}")))?;
            let value = HeaderValue::try_from(v.as_str())
                .map_err(|e| TransportError::Protocol(format!("header {k}: {e}")))?;
            headers.insert(name, value);
        }
        Ok(Self {
            inner: Arc::new(Inner {
                http: reqwest::Client::new(),
                cfg,
                headers,
                session_id: Mutex::new(None),
                protocol_version: Mutex::new(None),
                handler: HandlerSlot::default(),
                closed: CancellationToken::new(),
                listener: StdMutex::default(),
            }),
        })
    }

    /// Opens the standalone `GET` stream (once).
    fn start_listener(&self) {
        let mut slot = self
            .inner
            .listener
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if slot.is_none() && !self.inner.closed.is_cancelled() {
            *slot = Some(tokio::spawn(Arc::clone(&self.inner).listen()));
        }
    }

    fn stop_listener(&self) {
        self.inner.closed.cancel();
        if let Some(t) = self
            .inner
            .listener
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
        {
            t.abort();
        }
    }
}

impl Drop for StreamableHttpTransport {
    fn drop(&mut self) {
        self.stop_listener();
    }
}

fn is_sse(resp: &reqwest::Response) -> bool {
    resp.headers()
        .get(CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|ct| ct.starts_with("text/event-stream"))
}

impl Inner {
    /// One HTTP exchange: a POST of `body`, or a GET of the event stream (resuming after
    /// `last_event_id` if given).
    async fn send(
        &self,
        body: Option<&Value>,
        last_event_id: Option<&str>,
        retry_auth: bool,
    ) -> Result<reqwest::Response, TransportError> {
        let mut req = match body {
            Some(b) => self
                .http
                .request(Method::POST, &self.cfg.url)
                .header(CONTENT_TYPE, "application/json")
                .header(ACCEPT, "application/json, text/event-stream")
                .json(b),
            None => self
                .http
                .request(Method::GET, &self.cfg.url)
                .header(ACCEPT, "text/event-stream"),
        }
        .headers(self.headers.clone());
        if let Some(id) = last_event_id {
            req = req.header(LAST_EVENT_ID, id);
        }
        if let Some(sid) = self.session_id.lock().await.clone() {
            req = req.header(SESSION_HEADER, sid);
        }
        if let Some(v) = self.protocol_version.lock().await.clone() {
            req = req.header(VERSION_HEADER, v);
        }
        let mut sent_token = None;
        if let Some(tp) = &self.cfg.token {
            let token = tp.token().await?;
            req = req.header(AUTHORIZATION, format!("Bearer {token}"));
            sent_token = Some(token);
        }
        let resp = req.send().await.map_err(map_reqwest)?;
        match resp.status().as_u16() {
            401 if retry_auth && self.cfg.token.is_some() => {
                if let (Some(tp), Some(token)) = (&self.cfg.token, &sent_token) {
                    tp.invalidate(token).await;
                }
                Box::pin(self.send(body, last_event_id, false)).await
            }
            401 => Err(TransportError::Unauthorized),
            404 if self.session_id.lock().await.is_some() => {
                Err(TransportError::Disconnected(SESSION_EXPIRED.into()))
            }
            s if !(200..300).contains(&s) => Err(TransportError::Http {
                status: s,
                body: resp.text().await.unwrap_or_default(),
            }),
            _ => {
                if let Some(sid) = resp
                    .headers()
                    .get(SESSION_HEADER)
                    .and_then(|v| v.to_str().ok())
                {
                    *self.session_id.lock().await = Some(sid.to_string());
                }
                Ok(resp)
            }
        }
    }

    /// Finds the response to `id` in a JSON or SSE body, answering server requests on the way
    /// and resuming a broken stream.
    async fn read_response(
        self: &Arc<Self>,
        resp: reqwest::Response,
        id: u64,
    ) -> Result<Result<Value, RpcError>, TransportError> {
        if !is_sse(&resp) {
            let body: Value = resp
                .json()
                .await
                .map_err(|e| TransportError::Protocol(e.to_string()))?;
            let messages = match body {
                Value::Array(items) => items,
                other => vec![other],
            };
            for m in &messages {
                if let Some(r) = self.handle_message(m, Some(id)) {
                    return Ok(r);
                }
            }
            return Err(TransportError::Protocol(format!(
                "no response for request {id}"
            )));
        }

        let mut last_id = None;
        let mut outcome = self.read_stream(resp, Some(id), &mut last_id).await;
        let mut resumes = 0;
        loop {
            let err = match outcome {
                Ok(Some(r)) => return Ok(r),
                Ok(None) => {
                    TransportError::Disconnected(format!("stream ended before response {id}"))
                }
                Err(e) => e,
            };
            // Without event ids there is nothing to resume from.
            let Some(from) = last_id.clone() else {
                return Err(err);
            };
            if resumes >= MAX_RESUMES || self.closed.is_cancelled() {
                return Err(err);
            }
            resumes += 1;
            tokio::time::sleep(Duration::from_millis(250 * u64::from(resumes))).await;
            tracing::debug!(url = %self.cfg.url, id, %from, "resuming MCP response stream");
            outcome = match self.send(None, Some(&from), true).await {
                Ok(resp) if is_sse(&resp) => self.read_stream(resp, Some(id), &mut last_id).await,
                Ok(_) => Err(TransportError::Protocol("resumed stream is not SSE".into())),
                Err(e) => Err(e),
            };
        }
    }

    /// Reads one event stream until `want`'s response (`Some`) or its end (`None`), keeping
    /// the last event id seen.
    async fn read_stream(
        self: &Arc<Self>,
        resp: reqwest::Response,
        want: Option<u64>,
        last_id: &mut Option<String>,
    ) -> Result<Option<Result<Value, RpcError>>, TransportError> {
        let mut events = oort_llm::sse::parse_sse_stream(Box::pin(resp.bytes_stream()));
        loop {
            let ev = tokio::select! {
                _ = self.closed.cancelled() => return Ok(None),
                ev = events.next() => ev,
            };
            let Some(ev) = ev else { return Ok(None) };
            let ev = ev.map_err(|e| TransportError::Disconnected(e.to_string()))?;
            if let Some(id) = ev.id.as_deref().filter(|i| !i.is_empty()) {
                *last_id = Some(id.to_string());
            }
            // Priming events carry only an id.
            if ev.data.trim().is_empty() {
                continue;
            }
            let Ok(m) = serde_json::from_str::<Value>(&ev.data) else {
                tracing::warn!(url = %self.cfg.url, "ignoring non-JSON SSE event");
                continue;
            };
            if let Some(r) = self.handle_message(&m, want) {
                return Ok(Some(r));
            }
        }
    }

    fn handle_message(
        self: &Arc<Self>,
        m: &Value,
        want: Option<u64>,
    ) -> Option<Result<Value, RpcError>> {
        match Incoming::parse(m)? {
            Incoming::Response { id, result } if Some(id) == want => Some(result),
            Incoming::Response { id, .. } => {
                tracing::warn!(id, "unexpected response id");
                None
            }
            Incoming::Request { id, method, params } => {
                // Answered off the stream: a question to the user can take minutes.
                let me = Arc::clone(self);
                tokio::spawn(async move {
                    let reply = me.handler.answer(want, &id, &method, params).await;
                    if let Err(e) = me.send(Some(&reply), None, true).await {
                        tracing::warn!(error = %e, "failed to answer server request");
                    }
                });
                None
            }
            Incoming::Notification { method, params } => {
                tracing::debug!(%method, "server notification");
                self.handler.notify(&method, params);
                None
            }
        }
    }

    /// The standalone `GET` stream: reopened (with `Last-Event-ID`) until the server says it
    /// has none, the session ends or it keeps failing.
    async fn listen(self: Arc<Self>) {
        let mut last_id: Option<String> = None;
        let mut failures = 0u32;
        while !self.closed.is_cancelled() {
            match self.send(None, last_id.as_deref(), true).await {
                Ok(resp) if is_sse(&resp) => {
                    failures = 0;
                    if let Err(e) = self.read_stream(resp, None, &mut last_id).await {
                        tracing::debug!(url = %self.cfg.url, error = %e, "MCP event stream dropped");
                        failures += 1;
                    }
                }
                Ok(_) => {
                    tracing::debug!(url = %self.cfg.url, "MCP GET is not an event stream; not listening");
                    return;
                }
                Err(TransportError::Http { status, .. })
                    if (400..500).contains(&status) || status == 501 =>
                {
                    tracing::debug!(url = %self.cfg.url, status, "server offers no standalone event stream");
                    return;
                }
                Err(TransportError::Unauthorized) => {
                    tracing::debug!(url = %self.cfg.url, "MCP event stream unauthorized");
                    return;
                }
                Err(TransportError::Disconnected(m)) if m == SESSION_EXPIRED => return,
                Err(e) => {
                    failures += 1;
                    tracing::debug!(url = %self.cfg.url, error = %e, failures, "MCP event stream failed");
                }
            }
            if failures >= MAX_LISTEN_FAILURES {
                tracing::warn!(url = %self.cfg.url, "giving up the MCP event stream");
                return;
            }
            let wait = Duration::from_secs((1u64 << failures.min(6)).min(60));
            tokio::select! {
                _ = self.closed.cancelled() => return,
                _ = tokio::time::sleep(wait) => {}
            }
        }
    }
}

fn map_reqwest(e: reqwest::Error) -> TransportError {
    if e.is_timeout() {
        TransportError::Timeout
    } else if e.is_connect() {
        TransportError::Disconnected(e.to_string())
    } else {
        TransportError::Io(e.to_string())
    }
}

#[async_trait]
impl McpTransport for StreamableHttpTransport {
    async fn request(
        &self,
        id: u64,
        method: &str,
        params: Option<Value>,
    ) -> Result<Result<Value, RpcError>, TransportError> {
        let resp = self
            .inner
            .send(Some(&protocol::request(id, method, params)), None, true)
            .await?;
        let result = self.inner.read_response(resp, id).await?;
        if method == "initialize"
            && let Ok(v) = &result
            && let Some(ver) = v.get("protocolVersion").and_then(Value::as_str)
        {
            *self.inner.protocol_version.lock().await = Some(ver.to_string());
        }
        Ok(result)
    }

    async fn notify(&self, method: &str, params: Option<Value>) -> Result<(), TransportError> {
        self.inner
            .send(Some(&protocol::notification(method, params)), None, true)
            .await?;
        if method == "notifications/initialized" {
            self.start_listener();
        }
        Ok(())
    }

    fn set_handler(&self, handler: Arc<dyn ServerHandler>) {
        self.inner.handler.set(handler);
    }

    /// Ends the server-side session (best effort).
    async fn close(&self) {
        self.stop_listener();
        let Some(sid) = self.inner.session_id.lock().await.take() else {
            return;
        };
        let _ = self
            .inner
            .http
            .delete(&self.inner.cfg.url)
            .headers(self.inner.headers.clone())
            .header(SESSION_HEADER, sid)
            .send()
            .await;
    }
}

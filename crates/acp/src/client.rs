//! The JSON-RPC peer: requests with ids and timeouts, notifications, and the agent's requests
//! to the client (`session/request_permission`).

use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use tokio::sync::{Mutex, mpsc, oneshot};
use tokio_util::sync::CancellationToken;

use crate::AcpError;
use crate::protocol::{
    CancelNotification, ClientCapabilities, ConfigOption, ConfigValue, ContentBlock,
    Implementation, InitializeRequest, InitializeResponse, LoadSessionRequest, LoadSessionResponse,
    McpServer, NewSessionRequest, NewSessionResponse, PROTOCOL_VERSION, PermissionOutcome,
    PromptRequest, PromptResponse, RequestPermissionRequest, RpcError, SessionNotification,
    SetConfigOptionRequest, SetModeRequest, method, parse_config_options,
};
use crate::transport::{self, StderrLog, TransportGuard, TransportSpec};

/// Something the agent sent on its own.
#[derive(Debug)]
pub enum AcpEvent {
    Update(SessionNotification),
    Permission(PermissionRequest),
}

/// A `session/request_permission` waiting for an answer. Dropping it answers `cancelled`.
#[derive(Debug)]
pub struct PermissionRequest {
    pub request: RequestPermissionRequest,
    responder: oneshot::Sender<PermissionOutcome>,
}

impl PermissionRequest {
    pub fn respond(self, outcome: PermissionOutcome) {
        let _ = self.responder.send(outcome);
    }
}

type Pending = Arc<Mutex<BTreeMap<u64, oneshot::Sender<Result<Value, RpcError>>>>>;

struct Inner {
    out: mpsc::Sender<String>,
    pending: Pending,
    next_id: AtomicU64,
    closed: CancellationToken,
    stderr: StderrLog,
    guard: Mutex<Option<TransportGuard>>,
    request_timeout: Duration,
}

/// A connected, initialized agent. Cheap to clone.
#[derive(Clone)]
pub struct AcpClient {
    inner: Arc<Inner>,
}

/// The result of [`connect`].
pub struct Connected {
    pub client: AcpClient,
    pub events: mpsc::Receiver<AcpEvent>,
    pub init: InitializeResponse,
    /// How long `initialize` took (spawn included).
    pub latency: Duration,
}

/// Opens the transport and runs the `initialize` handshake within `startup_timeout`.
pub async fn connect(
    spec: &TransportSpec,
    startup_timeout: Duration,
) -> Result<Connected, AcpError> {
    let started = Instant::now();
    let stderr = StderrLog::default();
    let wire = tokio::time::timeout(startup_timeout, transport::open(spec, stderr.clone()))
        .await
        .map_err(|_| AcpError::Timeout(format!("connecting to {}", spec.describe())))??;
    let (ev_tx, ev_rx) = mpsc::channel(512);
    let inner = Arc::new(Inner {
        out: wire.tx,
        pending: Arc::default(),
        next_id: AtomicU64::new(1),
        closed: CancellationToken::new(),
        stderr,
        guard: Mutex::new(Some(wire.guard)),
        request_timeout: Duration::from_secs(120),
    });
    tokio::spawn(dispatch(Arc::clone(&inner), wire.rx, ev_tx));
    let client = AcpClient { inner };
    let init = InitializeRequest {
        protocol_version: PROTOCOL_VERSION,
        client_capabilities: ClientCapabilities::default(),
        client_info: Implementation {
            name: "oort".into(),
            title: Some("Oort".into()),
            version: env!("CARGO_PKG_VERSION").into(),
        },
    };
    let init: InitializeResponse = match tokio::time::timeout(
        startup_timeout,
        client.request_untimed(method::INITIALIZE, &init),
    )
    .await
    {
        Ok(r) => r.map_err(|e| client.with_stderr(e))?,
        Err(_) => {
            let e = AcpError::Timeout(format!("`initialize` after {startup_timeout:?}"));
            let e = client.with_stderr(e);
            client.shutdown().await;
            return Err(e);
        }
    };
    if init.protocol_version != 0 && init.protocol_version != PROTOCOL_VERSION {
        client.shutdown().await;
        return Err(AcpError::Protocol(format!(
            "agent speaks ACP protocol version {}, oort supports {PROTOCOL_VERSION}",
            init.protocol_version
        )));
    }
    Ok(Connected {
        client,
        events: ev_rx,
        init,
        latency: started.elapsed(),
    })
}

fn parse_id(v: &Value) -> Option<u64> {
    v.as_u64()
        .or_else(|| v.as_str().and_then(|s| s.parse().ok()))
}

async fn dispatch(
    inner: Arc<Inner>,
    mut rx: mpsc::Receiver<String>,
    events: mpsc::Sender<AcpEvent>,
) {
    while let Some(line) = rx.recv().await {
        let msg: Value = match serde_json::from_str(&line) {
            Ok(v) => v,
            Err(e) => {
                tracing::debug!("ACP agent wrote a non-JSON line ({e}): {line}");
                continue;
            }
        };
        let method = msg.get("method").and_then(Value::as_str);
        let id = msg.get("id").filter(|v| !v.is_null());
        match (method, id) {
            (None, Some(id)) => {
                let Some(id) = parse_id(id) else { continue };
                let result = match msg.get("error") {
                    Some(err) => Err(serde_json::from_value(err.clone())
                        .unwrap_or_else(|_| RpcError::new(RpcError::INTERNAL, err.to_string()))),
                    None => Ok(msg.get("result").cloned().unwrap_or(Value::Null)),
                };
                if let Some(tx) = inner.pending.lock().await.remove(&id) {
                    let _ = tx.send(result);
                }
            }
            (Some(m), Some(id)) => {
                let id = id.clone();
                let params = msg.get("params").cloned().unwrap_or(Value::Null);
                handle_request(&inner, &events, m, id, params).await;
            }
            (Some(method::SESSION_UPDATE), None) => {
                match serde_json::from_value::<SessionNotification>(
                    msg.get("params").cloned().unwrap_or(Value::Null),
                ) {
                    Ok(n) => {
                        let _ = events.send(AcpEvent::Update(n)).await;
                    }
                    Err(e) => tracing::debug!("ignoring malformed session/update: {e}"),
                }
            }
            _ => {}
        }
    }
    inner.closed.cancel();
    let tail = inner.stderr.tail(5).join("\n");
    for (_, tx) in std::mem::take(&mut *inner.pending.lock().await) {
        let _ = tx.send(Err(RpcError::new(
            RpcError::INTERNAL,
            if tail.is_empty() {
                "agent connection closed".to_string()
            } else {
                format!("agent connection closed: {tail}")
            },
        )));
    }
}

async fn handle_request(
    inner: &Arc<Inner>,
    events: &mpsc::Sender<AcpEvent>,
    m: &str,
    id: Value,
    params: Value,
) {
    let reply = move |result: Result<Value, RpcError>| {
        let msg = match result {
            Ok(r) => json!({"jsonrpc": "2.0", "id": id, "result": r}),
            Err(e) => json!({"jsonrpc": "2.0", "id": id, "error": e}),
        };
        msg.to_string()
    };
    if m != method::SESSION_REQUEST_PERMISSION {
        let _ = inner
            .out
            .send(reply(Err(RpcError::new(
                RpcError::METHOD_NOT_FOUND,
                format!("oort does not implement `{m}`"),
            ))))
            .await;
        return;
    }
    let request: RequestPermissionRequest = match serde_json::from_value(params) {
        Ok(r) => r,
        Err(e) => {
            let _ = inner
                .out
                .send(reply(Err(RpcError::new(
                    RpcError::INVALID_PARAMS,
                    e.to_string(),
                ))))
                .await;
            return;
        }
    };
    let (tx, rx) = oneshot::channel();
    if events
        .send(AcpEvent::Permission(PermissionRequest {
            request,
            responder: tx,
        }))
        .await
        .is_err()
    {
        let _ = inner
            .out
            .send(reply(Ok(PermissionOutcome::Cancelled.to_response())))
            .await;
        return;
    }
    let out = inner.out.clone();
    let closed = inner.closed.clone();
    tokio::spawn(async move {
        let outcome = tokio::select! {
            r = rx => r.unwrap_or(PermissionOutcome::Cancelled),
            _ = closed.cancelled() => return,
        };
        let _ = out.send(reply(Ok(outcome.to_response()))).await;
    });
}

/// Removes a pending entry if the request future is dropped.
struct PendingGuard {
    pending: Pending,
    id: u64,
}

impl Drop for PendingGuard {
    fn drop(&mut self) {
        let (pending, id) = (self.pending.clone(), self.id);
        if let Ok(mut map) = pending.try_lock() {
            map.remove(&id);
        } else if let Ok(rt) = tokio::runtime::Handle::try_current() {
            rt.spawn(async move {
                pending.lock().await.remove(&id);
            });
        }
    }
}

impl AcpClient {
    fn with_stderr(&self, e: AcpError) -> AcpError {
        let tail = self.inner.stderr.tail(8);
        if tail.is_empty() {
            e
        } else {
            AcpError::Agent {
                message: e.to_string(),
                stderr: tail.join("\n"),
            }
        }
    }

    async fn request_untimed<T: DeserializeOwned>(
        &self,
        method: &str,
        params: &impl Serialize,
    ) -> Result<T, AcpError> {
        if self.inner.closed.is_cancelled() {
            return Err(self.with_stderr(AcpError::Closed));
        }
        let id = self.inner.next_id.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        self.inner.pending.lock().await.insert(id, tx);
        let _guard = PendingGuard {
            pending: Arc::clone(&self.inner.pending),
            id,
        };
        let msg = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
        self.inner
            .out
            .send(msg.to_string())
            .await
            .map_err(|_| AcpError::Closed)?;
        let value = rx.await.map_err(|_| AcpError::Closed)??;
        serde_json::from_value(value).map_err(|e| {
            AcpError::Protocol(format!("`{method}` returned an unexpected result: {e}"))
        })
    }

    /// A request answered within the default timeout.
    pub async fn request<T: DeserializeOwned>(
        &self,
        method: &str,
        params: &impl Serialize,
    ) -> Result<T, AcpError> {
        tokio::time::timeout(
            self.inner.request_timeout,
            self.request_untimed(method, params),
        )
        .await
        .map_err(|_| AcpError::Timeout(format!("`{method}`")))?
    }

    pub async fn notify(&self, method: &str, params: &impl Serialize) -> Result<(), AcpError> {
        let msg = json!({"jsonrpc": "2.0", "method": method, "params": params});
        self.inner
            .out
            .send(msg.to_string())
            .await
            .map_err(|_| AcpError::Closed)
    }

    pub async fn new_session(
        &self,
        cwd: &str,
        mcp_servers: Vec<McpServer>,
    ) -> Result<NewSessionResponse, AcpError> {
        self.request(
            method::SESSION_NEW,
            &NewSessionRequest {
                cwd: cwd.to_string(),
                mcp_servers,
            },
        )
        .await
    }

    pub async fn load_session(
        &self,
        session_id: &str,
        cwd: &str,
        mcp_servers: Vec<McpServer>,
    ) -> Result<LoadSessionResponse, AcpError> {
        self.request(
            method::SESSION_LOAD,
            &LoadSessionRequest {
                session_id: session_id.to_string(),
                cwd: cwd.to_string(),
                mcp_servers,
            },
        )
        .await
    }

    /// Runs one prompt turn; `session/update`s arrive on the event channel meanwhile. A turn has
    /// no timeout (agents may work for a long time); cancel it with [`Self::cancel`].
    pub async fn prompt(
        &self,
        session_id: &str,
        prompt: Vec<ContentBlock>,
    ) -> Result<PromptResponse, AcpError> {
        self.request_untimed(
            method::SESSION_PROMPT,
            &PromptRequest {
                session_id: session_id.to_string(),
                prompt,
            },
        )
        .await
    }

    pub async fn cancel(&self, session_id: &str) -> Result<(), AcpError> {
        self.notify(
            method::SESSION_CANCEL,
            &CancelNotification {
                session_id: session_id.to_string(),
            },
        )
        .await
    }

    pub async fn set_mode(&self, session_id: &str, mode_id: &str) -> Result<(), AcpError> {
        let _: Value = self
            .request(
                method::SESSION_SET_MODE,
                &SetModeRequest {
                    session_id: session_id.to_string(),
                    mode_id: mode_id.to_string(),
                },
            )
            .await?;
        Ok(())
    }

    /// `session/set_config_option`; returns the agent's full, updated option set.
    pub async fn set_config_option(
        &self,
        session_id: &str,
        config_id: &str,
        value: ConfigValue,
    ) -> Result<Vec<ConfigOption>, AcpError> {
        let r: Value = self
            .request(
                method::SESSION_SET_CONFIG_OPTION,
                &SetConfigOptionRequest {
                    session_id: session_id.to_string(),
                    config_id: config_id.to_string(),
                    value,
                },
            )
            .await?;
        Ok(parse_config_options(&r["configOptions"]))
    }

    pub fn is_closed(&self) -> bool {
        self.inner.closed.is_cancelled()
    }

    /// Cancelled when the connection is gone.
    pub fn closed(&self) -> CancellationToken {
        self.inner.closed.clone()
    }

    pub fn stderr_tail(&self, n: usize) -> Vec<String> {
        self.inner.stderr.tail(n)
    }

    /// Ends the connection (`SIGTERM`, then `SIGKILL` for a process).
    pub async fn shutdown(&self) {
        if let Some(guard) = self.inner.guard.lock().await.take() {
            guard.shutdown(Duration::from_secs(3)).await;
        }
        self.inner.closed.cancel();
    }
}

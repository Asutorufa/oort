use std::collections::{BTreeMap, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::sync::{mpsc, oneshot};
use tokio_util::sync::CancellationToken;

use crate::error::CodexError;
use crate::protocol::{
    AccountReadResult, ClientCapabilities, ClientInfo, CodexNotification, CodexServerRequest,
    IncomingFrame, InitializeParams, InitializeResult, McpServerStatusListResult, ModelListParams,
    ModelListResult, OutgoingNotification, OutgoingRequest, OutgoingResponse, RateLimitsSnapshot,
    ReviewStartParams, ReviewStartResponse, RpcError, RpcId, SkillsListParams, SkillsListResponse,
    ThreadForkParams, ThreadGoalResponse, ThreadGoalSetParams, ThreadListParams, ThreadListResult,
    ThreadReadParams, ThreadResponse, ThreadResumeParams, ThreadStartParams, TurnInterruptParams,
    TurnResponse, TurnStartParams, TurnSteerParams, TurnSteerResult,
};
use crate::transport::{self, LaunchSpec, Running, SpawnedProcess};

/// Maximum retries on `-32001` ("Server overloaded; retry later.").
const MAX_OVERLOAD_RETRIES: u32 = 4;
const BASE_BACKOFF_MS: u64 = 100;

/// Handle for replying to a server-initiated JSON-RPC request (`requestApproval`, `elicitation`, …).
///
/// If dropped without calling [`respond`](Self::respond) or [`respond_error`](Self::respond_error),
/// automatically sends a JSON-RPC error so the server never stalls waiting for a reply.
pub struct CodexServerRequestHandle {
    pub id: RpcId,
    pub request: CodexServerRequest,
    reply: Option<oneshot::Sender<Result<Value, RpcError>>>,
}

impl CodexServerRequestHandle {
    pub fn respond(mut self, result: Value) {
        if let Some(tx) = self.reply.take() {
            let _ = tx.send(Ok(result));
        }
    }

    pub fn respond_error(mut self, code: i64, message: impl Into<String>) {
        if let Some(tx) = self.reply.take() {
            let _ = tx.send(Err(RpcError {
                code,
                message: message.into(),
                data: None,
            }));
        }
    }
}

impl Drop for CodexServerRequestHandle {
    fn drop(&mut self) {
        if let Some(tx) = self.reply.take() {
            let _ = tx.send(Err(RpcError {
                code: -32000,
                message: "request cancelled by client".into(),
                data: None,
            }));
        }
    }
}

/// Upward event emitted by [`CodexClient`].
pub enum CodexEvent {
    Notification(CodexNotification),
    ServerRequest(CodexServerRequestHandle),
}

/// Result of [`connect`]: initialized client, handshake metadata, and event stream.
pub struct ConnectedCodex {
    pub client: CodexClient,
    pub init: InitializeResult,
    pub events: mpsc::Receiver<CodexEvent>,
    pub latency: Duration,
}

type PendingMap = BTreeMap<RpcId, oneshot::Sender<Result<Value, CodexError>>>;

/// Bidirectional JSON-RPC client for a running `codex app-server` child process.
#[derive(Clone)]
pub struct CodexClient {
    inner: Arc<ClientInner>,
}

struct ClientInner {
    next_id: AtomicU64,
    write_tx: mpsc::Sender<String>,
    pending: Mutex<PendingMap>,
    closed: CancellationToken,
    stderr_buf: Arc<Mutex<VecDeque<String>>>,
    process: tokio::sync::Mutex<Option<Running>>,
}

/// Spawns `spec`, performs the `initialize` + `initialized` handshake, and returns a live
/// [`ConnectedCodex`].
pub async fn connect(spec: &LaunchSpec, timeout: Duration) -> Result<ConnectedCodex, CodexError> {
    let started = Instant::now();
    let spawned = tokio::time::timeout(timeout, SpawnedProcess::launch(spec))
        .await
        .map_err(|_| CodexError::Timeout {
            operation: "start".into(),
        })??;
    let (client, events) = CodexClient::from_spawned(spawned);
    let init_params = InitializeParams {
        client_info: ClientInfo {
            name: "oort".into(),
            title: Some("Oort Workbench".into()),
            version: env!("CARGO_PKG_VERSION").into(),
        },
        capabilities: Some(ClientCapabilities {
            experimental_api: true,
            opt_out_notification_methods: vec![],
        }),
    };
    let init_res = tokio::time::timeout(timeout, client.request("initialize", Some(init_params)))
        .await
        .map_err(|_| CodexError::Timeout {
            operation: "initialize".into(),
        });
    let init: InitializeResult = match init_res {
        Ok(Ok(r)) => r,
        Ok(Err(e)) => {
            let stderr = client.stderr_tail(20).join("\n");
            client.shutdown().await;
            return if !stderr.is_empty() && matches!(e, CodexError::Closed) {
                Err(CodexError::Agent {
                    message: e.to_string(),
                    stderr,
                })
            } else {
                Err(e)
            };
        }
        Err(e) => {
            client.shutdown().await;
            return Err(e);
        }
    };
    client.notify("initialized", Some(json!({}))).await?;
    Ok(ConnectedCodex {
        client,
        init,
        events,
        latency: started.elapsed(),
    })
}

impl CodexClient {
    fn from_spawned(spawned: SpawnedProcess) -> (Self, mpsc::Receiver<CodexEvent>) {
        let SpawnedProcess {
            process,
            mut stdin,
            stdout,
            stderr_buf,
        } = spawned;
        let (write_tx, mut write_rx) = mpsc::channel::<String>(256);
        let (ev_tx, ev_rx) = mpsc::channel::<CodexEvent>(512);
        let closed = CancellationToken::new();
        let inner = Arc::new(ClientInner {
            next_id: AtomicU64::new(1),
            write_tx: write_tx.clone(),
            pending: Mutex::new(BTreeMap::new()),
            closed: closed.clone(),
            stderr_buf,
            process: tokio::sync::Mutex::new(Some(process)),
        });

        // Writer task: sends newline-delimited JSON frames to child stdin.
        let writer_closed = closed.clone();
        tokio::spawn(async move {
            while let Some(line) = write_rx.recv().await {
                if stdin.write_all(line.as_bytes()).await.is_err()
                    || stdin.write_all(b"\n").await.is_err()
                    || stdin.flush().await.is_err()
                {
                    break;
                }
            }
            writer_closed.cancel();
        });

        // Reader task: parses newline-delimited JSON frames from child stdout.
        let reader_inner = Arc::clone(&inner);
        tokio::spawn(async move {
            let mut lines = BufReader::new(stdout).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    continue;
                }
                let raw: Value = match serde_json::from_str(trimmed) {
                    Ok(v) => v,
                    Err(e) => {
                        tracing::debug!(error = %e, line = trimmed, "ignoring non-JSON stdout line from codex app-server");
                        continue;
                    }
                };
                let frame = match IncomingFrame::parse(raw) {
                    Ok(f) => f,
                    Err(e) => {
                        tracing::debug!(error = %e, "ignoring unrecognized frame from codex app-server");
                        continue;
                    }
                };
                match frame {
                    IncomingFrame::Response { id, result, error } => {
                        let tx = reader_inner
                            .pending
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .remove(&id);
                        if let Some(tx) = tx {
                            let res = match error {
                                Some(err) => Err(CodexError::Rpc {
                                    code: err.code,
                                    message: err.message,
                                    data: err.data,
                                }),
                                None => Ok(result.unwrap_or(Value::Null)),
                            };
                            let _ = tx.send(res);
                        }
                    }
                    IncomingFrame::Notification { method, params } => {
                        let notif = CodexNotification::parse(method, params);
                        if ev_tx.send(CodexEvent::Notification(notif)).await.is_err() {
                            break;
                        }
                    }
                    IncomingFrame::ServerRequest { id, method, params } => {
                        let req = CodexServerRequest::parse(method, params);
                        if let CodexServerRequest::Unknown { method, .. } = &req {
                            // Never stall the server on an unrecognized server-initiated request.
                            let resp = OutgoingResponse {
                                id,
                                result: None,
                                error: Some(RpcError {
                                    code: -32601,
                                    message: format!("unsupported client request `{method}`"),
                                    data: None,
                                }),
                            };
                            if let Ok(line) = serde_json::to_string(&resp) {
                                let _ = write_tx.send(line).await;
                            }
                            continue;
                        }
                        let (rep_tx, rep_rx) = oneshot::channel::<Result<Value, RpcError>>();
                        let reply_id = id.clone();
                        let reply_writer = write_tx.clone();
                        tokio::spawn(async move {
                            let resp = match rep_rx.await {
                                Ok(Ok(result)) => OutgoingResponse {
                                    id: reply_id,
                                    result: Some(result),
                                    error: None,
                                },
                                Ok(Err(err)) => OutgoingResponse {
                                    id: reply_id,
                                    result: None,
                                    error: Some(err),
                                },
                                Err(_) => OutgoingResponse {
                                    id: reply_id,
                                    result: None,
                                    error: Some(RpcError {
                                        code: -32000,
                                        message: "request handler dropped".into(),
                                        data: None,
                                    }),
                                },
                            };
                            if let Ok(line) = serde_json::to_string(&resp) {
                                let _ = reply_writer.send(line).await;
                            }
                        });
                        let handle = CodexServerRequestHandle {
                            id,
                            request: req,
                            reply: Some(rep_tx),
                        };
                        if ev_tx.send(CodexEvent::ServerRequest(handle)).await.is_err() {
                            break;
                        }
                    }
                }
            }
            reader_inner.closed.cancel();
            let pending = std::mem::take(
                &mut *reader_inner
                    .pending
                    .lock()
                    .unwrap_or_else(|e| e.into_inner()),
            );
            for (_, tx) in pending {
                let _ = tx.send(Err(CodexError::Closed));
            }
        });

        (Self { inner }, ev_rx)
    }

    pub fn is_closed(&self) -> bool {
        self.inner.closed.is_cancelled()
    }

    pub fn closed_token(&self) -> CancellationToken {
        self.inner.closed.clone()
    }

    pub fn stderr_tail(&self, n: usize) -> Vec<String> {
        transport::stderr_tail(&self.inner.stderr_buf, n)
    }

    /// Sends a JSON-RPC request with automatic bounded exponential backoff + jitter on `-32001`.
    pub async fn request<P: serde::Serialize, R: DeserializeOwned>(
        &self,
        method: &str,
        params: Option<P>,
    ) -> Result<R, CodexError> {
        let params_val = params.map(serde_json::to_value).transpose()?;
        let mut attempt: u32 = 0;
        loop {
            match self.request_once(method, params_val.clone()).await {
                Ok(val) => {
                    return serde_json::from_value(val).map_err(CodexError::Json);
                }
                Err(e) if e.is_overloaded() && attempt < MAX_OVERLOAD_RETRIES => {
                    attempt += 1;
                    let exp = BASE_BACKOFF_MS.saturating_mul(1u64 << (attempt - 1));
                    let jitter = (self.inner.next_id.load(Ordering::Relaxed) * 37) % 50;
                    let delay = Duration::from_millis(exp + jitter);
                    tracing::debug!(
                        method,
                        attempt,
                        delay_ms = delay.as_millis() as u64,
                        "codex app-server overloaded (-32001); retrying"
                    );
                    tokio::time::sleep(delay).await;
                }
                Err(e) => return Err(e),
            }
        }
    }

    async fn request_once(&self, method: &str, params: Option<Value>) -> Result<Value, CodexError> {
        if self.is_closed() {
            return Err(CodexError::Closed);
        }
        let id = RpcId::from(self.inner.next_id.fetch_add(1, Ordering::Relaxed));
        let frame = OutgoingRequest {
            method,
            id: id.clone(),
            params,
        };
        let line = serde_json::to_string(&frame)?;
        let (tx, rx) = oneshot::channel();
        self.inner
            .pending
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(id.clone(), tx);
        if self.inner.write_tx.send(line).await.is_err() {
            self.inner
                .pending
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(&id);
            return Err(CodexError::Closed);
        }
        rx.await.map_err(|_| CodexError::Closed)?
    }

    pub async fn notify(&self, method: &str, params: Option<Value>) -> Result<(), CodexError> {
        if self.is_closed() {
            return Err(CodexError::Closed);
        }
        let frame = OutgoingNotification { method, params };
        let line = serde_json::to_string(&frame)?;
        self.inner
            .write_tx
            .send(line)
            .await
            .map_err(|_| CodexError::Closed)
    }

    // ----- High-level typed RPC methods ---------------------------------------------------------

    pub async fn list_models(
        &self,
        params: ModelListParams,
    ) -> Result<ModelListResult, CodexError> {
        self.request("model/list", Some(params)).await
    }

    pub async fn account_read(&self) -> Result<AccountReadResult, CodexError> {
        self.request("account/read", Some(json!({ "refreshToken": false })))
            .await
    }

    pub async fn account_logout(&self) -> Result<Value, CodexError> {
        self.request("account/logout", Option::<Value>::None).await
    }

    /// The account's current rate limits (`rateLimits` of `account/rateLimits/read`).
    pub async fn account_rate_limits_read(&self) -> Result<Option<RateLimitsSnapshot>, CodexError> {
        let v: Value = self
            .request("account/rateLimits/read", None::<Value>)
            .await?;
        Ok(v.get("rateLimits")
            .or_else(|| v.get("rate_limits"))
            .and_then(RateLimitsSnapshot::parse))
    }

    pub async fn mcp_server_status_list(&self) -> Result<McpServerStatusListResult, CodexError> {
        self.request("mcpServerStatus/list", Some(json!({}))).await
    }

    pub async fn thread_start(
        &self,
        params: ThreadStartParams,
    ) -> Result<ThreadResponse, CodexError> {
        self.request("thread/start", Some(params)).await
    }

    pub async fn thread_resume(
        &self,
        params: ThreadResumeParams,
    ) -> Result<ThreadResponse, CodexError> {
        self.request("thread/resume", Some(params)).await
    }

    pub async fn thread_fork(
        &self,
        params: ThreadForkParams,
    ) -> Result<ThreadResponse, CodexError> {
        self.request("thread/fork", Some(params)).await
    }

    pub async fn thread_list(
        &self,
        params: ThreadListParams,
    ) -> Result<ThreadListResult, CodexError> {
        self.request("thread/list", Some(params)).await
    }

    pub async fn thread_read(
        &self,
        params: ThreadReadParams,
    ) -> Result<ThreadResponse, CodexError> {
        self.request("thread/read", Some(params)).await
    }

    pub async fn thread_unsubscribe(&self, thread_id: &str) -> Result<Value, CodexError> {
        self.request("thread/unsubscribe", Some(json!({ "threadId": thread_id })))
            .await
    }

    pub async fn thread_name_set(&self, thread_id: &str, name: &str) -> Result<Value, CodexError> {
        self.request(
            "thread/name/set",
            Some(json!({ "threadId": thread_id, "name": name })),
        )
        .await
    }

    pub async fn thread_goal_set(
        &self,
        params: ThreadGoalSetParams,
    ) -> Result<ThreadGoalResponse, CodexError> {
        self.request("thread/goal/set", Some(params)).await
    }

    pub async fn thread_goal_get(&self, thread_id: &str) -> Result<ThreadGoalResponse, CodexError> {
        self.request("thread/goal/get", Some(json!({ "threadId": thread_id })))
            .await
    }

    pub async fn thread_goal_clear(&self, thread_id: &str) -> Result<Value, CodexError> {
        self.request("thread/goal/clear", Some(json!({ "threadId": thread_id })))
            .await
    }

    pub async fn review_start(
        &self,
        params: ReviewStartParams,
    ) -> Result<ReviewStartResponse, CodexError> {
        self.request("review/start", Some(params)).await
    }

    /// Starts a manual compaction, which runs as a turn of its own (`turn/started` …
    /// `turn/completed`).
    pub async fn thread_compact_start(&self, thread_id: &str) -> Result<Value, CodexError> {
        self.request(
            "thread/compact/start",
            Some(json!({ "threadId": thread_id })),
        )
        .await
    }

    pub async fn skills_list(
        &self,
        params: SkillsListParams,
    ) -> Result<SkillsListResponse, CodexError> {
        self.request("skills/list", Some(params)).await
    }

    pub async fn turn_start(&self, params: TurnStartParams) -> Result<TurnResponse, CodexError> {
        self.request("turn/start", Some(params)).await
    }

    pub async fn turn_steer(&self, params: TurnSteerParams) -> Result<TurnSteerResult, CodexError> {
        self.request("turn/steer", Some(params)).await
    }

    pub async fn turn_interrupt(&self, params: TurnInterruptParams) -> Result<Value, CodexError> {
        self.request("turn/interrupt", Some(params)).await
    }

    /// Terminates the child process and marks the client closed.
    pub async fn shutdown(&self) {
        self.inner.closed.cancel();
        let process = self.inner.process.lock().await.take();
        if let Some(p) = process {
            p.stop().await;
        }
    }
}

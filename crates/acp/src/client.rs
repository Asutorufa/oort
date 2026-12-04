//! The ACP client: the official `agent-client-protocol` v1 connection, driven over Oort's own
//! transports (stdio with the sandbox, SSH, WebSocket, Streamable HTTP; see [`crate::transport`]).
//!
//! The connection runs in its own task. `session/update` notifications,
//! `session/request_permission` and `elicitation/create` requests, and `elicitation/complete`
//! notifications from the agent are forwarded, in order, on the event channel of [`Connected`];
//! a request is answered later ([`PermissionRequest::respond`], [`ElicitationRequest::respond`]),
//! so a user deciding never holds the dispatch loop.

use std::io;
use std::time::{Duration, Instant};

use agent_client_protocol::v1::{ConnectionTo, Responder};
use agent_client_protocol::{Agent, Client, Lines, UntypedMessage};
use tokio::sync::{Mutex, mpsc, oneshot};
use tokio_util::sync::CancellationToken;

use crate::protocol::{
    AuthenticateRequest, CancelNotification, ClientCapabilities, CloseSessionRequest,
    CompleteElicitationNotification, ConfigOption, ConfigValue, ContentBlock,
    CreateElicitationRequest, CreateElicitationResponse, CreateTerminalRequest,
    CreateTerminalResponse, ElicitationCapabilities, ElicitationFormCapabilities,
    ElicitationUrlCapabilities, FileSystemCapabilities, ForkSessionRequest, ForkSessionResponse,
    Implementation, InitializeRequest, InitializeResponse, KillTerminalRequest,
    KillTerminalResponse, ListSessionsRequest, ListSessionsResponse, LoadSessionRequest,
    LoadSessionResponse, LogoutRequest, McpServer, NewSessionRequest, NewSessionResponse,
    PromptRequest, PromptResponse, ProtocolVersion, ReadTextFileRequest, ReadTextFileResponse,
    ReleaseTerminalRequest, ReleaseTerminalResponse, RequestPermissionRequest,
    RequestPermissionResponse, ResumeSessionRequest, ResumeSessionResponse, SessionId,
    SessionNotification, SetSessionConfigOptionRequest, SetSessionModeRequest,
    TerminalOutputRequest, TerminalOutputResponse, WaitForTerminalExitRequest,
    WaitForTerminalExitResponse, WriteTextFileRequest, WriteTextFileResponse, config_view,
};
pub use crate::requests::*;
use crate::transport::{self, StderrLog, TransportGuard, TransportSpec};
use crate::{AcpError, RpcError};

/// Something the agent sent on its own.
#[derive(Debug)]
pub enum AcpEvent {
    Update(SessionNotification),
    Permission(PermissionRequest),
    /// `elicitation/create`: the agent asks the user for structured input or to open a URL.
    Elicitation(ElicitationRequest),
    /// `elicitation/complete`: a URL elicitation finished out of band.
    ElicitationComplete(CompleteElicitationNotification),
    /// `terminal/create`: the agent asks the client to spawn a managed command PTY (#127).
    TerminalCreate(TerminalCreateRequestHandle),
    /// `terminal/output`: the agent reads accumulated output & exit status.
    TerminalOutput(TerminalOutputRequestHandle),
    /// `terminal/wait_for_exit`: the agent waits for a terminal process to exit.
    TerminalWaitForExit(TerminalWaitForExitRequestHandle),
    /// `terminal/kill`: the agent terminates a running terminal process.
    TerminalKill(TerminalKillRequestHandle),
    /// `terminal/release`: the agent releases ownership of a terminal.
    TerminalRelease(TerminalReleaseRequestHandle),
    /// `fs/read_text_file`: the agent reads a file through the client (#126).
    FsRead(FsReadRequestHandle),
    /// `fs/write_text_file`: the agent writes a file through the client (#126).
    FsWrite(FsWriteRequestHandle),
}

/// What Oort offers to do for the agent (`clientCapabilities` in `initialize`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClientOffer {
    /// `terminal/*`: commands run in Oort's command PTYs.
    pub terminal: bool,
    /// `fs/read_text_file` and `fs/write_text_file` in the session workspace.
    pub fs: bool,
}

impl Default for ClientOffer {
    fn default() -> Self {
        Self {
            terminal: true,
            fs: true,
        }
    }
}

/// Whether an error is the agent saying it needs `authenticate` first (`-32000`, ACP's
/// `auth_required`).
pub fn is_auth_required(e: &AcpError) -> bool {
    match e {
        AcpError::Rpc(r) => r.code == -32000 && looks_like_auth(&r.message, r.data.as_ref()),
        AcpError::Agent { message, .. } => {
            message.contains("-32000") && looks_like_auth(message, None)
        }
        _ => false,
    }
}

fn looks_like_auth(message: &str, data: Option<&serde_json::Value>) -> bool {
    let m = message.to_ascii_lowercase();
    // `-32000` is the reserved `auth_required` code; some agents reuse it for other failures,
    // so a message that names something else is not taken for it.
    m.contains("auth")
        || m.contains("login")
        || m.contains("log in")
        || m.contains("sign in")
        || m.contains("credential")
        || m.contains("api key")
        || data.is_some_and(|d| d.to_string().to_ascii_lowercase().contains("auth"))
}

/// How an agent took a `_session/steering` request (codex-acp's steering extension).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SteerOutcome {
    /// The input joined the running turn.
    Injected,
    /// No turn was running; the agent started one with the input.
    StartedNewTurn,
    /// Nothing could take the input now: send it as a normal prompt later.
    PromptRequired,
    /// The agent could not take it (an unexpected error, or an unknown answer).
    Failed,
}

impl SteerOutcome {
    /// Reads the outcome from the response: `{"outcome": "injected"}`, a nested
    /// `{"outcome": {"outcome": …}}`, or a bare string.
    pub fn from_response(v: &serde_json::Value) -> Self {
        let name = v
            .as_str()
            .or_else(|| v.get("outcome").and_then(|o| o.as_str()))
            .or_else(|| v.pointer("/outcome/outcome").and_then(|o| o.as_str()));
        match name {
            Some("injected") => Self::Injected,
            Some("startedNewTurn") => Self::StartedNewTurn,
            Some("promptRequired") => Self::PromptRequired,
            _ => Self::Failed,
        }
    }
}

/// Whether the agent takes `_session/steering` (`_meta.steering.supported` in `initialize`).
pub fn steering_supported(init: &InitializeResponse) -> bool {
    init.meta
        .as_ref()
        .and_then(|m| m.get("steering"))
        .and_then(|s| s.get("supported"))
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false)
}

struct Inner {
    conn: ConnectionTo<Agent>,
    /// Cancelled when the connection is gone.
    closed: CancellationToken,
    /// Cancelled to end the connection.
    stop: CancellationToken,
    stderr: StderrLog,
    guard: Mutex<Option<TransportGuard>>,
    request_timeout: Duration,
}

/// A connected, initialized agent. Cheap to clone.
#[derive(Clone)]
pub struct AcpClient {
    inner: std::sync::Arc<Inner>,
}

/// The result of [`connect`].
pub struct Connected {
    pub client: AcpClient,
    pub events: mpsc::Receiver<AcpEvent>,
    pub init: InitializeResponse,
    /// How long `initialize` took (spawn included).
    pub latency: Duration,
}

fn rpc_error(e: agent_client_protocol::Error) -> AcpError {
    if agent_client_protocol::is_incoming_transport_closed(&e) {
        return AcpError::Closed;
    }
    AcpError::Rpc(RpcError {
        code: i64::from(i32::from(e.code)),
        message: e.message,
        data: e.data,
    })
}

/// Opens the transport, starts the connection and runs the `initialize` handshake within
/// `startup_timeout`, offering every client capability.
pub async fn connect(
    spec: &TransportSpec,
    startup_timeout: Duration,
) -> Result<Connected, AcpError> {
    connect_with(spec, startup_timeout, ClientOffer::default()).await
}

/// [`connect`], offering only the client capabilities in `offer`.
pub async fn connect_with(
    spec: &TransportSpec,
    startup_timeout: Duration,
    offer: ClientOffer,
) -> Result<Connected, AcpError> {
    let started = Instant::now();
    let stderr = StderrLog::default();
    let wire = tokio::time::timeout(startup_timeout, transport::open(spec, stderr.clone()))
        .await
        .map_err(|_| AcpError::Timeout(format!("connecting to {}", spec.describe())))??;
    let transport::Wire { tx, rx, guard } = wire;
    let outgoing = futures_util::sink::unfold(tx, |tx, line: String| async move {
        tx.send(line)
            .await
            .map_err(|_| io::Error::new(io::ErrorKind::BrokenPipe, "agent connection closed"))?;
        Ok::<_, io::Error>(tx)
    });
    let stop = CancellationToken::new();
    let closed = CancellationToken::new();
    // The agent's output ending (the process exited, the socket closed) closes the connection:
    // without this, a dead agent would look alive until Oort stopped it.
    let eof = closed.clone();
    let incoming = futures_util::stream::unfold(rx, move |mut rx| {
        let eof = eof.clone();
        async move {
            match rx.recv().await {
                Some(line) => Some((Ok::<_, io::Error>(line), rx)),
                None => {
                    eof.cancel();
                    None
                }
            }
        }
    });

    let (ev_tx, ev_rx) = mpsc::channel(512);
    let (conn_tx, conn_rx) = oneshot::channel::<ConnectionTo<Agent>>();
    let (
        updates,
        permissions,
        elicitations,
        completions,
        term_create,
        term_output,
        term_wait,
        term_kill,
        term_release,
        fs_read,
        fs_write,
    ) = (
        ev_tx.clone(),
        ev_tx.clone(),
        ev_tx.clone(),
        ev_tx.clone(),
        ev_tx.clone(),
        ev_tx.clone(),
        ev_tx.clone(),
        ev_tx.clone(),
        ev_tx.clone(),
        ev_tx.clone(),
        ev_tx,
    );
    let (stop_wait, closed_on_exit) = (stop.clone(), closed.clone());
    tokio::spawn(async move {
        let result = Client
            .v1()
            .name("oort")
            .on_receive_notification(
                async move |n: SessionNotification, _cx| {
                    let _ = updates.send(AcpEvent::Update(n)).await;
                    Ok(())
                },
                agent_client_protocol::on_receive_notification!(),
            )
            .on_receive_request(
                async move |request: RequestPermissionRequest,
                            responder: Responder<RequestPermissionResponse>,
                            _cx| {
                    // A request nobody receives is dropped, which answers `cancelled`.
                    let _ = permissions
                        .send(AcpEvent::Permission(PermissionRequest {
                            request,
                            responder: Some(responder),
                        }))
                        .await;
                    Ok(())
                },
                agent_client_protocol::on_receive_request!(),
            )
            .on_receive_request(
                async move |request: CreateElicitationRequest,
                            responder: Responder<CreateElicitationResponse>,
                            _cx| {
                    let _ = elicitations
                        .send(AcpEvent::Elicitation(ElicitationRequest {
                            request,
                            responder: Some(responder),
                        }))
                        .await;
                    Ok(())
                },
                agent_client_protocol::on_receive_request!(),
            )
            .on_receive_notification(
                async move |n: CompleteElicitationNotification, _cx| {
                    let _ = completions.send(AcpEvent::ElicitationComplete(n)).await;
                    Ok(())
                },
                agent_client_protocol::on_receive_notification!(),
            )
            .on_receive_request(
                async move |request: CreateTerminalRequest,
                            responder: Responder<CreateTerminalResponse>,
                            _cx| {
                    let _ = term_create
                        .send(AcpEvent::TerminalCreate(TerminalCreateRequestHandle {
                            request,
                            responder: Some(responder),
                        }))
                        .await;
                    Ok(())
                },
                agent_client_protocol::on_receive_request!(),
            )
            .on_receive_request(
                async move |request: TerminalOutputRequest,
                            responder: Responder<TerminalOutputResponse>,
                            _cx| {
                    let _ = term_output
                        .send(AcpEvent::TerminalOutput(TerminalOutputRequestHandle {
                            request,
                            responder: Some(responder),
                        }))
                        .await;
                    Ok(())
                },
                agent_client_protocol::on_receive_request!(),
            )
            .on_receive_request(
                async move |request: WaitForTerminalExitRequest,
                            responder: Responder<WaitForTerminalExitResponse>,
                            _cx| {
                    let _ = term_wait
                        .send(AcpEvent::TerminalWaitForExit(
                            TerminalWaitForExitRequestHandle {
                                request,
                                responder: Some(responder),
                            },
                        ))
                        .await;
                    Ok(())
                },
                agent_client_protocol::on_receive_request!(),
            )
            .on_receive_request(
                async move |request: KillTerminalRequest,
                            responder: Responder<KillTerminalResponse>,
                            _cx| {
                    let _ = term_kill
                        .send(AcpEvent::TerminalKill(TerminalKillRequestHandle {
                            request,
                            responder: Some(responder),
                        }))
                        .await;
                    Ok(())
                },
                agent_client_protocol::on_receive_request!(),
            )
            .on_receive_request(
                async move |request: ReleaseTerminalRequest,
                            responder: Responder<ReleaseTerminalResponse>,
                            _cx| {
                    let _ = term_release
                        .send(AcpEvent::TerminalRelease(TerminalReleaseRequestHandle {
                            request,
                            responder: Some(responder),
                        }))
                        .await;
                    Ok(())
                },
                agent_client_protocol::on_receive_request!(),
            )
            .on_receive_request(
                async move |request: ReadTextFileRequest,
                            responder: Responder<ReadTextFileResponse>,
                            _cx| {
                    let _ = fs_read
                        .send(AcpEvent::FsRead(FsReadRequestHandle {
                            request,
                            responder: Some(responder),
                        }))
                        .await;
                    Ok(())
                },
                agent_client_protocol::on_receive_request!(),
            )
            .on_receive_request(
                async move |request: WriteTextFileRequest,
                            responder: Responder<WriteTextFileResponse>,
                            _cx| {
                    let _ = fs_write
                        .send(AcpEvent::FsWrite(FsWriteRequestHandle {
                            request,
                            responder: Some(responder),
                        }))
                        .await;
                    Ok(())
                },
                agent_client_protocol::on_receive_request!(),
            )
            .connect_with(
                Lines::new(outgoing, incoming),
                async move |cx: ConnectionTo<Agent>| {
                    let _ = conn_tx.send(cx);
                    stop_wait.cancelled().await;
                    Ok(())
                },
            )
            .await;
        if let Err(e) = result {
            tracing::debug!(error = %e, "ACP connection ended");
        }
        closed_on_exit.cancel();
    });

    let fail = |e: AcpError, stderr: &StderrLog| with_stderr(stderr, e);
    let conn = match tokio::time::timeout(startup_timeout, conn_rx).await {
        Ok(Ok(c)) => c,
        Ok(Err(_)) => {
            guard.shutdown(Duration::from_secs(1)).await;
            return Err(fail(AcpError::Closed, &stderr));
        }
        Err(_) => {
            stop.cancel();
            guard.shutdown(Duration::from_secs(1)).await;
            return Err(fail(
                AcpError::Timeout("starting the connection".into()),
                &stderr,
            ));
        }
    };
    let client = AcpClient {
        inner: std::sync::Arc::new(Inner {
            conn,
            closed,
            stop,
            stderr,
            guard: Mutex::new(Some(guard)),
            request_timeout: Duration::from_secs(120),
        }),
    };
    let request = InitializeRequest::new(ProtocolVersion::V1)
        .client_capabilities(
            ClientCapabilities::new()
                .terminal(offer.terminal)
                .fs(FileSystemCapabilities::new()
                    .read_text_file(offer.fs)
                    .write_text_file(offer.fs))
                .elicitation(
                    ElicitationCapabilities::new()
                        .form(ElicitationFormCapabilities::new())
                        .url(ElicitationUrlCapabilities::new()),
                )
                .meta(terminal_output_meta()),
        )
        .client_info(
            Implementation::new("oort", env!("CARGO_PKG_VERSION")).title("Oort".to_string()),
        );
    let init = match tokio::time::timeout(
        startup_timeout,
        client.inner.conn.send_request(request).block_task(),
    )
    .await
    {
        Ok(Ok(r)) => r,
        Ok(Err(e)) => {
            let e = client.with_stderr(rpc_error(e));
            client.shutdown().await;
            return Err(e);
        }
        Err(_) => {
            let e = AcpError::Timeout(format!("`initialize` after {startup_timeout:?}"));
            let e = client.with_stderr(e);
            client.shutdown().await;
            return Err(e);
        }
    };
    if init.protocol_version != ProtocolVersion::V0 && init.protocol_version != ProtocolVersion::V1
    {
        client.shutdown().await;
        return Err(AcpError::Protocol(format!(
            "agent speaks ACP protocol version {}, oort supports {}",
            init.protocol_version,
            ProtocolVersion::V1
        )));
    }
    Ok(Connected {
        client,
        events: ev_rx,
        init,
        latency: started.elapsed(),
    })
}

fn with_stderr(stderr: &StderrLog, e: AcpError) -> AcpError {
    let tail = stderr.tail(8);
    if tail.is_empty() {
        e
    } else {
        AcpError::Agent {
            message: e.to_string(),
            stderr: tail.join("\n"),
        }
    }
}

impl AcpClient {
    fn with_stderr(&self, e: AcpError) -> AcpError {
        with_stderr(&self.inner.stderr, e)
    }

    /// Runs a request, failing when the connection goes away first.
    async fn call<T>(
        &self,
        what: &str,
        timeout: Option<Duration>,
        request: impl Future<Output = Result<T, agent_client_protocol::Error>>,
    ) -> Result<T, AcpError> {
        if self.inner.closed.is_cancelled() {
            return Err(self.with_stderr(AcpError::Closed));
        }
        let answered = async {
            tokio::select! {
                r = request => r.map_err(rpc_error),
                _ = self.inner.closed.cancelled() => Err(AcpError::Closed),
            }
        };
        let result = match timeout {
            Some(t) => tokio::time::timeout(t, answered)
                .await
                .map_err(|_| AcpError::Timeout(format!("`{what}`")))?,
            None => answered.await,
        };
        result.map_err(|e| match e {
            AcpError::Closed => self.with_stderr(e),
            other => other,
        })
    }

    pub async fn new_session(
        &self,
        cwd: &str,
        mcp_servers: Vec<McpServer>,
    ) -> Result<NewSessionResponse, AcpError> {
        let request = NewSessionRequest::new(cwd).mcp_servers(mcp_servers);
        self.call(
            "session/new",
            Some(self.inner.request_timeout),
            self.inner.conn.send_request(request).block_task(),
        )
        .await
    }

    /// `authenticate` with one of the methods the agent advertised in `initialize`. Agents
    /// may open a browser or a device flow of their own; the call waits up to 5 minutes.
    pub async fn authenticate(&self, method_id: &str) -> Result<(), AcpError> {
        let request = AuthenticateRequest::new(method_id.to_string());
        self.call(
            "authenticate",
            Some(Duration::from_secs(300)),
            self.inner.conn.send_request(request).block_task(),
        )
        .await?;
        Ok(())
    }

    /// `logout`: ends the agent's authenticated session.
    pub async fn logout(&self) -> Result<(), AcpError> {
        self.call(
            "logout",
            Some(self.inner.request_timeout),
            self.inner
                .conn
                .send_request(LogoutRequest::new())
                .block_task(),
        )
        .await?;
        Ok(())
    }

    /// `session/list`: one page of the agent's sessions, optionally only those in `cwd`.
    pub async fn list_sessions(
        &self,
        cwd: Option<&str>,
        cursor: Option<String>,
    ) -> Result<ListSessionsResponse, AcpError> {
        let request = ListSessionsRequest::new()
            .cwd(cwd.map(std::path::PathBuf::from))
            .cursor(cursor);
        self.call(
            "session/list",
            Some(self.inner.request_timeout),
            self.inner.conn.send_request(request).block_task(),
        )
        .await
    }

    /// `session/fork`: a new agent session that starts from `session_id`'s history.
    pub async fn fork_session(
        &self,
        session_id: &str,
        cwd: &str,
        mcp_servers: Vec<McpServer>,
    ) -> Result<ForkSessionResponse, AcpError> {
        let request =
            ForkSessionRequest::new(SessionId::new(session_id), cwd).mcp_servers(mcp_servers);
        self.call(
            "session/fork",
            Some(self.inner.request_timeout),
            self.inner.conn.send_request(request).block_task(),
        )
        .await
    }

    pub async fn load_session(
        &self,
        session_id: &str,
        cwd: &str,
        mcp_servers: Vec<McpServer>,
    ) -> Result<LoadSessionResponse, AcpError> {
        let request =
            LoadSessionRequest::new(SessionId::new(session_id), cwd).mcp_servers(mcp_servers);
        self.call(
            "session/load",
            Some(self.inner.request_timeout),
            self.inner.conn.send_request(request).block_task(),
        )
        .await
    }

    /// `session/resume`: reattaches to a session without replaying its history.
    pub async fn resume_session(
        &self,
        session_id: &str,
        cwd: &str,
        mcp_servers: Vec<McpServer>,
    ) -> Result<ResumeSessionResponse, AcpError> {
        let request =
            ResumeSessionRequest::new(SessionId::new(session_id), cwd).mcp_servers(mcp_servers);
        self.call(
            "session/resume",
            Some(self.inner.request_timeout),
            self.inner.conn.send_request(request).block_task(),
        )
        .await
    }

    /// `session/close`: lets the agent free the session's resources. Bounded by `timeout`, as
    /// it runs right before the connection is shut down.
    pub async fn close_session(&self, session_id: &str, timeout: Duration) -> Result<(), AcpError> {
        let request = CloseSessionRequest::new(SessionId::new(session_id));
        self.call(
            "session/close",
            Some(timeout),
            self.inner.conn.send_request(request).block_task(),
        )
        .await?;
        Ok(())
    }

    /// Runs one prompt turn; `session/update`s arrive on the event channel meanwhile. A turn has
    /// no timeout (agents may work for a long time); cancel it with [`Self::cancel`].
    pub async fn prompt(
        &self,
        session_id: &str,
        prompt: Vec<ContentBlock>,
    ) -> Result<PromptResponse, AcpError> {
        let request = PromptRequest::new(SessionId::new(session_id), prompt);
        self.call(
            "session/prompt",
            None,
            self.inner.conn.send_request(request).block_task(),
        )
        .await
    }

    /// `_session/steering`: adds input to the running turn. With `idleBehavior:
    /// promptRequired` the agent never starts a turn of its own for it: when nothing can take the
    /// input, it answers [`SteerOutcome::PromptRequired`] and the caller prompts later.
    pub async fn steer(
        &self,
        session_id: &str,
        prompt: Vec<ContentBlock>,
    ) -> Result<SteerOutcome, AcpError> {
        let request = UntypedMessage::new(
            "_session/steering",
            serde_json::json!({
                "sessionId": session_id,
                "prompt": prompt,
                "_meta": { "steering": { "idleBehavior": "promptRequired" } },
            }),
        )
        .map_err(rpc_error)?;
        let response = self
            .call(
                "_session/steering",
                Some(Duration::from_secs(30)),
                self.inner.conn.send_request(request).block_task(),
            )
            .await?;
        Ok(SteerOutcome::from_response(&response))
    }

    pub async fn cancel(&self, session_id: &str) -> Result<(), AcpError> {
        self.inner
            .conn
            .send_notification(CancelNotification::new(SessionId::new(session_id)))
            .map_err(rpc_error)
    }

    pub async fn set_mode(&self, session_id: &str, mode_id: &str) -> Result<(), AcpError> {
        let request = SetSessionModeRequest::new(SessionId::new(session_id), mode_id.to_string());
        self.call(
            "session/set_mode",
            Some(self.inner.request_timeout),
            self.inner.conn.send_request(request).block_task(),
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
        let request = SetSessionConfigOptionRequest::new(
            SessionId::new(session_id),
            config_id.to_string(),
            value.to_wire(),
        );
        let r = self
            .call(
                "session/set_config_option",
                Some(self.inner.request_timeout),
                self.inner.conn.send_request(request).block_task(),
            )
            .await?;
        Ok(config_view(&r.config_options))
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
        self.inner.stop.cancel();
        if let Some(guard) = self.inner.guard.lock().await.take() {
            guard.shutdown(Duration::from_secs(3)).await;
        }
        self.inner.closed.cancel();
    }
}

/// `_meta` on the client capabilities: Oort consumes agent-owned terminal output streamed in
/// `tool_call_update._meta` (`terminal_output` / `terminal_output_delta`, the Zed and AIR
/// conventions used by codex-acp).
fn terminal_output_meta() -> crate::protocol::Meta {
    let mut m = crate::protocol::Meta::new();
    m.insert("terminal_output".into(), serde_json::Value::Bool(true));
    m.insert(
        "terminal_output_delta".into(),
        serde_json::Value::Bool(true),
    );
    m
}

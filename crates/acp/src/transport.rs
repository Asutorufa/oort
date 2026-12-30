//! Transports: each one turns a connection into a pair of channels carrying one JSON-RPC
//! message per item.
//!
//! - [`TransportSpec::Process`]: a local child process speaking newline-delimited JSON over
//!   stdio. A remote agent over SSH is the same thing with `ssh … -- host <command>` as the
//!   process (the host side builds those arguments).
//! - [`TransportSpec::Node`]: the same on a reverse-connected remote node (`oort-node`).
//! - [`TransportSpec::WebSocket`]: one JSON-RPC message per text frame.
//! - [`TransportSpec::Http`]: Streamable HTTP in the style of MCP: every client message is
//!   POSTed, and the response (JSON or an SSE stream) carries the agent's messages, including
//!   its requests while a prompt runs.

use std::collections::{BTreeMap, VecDeque};
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use oort_node_proto::client::{StdioSpec, StreamHandle};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::process::{Child, Command};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

use crate::AcpError;

/// How to reach an agent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TransportSpec {
    Process(ProcessSpec),
    Node(StdioSpec),
    WebSocket(RemoteSpec),
    Http(RemoteSpec),
}

impl TransportSpec {
    /// A short label for logs and diagnostics.
    pub fn describe(&self) -> String {
        match self {
            Self::Process(p) => {
                let mut s = p.command.clone();
                for a in &p.args {
                    s.push(' ');
                    s.push_str(a);
                }
                s
            }
            Self::Node(p) => {
                format!("{} {} on {}", p.command, p.args.join(" "), p.node.name())
            }
            Self::WebSocket(r) | Self::Http(r) => r.url.clone(),
        }
    }
}

/// A child process speaking ACP over stdio.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProcessSpec {
    pub command: String,
    pub args: Vec<String>,
    /// Set in the child (after `env_remove`), already interpolated.
    pub env: BTreeMap<String, String>,
    /// Start from the host environment (`PATH`, `HOME`, …) instead of an empty one.
    pub inherit_env: bool,
    pub env_remove: Vec<String>,
    pub cwd: Option<PathBuf>,
}

/// A remote ACP server.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RemoteSpec {
    pub url: String,
    pub headers: BTreeMap<String, String>,
    pub tls_insecure_skip_verify: bool,
}

/// The last lines a process wrote to stderr (for diagnostics when it fails).
#[derive(Debug, Clone, Default)]
pub struct StderrLog(Arc<Mutex<VecDeque<String>>>);

impl StderrLog {
    const MAX_LINES: usize = 200;

    pub fn push(&self, line: String) {
        let mut q = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if q.len() == Self::MAX_LINES {
            q.pop_front();
        }
        q.push_back(line);
    }

    pub fn tail(&self, n: usize) -> Vec<String> {
        let q = self.0.lock().unwrap_or_else(|e| e.into_inner());
        q.iter().skip(q.len().saturating_sub(n)).cloned().collect()
    }
}

/// An open transport: `tx` sends a message, `rx` yields the agent's messages and ends when the
/// connection is gone.
pub struct Wire {
    pub tx: mpsc::Sender<String>,
    pub rx: mpsc::Receiver<String>,
    pub guard: TransportGuard,
}

/// Owns what keeps the transport alive. Dropping it kills a child process.
pub struct TransportGuard {
    child: Option<Child>,
    /// A process on a remote node.
    stream: Option<StreamHandle>,
    tasks: Vec<JoinHandle<()>>,
}

impl TransportGuard {
    /// Ends the connection: a child gets `SIGTERM` (its whole process group), then `SIGKILL`
    /// after `grace`.
    pub async fn shutdown(mut self, grace: Duration) {
        if let Some(mut child) = self.child.take() {
            #[cfg(unix)]
            if let Some(pid) = child.id() {
                // SAFETY: plain syscall; the process group is the child's own (see `spawn`).
                unsafe {
                    libc::kill(-(pid as i32), libc::SIGTERM);
                }
            }
            #[cfg(not(unix))]
            let _ = child.start_kill();
            if tokio::time::timeout(grace, child.wait()).await.is_err() {
                #[cfg(unix)]
                if let Some(pid) = child.id() {
                    // SAFETY: as above.
                    unsafe {
                        libc::kill(-(pid as i32), libc::SIGKILL);
                    }
                }
                let _ = child.kill().await;
            }
        }
        if let Some(stream) = self.stream.take() {
            stream.stop(grace).await;
        }
        for t in self.tasks.drain(..) {
            t.abort();
        }
    }
}

impl Drop for TransportGuard {
    fn drop(&mut self) {
        #[cfg(unix)]
        if let Some(pid) = self.child.as_ref().and_then(Child::id) {
            // SAFETY: plain syscall on the child's own process group.
            unsafe {
                libc::kill(-(pid as i32), libc::SIGKILL);
            }
        }
        for t in &self.tasks {
            t.abort();
        }
    }
}

const CHANNEL: usize = 256;

pub async fn open(spec: &TransportSpec, stderr: StderrLog) -> Result<Wire, AcpError> {
    match spec {
        TransportSpec::Process(p) => spawn(p, stderr),
        TransportSpec::Node(p) => on_node(p, stderr).await,
        TransportSpec::WebSocket(r) => websocket(r).await,
        TransportSpec::Http(r) => http(r),
    }
}

fn spawn(spec: &ProcessSpec, stderr: StderrLog) -> Result<Wire, AcpError> {
    if spec.command.trim().is_empty() {
        return Err(AcpError::Transport("command must not be empty".into()));
    }
    let mut cmd = Command::new(&spec.command);
    cmd.args(&spec.args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    if !spec.inherit_env {
        cmd.env_clear();
    }
    for k in &spec.env_remove {
        cmd.env_remove(k);
    }
    cmd.envs(&spec.env);
    if let Some(dir) = &spec.cwd {
        cmd.current_dir(dir);
    }
    // Its own process group, so that shutdown reaches wrappers' children too (`npx …`).
    #[cfg(unix)]
    cmd.process_group(0);
    let mut child = cmd
        .spawn()
        .map_err(|e| AcpError::Transport(format!("cannot start `{}`: {e}", spec.command)))?;
    let stdin = child.stdin.take().expect("piped");
    let stdout = child.stdout.take().expect("piped");
    let err = child.stderr.take().expect("piped");

    let (tx, rx, tasks) = pump(&spec.command, stdin, stdout, err, stderr);
    Ok(Wire {
        tx,
        rx,
        guard: TransportGuard {
            child: Some(child),
            stream: None,
            tasks,
        },
    })
}

async fn on_node(spec: &StdioSpec, stderr: StderrLog) -> Result<Wire, AcpError> {
    if spec.command.trim().is_empty() {
        return Err(AcpError::Transport("command must not be empty".into()));
    }
    let mut stream = spec
        .spawn()
        .await
        .map_err(|e| AcpError::Transport(e.message))?;
    let (stdin, stdout, err) = (
        stream.take_stdin().into_async_write(),
        stream.take_stdout(),
        stream.take_stderr(),
    );
    let (tx, rx, tasks) = pump(&spec.command, stdin, stdout, err, stderr);
    Ok(Wire {
        tx,
        rx,
        guard: TransportGuard {
            child: None,
            stream: Some(stream),
            tasks,
        },
    })
}

type Pumped = (
    mpsc::Sender<String>,
    mpsc::Receiver<String>,
    Vec<JoinHandle<()>>,
);

/// Turns a process' stdio into messages, one per line.
fn pump(
    command: &str,
    mut stdin: impl AsyncWrite + Send + Unpin + 'static,
    stdout: impl AsyncRead + Send + Unpin + 'static,
    err: impl AsyncRead + Send + Unpin + 'static,
    stderr: StderrLog,
) -> Pumped {
    let (out_tx, mut out_rx) = mpsc::channel::<String>(CHANNEL);
    let (in_tx, in_rx) = mpsc::channel::<String>(CHANNEL);
    let writer = tokio::spawn(async move {
        while let Some(msg) = out_rx.recv().await {
            let mut line = msg.into_bytes();
            line.push(b'\n');
            if stdin.write_all(&line).await.is_err() || stdin.flush().await.is_err() {
                break;
            }
        }
    });
    let reader = tokio::spawn(async move {
        let mut lines = BufReader::new(stdout).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            if line.trim().is_empty() {
                continue;
            }
            if in_tx.send(line).await.is_err() {
                break;
            }
        }
    });
    let command = command.to_string();
    let errs = tokio::spawn(async move {
        let mut lines = BufReader::new(err).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            tracing::debug!(agent = %command, "stderr: {line}");
            stderr.push(line);
        }
    });
    (out_tx, in_rx, vec![writer, reader, errs])
}

/// A rustls configuration with the platform's roots, or one that accepts any certificate.
fn tls_config(insecure: bool) -> Result<rustls::ClientConfig, AcpError> {
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let builder = rustls::ClientConfig::builder_with_provider(provider.clone())
        .with_safe_default_protocol_versions()
        .map_err(|e| AcpError::Transport(e.to_string()))?;
    if insecure {
        return Ok(builder
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(AnyCert(provider)))
            .with_no_client_auth());
    }
    let mut roots = rustls::RootCertStore::empty();
    for cert in rustls_native_certs::load_native_certs().certs {
        let _ = roots.add(cert);
    }
    Ok(builder.with_root_certificates(roots).with_no_client_auth())
}

/// `tls_insecure_skip_verify`: for self-signed servers on a LAN, opted into per agent.
#[derive(Debug)]
struct AnyCert(Arc<rustls::crypto::CryptoProvider>);

impl rustls::client::danger::ServerCertVerifier for AnyCert {
    fn verify_server_cert(
        &self,
        _end_entity: &rustls::pki_types::CertificateDer<'_>,
        _intermediates: &[rustls::pki_types::CertificateDer<'_>],
        _server_name: &rustls::pki_types::ServerName<'_>,
        _ocsp_response: &[u8],
        _now: rustls::pki_types::UnixTime,
    ) -> Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
        Ok(rustls::client::danger::ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &rustls::pki_types::CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(
            message,
            cert,
            dss,
            &self.0.signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &rustls::pki_types::CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(
            message,
            cert,
            dss,
            &self.0.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        self.0.signature_verification_algorithms.supported_schemes()
    }
}

async fn websocket(spec: &RemoteSpec) -> Result<Wire, AcpError> {
    use tokio_tungstenite::tungstenite::Message;
    use tokio_tungstenite::tungstenite::client::IntoClientRequest;
    use tokio_tungstenite::tungstenite::http::{HeaderName, HeaderValue};

    let mut req = spec
        .url
        .as_str()
        .into_client_request()
        .map_err(|e| AcpError::Transport(format!("invalid url: {e}")))?;
    for (k, v) in &spec.headers {
        let name = HeaderName::from_bytes(k.as_bytes())
            .map_err(|e| AcpError::Transport(format!("header `{k}`: {e}")))?;
        let value = HeaderValue::from_str(v)
            .map_err(|e| AcpError::Transport(format!("header `{k}`: {e}")))?;
        req.headers_mut().insert(name, value);
    }
    let connector =
        tokio_tungstenite::Connector::Rustls(Arc::new(tls_config(spec.tls_insecure_skip_verify)?));
    let (ws, _) =
        tokio_tungstenite::connect_async_tls_with_config(req, None, false, Some(connector))
            .await
            .map_err(|e| AcpError::Transport(format!("cannot connect to {}: {e}", spec.url)))?;
    let (mut sink, mut stream) = ws.split();
    let (out_tx, mut out_rx) = mpsc::channel::<String>(CHANNEL);
    let (in_tx, in_rx) = mpsc::channel::<String>(CHANNEL);
    let writer = tokio::spawn(async move {
        while let Some(msg) = out_rx.recv().await {
            if sink.send(Message::text(msg)).await.is_err() {
                break;
            }
        }
        let _ = sink.close().await;
    });
    let reader = tokio::spawn(async move {
        while let Some(Ok(frame)) = stream.next().await {
            let text = match frame {
                Message::Text(t) => t.to_string(),
                Message::Binary(b) => String::from_utf8_lossy(&b).into_owned(),
                Message::Close(_) => break,
                _ => continue,
            };
            for line in text.lines().filter(|l| !l.trim().is_empty()) {
                if in_tx.send(line.to_string()).await.is_err() {
                    return;
                }
            }
        }
    });
    Ok(Wire {
        tx: out_tx,
        rx: in_rx,
        guard: TransportGuard {
            child: None,
            stream: None,
            tasks: vec![writer, reader],
        },
    })
}

fn http(spec: &RemoteSpec) -> Result<Wire, AcpError> {
    let client = reqwest::Client::builder()
        .use_preconfigured_tls(tls_config(spec.tls_insecure_skip_verify)?)
        .connect_timeout(Duration::from_secs(15))
        .build()
        .map_err(|e| AcpError::Transport(e.to_string()))?;
    let url = reqwest::Url::parse(&spec.url)
        .map_err(|e| AcpError::Transport(format!("invalid url: {e}")))?;
    let headers = spec.headers.clone();
    let (out_tx, mut out_rx) = mpsc::channel::<String>(CHANNEL);
    let (in_tx, in_rx) = mpsc::channel::<String>(CHANNEL);
    let session: Arc<Mutex<Option<String>>> = Arc::default();
    let writer = tokio::spawn(async move {
        while let Some(msg) = out_rx.recv().await {
            let mut req = client
                .post(url.clone())
                .header("content-type", "application/json")
                .header("accept", "application/json, text/event-stream")
                .body(msg);
            for (k, v) in &headers {
                req = req.header(k.as_str(), v.as_str());
            }
            if let Some(id) = session.lock().unwrap_or_else(|e| e.into_inner()).clone() {
                req = req.header("acp-session-id", id);
            }
            let resp = match req.send().await {
                Ok(r) => r,
                Err(e) => {
                    tracing::warn!("ACP HTTP request failed: {e}");
                    break;
                }
            };
            if let Some(id) = resp
                .headers()
                .get("acp-session-id")
                .or_else(|| resp.headers().get("mcp-session-id"))
                .and_then(|v| v.to_str().ok())
            {
                *session.lock().unwrap_or_else(|e| e.into_inner()) = Some(id.to_string());
            }
            if !resp.status().is_success() {
                tracing::warn!("ACP HTTP server answered {}", resp.status());
                if resp.status().is_server_error() || resp.status().as_u16() == 404 {
                    break;
                }
                continue;
            }
            let sse = resp
                .headers()
                .get("content-type")
                .and_then(|v| v.to_str().ok())
                .is_some_and(|c| c.starts_with("text/event-stream"));
            // Responses stream concurrently: a long prompt must not hold back `session/cancel`
            // or the answer to a permission request.
            let tx = in_tx.clone();
            tokio::spawn(async move {
                if sse {
                    read_sse(resp, tx).await;
                } else if let Ok(body) = resp.text().await {
                    push_json(&body, &tx).await;
                }
            });
        }
    });
    Ok(Wire {
        tx: out_tx,
        rx: in_rx,
        guard: TransportGuard {
            child: None,
            stream: None,
            tasks: vec![writer],
        },
    })
}

/// Sends a JSON body (one message or a batch) as separate messages.
async fn push_json(body: &str, tx: &mpsc::Sender<String>) {
    let body = body.trim();
    if body.is_empty() {
        return;
    }
    match serde_json::from_str::<serde_json::Value>(body) {
        Ok(serde_json::Value::Array(items)) => {
            for item in items {
                let _ = tx.send(item.to_string()).await;
            }
        }
        Ok(v) => {
            let _ = tx.send(v.to_string()).await;
        }
        Err(e) => tracing::warn!("ACP HTTP server sent invalid JSON: {e}"),
    }
}

async fn read_sse(resp: reqwest::Response, tx: mpsc::Sender<String>) {
    let mut stream = resp.bytes_stream();
    let mut buf = String::new();
    let mut data = String::new();
    while let Some(Ok(chunk)) = stream.next().await {
        buf.push_str(&String::from_utf8_lossy(&chunk));
        while let Some(pos) = buf.find('\n') {
            let line = buf[..pos].trim_end_matches('\r').to_string();
            buf.drain(..=pos);
            if line.is_empty() {
                if !data.is_empty() {
                    push_json(&std::mem::take(&mut data), &tx).await;
                }
            } else if let Some(d) = line.strip_prefix("data:") {
                if !data.is_empty() {
                    data.push('\n');
                }
                data.push_str(d.strip_prefix(' ').unwrap_or(d));
            }
        }
    }
    if !data.is_empty() {
        push_json(&data, &tx).await;
    }
}

//! stdio transport: a local MCP server subprocess speaking newline-delimited JSON-RPC.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, Command};
use tokio::sync::{Mutex, oneshot};
use tokio::task::JoinHandle;

use super::{HandlerSlot, McpTransport, ServerHandler, TransportError};
use crate::protocol::{self, Incoming, RpcError};

/// How to launch a stdio MCP server.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct StdioServerConfig {
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    #[serde(default)]
    pub cwd: Option<PathBuf>,
}

const STDERR_TAIL_LINES: usize = 3;

type Pending = Arc<Mutex<BTreeMap<u64, oneshot::Sender<Result<Value, RpcError>>>>>;

/// Owns the child process. On Unix the server runs in its own process group, so closing or
/// dropping the transport also ends what it started (`npx` → `node` → `chrome` and its tabs),
/// not just the direct child (`kill_on_drop`).
pub struct StdioTransport {
    name: String,
    stdin: Arc<Mutex<Option<ChildStdin>>>,
    pending: Pending,
    handler: HandlerSlot,
    /// The last lines the server wrote to stderr: why it exited, in its own words.
    stderr_tail: Arc<std::sync::Mutex<std::collections::VecDeque<String>>>,
    child: Mutex<Option<Child>>,
    /// The process group the server leads (Unix).
    pgid: Option<i32>,
    /// How long `close` waits for a clean exit after closing stdin.
    close_grace: Duration,
    /// Private temp directory (`TMPDIR`) owned by this subprocess, removed on drop.
    temp_dir: Option<PathBuf>,
    tasks: Vec<JoinHandle<()>>,
}

/// Creates a private `0700` temp directory for a stdio MCP server unless the user already
/// configured `TMPDIR` (or `TEMP`/`TMP` on Windows).
fn create_private_temp_dir(cfg: &StdioServerConfig) -> Option<PathBuf> {
    if cfg.env.contains_key("TMPDIR") {
        return None;
    }
    #[cfg(windows)]
    if cfg.env.contains_key("TEMP") || cfg.env.contains_key("TMP") {
        return None;
    }
    let mut rnd = [0u8; 6];
    getrandom::fill(&mut rnd).ok()?;
    let mut hex = String::with_capacity(12);
    for b in rnd {
        use std::fmt::Write;
        let _ = write!(&mut hex, "{b:02x}");
    }
    let path = std::env::temp_dir().join(format!("oort-mcp-{hex}"));
    let mut builder = std::fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    if let Err(e) = builder.create(&path) {
        tracing::warn!(error = %e, "could not create private temp dir for stdio MCP server");
        return None;
    }
    Some(path.canonicalize().unwrap_or(path))
}

/// Removes a pending entry when the request future is dropped (timeout / cancel).
struct PendingGuard {
    pending: Pending,
    id: u64,
}

impl Drop for PendingGuard {
    fn drop(&mut self) {
        let (pending, id) = (self.pending.clone(), self.id);
        if let Ok(mut map) = pending.try_lock() {
            map.remove(&id);
        } else {
            tokio::spawn(async move {
                pending.lock().await.remove(&id);
            });
        }
    }
}

impl StdioTransport {
    /// Spawns the server. `name` is used for logs.
    pub fn spawn(name: impl Into<String>, cfg: &StdioServerConfig) -> Result<Self, TransportError> {
        let name = name.into();
        let temp_dir = create_private_temp_dir(cfg);
        let mut cmd = Command::new(&cfg.command);
        cmd.args(&cfg.args)
            .envs(&cfg.env)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        if let Some(dir) = &temp_dir {
            cmd.env("TMPDIR", dir);
            #[cfg(windows)]
            {
                cmd.env("TEMP", dir);
                cmd.env("TMP", dir);
            }
        }
        #[cfg(unix)]
        cmd.process_group(0);
        if let Some(dir) = &cfg.cwd {
            cmd.current_dir(dir);
        }
        let mut child = match cmd.spawn() {
            Ok(child) => child,
            Err(e) => {
                if let Some(dir) = &temp_dir {
                    let _ = std::fs::remove_dir_all(dir);
                }
                return Err(TransportError::Io(format!("spawn `{}`: {e}", cfg.command)));
            }
        };
        let stdin = Arc::new(Mutex::new(child.stdin.take()));
        let stdout = child.stdout.take().expect("piped stdout");
        let stderr = child.stderr.take().expect("piped stderr");
        let pending: Pending = Arc::default();
        let handler = HandlerSlot::default();

        let reader = tokio::spawn(read_loop(
            name.clone(),
            stdout,
            pending.clone(),
            stdin.clone(),
            handler.clone(),
        ));
        let log_name = name.clone();
        let stderr_tail: Arc<std::sync::Mutex<std::collections::VecDeque<String>>> = Arc::default();
        let tail = stderr_tail.clone();
        let stderr_task = tokio::spawn(async move {
            let mut lines = BufReader::new(stderr).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                tracing::debug!(server = %log_name, "stderr: {line}");
                if line.trim().is_empty() {
                    continue;
                }
                let mut tail = tail.lock().unwrap_or_else(|e| e.into_inner());
                if tail.len() == STDERR_TAIL_LINES {
                    tail.pop_front();
                }
                tail.push_back(line.chars().take(300).collect());
            }
        });
        Ok(Self {
            name,
            stdin,
            pending,
            handler,
            stderr_tail,
            pgid: if cfg!(unix) {
                child.id().and_then(|id| i32::try_from(id).ok())
            } else {
                None
            },
            close_grace: CLOSE_GRACE,
            temp_dir,
            child: Mutex::new(Some(child)),
            tasks: vec![reader, stderr_task],
        })
    }

    /// `server exited`, with what it last wrote to stderr.
    fn exited(&self) -> TransportError {
        let tail = self.stderr_tail.lock().unwrap_or_else(|e| e.into_inner());
        let mut msg = format!("server `{}` exited", self.name);
        if !tail.is_empty() {
            msg.push_str(": ");
            msg.push_str(&tail.iter().cloned().collect::<Vec<_>>().join(" | "));
        }
        TransportError::Disconnected(msg)
    }

    async fn write(&self, msg: &Value) -> Result<(), TransportError> {
        write_line(&self.stdin, msg).await
    }
}

async fn write_line(stdin: &Mutex<Option<ChildStdin>>, msg: &Value) -> Result<(), TransportError> {
    let mut guard = stdin.lock().await;
    let pipe = guard
        .as_mut()
        .ok_or_else(|| TransportError::Disconnected("stdin closed".into()))?;
    let mut line = serde_json::to_vec(msg).map_err(|e| TransportError::Protocol(e.to_string()))?;
    line.push(b'\n');
    pipe.write_all(&line)
        .await
        .map_err(|e| TransportError::Disconnected(format!("write failed: {e}")))?;
    pipe.flush()
        .await
        .map_err(|e| TransportError::Disconnected(format!("flush failed: {e}")))
}

async fn read_loop(
    name: String,
    stdout: tokio::process::ChildStdout,
    pending: Pending,
    stdin: Arc<Mutex<Option<ChildStdin>>>,
    handler: HandlerSlot,
) {
    let mut lines = BufReader::new(stdout).lines();
    loop {
        let line = match lines.next_line().await {
            Ok(Some(l)) => l,
            Ok(None) => break,
            Err(e) => {
                tracing::error!(server = %name, error = %e, "stdout read failed");
                break;
            }
        };
        if line.trim().is_empty() {
            continue;
        }
        let Ok(value) = serde_json::from_str::<Value>(&line) else {
            tracing::warn!(server = %name, "ignoring non-JSON line from server: {line}");
            continue;
        };
        match Incoming::parse(&value) {
            Some(Incoming::Response { id, result }) => {
                if let Some(tx) = pending.lock().await.remove(&id) {
                    let _ = tx.send(result);
                }
            }
            Some(Incoming::Request { id, method, params }) => {
                // Answered off the reader: a question to the user can take minutes.
                let (handler, stdin, name) = (handler.clone(), stdin.clone(), name.clone());
                tokio::spawn(async move {
                    let reply = handler.answer(None, &id, &method, params).await;
                    if let Err(e) = write_line(&stdin, &reply).await {
                        tracing::warn!(server = %name, error = %e, "failed to answer server request");
                    }
                });
            }
            Some(Incoming::Notification { method, params }) => {
                tracing::debug!(server = %name, %method, "server notification");
                handler.notify(&method, params);
            }
            None => tracing::warn!(server = %name, "ignoring malformed JSON-RPC message"),
        }
    }
    // EOF: fail every waiter (dropping the senders) so no request hangs forever.
    pending.lock().await.clear();
    tracing::info!(server = %name, "server stdout closed");
}

#[async_trait]
impl McpTransport for StdioTransport {
    async fn request(
        &self,
        id: u64,
        method: &str,
        params: Option<Value>,
    ) -> Result<Result<Value, RpcError>, TransportError> {
        let (tx, rx) = oneshot::channel();
        self.pending.lock().await.insert(id, tx);
        let _guard = PendingGuard {
            pending: self.pending.clone(),
            id,
        };
        self.write(&protocol::request(id, method, params)).await?;
        match rx.await {
            Ok(r) => Ok(r),
            Err(_) => {
                // The stderr reader may still be draining the last lines.
                tokio::time::sleep(Duration::from_millis(50)).await;
                Err(self.exited())
            }
        }
    }

    async fn notify(&self, method: &str, params: Option<Value>) -> Result<(), TransportError> {
        self.write(&protocol::notification(method, params)).await
    }

    fn set_handler(&self, handler: Arc<dyn ServerHandler>) {
        self.handler.set(handler);
    }

    fn temp_dir(&self) -> Option<&std::path::Path> {
        self.temp_dir.as_deref()
    }

    /// Closes stdin (the MCP shutdown signal) and waits [`CLOSE_GRACE`] for a clean exit (a
    /// browser closing its profile); then `SIGTERM`s the whole process group, and `SIGKILL`s
    /// whatever is left of it [`TERM_GRACE`] later.
    async fn close(&self) {
        self.stdin.lock().await.take();
        if let Some(mut child) = self.child.lock().await.take() {
            let exited = tokio::time::timeout(self.close_grace, child.wait())
                .await
                .is_ok();
            if !exited {
                tracing::warn!(server = %self.name, "server did not exit; terminating it");
            }
            // Even after a clean exit, what it started may still run.
            if !self.end_group().await && !exited {
                let _ = child.kill().await;
            }
            let _ = tokio::time::timeout(TERM_GRACE, child.wait()).await;
        }
        for t in &self.tasks {
            t.abort();
        }
    }
}

const CLOSE_GRACE: Duration = Duration::from_secs(3);
const TERM_GRACE: Duration = Duration::from_millis(800);

impl StdioTransport {
    /// `SIGTERM`, then `SIGKILL`, to the server's process group; `false` without one.
    async fn end_group(&self) -> bool {
        #[cfg(unix)]
        if let Some(pgid) = self.pgid {
            if !group::signal(pgid, libc::SIGTERM) {
                return true; // already gone
            }
            let deadline = tokio::time::Instant::now() + TERM_GRACE;
            while tokio::time::Instant::now() < deadline {
                tokio::time::sleep(Duration::from_millis(50)).await;
                if !group::signal(pgid, 0) {
                    return true;
                }
            }
            tracing::warn!(server = %self.name, "process group outlived SIGTERM; killing it");
            group::signal(pgid, libc::SIGKILL);
            return true;
        }
        false
    }
}

#[cfg(unix)]
mod group {
    /// Sends `sig` to process group `pgid` (`0` only checks that a member is left).
    pub(super) fn signal(pgid: i32, sig: i32) -> bool {
        // SAFETY: kill(2) with a negative pid only signals that process group.
        unsafe { libc::kill(-pgid, sig) == 0 }
    }
}

impl Drop for StdioTransport {
    fn drop(&mut self) {
        for t in &self.tasks {
            t.abort();
        }
        // Dropped without `close`: nothing waits, so end the whole group at once.
        #[cfg(unix)]
        if let Some(pgid) = self.pgid {
            let unreaped = match self.child.try_lock() {
                Ok(child) => child.is_some(),
                Err(_) => true,
            };
            if unreaped {
                group::signal(pgid, libc::SIGKILL);
            }
        }
        if let Some(dir) = &self.temp_dir {
            let _ = std::fs::remove_dir_all(dir);
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_crashed_server_says_why() {
        let cfg = StdioServerConfig {
            command: "sh".into(),
            args: vec![
                "-c".into(),
                "echo 'npm ERR! 404 Not Found - chrome-devtools-mcp' >&2; read x; exit 1".into(),
            ],
            ..Default::default()
        };
        let t = StdioTransport::spawn("browser", &cfg).unwrap();
        let err = t
            .request(1, "initialize", None)
            .await
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("exited") && err.contains("npm ERR! 404"),
            "{err}"
        );
    }

    async fn pid_from_stderr(t: &StdioTransport) -> i32 {
        for _ in 0..100 {
            if let Some(line) = t.stderr_tail.lock().unwrap().back() {
                return line.trim().parse().unwrap();
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("no pid on stderr");
    }

    /// Gone, or a zombie waiting for init to reap it.
    async fn ended(pid: i32) -> bool {
        for _ in 0..100 {
            let state = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok();
            let zombie = state.as_deref().is_some_and(|s| {
                s.rsplit(')')
                    .next()
                    .is_some_and(|rest| rest.trim_start().starts_with('Z'))
            });
            // SAFETY: signal 0 only checks that the process exists.
            if zombie || unsafe { libc::kill(pid, 0) } != 0 {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        false
    }

    fn spawn_with_grandchild() -> StdioTransport {
        let cfg = StdioServerConfig {
            command: "sh".into(),
            // A server that ignores stdin closing and leaves a child of its own behind.
            args: vec!["-c".into(), "sleep 60 & echo $! >&2; wait".into()],
            ..Default::default()
        };
        let mut t = StdioTransport::spawn("browser", &cfg).unwrap();
        t.close_grace = Duration::from_millis(200);
        t
    }

    #[tokio::test]
    async fn close_ends_what_the_server_started() {
        let t = spawn_with_grandchild();
        let grandchild = pid_from_stderr(&t).await;
        t.close().await;
        assert!(
            ended(grandchild).await,
            "grandchild {grandchild} survived close"
        );
    }

    #[tokio::test]
    async fn drop_ends_what_the_server_started() {
        let t = spawn_with_grandchild();
        let grandchild = pid_from_stderr(&t).await;
        drop(t);
        assert!(
            ended(grandchild).await,
            "grandchild {grandchild} survived drop"
        );
    }
}

//! Running plugin commands: JSON in on stdin, JSON out on stdout.

mod duplex;

pub use duplex::{DuplexProcess, DuplexSpec, DuplexStatus};

use std::collections::BTreeMap;
use std::path::Path;
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::Value;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, Command};
use tokio::sync::oneshot;

/// Most a command may answer with.
const MAX_STDOUT: u64 = 4 * 1024 * 1024;
/// Error output kept for messages.
const MAX_STDERR: usize = 4096;
const FIRST_BACKOFF: Duration = Duration::from_millis(250);
const MAX_BACKOFF: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RunError {
    #[error("could not start `{command}`: {message}")]
    Spawn { command: String, message: String },
    #[error("no answer within {0} ms")]
    Timeout(u64),
    #[error("{status}{}", suffix(stderr))]
    Exit { status: String, stderr: String },
    #[error("the answer is not JSON: {0}")]
    BadAnswer(String),
    /// A persistent command crashed and is not started again yet.
    #[error("the process keeps failing; next start in {0} ms")]
    BackingOff(u64),
    /// A channel process is starting, or stopped.
    #[error("the channel process is {0}")]
    NotReady(String),
    /// A channel process answered `"ok": false`.
    #[error("{0}")]
    Refused(String),
    /// The same, saying whether and when to try again (#282).
    #[error("{message}")]
    Retry {
        message: String,
        /// `false`: it will never work.
        retryable: Option<bool>,
        retry_after_ms: Option<u64>,
    },
}

fn suffix(stderr: &str) -> String {
    match stderr.trim() {
        "" => String::new(),
        s => format!(": {s}"),
    }
}

/// Kills the process and everything it started when dropped.
struct Group {
    child: Child,
}

impl Drop for Group {
    fn drop(&mut self) {
        #[cfg(unix)]
        if let Some(pid) = self.child.id() {
            // SAFETY: a plain syscall. `id()` is `Some` only until the child is reaped, so the
            // group (the child leads its own) cannot have been reused.
            unsafe {
                libc::killpg(pid as libc::pid_t, libc::SIGKILL);
            }
        }
        let _ = self.child.start_kill();
    }
}

fn spawn(plugin_id: &str, dir: &Path, command: &str) -> Result<Group, RunError> {
    let fail = |message: String| RunError::Spawn {
        command: command.to_string(),
        message,
    };
    let argv = shell_words::split(command).map_err(|e| fail(e.to_string()))?;
    let (program, args) = argv.split_first().ok_or_else(|| fail("empty".into()))?;
    // `./run.sh` and `bin/run` are files of the plugin.
    let local = dir.join(program);
    let program = if program.contains('/') && local.is_file() {
        local.into_os_string()
    } else {
        program.into()
    };
    let mut cmd = Command::new(program);
    cmd.args(args)
        .current_dir(dir)
        .env("OORT_PLUGIN_ID", plugin_id)
        .env("OORT_PLUGIN_DIR", dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(unix)]
    cmd.process_group(0);
    let child = cmd.spawn().map_err(|e| fail(e.to_string()))?;
    Ok(Group { child })
}

/// The end of a stream, as text.
async fn tail(mut r: impl AsyncRead + Unpin) -> String {
    let mut kept = Vec::new();
    let mut buf = [0u8; 4096];
    while let Ok(n) = r.read(&mut buf).await {
        if n == 0 {
            break;
        }
        kept.extend_from_slice(&buf[..n]);
        if kept.len() > MAX_STDERR {
            kept.drain(..kept.len() - MAX_STDERR);
        }
    }
    String::from_utf8_lossy(&kept).into_owned()
}

/// Runs `command` in `dir` once. No output means `null`.
pub async fn run_once(
    plugin_id: &str,
    dir: &Path,
    command: &str,
    input: &Value,
    timeout: Duration,
) -> Result<Value, RunError> {
    let mut group = spawn(plugin_id, dir, command)?;
    let child = &mut group.child;
    let (stdin, stdout, stderr) = (child.stdin.take(), child.stdout.take(), child.stderr.take());
    let body = input.to_string();
    let run = async {
        let write = async {
            if let Some(mut w) = stdin {
                // A hook that ignores its input may close stdin early.
                let _ = w.write_all(body.as_bytes()).await;
                let _ = w.write_all(b"\n").await;
            }
        };
        let read = async {
            let mut out = Vec::new();
            if let Some(r) = stdout {
                let _ = r.take(MAX_STDOUT).read_to_end(&mut out).await;
            }
            out
        };
        let errors = async {
            match stderr {
                Some(r) => tail(r).await,
                None => String::new(),
            }
        };
        let ((), out, errors) = tokio::join!(write, read, errors);
        (child.wait().await, out, errors)
    };
    let (status, out, stderr) = tokio::time::timeout(timeout, run)
        .await
        .map_err(|_| RunError::Timeout(timeout.as_millis() as u64))?;
    match status {
        Ok(s) if s.success() => {}
        Ok(s) => {
            return Err(RunError::Exit {
                status: s.to_string(),
                stderr,
            });
        }
        Err(e) => {
            return Err(RunError::Exit {
                status: e.to_string(),
                stderr,
            });
        }
    }
    if out.iter().all(u8::is_ascii_whitespace) {
        return Ok(Value::Null);
    }
    serde_json::from_slice(&out).map_err(|e| RunError::BadAnswer(e.to_string()))
}

type Waiting = Arc<Mutex<BTreeMap<String, oneshot::Sender<Value>>>>;

struct Live {
    _group: Group,
    stdin: ChildStdin,
    waiting: Waiting,
    stderr: Arc<Mutex<String>>,
    reader: tokio::task::JoinHandle<()>,
}

impl Drop for Live {
    fn drop(&mut self) {
        self.reader.abort();
    }
}

#[derive(Default)]
struct State {
    live: Option<Live>,
    failures: u32,
    retry_at: Option<Instant>,
    next_id: u64,
}

/// One long-lived command answering NDJSON requests, matched by `id`.
pub(crate) struct Persistent {
    plugin_id: String,
    dir: std::path::PathBuf,
    command: String,
    state: tokio::sync::Mutex<State>,
}

impl Persistent {
    pub fn new(plugin_id: &str, dir: &Path, command: &str) -> Self {
        Self {
            plugin_id: plugin_id.into(),
            dir: dir.into(),
            command: command.into(),
            state: Default::default(),
        }
    }

    fn start(&self) -> Result<Live, RunError> {
        let mut group = spawn(&self.plugin_id, &self.dir, &self.command)?;
        let missing = || RunError::Spawn {
            command: self.command.clone(),
            message: "no pipes".into(),
        };
        let stdin = group.child.stdin.take().ok_or_else(missing)?;
        let stdout = group.child.stdout.take().ok_or_else(missing)?;
        let stderr_pipe = group.child.stderr.take().ok_or_else(missing)?;
        let waiting: Waiting = Default::default();
        let stderr: Arc<Mutex<String>> = Default::default();
        let (to, errors) = (waiting.clone(), stderr.clone());
        let plugin = self.plugin_id.clone();
        let reader = tokio::spawn(async move {
            let log = async {
                let mut lines = BufReader::new(stderr_pipe).lines();
                while let Ok(Some(line)) = lines.next_line().await {
                    tracing::debug!(%plugin, %line, "plugin stderr");
                    if let Ok(mut last) = errors.lock() {
                        *last = line;
                    }
                }
            };
            let answers = async {
                let mut r = BufReader::new(stdout);
                let mut line = Vec::new();
                loop {
                    line.clear();
                    match (&mut r).take(MAX_STDOUT).read_until(b'\n', &mut line).await {
                        Ok(n) if n > 0 => {}
                        _ => break,
                    }
                    let Ok(v) = serde_json::from_slice::<Value>(&line) else {
                        continue;
                    };
                    if let Some(id) = v.get("id").and_then(Value::as_str)
                        && let Ok(mut w) = to.lock()
                        && let Some(tx) = w.remove(id)
                    {
                        let _ = tx.send(v);
                    }
                }
                // Dropping the senders fails what still waits.
                if let Ok(mut w) = to.lock() {
                    w.clear();
                }
            };
            tokio::join!(log, answers);
        });
        Ok(Live {
            _group: group,
            stdin,
            waiting,
            stderr,
            reader,
        })
    }

    /// Stops the process and delays its next start, longer after each failure in a row.
    fn failed(st: &mut State) {
        st.live = None;
        let wait = FIRST_BACKOFF
            .saturating_mul(1 << st.failures.min(10))
            .min(MAX_BACKOFF);
        st.failures += 1;
        st.retry_at = Some(Instant::now() + wait);
    }

    pub async fn call(&self, mut input: Value, timeout: Duration) -> Result<Value, RunError> {
        let deadline = tokio::time::Instant::now() + timeout;
        let late = || RunError::Timeout(timeout.as_millis() as u64);
        let (rx, waiting, stderr, id) = {
            let mut st = self.state.lock().await;
            if st.live.as_ref().is_some_and(|l| l.reader.is_finished()) {
                Self::failed(&mut st);
            }
            if st.live.is_none() {
                if let Some(at) = st.retry_at
                    && let Some(left) = at.checked_duration_since(Instant::now())
                {
                    return Err(RunError::BackingOff(left.as_millis() as u64));
                }
                match self.start() {
                    Ok(live) => st.live = Some(live),
                    Err(e) => {
                        Self::failed(&mut st);
                        return Err(e);
                    }
                }
            }
            st.next_id += 1;
            let id = format!("req_{}", st.next_id);
            input["id"] = Value::String(id.clone());
            let mut line = input.to_string();
            line.push('\n');
            let (tx, rx) = oneshot::channel();
            let Some(live) = st.live.as_mut() else {
                return Err(late());
            };
            if let Ok(mut w) = live.waiting.lock() {
                w.insert(id.clone(), tx);
            }
            let (waiting, stderr) = (live.waiting.clone(), live.stderr.clone());
            let wrote =
                tokio::time::timeout_at(deadline, live.stdin.write_all(line.as_bytes())).await;
            if !matches!(wrote, Ok(Ok(()))) {
                Self::failed(&mut st);
                return Err(match wrote {
                    Err(_) => late(),
                    _ => exited(&stderr),
                });
            }
            (rx, waiting, stderr, id)
        };
        match tokio::time::timeout_at(deadline, rx).await {
            Ok(Ok(v)) => {
                let mut st = self.state.lock().await;
                st.failures = 0;
                st.retry_at = None;
                Ok(v)
            }
            Ok(Err(_)) => Err(exited(&stderr)),
            Err(_) => {
                let mut st = self.state.lock().await;
                // Another request may have replaced the process already.
                if st
                    .live
                    .as_ref()
                    .is_some_and(|l| Arc::ptr_eq(&l.waiting, &waiting))
                {
                    Self::failed(&mut st);
                }
                if let Ok(mut w) = waiting.lock() {
                    w.remove(&id);
                }
                Err(late())
            }
        }
    }
}

fn exited(stderr: &Mutex<String>) -> RunError {
    RunError::Exit {
        status: "the process ended".into(),
        stderr: stderr.lock().map(|s| s.clone()).unwrap_or_default(),
    }
}

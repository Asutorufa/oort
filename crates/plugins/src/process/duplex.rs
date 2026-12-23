//! Channel plugins (#98): one long-lived process per channel, speaking NDJSON both ways.
//!
//! Oort writes requests with an `id` and a `method` (`init`, `send`, `edit`, `health_check`,
//! `shutdown`, and what the channel's capabilities add); the process answers each with the same
//! `id` and `"ok": true` (or `"ok": false, "error": …`, with `retryable` and `retry_after_ms`
//! when it knows). Lines without an `id` are the process's own:
//! `{"event": "inbound", "payload": …}` goes to [`DuplexProcess::start`]'s receiver, anything
//! else is ignored. A supervisor task starts the process, sends `init` (with the channel's
//! configuration, secrets resolved, so they never show in arguments or logs), and starts it
//! again after a crash, waiting longer after each failure in a row.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::Serialize;
use serde_json::{Map, Value};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::ChildStdin;
use tokio::sync::{mpsc, oneshot, watch};
use tokio::task::JoinHandle;

use super::{FIRST_BACKOFF, Group, MAX_BACKOFF, MAX_STDOUT, RunError, spawn};

/// Inbound events waiting for Oort; more are dropped.
const INBOUND_BUFFER: usize = 256;
/// How long `shutdown` may take before the process group is killed.
const GRACE: Duration = Duration::from_secs(2);

/// What to run, and the `init` request it gets first.
#[derive(Debug, Clone)]
pub struct DuplexSpec {
    pub plugin_id: String,
    pub dir: PathBuf,
    pub command: String,
    /// Fields of the `init` request (`channel_id`, `kind`, `mode`, `config` …).
    pub init: Value,
    /// For each request, `init` included.
    pub timeout: Duration,
}

/// Where the process stands.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum DuplexStatus {
    Starting,
    Healthy,
    BackingOff { error: String, retry_in_ms: u64 },
    Stopped,
}

impl DuplexStatus {
    /// `healthy`, `starting`, `stopped` or `backing_off: <error> (retry in 4s)`.
    pub fn describe(&self) -> String {
        match self {
            Self::Starting => "starting".into(),
            Self::Healthy => "healthy".into(),
            Self::Stopped => "stopped".into(),
            Self::BackingOff { error, retry_in_ms } => {
                format!(
                    "backing_off: {error} (retry in {}s)",
                    retry_in_ms.div_ceil(1000)
                )
            }
        }
    }
}

#[derive(Debug, Clone)]
enum Phase {
    Starting,
    Healthy,
    BackingOff { error: String, until: Instant },
    Stopped,
}

type Waiting = Mutex<BTreeMap<String, oneshot::Sender<Value>>>;

/// The pipes of one running process.
struct Conn {
    stdin: tokio::sync::Mutex<ChildStdin>,
    waiting: Waiting,
}

/// The process and its reader tasks; dropping it kills them.
struct Running {
    _group: Group,
    tasks: Vec<JoinHandle<()>>,
}

impl Drop for Running {
    fn drop(&mut self) {
        for t in &self.tasks {
            t.abort();
        }
    }
}

#[derive(Default)]
struct Shared {
    conn: Mutex<Option<Arc<Conn>>>,
    phase: Mutex<Option<Phase>>,
    /// The last line the process wrote to stderr.
    stderr: Mutex<String>,
    /// What the process answered `init` with.
    init: Mutex<Value>,
    next_id: AtomicU64,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl Shared {
    fn set(&self, phase: Phase) {
        *lock(&self.phase) = Some(phase);
    }

    fn ended(&self) -> String {
        match lock(&self.stderr).trim() {
            "" => "the process ended".into(),
            s => format!("the process ended: {s}"),
        }
    }
}

/// A supervised channel process.
pub struct DuplexProcess {
    shared: Arc<Shared>,
    stop: watch::Sender<bool>,
    task: Mutex<Option<JoinHandle<()>>>,
}

impl DuplexProcess {
    /// Starts supervising; the receiver gets each `inbound` event's `payload`.
    pub fn start(spec: DuplexSpec) -> (Self, mpsc::Receiver<Value>) {
        Self::start_with(spec, Vec::new())
    }

    /// Like [`Self::start`]; `setup` are requests (method and parameters) sent each time `init`
    /// went well. One that fails is logged only.
    pub fn start_with(
        spec: DuplexSpec,
        setup: Vec<(String, Value)>,
    ) -> (Self, mpsc::Receiver<Value>) {
        let (tx, rx) = mpsc::channel(INBOUND_BUFFER);
        let shared = Arc::new(Shared::default());
        shared.set(Phase::Starting);
        let (stop, stopped) = watch::channel(false);
        let task = tokio::spawn(supervise(spec, setup, shared.clone(), tx, stopped));
        let p = Self {
            shared,
            stop,
            task: Mutex::new(Some(task)),
        };
        (p, rx)
    }

    pub fn status(&self) -> DuplexStatus {
        match lock(&self.shared.phase).clone().unwrap_or(Phase::Stopped) {
            Phase::Starting => DuplexStatus::Starting,
            Phase::Healthy => DuplexStatus::Healthy,
            Phase::Stopped => DuplexStatus::Stopped,
            Phase::BackingOff { error, until } => DuplexStatus::BackingOff {
                error,
                retry_in_ms: until.saturating_duration_since(Instant::now()).as_millis() as u64,
            },
        }
    }

    /// The last line the process wrote to stderr.
    pub fn last_stderr(&self) -> String {
        lock(&self.shared.stderr).clone()
    }

    /// What the process answered `init` with last (`null` before that).
    pub fn init_answer(&self) -> Value {
        lock(&self.shared.init).clone()
    }

    /// One request; `params` are merged into it. Answers only while the process is healthy.
    pub async fn call(
        &self,
        method: &str,
        params: Value,
        timeout: Duration,
    ) -> Result<Value, RunError> {
        let status = self.status();
        let conn = lock(&self.shared.conn).clone();
        match (status, conn) {
            (DuplexStatus::Healthy, Some(conn)) => {
                call_on(&self.shared, &conn, method, params, timeout).await
            }
            (DuplexStatus::BackingOff { retry_in_ms, .. }, _) => {
                Err(RunError::BackingOff(retry_in_ms))
            }
            (s, _) => Err(RunError::NotReady(s.describe())),
        }
    }

    /// Asks the process to stop, then ends it.
    pub async fn shutdown(&self) {
        let _ = self.stop.send(true);
        let task = lock(&self.task).take();
        if let Some(mut task) = task
            && tokio::time::timeout(GRACE * 2, &mut task).await.is_err()
        {
            task.abort();
        }
    }
}

impl Drop for DuplexProcess {
    fn drop(&mut self) {
        // The supervisor sees it and stops the process; aborting would kill it as well.
        let _ = self.stop.send(true);
    }
}

async fn call_on(
    shared: &Shared,
    conn: &Conn,
    method: &str,
    params: Value,
    timeout: Duration,
) -> Result<Value, RunError> {
    let id = format!("req_{}", shared.next_id.fetch_add(1, Ordering::Relaxed) + 1);
    let mut req = match params {
        Value::Object(m) => m,
        Value::Null => Map::new(),
        other => Map::from_iter([("params".to_string(), other)]),
    };
    req.insert("id".into(), Value::String(id.clone()));
    req.insert("method".into(), Value::String(method.into()));
    let mut line = Value::Object(req).to_string();
    line.push('\n');
    let (tx, rx) = oneshot::channel();
    lock(&conn.waiting).insert(id.clone(), tx);
    let exchange = async {
        let mut stdin = conn.stdin.lock().await;
        stdin
            .write_all(line.as_bytes())
            .await
            .map_err(|_| RunError::NotReady(shared.ended()))?;
        stdin
            .flush()
            .await
            .map_err(|_| RunError::NotReady(shared.ended()))?;
        drop(stdin);
        rx.await.map_err(|_| RunError::NotReady(shared.ended()))
    };
    let answer = match tokio::time::timeout(timeout, exchange).await {
        Ok(answer) => answer?,
        Err(_) => {
            lock(&conn.waiting).remove(&id);
            return Err(RunError::Timeout(timeout.as_millis() as u64));
        }
    };
    if answer.get("ok") == Some(&Value::Bool(true)) {
        return Ok(answer);
    }
    let message = answer
        .get("error")
        .and_then(Value::as_str)
        .map(str::to_string)
        .unwrap_or_else(|| format!("`{method}` failed without saying why"));
    let retryable = answer.get("retryable").and_then(Value::as_bool);
    let retry_after_ms = answer.get("retry_after_ms").and_then(Value::as_u64);
    Err(match (retryable, retry_after_ms) {
        (None, None) => RunError::Refused(message),
        _ => RunError::Retry {
            message,
            retryable,
            retry_after_ms,
        },
    })
}

/// Spawns the process and its readers; `done` turns true when its stdout ends.
fn open(
    spec: &DuplexSpec,
    shared: &Arc<Shared>,
    inbound: mpsc::Sender<Value>,
) -> Result<(Running, Arc<Conn>, watch::Receiver<bool>), RunError> {
    let mut group = spawn(&spec.plugin_id, &spec.dir, &spec.command)?;
    let missing = || RunError::Spawn {
        command: spec.command.clone(),
        message: "no pipes".into(),
    };
    let stdin = group.child.stdin.take().ok_or_else(missing)?;
    let stdout = group.child.stdout.take().ok_or_else(missing)?;
    let stderr = group.child.stderr.take().ok_or_else(missing)?;
    let conn = Arc::new(Conn {
        stdin: tokio::sync::Mutex::new(stdin),
        waiting: Mutex::default(),
    });
    let (done_tx, done) = watch::channel(false);
    let plugin = spec.plugin_id.clone();
    let errors = {
        let shared = shared.clone();
        let plugin = plugin.clone();
        tokio::spawn(async move {
            let mut lines = BufReader::new(stderr).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                tracing::debug!(%plugin, %line, "channel plugin stderr");
                if !line.trim().is_empty() {
                    *lock(&shared.stderr) = line;
                }
            }
        })
    };
    let reader = {
        let conn = conn.clone();
        tokio::spawn(async move {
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
                if let Some(id) = v.get("id").and_then(Value::as_str) {
                    if let Some(tx) = lock(&conn.waiting).remove(id) {
                        let _ = tx.send(v);
                    }
                } else if v.get("event").and_then(Value::as_str) == Some("inbound") {
                    let payload = v.get("payload").cloned().unwrap_or(Value::Null);
                    if inbound.try_send(payload).is_err() {
                        tracing::warn!(%plugin, "channel inbound event dropped (queue full)");
                    }
                }
            }
            // Dropping the senders fails what still waits.
            lock(&conn.waiting).clear();
            let _ = done_tx.send(true);
        })
    };
    let running = Running {
        _group: group,
        tasks: vec![errors, reader],
    };
    Ok((running, conn, done))
}

/// Sends the set-up requests one after the other.
async fn set_up(spec: &DuplexSpec, setup: &[(String, Value)], shared: &Shared, conn: &Conn) {
    for (method, params) in setup {
        if let Err(e) = call_on(shared, conn, method, params.clone(), spec.timeout).await {
            tracing::warn!(plugin = %spec.plugin_id, %method, error = %e, "channel set-up failed");
        }
    }
}

async fn supervise(
    spec: DuplexSpec,
    setup: Vec<(String, Value)>,
    shared: Arc<Shared>,
    inbound: mpsc::Sender<Value>,
    mut stop: watch::Receiver<bool>,
) {
    let mut failures = 0u32;
    while !*stop.borrow() {
        shared.set(Phase::Starting);
        let error = match open(&spec, &shared, inbound.clone()) {
            Err(e) => e.to_string(),
            Ok((running, conn, mut done)) => {
                *lock(&shared.conn) = Some(conn.clone());
                let error = match call_on(&shared, &conn, "init", spec.init.clone(), spec.timeout)
                    .await
                {
                    Err(e) => format!("init: {e}"),
                    Ok(answer) => {
                        *lock(&shared.init) = answer;
                        shared.set(Phase::Healthy);
                        failures = 0;
                        let stopping = tokio::select! {
                            _ = done.wait_for(|d| *d) => false,
                            _ = stop.changed() => true,
                            // Never ends the wait itself.
                            _ = async {
                                set_up(&spec, &setup, &shared, &conn).await;
                                std::future::pending::<()>().await
                            } => false,
                        };
                        if stopping {
                            let _ = call_on(&shared, &conn, "shutdown", Value::Null, GRACE).await;
                            let _ = tokio::time::timeout(GRACE, done.wait_for(|d| *d)).await;
                            *lock(&shared.conn) = None;
                            drop(running);
                            break;
                        }
                        shared.ended()
                    }
                };
                *lock(&shared.conn) = None;
                drop(running);
                error
            }
        };
        let wait = FIRST_BACKOFF
            .saturating_mul(1 << failures.min(10))
            .min(MAX_BACKOFF);
        failures += 1;
        tracing::warn!(plugin = %spec.plugin_id, %error, "channel process failed");
        shared.set(Phase::BackingOff {
            error,
            until: Instant::now() + wait,
        });
        tokio::select! {
            _ = tokio::time::sleep(wait) => {}
            _ = stop.changed() => break,
        }
    }
    *lock(&shared.conn) = None;
    shared.set(Phase::Stopped);
}

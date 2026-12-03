//! Per-session background shell tasks started via `run_command(background: true)`.
//!
//! Each task runs in its own process group so `stop_background_task`, session deletion,
//! or manager drop cleanly terminates the entire subprocess tree.

use std::collections::{BTreeMap, VecDeque};
use std::path::Path;
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use oort_agent::{LocalTool, LocalToolExecutor, ToolContext, ToolError, ToolOutput};
use serde::Serialize;
use serde_json::{Value, json};
use tokio::io::AsyncReadExt;
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;

use super::{BuiltinContext, now_ms, str_arg, tool_def};
use crate::sandboxing::{self, PreparedSandbox};

const MAX_RUNNING_TASKS: usize = 8;
const MAX_BG_OUTPUT_BYTES: usize = 1024 * 1024;
const DEFAULT_READ_BYTES: usize = 16 * 1024;
const MAX_READ_BYTES: usize = 64 * 1024;
const MAX_WAIT_SECS: u64 = 30;

pub(crate) fn kill_group(pid: Option<u32>) {
    #[cfg(unix)]
    if let Some(pid) = pid {
        // SAFETY: plain syscall; the group was created for this child (`process_group(0)`).
        unsafe {
            libc::killpg(pid as libc::pid_t, libc::SIGKILL);
        }
    }
    #[cfg(not(unix))]
    let _ = pid;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BgTaskStatus {
    Running,
    Exited(Option<i32>),
    Stopped,
}

impl BgTaskStatus {
    fn as_str(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Exited(_) => "exited",
            Self::Stopped => "stopped",
        }
    }

    fn exit_code(self) -> Option<i32> {
        match self {
            Self::Exited(code) => code,
            Self::Running | Self::Stopped => None,
        }
    }
}

struct BgTaskState {
    pid: Option<u32>,
    status: BgTaskStatus,
    finished_at_ms: Option<i64>,
    buf: VecDeque<u8>,
    total_bytes: usize,
}

impl BgTaskState {
    fn append(&mut self, bytes: &[u8]) {
        if bytes.is_empty() {
            return;
        }
        self.total_bytes = self.total_bytes.saturating_add(bytes.len());
        if bytes.len() >= MAX_BG_OUTPUT_BYTES {
            self.buf.clear();
            let start = bytes.len() - MAX_BG_OUTPUT_BYTES;
            self.buf.extend(&bytes[start..]);
            return;
        }
        let overflow = (self.buf.len() + bytes.len()).saturating_sub(MAX_BG_OUTPUT_BYTES);
        if overflow > 0 {
            self.buf.drain(..overflow);
        }
        self.buf.extend(bytes);
    }
}

struct BgTaskEntry {
    id: String,
    command: String,
    cwd: String,
    sandbox: Option<String>,
    /// Stops work that killing the process group does not (e.g. a container).
    cleanup: Option<oort_sandbox::CommandSpec>,
    started_at_ms: i64,
    cancel: CancellationToken,
    notify: Notify,
    state: Mutex<BgTaskState>,
}

impl BgTaskEntry {
    fn summary(&self) -> BgTaskSummary {
        let st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        BgTaskSummary {
            task_id: self.id.clone(),
            command: self.command.clone(),
            cwd: self.cwd.clone(),
            sandbox: self.sandbox.clone(),
            status: st.status.as_str().to_string(),
            exit_code: st.status.exit_code(),
            pid: st.pid,
            started_at_ms: self.started_at_ms,
            finished_at_ms: st.finished_at_ms,
            output_bytes: st.total_bytes,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct BgTaskSummary {
    pub task_id: String,
    pub command: String,
    pub cwd: String,
    /// `bwrap (offline)`, `none (unsandboxed)`, … when sandboxing is configured.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sandbox: Option<String>,
    pub status: String,
    pub exit_code: Option<i32>,
    pub pid: Option<u32>,
    pub started_at_ms: i64,
    pub finished_at_ms: Option<i64>,
    pub output_bytes: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct BgTaskRead {
    pub task_id: String,
    pub status: String,
    pub exit_code: Option<i32>,
    pub offset: usize,
    pub next_offset: usize,
    pub total_bytes: usize,
    pub truncated_before_offset: bool,
    pub output: String,
}

#[derive(Default)]
struct ManagerState {
    next_id: u64,
    tasks: BTreeMap<String, Arc<BgTaskEntry>>,
}

/// Manages background shell processes scoped to a single session.
#[derive(Default)]
pub struct BackgroundTaskManager {
    inner: Mutex<ManagerState>,
}

impl Drop for BackgroundTaskManager {
    fn drop(&mut self) {
        self.stop_all();
    }
}

impl BackgroundTaskManager {
    pub fn new() -> Self {
        Self::default()
    }

    /// Starts a command in the background and returns its initial summary.
    pub async fn start(
        &self,
        command: &str,
        cwd: &Path,
        sandbox: Option<&PreparedSandbox>,
    ) -> Result<BgTaskSummary, ToolError> {
        let task_id = {
            let mut mgr = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            let running = mgr
                .tasks
                .values()
                .filter(|e| {
                    e.state.lock().unwrap_or_else(|x| x.into_inner()).status
                        == BgTaskStatus::Running
                })
                .count();
            if running >= MAX_RUNNING_TASKS {
                return Err(ToolError::Failed(format!(
                    "at most {MAX_RUNNING_TASKS} background tasks can run concurrently; stop one first"
                )));
            }
            mgr.next_id += 1;
            format!("bg_{}", mgr.next_id)
        };

        let (mut cmd, wrapped) = sandboxing::shell_command(command, cwd, sandbox)?;
        cmd.stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);

        let mut child = cmd
            .spawn()
            .map_err(|e| ToolError::Failed(format!("spawn: {e}")))?;
        let pid = child.id();
        let mut out = child.stdout.take().expect("piped");
        let mut err = child.stderr.take().expect("piped");

        let entry = Arc::new(BgTaskEntry {
            id: task_id.clone(),
            command: command.to_string(),
            cwd: cwd.display().to_string(),
            sandbox: sandboxing::header(sandbox)
                .map(|h| h.trim_start_matches("sandbox: ").to_string()),
            cleanup: wrapped.cleanup.clone(),
            started_at_ms: now_ms(),
            cancel: CancellationToken::new(),
            notify: Notify::new(),
            state: Mutex::new(BgTaskState {
                pid,
                status: BgTaskStatus::Running,
                finished_at_ms: None,
                buf: VecDeque::new(),
                total_bytes: 0,
            }),
        });

        {
            let mut mgr = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            mgr.tasks.insert(task_id, Arc::clone(&entry));
        }

        let summary = entry.summary();

        let e_out = Arc::clone(&entry);
        let read_out = tokio::spawn(async move {
            let mut buf = [0u8; 4096];
            while let Ok(n) = out.read(&mut buf).await {
                if n == 0 {
                    break;
                }
                e_out
                    .state
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .append(&buf[..n]);
                e_out.notify.notify_waiters();
            }
        });

        let e_err = Arc::clone(&entry);
        let read_err = tokio::spawn(async move {
            let mut buf = [0u8; 4096];
            while let Ok(n) = err.read(&mut buf).await {
                if n == 0 {
                    break;
                }
                e_err
                    .state
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .append(&buf[..n]);
                e_err.notify.notify_waiters();
            }
        });

        let sup = Arc::clone(&entry);
        tokio::spawn(async move {
            // Keeps temp sandbox profiles alive for the life of the task.
            let wrapped = wrapped;
            let status = tokio::select! {
                res = child.wait() => {
                    let _ = tokio::time::timeout(Duration::from_secs(1), read_out).await;
                    let _ = tokio::time::timeout(Duration::from_secs(1), read_err).await;
                    BgTaskStatus::Exited(res.ok().and_then(|s| s.code()))
                }
                _ = sup.cancel.cancelled() => {
                    kill_group(pid);
                    let _ = child.kill().await;
                    let _ = child.wait().await;
                    wrapped.spawn_cleanup();
                    let _ = tokio::time::timeout(Duration::from_millis(500), read_out).await;
                    let _ = tokio::time::timeout(Duration::from_millis(500), read_err).await;
                    BgTaskStatus::Stopped
                }
            };
            {
                let mut st = sup.state.lock().unwrap_or_else(|e| e.into_inner());
                st.status = status;
                st.finished_at_ms = Some(now_ms());
            }
            sup.notify.notify_waiters();
        });

        Ok(summary)
    }

    pub fn list(&self) -> Vec<BgTaskSummary> {
        let mgr = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        mgr.tasks.values().map(|e| e.summary()).collect()
    }

    pub async fn read(
        &self,
        task_id: &str,
        offset: usize,
        max_bytes: usize,
        wait_secs: u64,
    ) -> Result<BgTaskRead, ToolError> {
        let entry = self.get(task_id)?;
        let wait_secs = wait_secs.min(MAX_WAIT_SECS);
        if wait_secs > 0 {
            let deadline = tokio::time::Instant::now() + Duration::from_secs(wait_secs);
            loop {
                let notified = entry.notify.notified();
                {
                    let st = entry.state.lock().unwrap_or_else(|e| e.into_inner());
                    if st.total_bytes > offset || st.status != BgTaskStatus::Running {
                        break;
                    }
                }
                if tokio::time::timeout_at(deadline, notified).await.is_err() {
                    break;
                }
            }
        }

        let st = entry.state.lock().unwrap_or_else(|e| e.into_inner());
        let earliest = st.total_bytes.saturating_sub(st.buf.len());
        let truncated_before_offset = offset < earliest;
        let effective_offset = offset.max(earliest);
        let rel_start = effective_offset.saturating_sub(earliest);
        let available = st.buf.len().saturating_sub(rel_start);
        let take = available.min(max_bytes);
        let mut bytes = Vec::with_capacity(take);
        let (a, b) = st.buf.as_slices();
        if rel_start < a.len() {
            let from_a = (a.len() - rel_start).min(take);
            bytes.extend_from_slice(&a[rel_start..rel_start + from_a]);
            let rem = take - from_a;
            if rem > 0 {
                bytes.extend_from_slice(&b[..rem.min(b.len())]);
            }
        } else {
            let b_start = rel_start - a.len();
            if b_start < b.len() {
                bytes.extend_from_slice(&b[b_start..(b_start + take).min(b.len())]);
            }
        }
        let next_offset = effective_offset + bytes.len();
        Ok(BgTaskRead {
            task_id: entry.id.clone(),
            status: st.status.as_str().to_string(),
            exit_code: st.status.exit_code(),
            offset: effective_offset,
            next_offset,
            total_bytes: st.total_bytes,
            truncated_before_offset,
            output: String::from_utf8_lossy(&bytes).into_owned(),
        })
    }

    pub async fn stop(&self, task_id: &str) -> Result<BgTaskSummary, ToolError> {
        let entry = self.get(task_id)?;
        let already_done =
            entry.state.lock().unwrap_or_else(|e| e.into_inner()).status != BgTaskStatus::Running;
        if !already_done {
            let notified = entry.notify.notified();
            entry.cancel.cancel();
            let _ = tokio::time::timeout(Duration::from_secs(2), notified).await;
        }
        Ok(entry.summary())
    }

    /// Terminates all running background tasks immediately.
    pub fn stop_all(&self) {
        let mgr = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        for entry in mgr.tasks.values() {
            entry.cancel.cancel();
            let st = entry.state.lock().unwrap_or_else(|e| e.into_inner());
            if st.status == BgTaskStatus::Running {
                kill_group(st.pid);
                if let Some(c) = &entry.cleanup {
                    c.spawn_detached();
                }
            }
        }
    }

    fn get(&self, task_id: &str) -> Result<Arc<BgTaskEntry>, ToolError> {
        let mgr = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        mgr.tasks.get(task_id).cloned().ok_or_else(|| {
            ToolError::InvalidArguments(format!("unknown background task `{task_id}`"))
        })
    }
}

// ----- tools ---------------------------------------------------------------------------------

pub struct ListBackgroundTasks {
    ctx: BuiltinContext,
}

tool_def!(ListBackgroundTasks, "list_background_tasks", true,
"List background shell tasks started in this session along with their status, exit code, and output size.",
{
    "type": "object",
    "properties": {}
});

#[async_trait]
impl LocalTool for ListBackgroundTasks {
    async fn run(&self, _args: Value, _ctx: ToolContext) -> Result<ToolOutput, ToolError> {
        let tasks = self.ctx.bg_tasks.list();
        let body = json!({ "tasks": tasks });
        Ok(ToolOutput::ok(
            serde_json::to_string_pretty(&body).unwrap_or_default(),
        ))
    }
}

pub struct ReadBackgroundTask {
    ctx: BuiltinContext,
}

tool_def!(ReadBackgroundTask, "read_background_task", true,
"Read incremental stdout/stderr output from a background task started with `run_command(background: true)`. Pass `next_offset` from the previous call as `offset` to tail new output.",
{
    "type": "object",
    "properties": {
        "task_id": { "type": "string", "description": "Background task id (e.g. bg_1)" },
        "offset": { "type": "integer", "minimum": 0, "description": "Byte offset to start reading from (default 0)" },
        "max_bytes": { "type": "integer", "minimum": 256, "maximum": 65536, "description": "Maximum bytes to return (default 16384)" },
        "wait_secs": { "type": "integer", "minimum": 0, "maximum": 30, "description": "Optional seconds to wait for new output or task exit before returning (default 0)" }
    },
    "required": ["task_id"]
});

#[async_trait]
impl LocalTool for ReadBackgroundTask {
    async fn run(&self, args: Value, _ctx: ToolContext) -> Result<ToolOutput, ToolError> {
        let task_id = str_arg(&args, "task_id")?;
        let offset = args.get("offset").and_then(Value::as_u64).unwrap_or(0) as usize;
        let max_bytes = args
            .get("max_bytes")
            .and_then(Value::as_u64)
            .map_or(DEFAULT_READ_BYTES, |v| {
                (v as usize).clamp(256, MAX_READ_BYTES)
            });
        let wait_secs = args.get("wait_secs").and_then(Value::as_u64).unwrap_or(0);
        let res = self
            .ctx
            .bg_tasks
            .read(task_id, offset, max_bytes, wait_secs)
            .await?;
        Ok(ToolOutput::ok(
            serde_json::to_string_pretty(&res).unwrap_or_default(),
        ))
    }
}

pub struct StopBackgroundTask {
    ctx: BuiltinContext,
}

tool_def!(StopBackgroundTask, "stop_background_task", false,
"Stop a running background task by killing its process group.",
{
    "type": "object",
    "properties": {
        "task_id": { "type": "string", "description": "Background task id (e.g. bg_1)" }
    },
    "required": ["task_id"]
});

#[async_trait]
impl LocalTool for StopBackgroundTask {
    async fn run(&self, args: Value, _ctx: ToolContext) -> Result<ToolOutput, ToolError> {
        let task_id = str_arg(&args, "task_id")?;
        let summary = self.ctx.bg_tasks.stop(task_id).await?;
        Ok(ToolOutput::ok(
            serde_json::to_string_pretty(&summary).unwrap_or_default(),
        ))
    }
}

pub(super) fn add(ex: LocalToolExecutor, ctx: &BuiltinContext) -> LocalToolExecutor {
    ex.with_tool(Arc::new(ListBackgroundTasks { ctx: ctx.clone() }))
        .with_tool(Arc::new(ReadBackgroundTask { ctx: ctx.clone() }))
        .with_tool(Arc::new(StopBackgroundTask { ctx: ctx.clone() }))
}

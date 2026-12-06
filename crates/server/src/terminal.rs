//! Interactive PTY terminals and managed Command PTYs (#107, #127).
//!
//! `TerminalManager` unifies three PTY origins under one lifecycle:
//! - `"shell"`: user-opened login shell (local PTY or `ssh -tt`). Unlocked by default.
//! - `"command"`: native `run_command` tool call. Read-only (`interactive_lock = true`) by default
//!   until the user clicks **Take over**; supports per-command **Stop** without aborting the turn.
//! - `"acp"`: ACP `terminal/create|output|wait_for_exit|kill|release` delegation (#126, #127).
//!
//! - `GET    /api/terminal/config`
//! - `GET    /api/terminal/sessions?session_id=…`
//! - `POST   /api/terminal/sessions` `{ session_id, root?, cols?, rows? }`
//! - `DELETE /api/terminal/sessions/{term_id}`
//! - `GET    /api/terminal/sessions/{term_id}/buffer` (recent output as plain text)
//! - `POST   /api/terminal/sessions/{term_id}/takeover` `{ locked?: bool }`
//! - `POST   /api/terminal/sessions/{term_id}/kill`
//! - `POST   /api/terminal/sessions/{term_id}/release`
//! - `GET    /api/terminal/ws?term_id=…` (or `?session_id=…&root=…` to open one): binary frames
//!   carry raw PTY bytes both ways (stdin ignored while `interactive_lock == true`); text frames
//!   carry JSON control messages (`resize`, `ping`/`pong`, `hello`, `lock`, `exit`).

use std::collections::{BTreeMap, VecDeque};
use std::io::{Read, Write};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use axum::Router;
use axum::body::Bytes;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Json, Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use futures_util::{SinkExt, StreamExt};
use oort_agent::ToolError;
use oort_tools::{
    CommandExitStatus, CommandPtySpec, CommandTerminalBackend, ManagedCommandHandle,
    normalize_pty_output, truncate_from_start,
};
use portable_pty::{ChildKiller, CommandBuilder, MasterPty, PtySize, native_pty_system};
use serde::{Deserialize, Serialize};
use tokio::sync::broadcast;
use tokio_util::sync::CancellationToken;

use crate::api::ApiError;
use crate::manager::SessionManager;

type AppState = Arc<SessionManager>;
type ApiResult<T> = Result<Json<T>, ApiError>;

/// User shells open at once on this server.
pub const MAX_TERMINALS: usize = 8;
/// User shells open at once for one chat session.
pub const MAX_PER_SESSION: usize = 4;
/// Exited agent command tabs retained per session before oldest are pruned (#127).
pub const MAX_RETAINED_EXITED_COMMANDS: usize = 10;
/// Recent output kept per terminal (replayed on reconnect, offered to "Send to Chat").
pub const SCROLLBACK_BYTES: usize = 64 * 1024;
/// Maximum raw bytes accumulated per managed command PTY for LLM / ACP `output()`.
pub const MAX_COMMAND_ACCUM_BYTES: usize = 2 * 1024 * 1024;
/// A terminal nobody is attached to is closed after this long without output.
pub const IDLE_TIMEOUT: Duration = Duration::from_secs(30 * 60);

const DEFAULT_COLS: u16 = 100;
const DEFAULT_ROWS: u16 = 24;
const DEFAULT_CMD_COLS: u16 = 120;
const DEFAULT_CMD_ROWS: u16 = 36;

type ChangeCallback = Arc<dyn Fn(&TerminalInfo, bool) + Send + Sync>;

// ----- manager -------------------------------------------------------------------------------

/// What the UI shows for one terminal tab.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TerminalInfo {
    pub term_id: String,
    pub session_id: String,
    /// Root alias in a multi-root project (empty for a single-root workspace).
    pub root: String,
    /// `local · ~/oort`, `ssh · gpu-box`, or the command summary.
    pub label: String,
    /// Transport kind: `local` or `ssh`.
    pub kind: String,
    /// Origin: `shell` (user-opened), `command` (native `run_command`), or `acp` (ACP `terminal/*`).
    pub origin: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool_call_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    /// `"running"` or `"exited"`.
    pub status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ssh_host: Option<String>,
    /// Working directory the process started in (remote path for SSH).
    pub cwd: String,
    /// `zsh`, `ssh -tt gpu-box`, `sh`, …
    pub program: String,
    pub cols: u16,
    pub rows: u16,
    pub created_at_ms: i64,
    pub last_output_at_ms: i64,
    pub running: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub signal: Option<String>,
    /// When `true`, browser stdin frames are rejected until the user clicks Take over.
    pub interactive_lock: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sandbox_driver: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub aborted_by_user: bool,
    /// Browser connections currently attached.
    pub attached: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct TerminalConfigView {
    pub max_terminals: usize,
    pub max_per_session: usize,
    pub scrollback_bytes: usize,
}

struct TermState {
    ring: VecDeque<u8>,
    accum: Vec<u8>,
    accum_truncated: bool,
    running: bool,
    exit_code: Option<i32>,
    signal: Option<String>,
    interactive_lock: bool,
    aborted_by_user: bool,
    released: bool,
    attached: usize,
    last_active: Instant,
    last_output_at_ms: i64,
    cols: u16,
    rows: u16,
}

pub struct Terminal {
    id: String,
    session_id: String,
    root: String,
    label: String,
    kind: &'static str,
    origin: &'static str,
    /// The tool call the terminal shows; ACP binds it after `terminal/create` (#133).
    tool_call_id: Mutex<Option<String>>,
    command: Option<String>,
    ssh_host: Option<String>,
    sandbox_driver: Option<String>,
    output_byte_limit: Option<usize>,
    cwd: String,
    program: String,
    created_at_ms: i64,
    pid: Option<u32>,
    master: Mutex<Box<dyn MasterPty + Send>>,
    writer: Mutex<Box<dyn Write + Send>>,
    killer: Mutex<Box<dyn ChildKiller + Send + Sync>>,
    out: broadcast::Sender<Bytes>,
    ctrl: broadcast::Sender<String>,
    state: Mutex<TermState>,
    /// Cancelled once the process has exited (or the terminal was closed).
    done: CancellationToken,
}

impl Terminal {
    fn st(&self) -> std::sync::MutexGuard<'_, TermState> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn info(&self) -> TerminalInfo {
        let st = self.st();
        TerminalInfo {
            term_id: self.id.clone(),
            session_id: self.session_id.clone(),
            root: self.root.clone(),
            label: self.label.clone(),
            kind: self.kind.to_string(),
            origin: self.origin.to_string(),
            tool_call_id: self
                .tool_call_id
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clone(),
            command: self.command.clone(),
            status: if st.running { "running" } else { "exited" }.to_string(),
            ssh_host: self.ssh_host.clone(),
            cwd: self.cwd.clone(),
            program: self.program.clone(),
            cols: st.cols,
            rows: st.rows,
            created_at_ms: self.created_at_ms,
            last_output_at_ms: st.last_output_at_ms,
            running: st.running,
            exit_code: st.exit_code,
            signal: st.signal.clone(),
            interactive_lock: st.interactive_lock,
            sandbox_driver: self.sandbox_driver.clone(),
            aborted_by_user: st.aborted_by_user,
            attached: st.attached,
        }
    }

    pub fn is_command(&self) -> bool {
        self.origin != "shell"
    }

    pub fn is_locked(&self) -> bool {
        self.st().interactive_lock
    }

    /// Raw recent output (oldest first).
    pub fn scrollback(&self) -> Vec<u8> {
        let st = self.st();
        let (a, b) = st.ring.as_slices();
        [a, b].concat()
    }

    /// Normalized LLM-safe output, truncation flag, and exit status (if exited).
    pub fn command_output(
        &self,
        byte_limit: Option<usize>,
    ) -> (String, bool, Option<CommandExitStatus>) {
        let (raw, accum_truncated, exit) = {
            let st = self.st();
            let exit = (!st.running).then(|| CommandExitStatus {
                exit_code: st.exit_code,
                signal: st.signal.clone(),
                aborted_by_user: st.aborted_by_user,
            });
            (st.accum.clone(), st.accum_truncated, exit)
        };
        let normalized = normalize_pty_output(&raw);
        let limit = byte_limit.or(self.output_byte_limit);
        let (text, trimmed) = match limit {
            Some(max) => truncate_from_start(&normalized, max),
            None => (normalized, false),
        };
        (text, accum_truncated || trimmed, exit)
    }

    pub fn write(&self, bytes: &[u8]) -> std::io::Result<()> {
        if !self.st().running {
            return Ok(());
        }
        let mut w = self.writer.lock().unwrap_or_else(|e| e.into_inner());
        w.write_all(bytes)?;
        w.flush()
    }

    pub fn resize(&self, cols: u16, rows: u16) {
        let cols = cols.clamp(2, 1000);
        let rows = rows.clamp(1, 500);
        {
            let mut st = self.st();
            if st.cols == cols && st.rows == rows {
                return;
            }
            st.cols = cols;
            st.rows = rows;
        }
        let _ = self
            .master
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .resize(PtySize {
                rows,
                cols,
                pixel_width: 0,
                pixel_height: 0,
            });
    }

    /// Ends the process and its process group immediately (`SIGHUP` + `SIGKILL`).
    pub fn kill(&self) {
        #[cfg(unix)]
        if let Some(pid) = self.pid {
            // SAFETY: plain syscalls; the child leads its own session/process group (setsid).
            unsafe {
                libc::killpg(pid as libc::pid_t, libc::SIGHUP);
                libc::killpg(pid as libc::pid_t, libc::SIGKILL);
            }
        }
        let _ = self.killer.lock().unwrap_or_else(|e| e.into_inner()).kill();
        self.done.cancel();
    }

    /// Graceful process-group stop (`SIGTERM` -> grace period -> `SIGKILL`) for command PTYs.
    pub fn stop_gracefully(self: &Arc<Self>, by_user: bool) {
        {
            let mut st = self.st();
            if !st.running {
                return;
            }
            if by_user {
                st.aborted_by_user = true;
            }
        }
        #[cfg(unix)]
        if let Some(pid) = self.pid {
            // SAFETY: plain syscall to the child's process group.
            unsafe {
                libc::killpg(pid as libc::pid_t, libc::SIGTERM);
            }
            let term = Arc::clone(self);
            std::thread::Builder::new()
                .name(format!("oort-pty-kill-{}", self.id))
                .spawn(move || {
                    for _ in 0..10 {
                        if !term.st().running {
                            return;
                        }
                        std::thread::sleep(Duration::from_millis(30));
                    }
                    if term.st().running {
                        term.kill();
                    }
                })
                .ok();
            return;
        }
        self.kill();
    }

    fn append(&self, bytes: &[u8]) {
        let mut st = self.st();
        st.last_active = Instant::now();
        st.last_output_at_ms = now_ms();
        let ring = &mut st.ring;
        if bytes.len() >= SCROLLBACK_BYTES {
            ring.clear();
            ring.extend(&bytes[bytes.len() - SCROLLBACK_BYTES..]);
        } else {
            let overflow = (ring.len() + bytes.len()).saturating_sub(SCROLLBACK_BYTES);
            ring.drain(..overflow);
            ring.extend(bytes);
        }
        if self.is_command() {
            if bytes.len() >= MAX_COMMAND_ACCUM_BYTES {
                st.accum.clear();
                st.accum
                    .extend_from_slice(&bytes[bytes.len() - MAX_COMMAND_ACCUM_BYTES..]);
                st.accum_truncated = true;
            } else {
                let overflow =
                    (st.accum.len() + bytes.len()).saturating_sub(MAX_COMMAND_ACCUM_BYTES);
                if overflow > 0 {
                    st.accum.drain(..overflow);
                    st.accum_truncated = true;
                }
                st.accum.extend_from_slice(bytes);
            }
        }
    }
}

/// What a new user terminal runs.
pub enum TerminalTarget {
    Local {
        dir: std::path::PathBuf,
    },
    Ssh {
        target: oort_tools::SshTarget,
        dir: String,
    },
}

pub struct OpenRequest {
    pub session_id: String,
    pub root: String,
    pub target: TerminalTarget,
    pub cols: u16,
    pub rows: u16,
}

/// The in-memory registry of open terminals (user shells + managed command PTYs).
pub struct TerminalManager {
    terms: Mutex<BTreeMap<String, Arc<Terminal>>>,
    next: AtomicU64,
    reaper: std::sync::Once,
    /// `--public-url`: an extra allowed browser origin.
    public_url: Mutex<Option<String>>,
    /// Notified whenever a terminal is created, updated, or removed.
    on_change: Mutex<Option<ChangeCallback>>,
}

impl Default for TerminalManager {
    fn default() -> Self {
        Self {
            terms: Mutex::default(),
            next: AtomicU64::new(0),
            reaper: std::sync::Once::new(),
            public_url: Mutex::default(),
            on_change: Mutex::default(),
        }
    }
}

impl TerminalManager {
    pub fn set_public_url(&self, url: Option<String>) {
        *self.public_url.lock().unwrap_or_else(|e| e.into_inner()) = url;
    }

    pub fn public_url(&self) -> Option<String> {
        self.public_url
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub fn set_on_change(&self, cb: ChangeCallback) {
        *self.on_change.lock().unwrap_or_else(|e| e.into_inner()) = Some(cb);
    }

    fn notify(&self, info: &TerminalInfo, removed: bool) {
        let cb = self
            .on_change
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        if let Some(cb) = cb {
            cb(info, removed);
        }
    }

    pub fn config(&self) -> TerminalConfigView {
        TerminalConfigView {
            max_terminals: MAX_TERMINALS,
            max_per_session: MAX_PER_SESSION,
            scrollback_bytes: SCROLLBACK_BYTES,
        }
    }

    fn map(&self) -> std::sync::MutexGuard<'_, BTreeMap<String, Arc<Terminal>>> {
        self.terms.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn get(&self, term_id: &str) -> Option<Arc<Terminal>> {
        self.map().get(term_id).cloned()
    }

    pub fn list(&self, session_id: Option<&str>) -> Vec<TerminalInfo> {
        self.map()
            .values()
            .filter(|t| session_id.is_none_or(|s| t.session_id == s))
            .map(|t| t.info())
            .collect()
    }

    pub fn close(&self, term_id: &str) -> bool {
        let t = self.map().remove(term_id);
        if let Some(t) = &t {
            t.kill();
            self.notify(&t.info(), true);
        }
        t.is_some()
    }

    pub fn close_session(&self, session_id: &str) {
        let gone: Vec<_> = {
            let mut m = self.map();
            let ids: Vec<String> = m
                .values()
                .filter(|t| t.session_id == session_id)
                .map(|t| t.id.clone())
                .collect();
            ids.iter().filter_map(|id| m.remove(id)).collect()
        };
        for t in gone {
            t.kill();
            self.notify(&t.info(), true);
        }
    }

    pub fn close_all(&self) {
        let all = std::mem::take(&mut *self.map());
        for t in all.into_values() {
            t.kill();
        }
    }

    /// Prunes oldest exited command/ACP tabs for `session_id` beyond `MAX_RETAINED_EXITED_COMMANDS`.
    fn prune_exited_commands(&self, session_id: &str) {
        let removed: Vec<Arc<Terminal>> = {
            let mut m = self.map();
            let mut exited: Vec<(i64, String)> = m
                .values()
                .filter(|t| t.session_id == session_id && t.is_command() && !t.st().running)
                .map(|t| (t.created_at_ms, t.id.clone()))
                .collect();
            if exited.len() <= MAX_RETAINED_EXITED_COMMANDS {
                return;
            }
            exited.sort_by_key(|(ts, _)| *ts);
            let drop_n = exited.len() - MAX_RETAINED_EXITED_COMMANDS;
            exited
                .into_iter()
                .take(drop_n)
                .filter_map(|(_, id)| m.remove(&id))
                .collect()
        };
        for t in removed {
            self.notify(&t.info(), true);
        }
    }

    /// Closes idle terminals nobody watches, and forgets exited user shells nobody watches.
    pub fn sweep(&self, idle: Duration) {
        let gone: Vec<_> = {
            let mut m = self.map();
            let ids: Vec<String> = m
                .values()
                .filter(|t| {
                    let st = t.st();
                    if st.attached > 0 {
                        return false;
                    }
                    if t.is_command() {
                        // Exited command tabs stay inspectable until idle timeout or cap pruning.
                        !st.running && st.released && st.last_active.elapsed() >= idle
                    } else {
                        !st.running || st.last_active.elapsed() >= idle
                    }
                })
                .map(|t| t.id.clone())
                .collect();
            ids.iter().filter_map(|id| m.remove(id)).collect()
        };
        for t in gone {
            t.kill();
            self.notify(&t.info(), true);
        }
    }

    fn start_reaper(self: &Arc<Self>) {
        let weak = Arc::downgrade(self);
        self.reaper.call_once(|| {
            tokio::spawn(async move {
                let mut tick = tokio::time::interval(Duration::from_secs(60));
                tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
                loop {
                    tick.tick().await;
                    let Some(me) = weak.upgrade() else { return };
                    me.sweep(IDLE_TIMEOUT);
                }
            });
        });
    }

    /// Spawns a user shell on a new PTY.
    pub fn open(self: &Arc<Self>, req: OpenRequest) -> Result<Arc<Terminal>, ApiError> {
        {
            let m = self.map();
            let shell_count = m.values().filter(|t| !t.is_command()).count();
            if shell_count >= MAX_TERMINALS {
                return Err(ApiError::Conflict(format!(
                    "at most {MAX_TERMINALS} terminals can be open on this server; close one first"
                )));
            }
            if m.values()
                .filter(|t| !t.is_command() && t.session_id == req.session_id)
                .count()
                >= MAX_PER_SESSION
            {
                return Err(ApiError::Conflict(format!(
                    "at most {MAX_PER_SESSION} terminals can be open per chat; close one first"
                )));
            }
        }
        self.start_reaper();

        let cols = if req.cols == 0 {
            DEFAULT_COLS
        } else {
            req.cols
        }
        .clamp(2, 1000);
        let rows = if req.rows == 0 {
            DEFAULT_ROWS
        } else {
            req.rows
        }
        .clamp(1, 500);
        let (cmd, kind, ssh_host, cwd, program, label) = build_command(&req.target);

        let term = self.spawn_pty(SpawnPtyParams {
            session_id: req.session_id,
            root: req.root,
            label,
            kind,
            origin: "shell",
            tool_call_id: None,
            command: None,
            ssh_host,
            sandbox_driver: None,
            output_byte_limit: None,
            cwd,
            program,
            cols,
            rows,
            interactive_lock: false,
            cmd,
        })?;
        tracing::info!(term = %term.id, session = %term.session_id, program = %term.program, "terminal opened");
        Ok(term)
    }

    /// Spawns a managed command PTY (`run_command` or ACP `terminal/create`).
    pub fn spawn_command(
        self: &Arc<Self>,
        spec: CommandPtySpec,
    ) -> Result<Arc<Terminal>, ApiError> {
        self.start_reaper();
        let cols = if spec.cols == 0 {
            DEFAULT_CMD_COLS
        } else {
            spec.cols
        }
        .clamp(2, 1000);
        let rows = if spec.rows == 0 {
            DEFAULT_CMD_ROWS
        } else {
            spec.rows
        }
        .clamp(1, 500);

        let mut cmd = CommandBuilder::new(&spec.program);
        cmd.args(&spec.args);
        cmd.cwd(&spec.cwd);
        cmd.env("TERM", "xterm-256color");
        cmd.env("COLORTERM", "truecolor");
        cmd.env("PAGER", "cat");
        cmd.env("GIT_PAGER", "cat");
        cmd.env("OORT_TERMINAL", "1");
        for (k, v) in &spec.env {
            cmd.env(k, v);
        }

        let label = command_tab_label(&spec.command_display);
        let cwd = spec.cwd.display().to_string();
        let term = self.spawn_pty(SpawnPtyParams {
            session_id: spec.session_id,
            root: spec.root,
            label,
            kind: "local",
            origin: spec.origin.as_str(),
            tool_call_id: spec.tool_call_id,
            command: Some(spec.command_display),
            ssh_host: None,
            sandbox_driver: spec.sandbox_driver,
            output_byte_limit: spec.output_byte_limit,
            cwd,
            program: spec.program,
            cols,
            rows,
            interactive_lock: true,
            cmd,
        })?;
        tracing::info!(
            term = %term.id,
            session = %term.session_id,
            origin = %term.origin,
            "command terminal spawned"
        );
        Ok(term)
    }

    fn spawn_pty(self: &Arc<Self>, p: SpawnPtyParams) -> Result<Arc<Terminal>, ApiError> {
        let pty = native_pty_system()
            .openpty(PtySize {
                rows: p.rows,
                cols: p.cols,
                pixel_width: 0,
                pixel_height: 0,
            })
            .map_err(|e| ApiError::Internal(format!("openpty: {e}")))?;
        let mut child = pty
            .slave
            .spawn_command(p.cmd)
            .map_err(|e| ApiError::Internal(format!("spawn {}: {e}", p.program)))?;
        // The slave end belongs to the child now; holding it would keep EOF from arriving.
        drop(pty.slave);
        let reader = pty
            .master
            .try_clone_reader()
            .map_err(|e| ApiError::Internal(format!("pty reader: {e}")))?;
        let writer = pty
            .master
            .take_writer()
            .map_err(|e| ApiError::Internal(format!("pty writer: {e}")))?;
        let pid = child.process_id();
        let killer = child.clone_killer();

        let n = self.next.fetch_add(1, Ordering::Relaxed) + 1;
        let created = now_ms();
        let term = Arc::new(Terminal {
            id: format!("term_{n}"),
            session_id: p.session_id,
            root: p.root,
            label: p.label,
            kind: p.kind,
            origin: p.origin,
            tool_call_id: Mutex::new(p.tool_call_id),
            command: p.command,
            ssh_host: p.ssh_host,
            sandbox_driver: p.sandbox_driver,
            output_byte_limit: p.output_byte_limit,
            cwd: p.cwd,
            program: p.program,
            created_at_ms: created,
            pid,
            master: Mutex::new(pty.master),
            writer: Mutex::new(writer),
            killer: Mutex::new(killer),
            out: broadcast::channel(512).0,
            ctrl: broadcast::channel(64).0,
            state: Mutex::new(TermState {
                ring: VecDeque::new(),
                accum: Vec::new(),
                accum_truncated: false,
                running: true,
                exit_code: None,
                signal: None,
                interactive_lock: p.interactive_lock,
                aborted_by_user: false,
                released: false,
                attached: 0,
                last_active: Instant::now(),
                last_output_at_ms: created,
                cols: p.cols,
                rows: p.rows,
            }),
            done: CancellationToken::new(),
        });

        self.map().insert(term.id.clone(), Arc::clone(&term));
        self.notify(&term.info(), false);

        // Blocking PTY I/O runs on plain threads.
        let t = Arc::clone(&term);
        std::thread::Builder::new()
            .name(format!("oort-pty-read-{n}"))
            .spawn(move || pump(reader, &t))
            .map_err(|e| ApiError::Internal(e.to_string()))?;

        let t = Arc::clone(&term);
        let mgr = Arc::downgrade(self);
        std::thread::Builder::new()
            .name(format!("oort-pty-wait-{n}"))
            .spawn(move || {
                let status = child.wait().ok();
                let (code, signal) = match status {
                    Some(s) => {
                        let sig = s.signal().map(str::to_string);
                        let code = if sig.is_some() {
                            None
                        } else {
                            Some(s.exit_code() as i32)
                        };
                        (code, sig)
                    }
                    None => (None, None),
                };
                {
                    let mut st = t.st();
                    st.running = false;
                    st.exit_code = code;
                    st.signal = signal;
                    st.last_active = Instant::now();
                }
                t.done.cancel();
                if let Some(mgr) = mgr.upgrade() {
                    mgr.notify(&t.info(), false);
                    if t.is_command() {
                        mgr.prune_exited_commands(&t.session_id);
                    }
                }
            })
            .map_err(|e| ApiError::Internal(e.to_string()))?;

        Ok(term)
    }

    /// Binds a terminal to the tool call that shows it, so "Open in Terminal" finds it by call id.
    /// Returns false for an unknown terminal or one already bound to another call.
    pub fn set_tool_call_id(&self, term_id: &str, tool_call_id: &str) -> bool {
        let Some(t) = self.get(term_id) else {
            return false;
        };
        {
            let mut slot = t.tool_call_id.lock().unwrap_or_else(|e| e.into_inner());
            match slot.as_deref() {
                Some(id) if id == tool_call_id => return true,
                Some(_) => return false,
                None => *slot = Some(tool_call_id.to_string()),
            }
        }
        self.notify(&t.info(), false);
        true
    }

    /// Returns accumulated normalized output, truncation flag, and exit status (if exited).
    pub fn output(
        &self,
        term_id: &str,
        byte_limit: Option<usize>,
    ) -> Option<(String, bool, Option<CommandExitStatus>)> {
        let t = self.get(term_id)?;
        Some(t.command_output(byte_limit))
    }

    /// Awaits process exit and returns its exit status.
    pub async fn wait_for_exit(&self, term_id: &str) -> Option<CommandExitStatus> {
        let t = self.get(term_id)?;
        t.done.cancelled().await;
        let st = t.st();
        Some(CommandExitStatus {
            exit_code: st.exit_code,
            signal: st.signal.clone(),
            aborted_by_user: st.aborted_by_user,
        })
    }

    /// Kills a managed command PTY without closing its tab (keeps output inspectable).
    pub fn kill_command(&self, term_id: &str, by_user: bool) -> Option<TerminalInfo> {
        let t = self.get(term_id)?;
        t.stop_gracefully(by_user);
        let info = t.info();
        self.notify(&info, false);
        Some(info)
    }

    /// Detaches agent ownership of a command PTY; if `kill_if_running` is true and it is still
    /// running, stops it. Keeps the exited tab inspectable until closed or pruned.
    pub fn release(&self, term_id: &str, kill_if_running: bool) -> Option<TerminalInfo> {
        let t = self.get(term_id)?;
        let running = {
            let mut st = t.st();
            st.released = true;
            st.running
        };
        if kill_if_running && running {
            t.stop_gracefully(false);
        }
        let info = t.info();
        self.notify(&info, false);
        if t.is_command() && !info.running {
            self.prune_exited_commands(&t.session_id);
        }
        Some(info)
    }

    /// Toggles or sets `interactive_lock` on a terminal (Take over / Release lock).
    pub fn set_interactive_lock(
        &self,
        term_id: &str,
        locked: Option<bool>,
    ) -> Option<TerminalInfo> {
        let t = self.get(term_id)?;
        let new_locked = {
            let mut st = t.st();
            let next = locked.unwrap_or(!st.interactive_lock);
            st.interactive_lock = next;
            next
        };
        let frame = serde_json::json!({
            "type": "lock",
            "interactive_lock": new_locked,
        })
        .to_string();
        let _ = t.ctrl.send(frame);
        let info = t.info();
        self.notify(&info, false);
        Some(info)
    }
}

struct SpawnPtyParams {
    session_id: String,
    root: String,
    label: String,
    kind: &'static str,
    origin: &'static str,
    tool_call_id: Option<String>,
    command: Option<String>,
    ssh_host: Option<String>,
    sandbox_driver: Option<String>,
    output_byte_limit: Option<usize>,
    cwd: String,
    program: String,
    cols: u16,
    rows: u16,
    interactive_lock: bool,
    cmd: CommandBuilder,
}

/// Short tab title derived from a command string.
fn command_tab_label(cmd: &str) -> String {
    let first = cmd.lines().next().unwrap_or(cmd).trim();
    let mut out = String::new();
    for ch in first.chars().take(28) {
        out.push(ch);
    }
    if first.chars().count() > 28 {
        out.push('…');
    }
    if out.is_empty() {
        "command".to_string()
    } else {
        out
    }
}

// ----- CommandTerminalBackend adapter --------------------------------------------------------

struct ManagedTerminalHandleImpl {
    term: Arc<Terminal>,
    mgr: Arc<TerminalManager>,
}

#[async_trait]
impl ManagedCommandHandle for ManagedTerminalHandleImpl {
    fn term_id(&self) -> &str {
        &self.term.id
    }

    fn subscribe_chunks(&self) -> broadcast::Receiver<Vec<u8>> {
        let mut src = self.term.out.subscribe();
        let (tx, rx) = broadcast::channel(256);
        let done = self.term.done.clone();
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    chunk = src.recv() => match chunk {
                        Ok(bytes) => {
                            if tx.send(bytes.to_vec()).is_err() {
                                break;
                            }
                        }
                        Err(broadcast::error::RecvError::Lagged(_)) => {}
                        Err(broadcast::error::RecvError::Closed) => break,
                    },
                    _ = done.cancelled() => {
                        tokio::time::sleep(Duration::from_millis(25)).await;
                        while let Ok(bytes) = src.try_recv() {
                            let _ = tx.send(bytes.to_vec());
                        }
                        break;
                    }
                }
            }
        });
        rx
    }

    fn output(&self, byte_limit: Option<usize>) -> (String, bool, Option<CommandExitStatus>) {
        self.term.command_output(byte_limit)
    }

    async fn wait_for_exit(&self) -> CommandExitStatus {
        self.term.done.cancelled().await;
        let st = self.term.st();
        CommandExitStatus {
            exit_code: st.exit_code,
            signal: st.signal.clone(),
            aborted_by_user: st.aborted_by_user,
        }
    }

    fn kill(&self) {
        self.term.stop_gracefully(false);
    }

    fn release(&self) {
        let _ = self.mgr.release(&self.term.id, false);
    }
}

/// Wrapper implementing [`CommandTerminalBackend`] over an `Arc<TerminalManager>`.
pub struct TerminalBackendAdapter(pub Arc<TerminalManager>);

#[async_trait]
impl CommandTerminalBackend for TerminalBackendAdapter {
    async fn spawn_command(
        &self,
        spec: CommandPtySpec,
    ) -> Result<Arc<dyn ManagedCommandHandle>, ToolError> {
        let term = self
            .0
            .spawn_command(spec)
            .map_err(|e| ToolError::Failed(e.to_string()))?;
        Ok(Arc::new(ManagedTerminalHandleImpl {
            term,
            mgr: Arc::clone(&self.0),
        }))
    }
}

fn pump(mut reader: Box<dyn Read + Send>, t: &Terminal) {
    let mut buf = [0u8; 8192];
    loop {
        match reader.read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                t.append(&buf[..n]);
                let _ = t.out.send(Bytes::copy_from_slice(&buf[..n]));
            }
        }
    }
}

type Built = (
    CommandBuilder,
    &'static str,
    Option<String>,
    String,
    String,
    String,
);

fn build_command(target: &TerminalTarget) -> Built {
    match target {
        TerminalTarget::Local { dir } => {
            let shell = default_shell();
            let mut cmd = CommandBuilder::new(&shell);
            #[cfg(unix)]
            cmd.arg("-l");
            cmd.cwd(dir);
            cmd.env("TERM", "xterm-256color");
            cmd.env("COLORTERM", "truecolor");
            cmd.env("OORT_TERMINAL", "1");
            let program = std::path::Path::new(&shell)
                .file_name()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or(shell.clone());
            let cwd = dir.display().to_string();
            let label = format!("local · {}", short_path(&cwd));
            (cmd, "local", None, cwd, program, label)
        }
        TerminalTarget::Ssh { target, dir } => {
            let mut cmd = CommandBuilder::new("ssh");
            cmd.args(target.interactive_args(dir));
            cmd.env("TERM", "xterm-256color");
            let program = format!("ssh -tt {}", target.name);
            let label = format!("ssh · {}", target.name);
            (
                cmd,
                "ssh",
                Some(target.name.clone()),
                dir.clone(),
                program,
                label,
            )
        }
    }
}

fn default_shell() -> String {
    #[cfg(unix)]
    {
        std::env::var("SHELL")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| "/bin/sh".into())
    }
    #[cfg(not(unix))]
    {
        std::env::var("COMSPEC").unwrap_or_else(|_| "cmd.exe".into())
    }
}

/// `/home/me/oort` → `~/oort`.
fn short_path(p: &str) -> String {
    if let Some(home) = std::env::var_os("HOME").map(|h| h.to_string_lossy().into_owned())
        && !home.is_empty()
        && let Some(rest) = p.strip_prefix(&home)
        && (rest.is_empty() || rest.starts_with('/'))
    {
        return format!("~{rest}");
    }
    p.to_string()
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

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

async fn get_config(State(m): State<AppState>) -> Json<TerminalConfigView> {
    Json(m.terminals().config())
}

#[derive(Debug, Deserialize)]
struct ListQuery {
    session_id: Option<String>,
}

async fn list(State(m): State<AppState>, Query(q): Query<ListQuery>) -> Json<Vec<TerminalInfo>> {
    Json(m.terminals().list(q.session_id.as_deref()))
}

#[derive(Debug, Default, Deserialize)]
struct CreateRequest {
    session_id: String,
    /// Root alias (default: the primary root).
    #[serde(default, alias = "root_id")]
    root: Option<String>,
    #[serde(default)]
    cols: u16,
    #[serde(default)]
    rows: u16,
}

async fn create(
    State(m): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<CreateRequest>,
) -> ApiResult<TerminalInfo> {
    check_origin(&m, &headers)?;
    let t = open_for_session(&m, &req).await?;
    Ok(Json(t.info()))
}

async fn open_for_session(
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

async fn delete_terminal(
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
struct TakeoverRequest {
    /// Set `false` to take over (unlock stdin), `true` to re-lock; omit to toggle.
    #[serde(default)]
    locked: Option<bool>,
}

async fn takeover(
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

async fn kill_terminal(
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

async fn release_terminal(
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
struct BufferView {
    term_id: String,
    /// Recent output with escape sequences removed.
    text: String,
    bytes: usize,
}

async fn buffer(State(m): State<AppState>, Path(term_id): Path<String>) -> ApiResult<BufferView> {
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
fn check_origin(m: &SessionManager, headers: &HeaderMap) -> Result<(), ApiError> {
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
fn same_origin_fetch(headers: &HeaderMap) -> bool {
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
struct WsQuery {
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
enum Control {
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

async fn ws(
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

async fn attach(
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

#[cfg(test)]
mod tests {
    use super::*;
    use oort_tools::CommandOrigin;

    #[test]
    fn plain_text_drops_escapes_and_applies_overwrites() {
        let raw =
            b"\x1b[1;32mok\x1b[0m done\r\nprogress 10%\rprogress 100%\n\x1b]0;title\x07$ lsx\x08\n";
        assert_eq!(plain_text(raw), "ok done\nprogress 100%\n$ ls\n");
    }

    #[test]
    fn origin_must_match_host_or_public_url() {
        let mut h = HeaderMap::new();
        h.insert("host", "127.0.0.1:3000".parse().unwrap());
        assert!(origin_allowed("http://127.0.0.1:3000", &h, None));
        assert!(!origin_allowed("http://evil.example", &h, None));
        assert!(!origin_allowed("http://127.0.0.1:4000", &h, None));
        assert!(origin_allowed(
            "https://oort.example",
            &h,
            Some("https://oort.example/")
        ));
        assert!(!origin_allowed("null", &h, None));
    }

    #[tokio::test]
    async fn local_terminal_echoes_and_exits() {
        if !cfg!(unix) {
            return;
        }
        let mgr = Arc::new(TerminalManager::default());
        let dir = std::env::temp_dir();
        let t = mgr
            .open(OpenRequest {
                session_id: "s1".into(),
                root: String::new(),
                target: TerminalTarget::Local { dir },
                cols: 80,
                rows: 24,
            })
            .expect("open");
        assert_eq!(mgr.list(Some("s1")).len(), 1);
        assert_eq!(t.info().origin, "shell");
        assert!(!t.info().interactive_lock);
        t.write(b"echo oort-$((40+2))\nexit 3\n").unwrap();
        tokio::time::timeout(Duration::from_secs(10), t.done.cancelled())
            .await
            .expect("shell exits");
        let mut text = String::new();
        for _ in 0..50 {
            text = plain_text(&t.scrollback());
            if text.contains("oort-42") {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(text.contains("oort-42"), "{text}");
        assert_eq!(t.info().exit_code, Some(3));
        mgr.sweep(IDLE_TIMEOUT);
        assert!(mgr.list(None).is_empty());
    }

    #[tokio::test]
    async fn command_pty_normalizes_output_and_defaults_locked() {
        if !cfg!(unix) {
            return;
        }
        let mgr = Arc::new(TerminalManager::default());
        let t = mgr
            .spawn_command(CommandPtySpec {
                session_id: "s-cmd".into(),
                root: String::new(),
                tool_call_id: Some("call_1".into()),
                command_display: "printf progress".into(),
                program: "sh".into(),
                args: vec![
                    "-c".into(),
                    "printf '\\033[32mhi\\033[0m\\r\\n10%%\\r100%%\\n'".into(),
                ],
                cwd: std::env::temp_dir(),
                env: vec![],
                cols: 120,
                rows: 36,
                sandbox_driver: Some("bwrap".into()),
                output_byte_limit: None,
                origin: CommandOrigin::Command,
            })
            .expect("spawn_command");
        let info = t.info();
        assert_eq!(info.origin, "command");
        assert!(info.interactive_lock);
        assert_eq!(info.tool_call_id.as_deref(), Some("call_1"));
        assert_eq!(info.sandbox_driver.as_deref(), Some("bwrap"));

        let exit = tokio::time::timeout(Duration::from_secs(10), mgr.wait_for_exit(&t.id))
            .await
            .expect("wait")
            .expect("status");
        assert_eq!(exit.exit_code, Some(0));
        assert!(!exit.aborted_by_user);

        // Give reader thread a moment to flush trailing bytes.
        let mut out = String::new();
        for _ in 0..30 {
            let (text, _, _) = mgr.output(&t.id, None).unwrap();
            out = text;
            if out.contains("100%") {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(out.contains("hi"), "got: {out:?}");
        assert!(out.contains("100%"), "got: {out:?}");
        assert!(!out.contains("\x1b["), "ANSI not stripped: {out:?}");
    }

    #[tokio::test]
    async fn command_pty_takeover_accepts_stdin_and_kill_aborts_gracefully() {
        if !cfg!(unix) {
            return;
        }
        let mgr = Arc::new(TerminalManager::default());
        // Interactive command waiting for stdin line.
        let t = mgr
            .spawn_command(CommandPtySpec {
                session_id: "s-takeover".into(),
                root: String::new(),
                tool_call_id: None,
                command_display: "read ans".into(),
                program: "sh".into(),
                args: vec![
                    "-c".into(),
                    "printf 'prompt: '; read ans; printf 'got=%s\\n' \"$ans\"".into(),
                ],
                cwd: std::env::temp_dir(),
                env: vec![],
                cols: 80,
                rows: 24,
                sandbox_driver: None,
                output_byte_limit: None,
                origin: CommandOrigin::Acp,
            })
            .expect("spawn");
        assert!(t.is_locked());
        let unlocked = mgr.set_interactive_lock(&t.id, Some(false)).unwrap();
        assert!(!unlocked.interactive_lock);
        t.write(b"yes\n").unwrap();
        let exit = tokio::time::timeout(Duration::from_secs(10), mgr.wait_for_exit(&t.id))
            .await
            .expect("wait")
            .expect("status");
        assert_eq!(exit.exit_code, Some(0));
        let mut out = String::new();
        for _ in 0..30 {
            out = mgr.output(&t.id, None).unwrap().0;
            if out.contains("got=yes") {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(out.contains("got=yes"), "got: {out:?}");

        // Now test per-command kill by user.
        let t2 = mgr
            .spawn_command(CommandPtySpec {
                session_id: "s-takeover".into(),
                root: String::new(),
                tool_call_id: None,
                command_display: "sleep 30".into(),
                program: "sh".into(),
                args: vec!["-c".into(), "echo started; sleep 30".into()],
                cwd: std::env::temp_dir(),
                env: vec![],
                cols: 80,
                rows: 24,
                sandbox_driver: None,
                output_byte_limit: None,
                origin: CommandOrigin::Command,
            })
            .expect("spawn sleep");
        tokio::time::sleep(Duration::from_millis(120)).await;
        let killed = mgr.kill_command(&t2.id, true).unwrap();
        assert!(killed.aborted_by_user);
        let exit2 = tokio::time::timeout(Duration::from_secs(10), mgr.wait_for_exit(&t2.id))
            .await
            .expect("killed exits")
            .expect("status");
        assert!(exit2.aborted_by_user);
    }
}

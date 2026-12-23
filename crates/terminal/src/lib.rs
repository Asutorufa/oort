//! Interactive PTY terminals and managed Command PTYs (#107, #127).
//!
//! `TerminalManager` unifies three PTY origins under one lifecycle:
//! - `"shell"`: user-opened login shell (local PTY or `ssh -tt`). Unlocked by default.
//! - `"command"`: native `run_command` tool call. Read-only (`interactive_lock = true`) by default
//!   until the user clicks **Take over**; supports per-command **Stop** without aborting the turn.
//! - `"acp"`: ACP `terminal/create|output|wait_for_exit|kill|release` delegation (#126, #127).
//!
//! The HTTP and WebSocket endpoints that show them are the server's (`terminal_api.rs`).

use std::collections::{BTreeMap, VecDeque};
use std::io::Write;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use bytes::Bytes;
use oort_agent::ToolError;
use oort_tools::{CommandExitStatus, CommandPtySpec, normalize_pty_output, truncate_from_start};
use portable_pty::{ChildKiller, CommandBuilder, MasterPty, PtySize, native_pty_system};
use serde::{Deserialize, Serialize};
use tokio::sync::broadcast;
use tokio_util::sync::CancellationToken;

mod backend;
#[cfg(test)]
mod tests;

pub use backend::TerminalBackendAdapter;
use backend::*;

/// Why a terminal could not be opened.
#[derive(Debug, thiserror::Error)]
pub enum TerminalError {
    /// Too many are open.
    #[error("{0}")]
    Conflict(String),
    #[error("{0}")]
    Internal(String),
}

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

pub type ChangeCallback = Arc<dyn Fn(&TerminalInfo, bool) + Send + Sync>;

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
    pub(crate) ring: VecDeque<u8>,
    pub(crate) accum: Vec<u8>,
    pub(crate) accum_truncated: bool,
    pub(crate) running: bool,
    pub(crate) exit_code: Option<i32>,
    pub(crate) signal: Option<String>,
    pub(crate) interactive_lock: bool,
    pub(crate) aborted_by_user: bool,
    pub(crate) released: bool,
    pub(crate) attached: usize,
    pub(crate) last_active: Instant,
    pub(crate) last_output_at_ms: i64,
    pub(crate) cols: u16,
    pub(crate) rows: u16,
}

pub struct Terminal {
    pub(crate) id: String,
    pub(crate) session_id: String,
    pub(crate) root: String,
    pub(crate) label: String,
    pub(crate) kind: &'static str,
    pub(crate) origin: &'static str,
    /// The tool call the terminal shows; ACP binds it after `terminal/create` (#133).
    pub(crate) tool_call_id: Mutex<Option<String>>,
    pub(crate) command: Option<String>,
    pub(crate) ssh_host: Option<String>,
    pub(crate) sandbox_driver: Option<String>,
    pub(crate) output_byte_limit: Option<usize>,
    pub(crate) cwd: String,
    pub(crate) program: String,
    pub(crate) created_at_ms: i64,
    pub(crate) pid: Option<u32>,
    pub(crate) master: Mutex<Box<dyn MasterPty + Send>>,
    pub(crate) writer: Mutex<Box<dyn Write + Send>>,
    pub(crate) killer: Mutex<Box<dyn ChildKiller + Send + Sync>>,
    pub(crate) out: broadcast::Sender<Bytes>,
    pub(crate) ctrl: broadcast::Sender<String>,
    pub(crate) state: Mutex<TermState>,
    /// Cancelled once the process has exited (or the terminal was closed).
    pub(crate) done: CancellationToken,
}

impl Terminal {
    pub(crate) fn st(&self) -> std::sync::MutexGuard<'_, TermState> {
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

    pub fn id(&self) -> &str {
        &self.id
    }

    /// Resolves once the process has exited (or the terminal was closed).
    pub async fn exited(&self) {
        self.done.cancelled().await;
    }

    /// Shows the terminal to one more viewer, until the [`Attachment`] is dropped.
    pub fn attach(self: &Arc<Self>) -> Attachment {
        // Subscribe before taking the scrollback so nothing falls between the two.
        let output = self.out.subscribe();
        let control = self.ctrl.subscribe();
        let backlog = self.scrollback();
        self.st().attached += 1;
        Attachment {
            output,
            control,
            backlog,
            term: Arc::clone(self),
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

    pub(crate) fn append(&self, bytes: &[u8]) {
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

/// A viewer's end of a terminal. A terminal with one is never closed for being idle.
pub struct Attachment {
    /// Raw PTY output from now on.
    pub output: broadcast::Receiver<Bytes>,
    /// JSON control frames (`lock`).
    pub control: broadcast::Receiver<String>,
    /// Recent output before `output` starts.
    pub backlog: Vec<u8>,
    term: Arc<Terminal>,
}

impl Drop for Attachment {
    fn drop(&mut self) {
        let mut st = self.term.st();
        st.attached = st.attached.saturating_sub(1);
        st.last_active = Instant::now();
    }
}

/// Terminal output as plain text: escape sequences dropped, carriage-return overwrites and
/// backspaces applied, so it reads like the screen did.
pub fn plain_text(raw: &[u8]) -> String {
    normalize_pty_output(raw)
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

    pub(crate) fn notify(&self, info: &TerminalInfo, removed: bool) {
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

    pub(crate) fn map(&self) -> std::sync::MutexGuard<'_, BTreeMap<String, Arc<Terminal>>> {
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
    pub(crate) fn prune_exited_commands(&self, session_id: &str) {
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

    pub(crate) fn start_reaper(self: &Arc<Self>) {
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
    pub fn open(self: &Arc<Self>, req: OpenRequest) -> Result<Arc<Terminal>, TerminalError> {
        {
            let m = self.map();
            let shell_count = m.values().filter(|t| !t.is_command()).count();
            if shell_count >= MAX_TERMINALS {
                return Err(TerminalError::Conflict(format!(
                    "at most {MAX_TERMINALS} terminals can be open on this server; close one first"
                )));
            }
            if m.values()
                .filter(|t| !t.is_command() && t.session_id == req.session_id)
                .count()
                >= MAX_PER_SESSION
            {
                return Err(TerminalError::Conflict(format!(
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
    ) -> Result<Arc<Terminal>, TerminalError> {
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

    fn spawn_pty(self: &Arc<Self>, p: SpawnPtyParams) -> Result<Arc<Terminal>, TerminalError> {
        let pty = native_pty_system()
            .openpty(PtySize {
                rows: p.rows,
                cols: p.cols,
                pixel_width: 0,
                pixel_height: 0,
            })
            .map_err(|e| TerminalError::Internal(format!("openpty: {e}")))?;
        let mut child = pty
            .slave
            .spawn_command(p.cmd)
            .map_err(|e| TerminalError::Internal(format!("spawn {}: {e}", p.program)))?;
        // The slave end belongs to the child now; holding it would keep EOF from arriving.
        drop(pty.slave);
        let reader = pty
            .master
            .try_clone_reader()
            .map_err(|e| TerminalError::Internal(format!("pty reader: {e}")))?;
        let writer = pty
            .master
            .take_writer()
            .map_err(|e| TerminalError::Internal(format!("pty writer: {e}")))?;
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
            .map_err(|e| TerminalError::Internal(e.to_string()))?;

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
            .map_err(|e| TerminalError::Internal(e.to_string()))?;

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

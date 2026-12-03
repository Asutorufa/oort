//! Interactive PTY terminals for the chat's terminal drawer (#107).
//!
//! A terminal is opened by the user (never by the model) for one session and one of its
//! workspace roots: a local root gets a login shell on a local PTY (`portable-pty`), an SSH
//! root gets `ssh -tt` over the host's shared `ControlMaster` connection. Terminals live in
//! memory only; they outlive a browser tab (a reconnect replays the recent output) and end on
//! exit, on close, when their session is deleted, after an idle timeout, or at shutdown.
//!
//! The agent has no way to write into a terminal: its commands keep going through
//! `run_command`, approvals and the OS sandbox.
//!
//! - `GET    /api/terminal/config`
//! - `GET    /api/terminal/sessions?session_id=…`
//! - `POST   /api/terminal/sessions` `{ session_id, root?, cols?, rows? }`
//! - `DELETE /api/terminal/sessions/{term_id}`
//! - `GET    /api/terminal/sessions/{term_id}/buffer` (recent output as plain text)
//! - `GET    /api/terminal/ws?term_id=…` (or `?session_id=…&root=…` to open one): binary frames
//!   carry raw PTY bytes both ways; text frames carry JSON control messages
//!   (`resize {cols, rows}`, `ping`/`pong`, `hello`, `exit {code}`).

use std::collections::{BTreeMap, VecDeque};
use std::io::{Read, Write};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::Router;
use axum::body::Bytes;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Json, Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use futures_util::{SinkExt, StreamExt};
use portable_pty::{ChildKiller, CommandBuilder, MasterPty, PtySize, native_pty_system};
use serde::{Deserialize, Serialize};
use tokio::sync::broadcast;
use tokio_util::sync::CancellationToken;

use crate::api::ApiError;
use crate::manager::SessionManager;

type AppState = Arc<SessionManager>;
type ApiResult<T> = Result<Json<T>, ApiError>;

/// Terminals open at once on this server.
pub const MAX_TERMINALS: usize = 8;
/// Terminals open at once for one chat session.
pub const MAX_PER_SESSION: usize = 4;
/// Recent output kept per terminal (replayed on reconnect, offered to "Send to Chat").
pub const SCROLLBACK_BYTES: usize = 64 * 1024;
/// A terminal nobody is attached to is closed after this long without output.
pub const IDLE_TIMEOUT: Duration = Duration::from_secs(30 * 60);

const DEFAULT_COLS: u16 = 100;
const DEFAULT_ROWS: u16 = 24;

// ----- manager -------------------------------------------------------------------------------

/// What the UI shows for one terminal tab.
#[derive(Debug, Clone, Serialize)]
pub struct TerminalInfo {
    pub term_id: String,
    pub session_id: String,
    /// Root alias in a multi-root project (empty for a single-root workspace).
    pub root: String,
    /// `local · ~/oort`, `ssh · gpu-box`.
    pub label: String,
    /// `local` or `ssh`.
    pub kind: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ssh_host: Option<String>,
    /// Working directory the shell started in (remote path for SSH).
    pub cwd: String,
    /// `zsh`, `ssh -tt gpu-box`, …
    pub program: String,
    pub cols: u16,
    pub rows: u16,
    pub created_at_ms: i64,
    pub running: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
    /// Browser connections currently attached.
    pub attached: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct TerminalConfigView {
    pub enabled: bool,
    pub max_terminals: usize,
    pub max_per_session: usize,
    pub scrollback_bytes: usize,
}

struct TermState {
    ring: VecDeque<u8>,
    running: bool,
    exit_code: Option<i32>,
    attached: usize,
    last_active: Instant,
    cols: u16,
    rows: u16,
}

pub struct Terminal {
    id: String,
    session_id: String,
    root: String,
    label: String,
    kind: &'static str,
    ssh_host: Option<String>,
    cwd: String,
    program: String,
    created_at_ms: i64,
    pid: Option<u32>,
    master: Mutex<Box<dyn MasterPty + Send>>,
    writer: Mutex<Box<dyn Write + Send>>,
    killer: Mutex<Box<dyn ChildKiller + Send + Sync>>,
    out: broadcast::Sender<Bytes>,
    state: Mutex<TermState>,
    /// Cancelled once the shell has exited (or the terminal was closed).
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
            kind: self.kind,
            ssh_host: self.ssh_host.clone(),
            cwd: self.cwd.clone(),
            program: self.program.clone(),
            cols: st.cols,
            rows: st.rows,
            created_at_ms: self.created_at_ms,
            running: st.running,
            exit_code: st.exit_code,
            attached: st.attached,
        }
    }

    /// Raw recent output (oldest first).
    pub fn scrollback(&self) -> Vec<u8> {
        let st = self.st();
        let (a, b) = st.ring.as_slices();
        [a, b].concat()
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

    /// Ends the shell and everything it started (its process group).
    pub fn kill(&self) {
        #[cfg(unix)]
        if let Some(pid) = self.pid {
            // SAFETY: plain syscalls; the shell leads its own session/process group (setsid).
            unsafe {
                libc::killpg(pid as libc::pid_t, libc::SIGHUP);
                libc::killpg(pid as libc::pid_t, libc::SIGKILL);
            }
        }
        let _ = self.killer.lock().unwrap_or_else(|e| e.into_inner()).kill();
        self.done.cancel();
    }

    fn append(&self, bytes: &[u8]) {
        let mut st = self.st();
        st.last_active = Instant::now();
        let ring = &mut st.ring;
        if bytes.len() >= SCROLLBACK_BYTES {
            ring.clear();
            ring.extend(&bytes[bytes.len() - SCROLLBACK_BYTES..]);
        } else {
            let overflow = (ring.len() + bytes.len()).saturating_sub(SCROLLBACK_BYTES);
            ring.drain(..overflow);
            ring.extend(bytes);
        }
    }
}

/// What a new terminal runs.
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

/// The in-memory registry of open terminals.
pub struct TerminalManager {
    enabled: std::sync::atomic::AtomicBool,
    terms: Mutex<BTreeMap<String, Arc<Terminal>>>,
    next: AtomicU64,
    reaper: std::sync::Once,
    /// `OORT_PUBLIC_URL`: an extra allowed browser origin.
    public_url: Mutex<Option<String>>,
}

impl Default for TerminalManager {
    fn default() -> Self {
        Self {
            enabled: std::sync::atomic::AtomicBool::new(true),
            terms: Mutex::default(),
            next: AtomicU64::new(0),
            reaper: std::sync::Once::new(),
            public_url: Mutex::default(),
        }
    }
}

impl TerminalManager {
    pub fn new(enabled: bool) -> Self {
        let m = Self::default();
        m.set_enabled(enabled);
        m
    }

    pub fn set_public_url(&self, url: Option<String>) {
        *self.public_url.lock().unwrap_or_else(|e| e.into_inner()) = url;
    }

    pub fn public_url(&self) -> Option<String> {
        self.public_url
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub fn enabled(&self) -> bool {
        self.enabled.load(Ordering::Relaxed)
    }

    /// Turning terminals off also closes the open ones.
    pub fn set_enabled(&self, on: bool) {
        self.enabled.store(on, Ordering::Relaxed);
        if !on {
            self.close_all();
        }
    }

    pub fn config(&self) -> TerminalConfigView {
        TerminalConfigView {
            enabled: self.enabled(),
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
        }
    }

    pub fn close_all(&self) {
        let all = std::mem::take(&mut *self.map());
        for t in all.into_values() {
            t.kill();
        }
    }

    /// Closes idle terminals nobody watches, and forgets exited ones nobody watches.
    pub fn sweep(&self, idle: Duration) {
        let gone: Vec<_> = {
            let mut m = self.map();
            let ids: Vec<String> = m
                .values()
                .filter(|t| {
                    let st = t.st();
                    st.attached == 0 && (!st.running || st.last_active.elapsed() >= idle)
                })
                .map(|t| t.id.clone())
                .collect();
            ids.iter().filter_map(|id| m.remove(id)).collect()
        };
        for t in gone {
            t.kill();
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

    /// Spawns a shell on a new PTY.
    pub fn open(self: &Arc<Self>, req: OpenRequest) -> Result<Arc<Terminal>, ApiError> {
        if !self.enabled() {
            return Err(ApiError::Conflict(
                "the terminal is disabled on this server (OORT_TERMINAL_ENABLED)".into(),
            ));
        }
        {
            let m = self.map();
            if m.len() >= MAX_TERMINALS {
                return Err(ApiError::Conflict(format!(
                    "at most {MAX_TERMINALS} terminals can be open on this server; close one first"
                )));
            }
            if m.values()
                .filter(|t| t.session_id == req.session_id)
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

        let pty = native_pty_system()
            .openpty(PtySize {
                rows,
                cols,
                pixel_width: 0,
                pixel_height: 0,
            })
            .map_err(|e| ApiError::Internal(format!("openpty: {e}")))?;
        let mut child = pty
            .slave
            .spawn_command(cmd)
            .map_err(|e| ApiError::Internal(format!("spawn {program}: {e}")))?;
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
        let term = Arc::new(Terminal {
            id: format!("term_{n}"),
            session_id: req.session_id,
            root: req.root,
            label,
            kind,
            ssh_host,
            cwd,
            program,
            created_at_ms: now_ms(),
            pid,
            master: Mutex::new(pty.master),
            writer: Mutex::new(writer),
            killer: Mutex::new(killer),
            out: broadcast::channel(512).0,
            state: Mutex::new(TermState {
                ring: VecDeque::new(),
                running: true,
                exit_code: None,
                attached: 0,
                last_active: Instant::now(),
                cols,
                rows,
            }),
            done: CancellationToken::new(),
        });

        // Blocking PTY I/O runs on plain threads.
        let t = Arc::clone(&term);
        std::thread::Builder::new()
            .name(format!("oort-pty-read-{n}"))
            .spawn(move || pump(reader, &t))
            .map_err(|e| ApiError::Internal(e.to_string()))?;
        let t = Arc::clone(&term);
        std::thread::Builder::new()
            .name(format!("oort-pty-wait-{n}"))
            .spawn(move || {
                let code = child.wait().ok().map(|s| s.exit_code() as i32);
                {
                    let mut st = t.st();
                    st.running = false;
                    st.exit_code = code;
                }
                t.done.cancel();
            })
            .map_err(|e| ApiError::Internal(e.to_string()))?;

        self.map().insert(term.id.clone(), Arc::clone(&term));
        tracing::info!(term = %term.id, session = %term.session_id, program = %term.program, "terminal opened");
        Ok(term)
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
    let s = String::from_utf8_lossy(raw);
    let mut out = String::with_capacity(s.len());
    let mut line = String::new();
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\x1b' => match chars.peek() {
                // CSI: parameters and intermediates, then one final byte.
                Some('[') => {
                    chars.next();
                    for c in chars.by_ref() {
                        if ('@'..='~').contains(&c) {
                            break;
                        }
                    }
                }
                // OSC / DCS / …: up to BEL or ST.
                Some(']' | 'P' | '_' | '^' | 'X') => {
                    chars.next();
                    while let Some(c) = chars.next() {
                        if c == '\x07' {
                            break;
                        }
                        if c == '\x1b' && chars.peek() == Some(&'\\') {
                            chars.next();
                            break;
                        }
                    }
                }
                // Two-character escape (charset selection takes one more).
                Some('(' | ')' | '*' | '+') => {
                    chars.next();
                    chars.next();
                }
                Some(_) => {
                    chars.next();
                }
                None => {}
            },
            '\r' => {
                if chars.peek() != Some(&'\n') {
                    line.clear();
                }
            }
            '\n' => {
                out.push_str(line.trim_end());
                out.push('\n');
                line.clear();
            }
            '\x08' => {
                line.pop();
            }
            '\t' => line.push(c),
            c if c.is_control() => {}
            c => line.push(c),
        }
    }
    out.push_str(line.trim_end());
    out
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
    if !m.terminals().enabled() {
        return Err(ApiError::Conflict(
            "the terminal is disabled on this server (OORT_TERMINAL_ENABLED)".into(),
        ));
    }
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

/// Rejects cross-site requests (Cross-Site WebSocket Hijacking): a browser's `Origin` must
/// name this server, the way it was reached or its configured public URL.
fn check_origin(m: &SessionManager, headers: &HeaderMap) -> Result<(), ApiError> {
    let Some(origin) = headers.get("origin").and_then(|v| v.to_str().ok()) else {
        // Not a browser request (curl, tests): nothing a page could forge.
        return Ok(());
    };
    if origin_allowed(origin, headers, m.terminals().public_url().as_deref()) {
        Ok(())
    } else {
        Err(ApiError::Forbidden(format!(
            "origin {origin} may not open terminals on this server"
        )))
    }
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
    upgrade.on_upgrade(move |socket| attach(socket, term, closing))
}

async fn attach(socket: WebSocket, term: Arc<Terminal>, closing: CancellationToken) {
    // Subscribe before taking the scrollback so nothing falls between the two.
    let mut rx = term.out.subscribe();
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
            _ = term.done.cancelled() => {
                // Let the reader thread hand over the last bytes the shell wrote.
                tokio::time::sleep(Duration::from_millis(50)).await;
                while let Ok(bytes) = rx.try_recv() {
                    if tx.send(Message::Binary(bytes)).await.is_err() {
                        break;
                    }
                }
                let code = term.st().exit_code;
                let msg = serde_json::json!({ "type": "exit", "code": code });
                let _ = tx.send(Message::Text(msg.to_string().into())).await;
                break;
            }
            msg = inbound.next() => match msg {
                Some(Ok(Message::Binary(b))) => {
                    if term.write(&b).is_err() {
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
                        if term.write(data.as_bytes()).is_err() {
                            break;
                        }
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
        let mgr = Arc::new(TerminalManager::new(true));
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
        t.write(b"echo oort-$((40+2))\nexit 3\n").unwrap();
        tokio::time::timeout(Duration::from_secs(10), t.done.cancelled())
            .await
            .expect("shell exits");
        // The reader thread may still be handing over the last bytes.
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

    #[test]
    fn limits_and_disable() {
        let mgr = Arc::new(TerminalManager::new(false));
        let err = mgr
            .open(OpenRequest {
                session_id: "s".into(),
                root: String::new(),
                target: TerminalTarget::Local {
                    dir: std::env::temp_dir(),
                },
                cols: 0,
                rows: 0,
            })
            .err()
            .expect("disabled");
        assert!(matches!(err, ApiError::Conflict(_)));
    }
}

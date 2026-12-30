//! Starting terminals: user shells and managed commands, here, over SSH or on a remote node.

use std::collections::VecDeque;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use bytes::Bytes;
use oort_node_proto::client::NodeHandle;
use oort_node_proto::{Capability, ProcessSpec, Program, PtySize, StreamExit, StreamOpen};
use oort_tools::{CommandPtySpec, RemoteHost};
use portable_pty::CommandBuilder;
use tokio::sync::broadcast;
use tokio_util::sync::CancellationToken;

use crate::transport::{LocalPty, NodePty, PtyTransport};
use crate::{
    MAX_PER_SESSION, MAX_TERMINALS, TermState, Terminal, TerminalError, TerminalManager, now_ms,
};

const SHELL_SIZE: PtySize = PtySize {
    cols: 100,
    rows: 24,
};
const COMMAND_SIZE: PtySize = PtySize {
    cols: 120,
    rows: 36,
};
/// How long a killed remote process may take to say that it ended.
const KILL_WAIT: std::time::Duration = std::time::Duration::from_secs(5);

/// What a new user terminal runs.
pub enum TerminalTarget {
    Local {
        dir: std::path::PathBuf,
    },
    Ssh {
        target: oort_tools::SshTarget,
        dir: String,
    },
    /// The shell of the account `oort-node` runs as.
    Node {
        node: Arc<NodeHandle>,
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

/// Everything about a new terminal but how its process is reached.
struct Params {
    session_id: String,
    root: String,
    label: String,
    kind: &'static str,
    origin: &'static str,
    tool_call_id: Option<String>,
    command: Option<String>,
    host: Option<RemoteHost>,
    sandbox_driver: Option<String>,
    output_byte_limit: Option<usize>,
    cwd: String,
    program: String,
    size: PtySize,
    interactive_lock: bool,
}

/// `cols` × `rows` within limits; 0 takes the default.
fn size(cols: u16, rows: u16, default: PtySize) -> PtySize {
    let or = |n, d| if n == 0 { d } else { n };
    PtySize {
        cols: or(cols, default.cols).clamp(2, 1000),
        rows: or(rows, default.rows).clamp(1, 500),
    }
}

impl TerminalManager {
    fn check_capacity(&self, session_id: &str) -> Result<(), TerminalError> {
        let m = self.map();
        let shells = || m.values().filter(|t| !t.is_command());
        if shells().count() >= MAX_TERMINALS {
            return Err(TerminalError::Conflict(format!(
                "at most {MAX_TERMINALS} terminals can be open on this server; close one first"
            )));
        }
        if shells().filter(|t| t.session_id == session_id).count() >= MAX_PER_SESSION {
            return Err(TerminalError::Conflict(format!(
                "at most {MAX_PER_SESSION} terminals can be open per chat; close one first"
            )));
        }
        Ok(())
    }

    /// Spawns a user shell on a new PTY.
    pub async fn open(self: &Arc<Self>, req: OpenRequest) -> Result<Arc<Terminal>, TerminalError> {
        self.check_capacity(&req.session_id)?;
        self.start_reaper();
        let mut p = Params {
            session_id: req.session_id,
            root: req.root,
            label: String::new(),
            kind: "local",
            origin: "shell",
            tool_call_id: None,
            command: None,
            host: None,
            sandbox_driver: None,
            output_byte_limit: None,
            cwd: String::new(),
            program: String::new(),
            size: size(req.cols, req.rows, SHELL_SIZE),
            interactive_lock: false,
        };
        let term = match req.target {
            TerminalTarget::Local { dir } => {
                let shell = default_shell();
                let mut cmd = CommandBuilder::new(&shell);
                #[cfg(unix)]
                cmd.arg("-l");
                cmd.cwd(&dir);
                cmd.env("TERM", "xterm-256color");
                cmd.env("COLORTERM", "truecolor");
                cmd.env("OORT_TERMINAL", "1");
                p.program = std::path::Path::new(&shell)
                    .file_name()
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or(shell);
                p.cwd = dir.display().to_string();
                p.label = format!("local · {}", short_path(&p.cwd));
                self.spawn_local(p, cmd)?
            }
            TerminalTarget::Ssh { target, dir } => {
                let mut cmd = CommandBuilder::new("ssh");
                cmd.args(target.interactive_args(&dir));
                cmd.env("TERM", "xterm-256color");
                p.kind = "ssh";
                p.program = format!("ssh -tt {}", target.name);
                p.label = format!("ssh · {}", target.name);
                p.host = Some(RemoteHost::Ssh(target.name));
                p.cwd = dir;
                self.spawn_local(p, cmd)?
            }
            TerminalTarget::Node { node, dir } => {
                p.label = format!("node · {}", node.name());
                p.cwd.clone_from(&dir);
                let spec = ProcessSpec {
                    root: dir,
                    cwd: String::new(),
                    program: Program::LoginShell,
                    env: env(&[("OORT_TERMINAL", "1")]),
                    stdin: true,
                    pty: Some(p.size),
                };
                self.spawn_node(p, &node, spec).await?
            }
        };
        tracing::info!(term = %term.id, session = %term.session_id, program = %term.program, "terminal opened");
        Ok(term)
    }

    /// Spawns a managed command PTY (`run_command` or ACP `terminal/create`) on this machine.
    pub fn spawn_command(
        self: &Arc<Self>,
        spec: CommandPtySpec,
    ) -> Result<Arc<Terminal>, TerminalError> {
        self.start_reaper();
        let mut cmd = CommandBuilder::new(&spec.program);
        cmd.args(&spec.args);
        cmd.cwd(&spec.cwd);
        cmd.env("TERM", "xterm-256color");
        cmd.env("COLORTERM", "truecolor");
        for (k, v) in COMMAND_ENV {
            cmd.env(k, v);
        }
        for (k, v) in &spec.env {
            cmd.env(k, v);
        }
        let term = self.spawn_local(command_params(spec), cmd)?;
        log_command(&term);
        Ok(term)
    }

    /// [`Self::spawn_command`], also for commands of a remote node.
    pub async fn spawn_any_command(
        self: &Arc<Self>,
        mut spec: CommandPtySpec,
    ) -> Result<Arc<Terminal>, TerminalError> {
        let Some(remote) = spec.remote.take() else {
            return self.spawn_command(spec);
        };
        self.start_reaper();
        let mut vars = env(COMMAND_ENV);
        vars.extend(std::mem::take(&mut spec.env));
        let p = command_params(spec);
        let spec = ProcessSpec {
            root: remote.root,
            cwd: remote.cwd,
            program: Program::Shell {
                command: remote.command,
            },
            env: vars,
            stdin: true,
            pty: Some(p.size),
        };
        let term = self.spawn_node(p, &remote.node, spec).await?;
        log_command(&term);
        Ok(term)
    }

    fn spawn_local(
        self: &Arc<Self>,
        p: Params,
        cmd: CommandBuilder,
    ) -> Result<Arc<Terminal>, TerminalError> {
        let (pty, mut reader, mut child) = LocalPty::spawn(cmd, p.size)
            .map_err(|e| TerminalError::Internal(format!("{}: {e}", p.program)))?;
        let term = self.register(p, Box::new(pty));

        // Blocking PTY I/O runs on plain threads.
        let t = Arc::clone(&term);
        std::thread::Builder::new()
            .name(format!("oort-pty-read-{}", term.id))
            .spawn(move || {
                let mut buf = [0u8; 8192];
                while let Ok(n) = reader.read(&mut buf) {
                    if n == 0 {
                        break;
                    }
                    t.show(Bytes::copy_from_slice(&buf[..n]));
                }
            })
            .map_err(|e| TerminalError::Internal(e.to_string()))?;

        let t = Arc::clone(&term);
        let mgr = Arc::downgrade(self);
        std::thread::Builder::new()
            .name(format!("oort-pty-wait-{}", term.id))
            .spawn(move || {
                let exit = child.wait().map_or_else(
                    |_| StreamExit::default(),
                    |s| {
                        let signal = s.signal().map(str::to_string);
                        StreamExit {
                            exit_code: signal.is_none().then(|| s.exit_code() as i32),
                            signal,
                        }
                    },
                );
                ended(&t, exit, &mgr);
            })
            .map_err(|e| TerminalError::Internal(e.to_string()))?;
        Ok(term)
    }

    async fn spawn_node(
        self: &Arc<Self>,
        mut p: Params,
        node: &NodeHandle,
        spec: ProcessSpec,
    ) -> Result<Arc<Terminal>, TerminalError> {
        let failed = |e: oort_node_proto::RemoteError| TerminalError::Conflict(e.message);
        node.require(Capability::Pty).map_err(failed)?;
        let mut stream = node.open(StreamOpen::Process(spec)).await.map_err(failed)?;
        if p.origin == "shell" {
            // Others may have opened meanwhile.
            self.check_capacity(&p.session_id)?;
        }
        p.kind = "node";
        p.host = Some(RemoteHost::Node(node.name()));
        p.program = stream.info.program.clone().unwrap_or_else(|| "sh".into());
        let pty = NodePty::new(stream.take_stdin(), stream.controls());
        let term = self.register(p, Box::new(pty));

        let t = Arc::clone(&term);
        let mgr = Arc::downgrade(self);
        tokio::spawn(async move {
            let mut out = stream.take_stdout();
            let run = async {
                while let Ok(Some(b)) = out.chunk().await {
                    t.show(b);
                }
                stream.wait().await
            };
            let killed = async {
                t.done.cancelled().await;
                tokio::time::sleep(KILL_WAIT).await;
            };
            let exit = tokio::select! {
                r = run => r.unwrap_or_else(|e| {
                    t.show(Bytes::from(format!("\r\n[{}]\r\n", e.message)));
                    StreamExit::default()
                }),
                () = killed => StreamExit::default(),
            };
            ended(&t, exit, &mgr);
        });
        Ok(term)
    }

    fn register(self: &Arc<Self>, p: Params, pty: Box<dyn PtyTransport>) -> Arc<Terminal> {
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
            host: p.host,
            sandbox_driver: p.sandbox_driver,
            output_byte_limit: p.output_byte_limit,
            cwd: p.cwd,
            program: p.program,
            created_at_ms: created,
            pty,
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
                cols: p.size.cols,
                rows: p.size.rows,
            }),
            done: CancellationToken::new(),
        });
        self.map().insert(term.id.clone(), Arc::clone(&term));
        self.notify(&term.info(), false);
        term
    }
}

/// Records how the process ended.
fn ended(t: &Terminal, exit: StreamExit, mgr: &std::sync::Weak<TerminalManager>) {
    {
        let mut st = t.st();
        st.running = false;
        st.exit_code = exit.exit_code;
        st.signal = exit.signal;
        st.last_active = Instant::now();
    }
    t.done.cancel();
    if let Some(mgr) = mgr.upgrade() {
        mgr.notify(&t.info(), false);
        if t.is_command() {
            mgr.prune_exited_commands(&t.session_id);
        }
    }
}

const COMMAND_ENV: &[(&str, &str)] = &[
    ("PAGER", "cat"),
    ("GIT_PAGER", "cat"),
    ("OORT_TERMINAL", "1"),
];

fn env(vars: &[(&str, &str)]) -> std::collections::BTreeMap<String, String> {
    vars.iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect()
}

fn command_params(spec: CommandPtySpec) -> Params {
    Params {
        session_id: spec.session_id,
        root: spec.root,
        label: command_tab_label(&spec.command_display),
        kind: "local",
        origin: spec.origin.as_str(),
        tool_call_id: spec.tool_call_id,
        command: Some(spec.command_display),
        host: None,
        sandbox_driver: spec.sandbox_driver,
        output_byte_limit: spec.output_byte_limit,
        cwd: spec.cwd.display().to_string(),
        program: spec.program,
        size: size(spec.cols, spec.rows, COMMAND_SIZE),
        interactive_lock: true,
    }
}

fn log_command(term: &Terminal) {
    tracing::info!(
        term = %term.id,
        session = %term.session_id,
        origin = %term.origin,
        "command terminal spawned"
    );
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

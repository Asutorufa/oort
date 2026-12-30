//! Processes the server starts: shell commands, git and external agents over pipes, and
//! anything on a pseudo terminal (`pty.rs`). Whatever is still running when its stream goes
//! away is killed with all its children.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use oort_node_proto::client::{IncomingStream, StreamReader, StreamWriter};
use oort_node_proto::{
    ErrorCode, MAX_PAYLOAD_BYTES, ProcessSpec, Program, RemoteError, StreamControl, StreamExit,
    StreamInfo,
};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::process::Command;

use crate::cli::TOKEN_ENV;
use crate::roots::{Policy, plain};
use crate::{git, pty};

/// Between asking a process to stop and killing it.
#[cfg(unix)]
const GRACE: Duration = Duration::from_millis(300);
/// Output of a process that ended is awaited while a child still holds its pipes.
const ORPHAN_WAIT: Duration = Duration::from_secs(2);

/// A program ready to start.
pub struct Launch {
    pub program: std::ffi::OsString,
    pub args: Vec<std::ffi::OsString>,
    pub env: Vec<(String, std::ffi::OsString)>,
    pub cwd: PathBuf,
}

impl Launch {
    /// Checks what `spec` asks for against the node's policy.
    fn new(policy: &Policy, spec: &ProcessSpec) -> Result<Self, RemoteError> {
        if !matches!(spec.program, Program::Git { .. }) {
            policy.check_exec()?;
        }
        let root = policy.root(&spec.root)?;
        let cwd = policy.existing(&root, &spec.cwd)?;
        if !cwd.is_dir() {
            return Err(RemoteError::new(
                ErrorCode::InvalidArguments,
                format!("cwd `{}` is not a directory", spec.cwd),
            ));
        }
        let mut env = Vec::new();
        let (program, args) = match &spec.program {
            Program::Shell { command } => shell(command),
            Program::LoginShell => login_shell(),
            Program::Git { args } => {
                // The environment can make git run programs as well.
                if !policy.exec && !spec.env.is_empty() {
                    return Err(crate::roots::denied(
                        "git with an environment is not allowed",
                    ));
                }
                env.push(("GIT_OPTIONAL_LOCKS".to_string(), "0".into()));
                env.push(("GIT_TERMINAL_PROMPT".to_string(), "0".into()));
                if let Some(c) = git::ceiling(policy, &cwd) {
                    env.push(("GIT_CEILING_DIRECTORIES".to_string(), c));
                }
                ("git".into(), git::arguments(policy, args)?)
            }
            Program::Exec { command, args } => {
                (find_program(command), args.iter().map(Into::into).collect())
            }
        };
        env.extend(spec.env.iter().map(|(k, v)| (k.clone(), v.into())));
        Ok(Self {
            program,
            args,
            env,
            cwd: plain(&cwd),
        })
    }

    pub fn name(&self) -> String {
        Path::new(&self.program)
            .file_stem()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default()
    }
}

fn shell(command: &str) -> (std::ffi::OsString, Vec<std::ffi::OsString>) {
    if cfg!(windows) {
        let args = [
            "-NoLogo",
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            command,
        ];
        ("powershell.exe".into(), args.map(Into::into).to_vec())
    } else {
        ("sh".into(), ["-c", command].map(Into::into).to_vec())
    }
}

fn login_shell() -> (std::ffi::OsString, Vec<std::ffi::OsString>) {
    if cfg!(windows) {
        return ("powershell.exe".into(), vec!["-NoLogo".into()]);
    }
    let shell = std::env::var_os("SHELL")
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "/bin/sh".into());
    (shell, vec!["-l".into()])
}

/// On Windows `npx` is `npx.cmd`, which is only started under its full name.
fn find_program(command: &str) -> std::ffi::OsString {
    if !cfg!(windows) || Path::new(command).extension().is_some() {
        return command.into();
    }
    let exts = std::env::var("PATHEXT").unwrap_or_else(|_| ".EXE;.CMD;.BAT".into());
    let dirs: Vec<PathBuf> = if command.contains(['/', '\\']) {
        vec![PathBuf::new()]
    } else {
        std::env::var_os("PATH")
            .map(|p| std::env::split_paths(&p).collect())
            .unwrap_or_default()
    };
    dirs.iter()
        .flat_map(|d| {
            exts.split(';')
                .map(move |e| d.join(format!("{command}{e}")))
        })
        .find(|p| p.is_file())
        .map_or_else(|| command.into(), PathBuf::into_os_string)
}

pub async fn run(policy: Arc<Policy>, spec: ProcessSpec, stream: IncomingStream) {
    let launch = match Launch::new(&policy, &spec) {
        Ok(l) => l,
        Err(e) => return stream.finish(Err(e)).await,
    };
    match spec.pty {
        Some(size) => pty::run(launch, size, stream).await,
        None => piped(launch, spec.stdin, stream).await,
    }
}

async fn piped(launch: Launch, stdin: bool, mut stream: IncomingStream) {
    let mut cmd = Command::new(&launch.program);
    cmd.args(&launch.args)
        .current_dir(&launch.cwd)
        .env_remove(TOKEN_ENV)
        .envs(launch.env.iter().map(|(k, v)| (k, v)))
        .stdin(if stdin { Stdio::piped() } else { Stdio::null() })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(unix)]
    cmd.process_group(0);
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            let e = RemoteError::failed(format!(
                "cannot start `{}`: {e}",
                launch.program.to_string_lossy()
            ));
            return stream.finish(Err(e)).await;
        }
    };
    let tree = Tree::new(child.id());
    stream
        .opened(StreamInfo {
            size: None,
            program: Some(launch.name()),
        })
        .await;

    let input = stream.take_reader();
    let feed = child
        .stdin
        .take()
        .map(|pipe| tokio::spawn(feed(input, pipe)));
    let out = Pump::start(child.stdout.take().expect("piped"), stream.take_writer());
    let err = Pump::start(child.stderr.take().expect("piped"), stream.take_stderr());

    let status = loop {
        tokio::select! {
            s = child.wait() => break s,
            () = stream.cancelled.cancelled() => {
                tree.kill();
                let _ = child.wait().await;
                break Err(std::io::Error::other("cancelled"));
            }
            Some(c) = stream.controls.recv() => match c {
                StreamControl::Kill => tree.kill(),
                StreamControl::Terminate => tree.terminate(),
                StreamControl::Resize { .. } => {}
            },
        }
    };
    tree.ended();
    if let Some(f) = feed {
        f.abort();
    }
    if !stream.cancelled.is_cancelled() {
        drain(&[&out, &err], ORPHAN_WAIT, &stream).await;
    }
    drop((out, err));
    let result = status
        .map(|s| exit(&s))
        .map_err(|e| RemoteError::failed(e.to_string()));
    stream.finish(result).await;
}

async fn feed(mut from: StreamReader, mut to: tokio::process::ChildStdin) {
    while let Ok(Some(b)) = from.chunk().await {
        if to.write_all(&b).await.is_err() || to.flush().await.is_err() {
            break;
        }
    }
    let _ = to.shutdown().await;
}

fn exit(s: &std::process::ExitStatus) -> StreamExit {
    #[cfg(unix)]
    let signal = std::os::unix::process::ExitStatusExt::signal(s).map(|n| n.to_string());
    #[cfg(not(unix))]
    let signal = None;
    StreamExit {
        exit_code: s.code(),
        signal,
    }
}

/// Copies one output of a process to its stream.
pub struct Pump {
    task: tokio::task::JoinHandle<()>,
    /// Waiting for the process, not for the server.
    idle: Arc<AtomicBool>,
}

impl Pump {
    pub fn start(mut src: impl AsyncRead + Unpin + Send + 'static, mut out: StreamWriter) -> Self {
        let idle = Arc::new(AtomicBool::new(true));
        let flag = idle.clone();
        let task = tokio::spawn(async move {
            let mut buf = vec![0; MAX_PAYLOAD_BYTES];
            loop {
                flag.store(true, Ordering::Release);
                let n = src.read(&mut buf).await.unwrap_or(0);
                flag.store(false, Ordering::Release);
                if n == 0 {
                    let _ = out.finish().await;
                    return;
                }
                if out.write_all(&buf[..n]).await.is_err() {
                    return;
                }
            }
        });
        Self { task, idle }
    }

    fn waits_for_process(&self) -> bool {
        !self.task.is_finished() && self.idle.load(Ordering::Acquire)
    }
}

impl Drop for Pump {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// Waits until the output of an ended process is sent, however slowly the server reads it. When
/// a background child keeps the pipes open and silent, gives up after `orphan`.
pub async fn drain(pumps: &[&Pump], orphan: Duration, stream: &IncomingStream) {
    const TICK: Duration = Duration::from_millis(10);
    let mut silent = Duration::ZERO;
    while pumps.iter().any(|p| !p.task.is_finished()) {
        tokio::select! {
            () = tokio::time::sleep(TICK) => {}
            () = stream.cancelled.cancelled() => return,
        }
        let blocked = pumps
            .iter()
            .filter(|p| !p.task.is_finished())
            .all(|p| p.waits_for_process());
        silent = if blocked {
            silent + TICK
        } else {
            Duration::ZERO
        };
        if silent >= orphan {
            return;
        }
    }
}

/// A started process with everything it starts. Killed when this is dropped before
/// [`Tree::ended`].
pub struct Tree {
    pid: Option<u32>,
    running: Arc<AtomicBool>,
}

impl Tree {
    /// `pid` must lead its own process group.
    pub fn new(pid: Option<u32>) -> Self {
        Self {
            pid,
            running: Arc::new(AtomicBool::new(true)),
        }
    }

    pub fn ended(&self) {
        self.running.store(false, Ordering::Release);
    }

    pub fn kill(&self) {
        if self.running.load(Ordering::Acquire) {
            kill_tree(self.pid);
        }
    }

    #[cfg(unix)]
    pub fn signal(&self, signal: libc::c_int) {
        if let Some(pid) = self.pid
            && self.running.load(Ordering::Acquire)
        {
            // SAFETY: plain syscall; the group was created for this child.
            unsafe {
                libc::killpg(pid as libc::pid_t, signal);
            }
        }
    }

    /// Asks the group to stop and kills it when it does not.
    pub fn terminate(&self) {
        #[cfg(unix)]
        {
            self.signal(libc::SIGTERM);
            let (pid, running) = (self.pid, self.running.clone());
            tokio::spawn(async move {
                tokio::time::sleep(GRACE).await;
                if running.load(Ordering::Acquire) {
                    kill_tree(pid);
                }
            });
        }
        #[cfg(not(unix))]
        self.kill();
    }
}

impl Drop for Tree {
    fn drop(&mut self) {
        self.kill();
        self.ended();
    }
}

fn kill_tree(pid: Option<u32>) {
    #[cfg(windows)]
    if let Some(pid) = pid {
        // Windows has no process groups to signal.
        let _ = std::process::Command::new("taskkill")
            .args(["/T", "/F", "/PID", &pid.to_string()])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    oort_workspace_fs::kill_group(pid);
}

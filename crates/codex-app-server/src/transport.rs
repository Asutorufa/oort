use std::collections::{BTreeMap, VecDeque};
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::{Arc, Mutex};

use std::time::Duration;

use oort_node_proto::client::{StdioSpec, StreamHandle};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, BufReader};
use tokio::process::{Child, Command};

use crate::error::CodexError;

const STDERR_CAP: usize = 200;

/// Local (or SSH-wrapped) process specification for spawning `codex app-server`.
#[derive(Debug, Clone, Default)]
pub struct ProcessSpec {
    pub command: String,
    pub args: Vec<String>,
    pub env: BTreeMap<String, String>,
    pub inherit_env: bool,
    pub env_remove: Vec<String>,
    pub cwd: Option<PathBuf>,
}

/// Where `codex app-server` runs.
#[derive(Debug, Clone)]
pub enum LaunchSpec {
    Process(ProcessSpec),
    /// On a reverse-connected remote node.
    Node(StdioSpec),
}

impl From<ProcessSpec> for LaunchSpec {
    fn from(p: ProcessSpec) -> Self {
        Self::Process(p)
    }
}

impl LaunchSpec {
    pub fn args_mut(&mut self) -> &mut Vec<String> {
        match self {
            Self::Process(p) => &mut p.args,
            Self::Node(p) => &mut p.args,
        }
    }

    pub fn env_mut(&mut self) -> &mut BTreeMap<String, String> {
        match self {
            Self::Process(p) => &mut p.env,
            Self::Node(p) => &mut p.env,
        }
    }
}

/// The running process. Dropping it kills the process.
pub enum Running {
    Child(Child),
    Node(StreamHandle),
}

impl Running {
    pub async fn stop(self) {
        const GRACE: Duration = Duration::from_secs(2);
        match self {
            Self::Child(mut c) => {
                let _ = c.start_kill();
                let _ = tokio::time::timeout(GRACE, c.wait()).await;
            }
            Self::Node(s) => s.stop(GRACE).await,
        }
    }
}

/// Spawned stdio process with drained stderr ring buffer.
pub struct SpawnedProcess {
    pub process: Running,
    pub stdin: Box<dyn AsyncWrite + Send + Unpin>,
    pub stdout: Box<dyn AsyncRead + Send + Unpin>,
    pub stderr_buf: Arc<Mutex<VecDeque<String>>>,
}

/// Keeps the last lines of `stderr`.
fn collect(stderr: impl AsyncRead + Send + Unpin + 'static) -> Arc<Mutex<VecDeque<String>>> {
    let kept = Arc::new(Mutex::new(VecDeque::with_capacity(STDERR_CAP)));
    let buf = Arc::clone(&kept);
    tokio::spawn(async move {
        let mut reader = BufReader::new(stderr).lines();
        while let Ok(Some(line)) = reader.next_line().await {
            let mut guard = buf.lock().unwrap_or_else(|e| e.into_inner());
            if guard.len() >= STDERR_CAP {
                guard.pop_front();
            }
            guard.push_back(line);
        }
    });
    kept
}

impl SpawnedProcess {
    pub async fn launch(spec: &LaunchSpec) -> Result<Self, CodexError> {
        match spec {
            LaunchSpec::Process(p) => Self::spawn(p),
            LaunchSpec::Node(p) => Self::on_node(p).await,
        }
    }

    async fn on_node(spec: &StdioSpec) -> Result<Self, CodexError> {
        let mut stream = spec.spawn().await.map_err(|e| CodexError::Spawn {
            command: spec.command.clone(),
            source: e.into(),
        })?;
        Ok(Self {
            stdin: Box::new(stream.take_stdin().into_async_write()),
            stdout: Box::new(stream.take_stdout()),
            stderr_buf: collect(stream.take_stderr()),
            process: Running::Node(stream),
        })
    }

    pub fn spawn(spec: &ProcessSpec) -> Result<Self, CodexError> {
        let mut cmd = Command::new(&spec.command);
        cmd.args(&spec.args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        if !spec.inherit_env {
            cmd.env_clear();
        }
        for key in &spec.env_remove {
            cmd.env_remove(key);
        }
        for (k, v) in &spec.env {
            cmd.env(k, v);
        }
        if let Some(cwd) = &spec.cwd {
            cmd.current_dir(cwd);
        }
        let mut child = cmd.spawn().map_err(|source| CodexError::Spawn {
            command: spec.command.clone(),
            source,
        })?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| CodexError::Protocol("child stdin pipe unavailable".into()))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| CodexError::Protocol("child stdout pipe unavailable".into()))?;
        let stderr = child
            .stderr
            .take()
            .ok_or_else(|| CodexError::Protocol("child stderr pipe unavailable".into()))?;
        Ok(Self {
            process: Running::Child(child),
            stdin: Box::new(stdin),
            stdout: Box::new(stdout),
            stderr_buf: collect(stderr),
        })
    }
}

pub fn stderr_tail(buf: &Mutex<VecDeque<String>>, n: usize) -> Vec<String> {
    let guard = buf.lock().unwrap_or_else(|e| e.into_inner());
    let skip = guard.len().saturating_sub(n);
    guard.iter().skip(skip).cloned().collect()
}

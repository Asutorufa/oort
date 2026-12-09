use std::collections::{BTreeMap, VecDeque};
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::{Arc, Mutex};

use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};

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

/// Spawned stdio process with drained stderr ring buffer.
pub struct SpawnedProcess {
    pub child: Child,
    pub stdin: ChildStdin,
    pub stdout: ChildStdout,
    pub stderr_buf: Arc<Mutex<VecDeque<String>>>,
}

impl SpawnedProcess {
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
        let stderr = child.stderr.take();
        let stderr_buf = Arc::new(Mutex::new(VecDeque::with_capacity(STDERR_CAP)));
        if let Some(stderr) = stderr {
            let buf = Arc::clone(&stderr_buf);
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
        }
        Ok(Self {
            child,
            stdin,
            stdout,
            stderr_buf,
        })
    }
}

pub fn stderr_tail(buf: &Mutex<VecDeque<String>>, n: usize) -> Vec<String> {
    let guard = buf.lock().unwrap_or_else(|e| e.into_inner());
    let skip = guard.len().saturating_sub(n);
    guard.iter().skip(skip).cloned().collect()
}

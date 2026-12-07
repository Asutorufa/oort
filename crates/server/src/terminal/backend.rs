use std::io::Read;
use std::sync::Arc;

use async_trait::async_trait;
use oort_tools::{CommandExitStatus, CommandTerminalBackend, ManagedCommandHandle};
use portable_pty::CommandBuilder;

use super::*;

pub(super) struct SpawnPtyParams {
    pub(super) session_id: String,
    pub(super) root: String,
    pub(super) label: String,
    pub(super) kind: &'static str,
    pub(super) origin: &'static str,
    pub(super) tool_call_id: Option<String>,
    pub(super) command: Option<String>,
    pub(super) ssh_host: Option<String>,
    pub(super) sandbox_driver: Option<String>,
    pub(super) output_byte_limit: Option<usize>,
    pub(super) cwd: String,
    pub(super) program: String,
    pub(super) cols: u16,
    pub(super) rows: u16,
    pub(super) interactive_lock: bool,
    pub(super) cmd: CommandBuilder,
}

/// Short tab title derived from a command string.
pub(super) fn command_tab_label(cmd: &str) -> String {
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

pub(super) struct ManagedTerminalHandleImpl {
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

pub(super) fn pump(mut reader: Box<dyn Read + Send>, t: &Terminal) {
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

pub(super) type Built = (
    CommandBuilder,
    &'static str,
    Option<String>,
    String,
    String,
    String,
);

pub(super) fn build_command(target: &TerminalTarget) -> Built {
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

pub(super) fn default_shell() -> String {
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
pub(super) fn short_path(p: &str) -> String {
    if let Some(home) = std::env::var_os("HOME").map(|h| h.to_string_lossy().into_owned())
        && !home.is_empty()
        && let Some(rest) = p.strip_prefix(&home)
        && (rest.is_empty() || rest.starts_with('/'))
    {
        return format!("~{rest}");
    }
    p.to_string()
}

pub(super) fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

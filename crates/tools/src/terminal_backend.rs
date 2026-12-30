//! Abstraction for running shell commands inside a managed Command PTY (#127).
//!
//! Implemented by `TerminalManager` in `oort-server` so `oort-tools` stays decoupled from the
//! HTTP/WebSocket server while native `run_command` and ACP `terminal/*` share one PTY lifecycle.

use std::path::PathBuf;
use std::sync::Arc;

use async_trait::async_trait;
use oort_agent::ToolError;
use oort_node_proto::client::NodeHandle;
use tokio::sync::broadcast;

/// Who spawned a managed Command PTY.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommandOrigin {
    /// Native `run_command` tool call.
    Command,
    /// ACP `terminal/create` delegation.
    Acp,
}

impl CommandOrigin {
    pub fn as_str(self) -> &'static str {
        match self {
            CommandOrigin::Command => "command",
            CommandOrigin::Acp => "acp",
        }
    }
}

/// Parameters for spawning a command on a managed PTY.
#[derive(Debug, Clone)]
pub struct CommandPtySpec {
    pub session_id: String,
    /// Workspace root alias (empty for single-root workspaces).
    pub root: String,
    /// Linked chat tool call id (if spawned by a tool call).
    pub tool_call_id: Option<String>,
    /// Human-readable command string shown in the terminal tab title/subtitle.
    pub command_display: String,
    /// Executable program to spawn (e.g. `sh`, `bwrap`, `sandbox-exec`, or ACP binary).
    pub program: String,
    /// Arguments passed to `program`.
    pub args: Vec<String>,
    /// Working directory on the host.
    pub cwd: PathBuf,
    /// Additional environment variables.
    pub env: Vec<(String, String)>,
    pub cols: u16,
    pub rows: u16,
    /// Name of the active OS sandbox driver (`bwrap`, `seatbelt`, `docker`, ...), if any.
    pub sandbox_driver: Option<String>,
    /// Optional byte cap on retained output for `output()`.
    pub output_byte_limit: Option<usize>,
    pub origin: CommandOrigin,
    /// Run this instead of `program` and `args`, on a remote node (#322).
    pub remote: Option<RemotePty>,
}

/// A command for a pseudo terminal of a remote node.
#[derive(Debug, Clone)]
pub struct RemotePty {
    pub node: Arc<NodeHandle>,
    pub root: String,
    /// Relative to `root`.
    pub cwd: String,
    /// One line for the node's shell.
    pub command: String,
}

/// Exit status of a managed command PTY.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandExitStatus {
    pub exit_code: Option<i32>,
    pub signal: Option<String>,
    /// True when the user explicitly clicked Stop in the UI.
    pub aborted_by_user: bool,
}

/// Live handle to a command running in a managed PTY.
#[async_trait]
pub trait ManagedCommandHandle: Send + Sync {
    /// Stable terminal identifier (`term_<n>`).
    fn term_id(&self) -> &str;

    /// Subscribe to raw PTY output chunks (for live streaming into chat tool cards).
    fn subscribe_chunks(&self) -> broadcast::Receiver<Vec<u8>>;

    /// Returns `(normalized_text, truncated, exit_status_if_exited)`.
    fn output(&self, byte_limit: Option<usize>) -> (String, bool, Option<CommandExitStatus>);

    /// Waits until the command process exits and returns its exit status.
    async fn wait_for_exit(&self) -> CommandExitStatus;

    /// Terminates the command's process group (`SIGTERM` -> grace -> `SIGKILL`).
    fn kill(&self);

    /// Detaches agent ownership (keeps an exited tab inspectable in the drawer).
    fn release(&self);
}

/// Backend capable of spawning commands inside managed PTYs.
#[async_trait]
pub trait CommandTerminalBackend: Send + Sync {
    async fn spawn_command(
        &self,
        spec: CommandPtySpec,
    ) -> Result<Arc<dyn ManagedCommandHandle>, ToolError>;
}

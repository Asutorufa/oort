use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// What a new stream carries.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum StreamOpen {
    /// The file's bytes, node → server. [`StreamInfo::size`] is its full size.
    ReadFile {
        root: String,
        path: String,
        /// Stop after this many bytes.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max_bytes: Option<u64>,
        /// The file is about to be replaced: apply the checks of a write.
        #[serde(default)]
        for_write: bool,
    },
    /// Exactly `size` bytes, server → node, written atomically.
    WriteFile {
        root: String,
        path: String,
        size: u64,
        overwrite: bool,
    },
    /// A process: stdin server → node, stdout and stderr (or the PTY) node → server.
    Process(ProcessSpec),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProcessSpec {
    pub root: String,
    /// Working directory, relative to `root`.
    #[serde(default)]
    pub cwd: String,
    pub program: Program,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub env: BTreeMap<String, String>,
    /// Whether the server sends stdin; otherwise the process reads end of file.
    #[serde(default)]
    pub stdin: bool,
    /// Run on a pseudo terminal of this size.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pty: Option<PtySize>,
}

/// What to run. Each kind needs its own [`crate::Capability`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Program {
    /// One line for the platform's shell (`sh -c`; PowerShell or `cmd` on Windows).
    Shell { command: String },
    /// The user's interactive shell.
    LoginShell,
    /// `git` with these arguments, no shell involved.
    Git { args: Vec<String> },
    /// A program whose stdio is forwarded (an external agent).
    Exec { command: String, args: Vec<String> },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct PtySize {
    pub cols: u16,
    pub rows: u16,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StreamInfo {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<u64>,
    /// Program name of a process (`zsh`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub program: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum StreamControl {
    Resize {
        cols: u16,
        rows: u16,
    },
    /// Ask the process group to stop, then kill it.
    Terminate,
    Kill,
}

/// How a stream ended.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StreamExit {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signal: Option<String>,
}

//! Plugins (#43): a directory with an `oort-plugin.toml` that bundles skills, presets and MCP
//! servers with out-of-process hooks, event triggers (#205) and sandboxed tool renderers
//! and chat scenes.
//!
//! Nothing here runs code inside oort. Every command is a subprocess that reads JSON on stdin
//! and answers with JSON on stdout: once per event (`oneshot`), or line by line for as long as
//! it lives (`persistent`).

mod bundle;
mod context;
mod hooks;
mod install;
mod manifest;
mod process;
mod scenes;

pub use bundle::{BrokenPlugin, MANIFEST, Plugin, confined, load, scan};
pub use context::{
    ContextProviderDecl, ContextScope, ContextSnapshot, ContextSuggestion,
    RESERVED_CONTEXT_PREFIXES, valid_prefix,
};
pub use hooks::{HookAction, HookRunner, tool_aliases};
pub use install::{FileChange, FileStatus, clone, diff_files, pull, remove, write_files};
pub use manifest::{
    ChannelDecl, CommandDecl, FailurePolicy, HookDecl, HookEvent, HookMode, LanguageServerDecl,
    Manifest, McpServerDecl, PluginInfo, PresetFile, RESERVED_CHANNEL_KINDS, TriggerDecl,
    TriggerKind, UiRendererDecl, Verify, valid_id,
};
pub use process::{DuplexProcess, DuplexSpec, DuplexStatus, RunError, run_once};
pub use scenes::ChatSceneDecl;

#[derive(Debug, thiserror::Error)]
pub enum PluginError {
    /// The manifest, or what it refers to, is not usable.
    #[error("{0}")]
    Invalid(String),
    #[error("git: {0}")]
    Git(String),
    #[error("{path}: {source}")]
    Io {
        path: String,
        source: std::io::Error,
    },
}

impl PluginError {
    fn io(path: &std::path::Path, source: std::io::Error) -> Self {
        Self::Io {
            path: path.display().to_string(),
            source,
        }
    }
}

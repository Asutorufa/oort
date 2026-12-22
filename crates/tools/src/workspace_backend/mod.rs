//! Unified `WorkspaceBackend` trait, `LocalWorkspaceBackend`, and multi-root `WorkspaceSet`
//! dispatcher (#62, aligned with #100 for future remote SSH backends).

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use oort_agent::{ToolContext, ToolError, ToolOutput};
use tokio::io::AsyncRead;
use tokio_util::sync::CancellationToken;

use crate::sandboxing::PreparedSandbox;

pub(super) const FRAME_BYTES: usize = 512;

/// Planned write or edit on a workspace file (used for both execution and approval previews).
#[derive(Debug, Clone)]
pub struct PlannedFileChange {
    pub path: PathBuf,
    pub display_path: String,
    pub created: bool,
    pub old: String,
    pub new: String,
}

/// Parameters for a `grep` search across a workspace backend.
#[derive(Debug, Clone)]
pub struct GrepRequest {
    pub pattern: String,
    pub path: Option<String>,
    pub include: Option<String>,
    pub literal: bool,
    pub case_sensitive: bool,
    pub context_lines: usize,
    pub max_matches: usize,
}

/// Result of a `grep` search on one backend.
#[derive(Debug, Clone, Default)]
pub struct GrepResult {
    pub output: String,
    pub matches: usize,
    pub more: bool,
    pub partial: usize,
}

/// Transport-agnostic workspace backend (implemented locally now; SSH backend in #100).
#[async_trait]
pub trait WorkspaceBackend: Send + Sync {
    /// Human-readable display of this root (e.g. `/path/to/repo` or `ssh://host/path`).
    fn root_display(&self) -> String;
    /// Canonical local filesystem path, or `None` for remote backends (used by MCP `roots/list`).
    fn local_path(&self) -> Option<&Path>;
    /// Whether this root lives on a remote host (e.g. SSH).
    fn is_remote(&self) -> bool {
        false
    }
    /// Display name of the remote SSH host (`None` for local roots).
    fn remote_host(&self) -> Option<String> {
        None
    }
    /// Whether writes/edits are prohibited on this root.
    fn read_only(&self) -> bool;

    async fn read_file(
        &self,
        rel: &str,
        offset: usize,
        limit: usize,
        max_bytes: usize,
    ) -> Result<String, ToolError>;

    /// The raw bytes of a file (a picture for `view_image`): its full size and at most
    /// `max_bytes` of it.
    async fn read_bytes(&self, rel: &str, max_bytes: u64) -> Result<(u64, Vec<u8>), ToolError>;

    async fn search_in_file(
        &self,
        rel: &str,
        pattern: &str,
        context_lines: usize,
        max_matches: usize,
    ) -> Result<String, ToolError>;

    async fn plan_write(
        &self,
        rel: &str,
        content: Option<&str>,
        old_string: Option<&str>,
        new_string: Option<&str>,
        replace_all: bool,
    ) -> Result<PlannedFileChange, ToolError>;

    async fn write_file(
        &self,
        rel: &str,
        content: Option<&str>,
        old_string: Option<&str>,
        new_string: Option<&str>,
        replace_all: bool,
    ) -> Result<String, ToolError>;

    /// Streams exactly `size` bytes of any content into a file, atomically. An existing file is
    /// refused unless `overwrite` is set. Returns the path inside the root.
    async fn write_stream(
        &self,
        rel: &str,
        size: u64,
        src: &mut (dyn AsyncRead + Send + Unpin),
        overwrite: bool,
    ) -> Result<String, ToolError>;

    /// The change `edits` make together, applied in order; nothing is written, and it fails if
    /// any of them does not match.
    async fn plan_edit(
        &self,
        rel: &str,
        edits: &[TextEdit<'_>],
    ) -> Result<PlannedFileChange, ToolError>;

    /// Writes what [`Self::plan_edit`] plans: all of `edits` or nothing.
    async fn edit_file(&self, rel: &str, edits: &[TextEdit<'_>]) -> Result<String, ToolError>;

    async fn glob(
        &self,
        pattern: &str,
        path: Option<&str>,
        prefix: Option<&str>,
        cancel: CancellationToken,
    ) -> Result<Vec<String>, ToolError>;

    async fn grep(
        &self,
        req: GrepRequest,
        prefix: Option<&str>,
        cancel: CancellationToken,
    ) -> Result<GrepResult, ToolError>;

    /// Runs `cmd` via the shell; `sandbox` is the OS sandbox to wrap it in (local roots).
    async fn run_command(
        &self,
        cmd: &str,
        cwd_rel: Option<&str>,
        timeout: Duration,
        max_output_bytes: usize,
        sandbox: Option<&PreparedSandbox>,
        ctx: ToolContext,
    ) -> Result<ToolOutput, ToolError>;
}

/// One named root inside a [`WorkspaceSet`].
#[derive(Clone)]
pub struct NamedRoot {
    pub alias: String,
    pub is_primary: bool,
    pub read_only: bool,
    pub backend: Arc<dyn WorkspaceBackend>,
}

/// Multi-root (or degenerate single-root) workspace dispatcher.
#[derive(Clone)]
pub struct WorkspaceSet {
    roots: Vec<NamedRoot>,
}

impl WorkspaceSet {
    /// Wraps a single local directory for backward-compatible single-root sessions.
    pub fn single_local(root: PathBuf) -> Self {
        Self {
            roots: vec![NamedRoot {
                alias: String::new(),
                is_primary: true,
                read_only: false,
                backend: Arc::new(LocalWorkspaceBackend::new(root, false)),
            }],
        }
    }

    /// Constructs a workspace set from named roots.
    pub fn from_roots(roots: Vec<NamedRoot>) -> Self {
        Self { roots }
    }

    pub fn is_empty(&self) -> bool {
        self.roots.is_empty()
    }

    pub fn is_multi_root(&self) -> bool {
        self.roots.len() > 1
    }

    pub fn roots(&self) -> &[NamedRoot] {
        &self.roots
    }

    pub fn primary(&self) -> Option<&NamedRoot> {
        self.roots
            .iter()
            .find(|r| r.is_primary)
            .or_else(|| self.roots.first())
    }

    pub fn by_alias(&self, alias: &str) -> Option<&NamedRoot> {
        let clean = alias.trim().trim_start_matches('@');
        if clean.is_empty() {
            return self.primary();
        }
        self.roots.iter().find(|r| r.alias == clean)
    }

    /// Resolves `(explicit_root, raw_path)` to `(NamedRoot, relative_path_inside_root)`.
    pub fn resolve_target<'a>(
        &'a self,
        explicit_root: Option<&str>,
        raw_path: &'a str,
    ) -> Result<(&'a NamedRoot, &'a str), ToolError> {
        let trimmed = raw_path.trim();
        let unprefixed = trimmed.strip_prefix('@').unwrap_or(trimmed);

        if let Some(alias) = explicit_root.map(str::trim).filter(|s| !s.is_empty()) {
            let root = self.by_alias(alias).ok_or_else(|| {
                ToolError::InvalidArguments(format!("unknown workspace root `{alias}`"))
            })?;
            let rel = strip_alias_prefix(unprefixed, &root.alias);
            return Ok((root, rel));
        }

        for root in &self.roots {
            if root.alias.is_empty() {
                continue;
            }
            if unprefixed == root.alias {
                return Ok((root, "."));
            }
            if let Some(rest) = unprefixed
                .strip_prefix(&root.alias)
                .and_then(|r| r.strip_prefix('/'))
            {
                return Ok((root, if rest.is_empty() { "." } else { rest }));
            }
        }

        let primary = self
            .primary()
            .ok_or_else(|| ToolError::Failed("no workspace root configured".into()))?;
        Ok((primary, trimmed))
    }

    /// Resolves the root and optional relative cwd for `run_command`.
    pub fn resolve_command_root<'a>(
        &'a self,
        explicit_root: Option<&str>,
        cwd: Option<&'a str>,
    ) -> Result<(&'a NamedRoot, Option<&'a str>), ToolError> {
        if let Some(alias) = explicit_root.map(str::trim).filter(|s| !s.is_empty()) {
            let root = self.by_alias(alias).ok_or_else(|| {
                ToolError::InvalidArguments(format!("unknown workspace root `{alias}`"))
            })?;
            let rel = cwd
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|c| strip_alias_prefix(c.strip_prefix('@').unwrap_or(c), &root.alias));
            return Ok((root, rel.filter(|r| *r != ".")));
        }
        if let Some(c) = cwd.map(str::trim).filter(|s| !s.is_empty()) {
            let (root, rel) = self.resolve_target(None, c)?;
            return Ok((root, (rel != ".").then_some(rel)));
        }
        let primary = self
            .primary()
            .ok_or_else(|| ToolError::Failed("no workspace root configured".into()))?;
        Ok((primary, None))
    }
}

pub(super) fn strip_alias_prefix<'a>(path: &'a str, alias: &str) -> &'a str {
    if alias.is_empty() {
        return path;
    }
    if path == alias {
        return ".";
    }
    path.strip_prefix(alias)
        .and_then(|r| r.strip_prefix('/'))
        .unwrap_or(path)
}

/// The error of a write that would replace a file it was not told to.
pub(crate) fn already_exists(rel: &str) -> ToolError {
    ToolError::InvalidArguments(format!(
        "{rel} already exists; choose another path or set `overwrite` to true"
    ))
}

mod edit;
mod local;
mod stream;

pub use edit::TextEdit;
pub(crate) use edit::compute_edit;
pub use local::LocalWorkspaceBackend;
pub(crate) use local::{
    command_output, compute_write, format_read, format_search_in_file, glob_matcher, grab,
    spawn_readers,
};
pub use stream::write_local_atomic;

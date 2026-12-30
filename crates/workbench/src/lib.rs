//! The workspace workbench (#166): file explorer and editor, Git source control, and code
//! navigation with the language servers of plugins.
//!
//! Every operation takes a [`Workbench`], the roots and language servers of one chat, and the
//! deserialized request. All of them route through [`NamedLocalRoot`] (local, multi-root
//! Projects, Git worktrees and remote SSH workspaces) and enforce canonical root containment.
//! The routes are the server's (`workspace_wb.rs`).

pub mod definition;
mod definition_heuristic;
mod error;
pub mod files;
pub mod git;
pub mod git_history;
mod git_parse;
pub mod lsp_features;
pub mod lsp_target;
pub mod navigation;
mod root;
#[cfg(test)]
mod tests;
pub mod transfer;
pub mod worktrees;

use std::path::{Component, Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use oort_lsp::LspPool;
use serde::Serialize;
use sha2::{Digest, Sha256};
use tokio::io::AsyncWriteExt;
use tokio::process::Command;

pub use error::WorkbenchError;
use lsp_target::PluginLsp;
pub use root::NamedLocalRoot;

pub(crate) const GIT_TIMEOUT: Duration = Duration::from_secs(15);
pub(crate) const GIT_SYNC_TIMEOUT: Duration = Duration::from_secs(60);
pub(crate) const MAX_EDITOR_BYTES: usize = 2 * 1024 * 1024;
/// Default of `--workspace-upload-max-bytes` (uploads are streamed, never buffered whole).
pub const DEFAULT_UPLOAD_MAX_BYTES: u64 = 4 * 1024 * 1024 * 1024;
pub(crate) const MAX_DIFF_BYTES: usize = 256 * 1024;

/// Finds the language server for a lowercase file extension.
pub type FindLanguageServer = Arc<dyn Fn(&str) -> Option<PluginLsp> + Send + Sync>;

/// What one chat's workbench works with.
#[derive(Clone)]
pub struct Workbench {
    pub roots: Vec<NamedLocalRoot>,
    pub lsp: Arc<LspPool>,
    pub find_language_server: FindLanguageServer,
}

impl Workbench {
    pub(crate) fn language_server(&self, ext: &str) -> Option<PluginLsp> {
        (self.find_language_server)(ext)
    }

    /// Files below a local `root` changed through oort: running language servers hear about it
    /// before they answer again.
    pub(crate) async fn files_changed(&self, root: &NamedLocalRoot) {
        if !root.is_remote()
            && let Ok(canon) = root.path.canonicalize()
        {
            self.lsp.files_changed(&canon).await;
        }
    }
}

// ----- roots summary -------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize)]
pub struct WorkbenchRootInfo {
    pub alias: String,
    pub label: String,
    pub path: String,
    pub is_primary: bool,
    pub read_only: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ssh_host: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub remote_node: Option<String>,
    pub is_git_repo: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct WorkbenchRootsResponse {
    pub roots: Vec<WorkbenchRootInfo>,
}

pub async fn list_roots(ws: &Workbench) -> WorkbenchRootsResponse {
    let infos = futures_util::future::join_all(ws.roots.iter().map(|r| async move {
        let is_git = git_for(
            r,
            &["rev-parse", "--is-inside-work-tree"],
            None,
            GIT_TIMEOUT,
        )
        .await
        .is_some_and(|o| o.status.success());
        let branch = if is_git {
            git_for(r, &["rev-parse", "--abbrev-ref", "HEAD"], None, GIT_TIMEOUT)
                .await
                .filter(|o| o.status.success())
                .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
                .filter(|s| !s.is_empty())
        } else {
            None
        };
        let label = if !r.alias.is_empty() {
            r.alias.clone()
        } else {
            r.path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| r.path.display().to_string())
        };
        WorkbenchRootInfo {
            alias: r.alias.clone(),
            label,
            path: r.path.display().to_string(),
            is_primary: r.is_primary,
            read_only: r.read_only,
            ssh_host: r.ssh_host(),
            remote_node: r.remote_node(),
            is_git_repo: is_git,
            branch,
        }
    }))
    .await;
    WorkbenchRootsResponse { roots: infos }
}

// ----- shared helpers ------------------------------------------------------------------------

pub(crate) fn etag_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

pub fn resolve_root<'a>(
    roots: &'a [NamedLocalRoot],
    explicit_root: Option<&str>,
) -> Result<&'a NamedLocalRoot, WorkbenchError> {
    if roots.is_empty() {
        return Err(WorkbenchError::BadRequest(
            "this session has no workspace_root".into(),
        ));
    }
    if let Some(alias) = explicit_root.map(str::trim).filter(|s| !s.is_empty()) {
        return roots.iter().find(|r| r.alias == alias).ok_or_else(|| {
            WorkbenchError::BadRequest(format!("unknown workspace root `{alias}`"))
        });
    }
    roots
        .iter()
        .find(|r| r.is_primary)
        .or_else(|| roots.first())
        .ok_or_else(|| WorkbenchError::BadRequest("this session has no workspace_root".into()))
}

pub(crate) fn check_writable(root: &NamedLocalRoot) -> Result<(), WorkbenchError> {
    if root.read_only {
        return Err(WorkbenchError::Forbidden(
            "this workspace root is read-only".into(),
        ));
    }
    Ok(())
}

/// Normalizes a workspace-relative path, rejecting absolute paths, NUL bytes, and `..` segments.
/// Empty or `.` returns `PathBuf::new()` when `allow_root` is true.
pub(crate) fn validate_rel_path(rel: &str, allow_root: bool) -> Result<PathBuf, WorkbenchError> {
    let trimmed = rel.trim();
    if trimmed.contains('\0') {
        return Err(WorkbenchError::BadRequest("invalid file path".into()));
    }
    if trimmed.is_empty() || trimmed == "." {
        if allow_root {
            return Ok(PathBuf::new());
        }
        return Err(WorkbenchError::BadRequest("file path is required".into()));
    }
    let p = Path::new(trimmed);
    if p.is_absolute() {
        return Err(WorkbenchError::BadRequest("path must be relative".into()));
    }
    let mut clean = PathBuf::new();
    for c in p.components() {
        match c {
            Component::Normal(seg) => clean.push(seg),
            Component::CurDir => {}
            _ => {
                return Err(WorkbenchError::BadRequest(
                    "path must stay inside the workspace".into(),
                ));
            }
        }
    }
    if clean.as_os_str().is_empty() && !allow_root {
        return Err(WorkbenchError::BadRequest("file path is required".into()));
    }
    Ok(clean)
}

/// Resolves an existing local path and guarantees canonical containment inside `root`.
pub(crate) fn resolve_local_existing(
    root: &Path,
    rel: &Path,
) -> Result<(PathBuf, PathBuf), WorkbenchError> {
    let canon_root = root
        .canonicalize()
        .map_err(|e| WorkbenchError::BadRequest(format!("workspace_root: {e}")))?;
    let target = if rel.as_os_str().is_empty() {
        canon_root.clone()
    } else {
        canon_root.join(rel)
    };
    let canon = target.canonicalize().map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            WorkbenchError::NotFound(format!("path `{}` not found", rel.display()))
        } else {
            WorkbenchError::BadRequest(format!("{}: {e}", rel.display()))
        }
    })?;
    if !canon.starts_with(&canon_root) {
        return Err(WorkbenchError::Forbidden(
            "path escapes workspace root".into(),
        ));
    }
    Ok((canon_root, canon))
}

/// Resolves a target path that may not exist yet, ensuring its nearest existing ancestor
/// stays inside `root` and refusing direct symlink targets.
pub(crate) fn resolve_local_writable(
    root: &Path,
    rel: &Path,
) -> Result<(PathBuf, PathBuf), WorkbenchError> {
    let canon_root = root
        .canonicalize()
        .map_err(|e| WorkbenchError::BadRequest(format!("workspace_root: {e}")))?;
    let candidate = canon_root.join(rel);
    // Reject if the final path itself is a symlink (even dangling).
    if let Ok(meta) = std::fs::symlink_metadata(&candidate)
        && meta.file_type().is_symlink()
    {
        return Err(WorkbenchError::Forbidden(
            "refusing to write through a symlink".into(),
        ));
    }
    // Walk up to the nearest existing ancestor and verify containment.
    let mut anc = candidate.as_path();
    while !anc.exists() {
        anc = anc
            .parent()
            .ok_or_else(|| WorkbenchError::Forbidden("path escapes workspace root".into()))?;
    }
    let canon_anc = anc
        .canonicalize()
        .map_err(|e| WorkbenchError::BadRequest(format!("invalid path: {e}")))?;
    if !canon_anc.starts_with(&canon_root) {
        return Err(WorkbenchError::Forbidden(
            "path escapes workspace root".into(),
        ));
    }
    Ok((canon_root, candidate))
}

pub(crate) async fn run_local_git(
    root: &Path,
    args: &[&str],
    stdin: Option<&[u8]>,
    timeout: Duration,
) -> Option<std::process::Output> {
    let mut cmd = Command::new("git");
    cmd.args(args)
        .current_dir(root)
        .env("GIT_OPTIONAL_LOCKS", "0")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .stdin(if stdin.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        });
    let mut child = cmd.spawn().ok()?;
    if let Some(payload) = stdin
        && let Some(mut child_in) = child.stdin.take()
    {
        let _ = child_in.write_all(payload).await;
        let _ = child_in.shutdown().await;
    }
    tokio::time::timeout(timeout, child.wait_with_output())
        .await
        .ok()?
        .ok()
}

pub(crate) async fn git_for(
    root: &NamedLocalRoot,
    args: &[&str],
    stdin: Option<&[u8]>,
    timeout: Duration,
) -> Option<std::process::Output> {
    match &root.remote {
        Some(remote) => remote.git(args, stdin, timeout).await,
        None => run_local_git(&root.path, args, stdin, timeout).await,
    }
}

pub(crate) fn git_error_msg(out: &std::process::Output, fallback: &str) -> String {
    let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
    if !err.is_empty() {
        return err;
    }
    let std_out = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if !std_out.is_empty() {
        return std_out;
    }
    fallback.to_string()
}

pub(crate) fn rel_to_unix(rel: &Path) -> String {
    rel.to_string_lossy().replace('\\', "/")
}

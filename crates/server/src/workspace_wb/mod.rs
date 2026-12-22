//! Workspace Workbench HTTP endpoints (#166):
//! - Lazy multi-root file explorer, CRUD, upload/download, and optimistic-concurrency file editor.
//! - Full Git source control: status, structured hunks, file/hunk stage/unstage/discard,
//!   commit + AI commit message generation, branch management, remote sync, and commit log.
//!
//! All operations route through [`NamedLocalRoot`] (supporting local, multi-root Projects,
//! Git worktrees, and Remote SSH workspaces) and enforce canonical root containment.

mod definition;
mod definition_heuristic;
mod files;
mod git;
mod git_history;
mod git_parse;
mod lsp_features;
mod lsp_target;
mod navigation;
#[cfg(test)]
mod tests;
mod transfer;
mod worktrees;

use std::path::{Component, Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::extract::{Json, Path as AxumPath, State};
use axum::routing::{delete, get, post};
use serde::Serialize;
use sha2::{Digest, Sha256};
use tokio::io::AsyncWriteExt;
use tokio::process::Command;

use crate::api::ApiError;
use crate::manager::SessionManager;
use crate::mentions::NamedLocalRoot;

pub(super) type AppState = Arc<SessionManager>;
pub(super) type ApiResult<T> = Result<Json<T>, ApiError>;

pub(super) const GIT_TIMEOUT: Duration = Duration::from_secs(15);
pub(super) const GIT_SYNC_TIMEOUT: Duration = Duration::from_secs(60);
pub(super) const MAX_EDITOR_BYTES: usize = 2 * 1024 * 1024;
/// Default of `--workspace-upload-max-bytes` (uploads are streamed, never buffered whole).
pub const DEFAULT_UPLOAD_MAX_BYTES: u64 = 4 * 1024 * 1024 * 1024;
pub(super) const MAX_DIFF_BYTES: usize = 256 * 1024;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/sessions/{id}/workspace/roots", get(list_roots))
        .route("/sessions/{id}/workspace/tree", get(files::list_tree))
        .route(
            "/sessions/{id}/workspace/file",
            get(files::read_file)
                .put(files::write_file)
                .post(files::create_file),
        )
        .route(
            "/sessions/{id}/workspace/definition",
            post(definition::resolve_definition),
        )
        .route(
            "/sessions/{id}/workspace/references",
            post(navigation::find_references),
        )
        .route(
            "/sessions/{id}/workspace/navigate",
            post(navigation::navigate),
        )
        .route("/sessions/{id}/workspace/hover", post(lsp_features::hover))
        .route(
            "/sessions/{id}/workspace/symbols",
            post(lsp_features::symbols),
        )
        .route(
            "/sessions/{id}/workspace/format",
            post(lsp_features::format_document),
        )
        .route(
            "/sessions/{id}/workspace/rename-symbol",
            post(lsp_features::rename_symbol),
        )
        .route(
            "/sessions/{id}/workspace/lsp/sync",
            post(lsp_features::sync),
        )
        .route(
            "/sessions/{id}/workspace/lsp/close",
            post(lsp_features::close),
        )
        .route("/sessions/{id}/workspace/mkdir", post(files::mkdir))
        .route("/sessions/{id}/workspace/rename", post(files::rename_entry))
        .route("/sessions/{id}/workspace/copy", post(files::copy_entry))
        .route(
            "/sessions/{id}/workspace/entry",
            delete(files::delete_entry),
        )
        .route(
            "/sessions/{id}/workspace/download",
            get(transfer::download_file),
        )
        .route(
            "/sessions/{id}/workspace/upload",
            post(transfer::upload_file),
        )
        .route("/sessions/{id}/workspace/git/status", get(git::git_status))
        .route("/sessions/{id}/workspace/git/diff", get(git::git_diff))
        .route("/sessions/{id}/workspace/git/stage", post(git::git_stage))
        .route(
            "/sessions/{id}/workspace/git/unstage",
            post(git::git_unstage),
        )
        .route(
            "/sessions/{id}/workspace/git/discard",
            post(git::git_discard),
        )
        .route("/sessions/{id}/workspace/git/commit", post(git::git_commit))
        .route(
            "/sessions/{id}/workspace/git/commit-message",
            post(git::git_commit_message),
        )
        .route(
            "/sessions/{id}/workspace/git/branches",
            get(git::git_branches),
        )
        .route(
            "/sessions/{id}/workspace/git/worktrees",
            get(worktrees::git_worktrees),
        )
        .route(
            "/sessions/{id}/workspace/git/checkout",
            post(git::git_checkout),
        )
        .route("/sessions/{id}/workspace/git/sync", post(git::git_sync))
        .route(
            "/sessions/{id}/workspace/git/log",
            get(git_history::git_log),
        )
        .route(
            "/sessions/{id}/workspace/git/show",
            get(git_history::git_show),
        )
        .route(
            "/sessions/{id}/workspace/git/commit-file-diff",
            get(git_history::git_commit_file_diff),
        )
        .route(
            "/sessions/{id}/workspace/git/compare",
            get(git_history::git_compare),
        )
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
    pub is_git_repo: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct WorkbenchRootsResponse {
    pub roots: Vec<WorkbenchRootInfo>,
}

async fn list_roots(
    State(mgr): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> ApiResult<WorkbenchRootsResponse> {
    let local_roots = mgr.session_local_roots(&id).await?;
    let infos = futures_util::future::join_all(local_roots.iter().map(|r| async move {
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
            is_git_repo: is_git,
            branch,
        }
    }))
    .await;
    Ok(Json(WorkbenchRootsResponse { roots: infos }))
}

// ----- shared helpers ------------------------------------------------------------------------

pub(super) fn etag_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

pub(super) fn resolve_root<'a>(
    roots: &'a [NamedLocalRoot],
    explicit_root: Option<&str>,
) -> Result<&'a NamedLocalRoot, ApiError> {
    if roots.is_empty() {
        return Err(ApiError::BadRequest(
            "this session has no workspace_root".into(),
        ));
    }
    if let Some(alias) = explicit_root.map(str::trim).filter(|s| !s.is_empty()) {
        return roots
            .iter()
            .find(|r| r.alias == alias)
            .ok_or_else(|| ApiError::BadRequest(format!("unknown workspace root `{alias}`")));
    }
    roots
        .iter()
        .find(|r| r.is_primary)
        .or_else(|| roots.first())
        .ok_or_else(|| ApiError::BadRequest("this session has no workspace_root".into()))
}

pub(super) fn check_writable(root: &NamedLocalRoot) -> Result<(), ApiError> {
    if root.read_only {
        return Err(ApiError::Forbidden(
            "this workspace root is read-only".into(),
        ));
    }
    Ok(())
}

/// Normalizes a workspace-relative path, rejecting absolute paths, NUL bytes, and `..` segments.
/// Empty or `.` returns `PathBuf::new()` when `allow_root` is true.
pub(super) fn validate_rel_path(rel: &str, allow_root: bool) -> Result<PathBuf, ApiError> {
    let trimmed = rel.trim();
    if trimmed.contains('\0') {
        return Err(ApiError::BadRequest("invalid file path".into()));
    }
    if trimmed.is_empty() || trimmed == "." {
        if allow_root {
            return Ok(PathBuf::new());
        }
        return Err(ApiError::BadRequest("file path is required".into()));
    }
    let p = Path::new(trimmed);
    if p.is_absolute() {
        return Err(ApiError::BadRequest("path must be relative".into()));
    }
    let mut clean = PathBuf::new();
    for c in p.components() {
        match c {
            Component::Normal(seg) => clean.push(seg),
            Component::CurDir => {}
            _ => {
                return Err(ApiError::BadRequest(
                    "path must stay inside the workspace".into(),
                ));
            }
        }
    }
    if clean.as_os_str().is_empty() && !allow_root {
        return Err(ApiError::BadRequest("file path is required".into()));
    }
    Ok(clean)
}

/// Resolves an existing local path and guarantees canonical containment inside `root`.
pub(super) fn resolve_local_existing(
    root: &Path,
    rel: &Path,
) -> Result<(PathBuf, PathBuf), ApiError> {
    let canon_root = root
        .canonicalize()
        .map_err(|e| ApiError::BadRequest(format!("workspace_root: {e}")))?;
    let target = if rel.as_os_str().is_empty() {
        canon_root.clone()
    } else {
        canon_root.join(rel)
    };
    let canon = target.canonicalize().map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            ApiError::NotFound(format!("path `{}` not found", rel.display()))
        } else {
            ApiError::BadRequest(format!("{}: {e}", rel.display()))
        }
    })?;
    if !canon.starts_with(&canon_root) {
        return Err(ApiError::Forbidden("path escapes workspace root".into()));
    }
    Ok((canon_root, canon))
}

/// Resolves a target path that may not exist yet, ensuring its nearest existing ancestor
/// stays inside `root` and refusing direct symlink targets.
pub(super) fn resolve_local_writable(
    root: &Path,
    rel: &Path,
) -> Result<(PathBuf, PathBuf), ApiError> {
    let canon_root = root
        .canonicalize()
        .map_err(|e| ApiError::BadRequest(format!("workspace_root: {e}")))?;
    let candidate = canon_root.join(rel);
    // Reject if the final path itself is a symlink (even dangling).
    if let Ok(meta) = std::fs::symlink_metadata(&candidate)
        && meta.file_type().is_symlink()
    {
        return Err(ApiError::Forbidden(
            "refusing to write through a symlink".into(),
        ));
    }
    // Walk up to the nearest existing ancestor and verify containment.
    let mut anc = candidate.as_path();
    while !anc.exists() {
        anc = anc
            .parent()
            .ok_or_else(|| ApiError::Forbidden("path escapes workspace root".into()))?;
    }
    let canon_anc = anc
        .canonicalize()
        .map_err(|e| ApiError::BadRequest(format!("invalid path: {e}")))?;
    if !canon_anc.starts_with(&canon_root) {
        return Err(ApiError::Forbidden("path escapes workspace root".into()));
    }
    Ok((canon_root, candidate))
}

pub(super) async fn run_local_git(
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

pub(super) async fn git_for(
    root: &NamedLocalRoot,
    args: &[&str],
    stdin: Option<&[u8]>,
    timeout: Duration,
) -> Option<std::process::Output> {
    match &root.ssh {
        Some(remote) => remote.git_with_stdin(args, stdin).await,
        None => run_local_git(&root.path, args, stdin, timeout).await,
    }
}

pub(super) fn git_error_msg(out: &std::process::Output, fallback: &str) -> String {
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

pub(super) fn rel_to_unix(rel: &Path) -> String {
    rel.to_string_lossy().replace('\\', "/")
}

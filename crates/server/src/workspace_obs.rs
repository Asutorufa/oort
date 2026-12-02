//! Session-scoped workspace observability endpoints:
//! - Background shell task listing, incremental output reading, and stopping.
//! - Workspace git status and per-file unified diff inspection.

use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::extract::{Json, Path as AxumPath, Query, State};
use axum::routing::{get, post};
use oort_tools::{BgTaskRead, BgTaskSummary};
use serde::{Deserialize, Serialize};
use tokio::process::Command;

use crate::api::ApiError;
use crate::manager::SessionManager;

type AppState = Arc<SessionManager>;
type ApiResult<T> = Result<Json<T>, ApiError>;

const GIT_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_DIFF_BYTES: usize = 128 * 1024;
const MAX_UNTRACKED_BYTES: usize = 64 * 1024;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/sessions/{id}/bg-tasks", get(list_bg_tasks))
        .route(
            "/sessions/{id}/bg-tasks/{task_id}/output",
            get(read_bg_task_output),
        )
        .route("/sessions/{id}/bg-tasks/{task_id}/stop", post(stop_bg_task))
        .route("/sessions/{id}/changes", get(list_changes))
        .route("/sessions/{id}/changes/diff", get(file_diff))
        .route(
            "/sessions/{id}/workspace-file",
            get(read_workspace_file).post(write_workspace_file),
        )
}

// ----- background tasks ----------------------------------------------------------------------

#[derive(Debug, Serialize)]
pub struct BgTasksResponse {
    pub tasks: Vec<BgTaskSummary>,
}

#[derive(Debug, Deserialize)]
struct BgTaskOutputQuery {
    #[serde(default)]
    offset: usize,
    #[serde(default = "default_max_bytes")]
    max_bytes: usize,
}

fn default_max_bytes() -> usize {
    16 * 1024
}

async fn list_bg_tasks(
    State(mgr): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> ApiResult<BgTasksResponse> {
    let _ = mgr.workspace_root(&id).await?;
    let tasks = mgr
        .registry()
        .session_bg_tasks(&id)
        .map(|b| b.list())
        .unwrap_or_default();
    Ok(Json(BgTasksResponse { tasks }))
}

async fn read_bg_task_output(
    State(mgr): State<AppState>,
    AxumPath((id, task_id)): AxumPath<(String, String)>,
    Query(q): Query<BgTaskOutputQuery>,
) -> ApiResult<BgTaskRead> {
    let _ = mgr.workspace_root(&id).await?;
    let Some(bg) = mgr.registry().session_bg_tasks(&id) else {
        return Err(ApiError::NotFound(format!(
            "background task `{task_id}` not found"
        )));
    };
    let max_bytes = q.max_bytes.clamp(256, 64 * 1024);
    let out = bg
        .read(&task_id, q.offset, max_bytes, 0)
        .await
        .map_err(|e| ApiError::NotFound(e.to_string()))?;
    Ok(Json(out))
}

async fn stop_bg_task(
    State(mgr): State<AppState>,
    AxumPath((id, task_id)): AxumPath<(String, String)>,
) -> ApiResult<BgTaskSummary> {
    let _ = mgr.workspace_root(&id).await?;
    let Some(bg) = mgr.registry().session_bg_tasks(&id) else {
        return Err(ApiError::NotFound(format!(
            "background task `{task_id}` not found"
        )));
    };
    let summary = bg
        .stop(&task_id)
        .await
        .map_err(|e| ApiError::NotFound(e.to_string()))?;
    Ok(Json(summary))
}

// ----- workspace git changes -----------------------------------------------------------------

#[derive(Debug, Clone, Serialize)]
pub struct WorkspaceChangedFile {
    pub path: String,
    /// Single-letter status code (`M`, `A`, `D`, `R`, `?`, `U`).
    pub status: String,
    pub staged: bool,
    pub untracked: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub insertions: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub deletions: Option<usize>,
}

#[derive(Debug, Clone, Serialize)]
pub struct WorkspaceChangesResponse {
    pub has_workspace: bool,
    pub is_git_repo: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    pub files: Vec<WorkspaceChangedFile>,
}

#[derive(Debug, Deserialize)]
struct DiffQuery {
    path: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct WorkspaceFileDiff {
    pub path: String,
    pub diff: String,
    pub truncated: bool,
}

async fn run_git(root: &Path, args: &[&str]) -> Option<std::process::Output> {
    let fut = Command::new("git")
        .args(args)
        .current_dir(root)
        .env("GIT_OPTIONAL_LOCKS", "0")
        .output();
    tokio::time::timeout(GIT_TIMEOUT, fut).await.ok()?.ok()
}

fn parse_numstat(raw: &str) -> BTreeMap<String, (usize, usize)> {
    let mut map = BTreeMap::new();
    for line in raw.lines() {
        let mut parts = line.splitn(3, '\t');
        let (Some(add), Some(del), Some(path)) = (parts.next(), parts.next(), parts.next()) else {
            continue;
        };
        if let (Ok(a), Ok(d)) = (add.parse::<usize>(), del.parse::<usize>()) {
            let entry = map.entry(path.to_string()).or_insert((0, 0));
            entry.0 += a;
            entry.1 += d;
        }
    }
    map
}

fn validate_rel_path(rel: &str) -> Result<PathBuf, ApiError> {
    if rel.is_empty() || rel.contains('\0') {
        return Err(ApiError::BadRequest("invalid file path".into()));
    }
    let p = Path::new(rel);
    if p.is_absolute() {
        return Err(ApiError::BadRequest("path must be relative".into()));
    }
    for c in p.components() {
        match c {
            Component::Normal(_) | Component::CurDir => {}
            _ => {
                return Err(ApiError::BadRequest(
                    "path must stay inside the workspace".into(),
                ));
            }
        }
    }
    Ok(p.to_path_buf())
}

async fn list_changes(
    State(mgr): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> ApiResult<WorkspaceChangesResponse> {
    let Some(root_str) = mgr.workspace_root(&id).await? else {
        return Ok(Json(WorkspaceChangesResponse {
            has_workspace: false,
            is_git_repo: false,
            branch: None,
            files: Vec::new(),
        }));
    };
    let root = PathBuf::from(&root_str);

    let Some(inside) = run_git(&root, &["rev-parse", "--is-inside-work-tree"]).await else {
        return Ok(Json(WorkspaceChangesResponse {
            has_workspace: true,
            is_git_repo: false,
            branch: None,
            files: Vec::new(),
        }));
    };
    if !inside.status.success() {
        return Ok(Json(WorkspaceChangesResponse {
            has_workspace: true,
            is_git_repo: false,
            branch: None,
            files: Vec::new(),
        }));
    }

    let branch = run_git(&root, &["rev-parse", "--abbrev-ref", "HEAD"])
        .await
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .filter(|s| !s.is_empty());

    let Some(status_out) = run_git(&root, &["status", "--porcelain=v1", "-uall"]).await else {
        return Ok(Json(WorkspaceChangesResponse {
            has_workspace: true,
            is_git_repo: true,
            branch,
            files: Vec::new(),
        }));
    };
    if !status_out.status.success() {
        return Ok(Json(WorkspaceChangesResponse {
            has_workspace: true,
            is_git_repo: true,
            branch,
            files: Vec::new(),
        }));
    }

    // Collect line stats against HEAD (fallback to unstaged diff if HEAD does not exist yet).
    let numstat = match run_git(&root, &["diff", "--numstat", "HEAD"]).await {
        Some(o) if o.status.success() => parse_numstat(&String::from_utf8_lossy(&o.stdout)),
        _ => run_git(&root, &["diff", "--numstat"])
            .await
            .filter(|o| o.status.success())
            .map(|o| parse_numstat(&String::from_utf8_lossy(&o.stdout)))
            .unwrap_or_default(),
    };

    let mut files = Vec::new();
    for line in String::from_utf8_lossy(&status_out.stdout).lines() {
        if line.len() < 4 {
            continue;
        }
        let bytes = line.as_bytes();
        let x = bytes[0] as char;
        let y = bytes[1] as char;
        let raw_path = line[3..].trim();
        let path = raw_path
            .split(" -> ")
            .last()
            .unwrap_or(raw_path)
            .trim_matches('"')
            .to_string();
        let untracked = x == '?' && y == '?';
        let staged = !untracked && x != ' ';
        let status = if untracked {
            "?".to_string()
        } else if y != ' ' {
            y.to_string()
        } else {
            x.to_string()
        };
        let (insertions, deletions) = numstat
            .get(&path)
            .map(|&(a, d)| (Some(a), Some(d)))
            .unwrap_or((None, None));
        files.push(WorkspaceChangedFile {
            path,
            status,
            staged,
            untracked,
            insertions,
            deletions,
        });
    }

    Ok(Json(WorkspaceChangesResponse {
        has_workspace: true,
        is_git_repo: true,
        branch,
        files,
    }))
}

async fn file_diff(
    State(mgr): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Query(q): Query<DiffQuery>,
) -> ApiResult<WorkspaceFileDiff> {
    let Some(root_str) = mgr.workspace_root(&id).await? else {
        return Err(ApiError::BadRequest(
            "this session has no workspace_root".into(),
        ));
    };
    let rel = validate_rel_path(&q.path)?;
    let root = PathBuf::from(&root_str);

    // Try tracked diff against HEAD, then unstaged diff.
    let mut diff_text = match run_git(&root, &["diff", "HEAD", "--", &q.path]).await {
        Some(o) if o.status.success() => String::from_utf8_lossy(&o.stdout).into_owned(),
        _ => run_git(&root, &["diff", "--", &q.path])
            .await
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
            .unwrap_or_default(),
    };

    // Untracked / newly added file: format its text content as a synthetic unified diff.
    if diff_text.trim().is_empty() {
        let full = root.join(&rel);
        if let Ok(canon) = full.canonicalize()
            && canon.starts_with(&root)
            && canon.is_file()
            && let Ok(bytes) = tokio::fs::read(&canon).await
        {
            if bytes.iter().take(8192).any(|&b| b == 0) {
                diff_text = format!("Binary file {} (preview unavailable)", q.path);
            } else {
                let slice = &bytes[..bytes.len().min(MAX_UNTRACKED_BYTES)];
                let text = String::from_utf8_lossy(slice);
                let line_count = text.lines().count();
                let mut out = format!(
                    "--- /dev/null\n+++ b/{}\n@@ -0,0 +1,{} @@\n",
                    q.path, line_count
                );
                for l in text.lines() {
                    out.push('+');
                    out.push_str(l);
                    out.push('\n');
                }
                if bytes.len() > MAX_UNTRACKED_BYTES {
                    out.push_str("\n…[file preview truncated]…\n");
                }
                diff_text = out;
            }
        }
    }

    let truncated = diff_text.len() > MAX_DIFF_BYTES;
    if truncated {
        let mut end = MAX_DIFF_BYTES;
        while end > 0 && !diff_text.is_char_boundary(end) {
            end -= 1;
        }
        diff_text.truncate(end);
        diff_text.push_str("\n…[diff truncated]…\n");
    }

    Ok(Json(WorkspaceFileDiff {
        path: q.path,
        diff: diff_text,
        truncated,
    }))
}

// ----- workspace file read/write (Canvas local integration) ----------------------------------

const MAX_WORKSPACE_READ_BYTES: usize = 512 * 1024;
const MAX_WORKSPACE_WRITE_BYTES: usize = 2 * 1024 * 1024;

#[derive(Debug, Deserialize)]
struct WorkspaceFileQuery {
    path: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct WorkspaceFileContent {
    pub path: String,
    pub content: String,
    pub size: usize,
}

#[derive(Debug, Deserialize)]
struct WorkspaceFileWriteRequest {
    path: String,
    content: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct WorkspaceFileWriteResponse {
    pub path: String,
    pub bytes: usize,
}

fn canonical_root(root_str: &str) -> Result<PathBuf, ApiError> {
    PathBuf::from(root_str)
        .canonicalize()
        .map_err(|_| ApiError::BadRequest("workspace_root is unavailable".into()))
}

async fn read_workspace_file(
    State(mgr): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Query(q): Query<WorkspaceFileQuery>,
) -> ApiResult<WorkspaceFileContent> {
    let Some(root_str) = mgr.workspace_root(&id).await? else {
        return Err(ApiError::BadRequest(
            "this session has no workspace_root".into(),
        ));
    };
    let rel = validate_rel_path(&q.path)?;
    let root = canonical_root(&root_str)?;
    let full = root.join(&rel);
    let canon = full
        .canonicalize()
        .map_err(|_| ApiError::NotFound(format!("file `{}` not found", q.path)))?;
    if !canon.starts_with(&root) {
        return Err(ApiError::BadRequest(
            "path must stay inside the workspace".into(),
        ));
    }
    if !canon.is_file() {
        return Err(ApiError::BadRequest(format!(
            "`{}` is not a regular file",
            q.path
        )));
    }
    let meta = tokio::fs::metadata(&canon)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    if meta.len() as usize > MAX_WORKSPACE_READ_BYTES {
        return Err(ApiError::BadRequest(format!(
            "file exceeds the {} KiB canvas preview limit",
            MAX_WORKSPACE_READ_BYTES / 1024
        )));
    }
    let bytes = tokio::fs::read(&canon)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    if bytes.iter().take(8192).any(|&b| b == 0) {
        return Err(ApiError::BadRequest(
            "binary files cannot be previewed in Canvas".into(),
        ));
    }
    let content = String::from_utf8(bytes)
        .map_err(|_| ApiError::BadRequest("file is not valid UTF-8".into()))?;
    let size = content.len();
    Ok(Json(WorkspaceFileContent {
        path: q.path,
        content,
        size,
    }))
}

async fn write_workspace_file(
    State(mgr): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Json(req): Json<WorkspaceFileWriteRequest>,
) -> ApiResult<WorkspaceFileWriteResponse> {
    let Some(root_str) = mgr.workspace_root(&id).await? else {
        return Err(ApiError::BadRequest(
            "this session has no workspace_root".into(),
        ));
    };
    let rel = validate_rel_path(&req.path)?;
    if req.content.len() > MAX_WORKSPACE_WRITE_BYTES {
        return Err(ApiError::BadRequest(format!(
            "content exceeds the {} MiB limit",
            MAX_WORKSPACE_WRITE_BYTES / (1024 * 1024)
        )));
    }
    let root = canonical_root(&root_str)?;
    let full = root.join(&rel);
    if let Some(parent) = full.parent() {
        // Verify any existing ancestor stays inside `root` before creating subdirectories.
        let mut probe = parent;
        while !probe.exists() {
            let Some(p) = probe.parent() else {
                break;
            };
            probe = p;
        }
        let canon_ancestor = probe
            .canonicalize()
            .map_err(|e| ApiError::Internal(e.to_string()))?;
        if !canon_ancestor.starts_with(&root) {
            return Err(ApiError::BadRequest(
                "path must stay inside the workspace".into(),
            ));
        }
        tokio::fs::create_dir_all(parent)
            .await
            .map_err(|e| ApiError::Internal(e.to_string()))?;
        let canon_parent = parent
            .canonicalize()
            .map_err(|e| ApiError::Internal(e.to_string()))?;
        if !canon_parent.starts_with(&root) {
            return Err(ApiError::BadRequest(
                "path must stay inside the workspace".into(),
            ));
        }
    }
    // Reject overwriting a symlink that points outside the workspace.
    if tokio::fs::symlink_metadata(&full).await.is_ok() {
        let canon_existing = full
            .canonicalize()
            .map_err(|_| ApiError::BadRequest("invalid target path".into()))?;
        if !canon_existing.starts_with(&root) {
            return Err(ApiError::BadRequest(
                "path must stay inside the workspace".into(),
            ));
        }
    }
    let bytes = req.content.len();
    tokio::fs::write(&full, req.content.as_bytes())
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    Ok(Json(WorkspaceFileWriteResponse {
        path: req.path,
        bytes,
    }))
}

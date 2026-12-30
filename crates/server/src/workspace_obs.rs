//! Session-scoped workspace observability endpoints:
//! - Background shell task listing, incremental output reading, and stopping.
//! - Multi-root workspace git status and per-file unified diff inspection (#42, #62).
//! - Workspace file read/write for Canvas integration (enforcing `read_only` roots).

use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::extract::{Json, Path as AxumPath, Query, State};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::routing::{get, post};
use futures_util::{Stream, StreamExt};
use oort_tools::{BgTaskRead, BgTaskSummary};
use serde::{Deserialize, Serialize};
use std::convert::Infallible;
use tokio::process::Command;

use crate::api::ApiError;
use crate::manager::SessionManager;
use oort_workbench::NamedLocalRoot;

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
        .route(
            "/sessions/{id}/bg-tasks/{task_id}/stream",
            get(stream_bg_task_output),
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

#[derive(Debug, Deserialize)]
struct BgTaskStreamQuery {
    /// Byte offset to start from (default: the last 64 KiB).
    offset: Option<usize>,
}

/// Tails a background task over SSE (#107): `output` events carry a [`BgTaskRead`] chunk,
/// then one `status` event with the final summary once the task has ended.
async fn stream_bg_task_output(
    State(mgr): State<AppState>,
    AxumPath((id, task_id)): AxumPath<(String, String)>,
    Query(q): Query<BgTaskStreamQuery>,
) -> Result<Sse<impl Stream<Item = Result<Event, Infallible>>>, ApiError> {
    let _ = mgr.workspace_root(&id).await?;
    let Some(bg) = mgr.registry().session_bg_tasks(&id) else {
        return Err(ApiError::NotFound(format!(
            "background task `{task_id}` not found"
        )));
    };
    const CHUNK: usize = 64 * 1024;
    // Validates the id and finds where the tail starts.
    let first = bg
        .read(&task_id, 0, 256, 0)
        .await
        .map_err(|e| ApiError::NotFound(e.to_string()))?;
    let offset = q
        .offset
        .unwrap_or_else(|| first.total_bytes.saturating_sub(CHUNK));
    let closing = mgr.closing();
    struct Tail {
        bg: Arc<oort_tools::BackgroundTaskManager>,
        task_id: String,
        offset: usize,
        done: bool,
    }
    let tail = Tail {
        bg,
        task_id,
        offset,
        done: false,
    };
    let events = futures_util::stream::unfold(tail, |mut t| async move {
        if t.done {
            return None;
        }
        // Waits up to 15 s for output; an empty read doubles as a keep-alive.
        let read = match t.bg.read(&t.task_id, t.offset, CHUNK, 15).await {
            Ok(r) => r,
            Err(e) => {
                t.done = true;
                let ev = Event::default().event("error").data(e.to_string());
                return Some((Ok(ev), t));
            }
        };
        t.offset = read.next_offset;
        if read.output.is_empty() && read.status != "running" {
            t.done = true;
            let summary = t.bg.list().into_iter().find(|s| s.task_id == t.task_id);
            let data = serde_json::to_string(&summary).unwrap_or_default();
            return Some((Ok(Event::default().event("status").data(data)), t));
        }
        let data = serde_json::to_string(&read).unwrap_or_default();
        Some((Ok(Event::default().event("output").data(data)), t))
    })
    .take_until(closing.cancelled_owned());
    Ok(Sse::new(events).keep_alive(KeepAlive::default()))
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
    #[serde(skip_serializing_if = "Option::is_none")]
    pub root: Option<String>,
}

/// Per-root Git change summary in multi-root Projects (#62).
#[derive(Debug, Clone, Serialize)]
pub struct WorkspaceRootChanges {
    pub alias: String,
    pub path: String,
    pub is_primary: bool,
    pub read_only: bool,
    pub is_git_repo: bool,
    /// SSH host of a remote root (#100).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ssh_host: Option<String>,
    /// Remote node, likewise (#322).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub remote_node: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    /// The commit the changes are compared with (a worktree's base, #106; else `HEAD`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base: Option<String>,
    pub insertions: usize,
    pub deletions: usize,
    pub files: Vec<WorkspaceChangedFile>,
}

#[derive(Debug, Clone, Serialize)]
pub struct WorkspaceChangesResponse {
    pub has_workspace: bool,
    pub is_git_repo: bool,
    /// SSH host of a single-root remote session (#100).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ssh_host: Option<String>,
    /// Remote node, likewise (#322).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub remote_node: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    /// Abbreviated worktree base commit the diff is relative to (#106).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base: Option<String>,
    pub files: Vec<WorkspaceChangedFile>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub roots: Vec<WorkspaceRootChanges>,
}

#[derive(Debug, Deserialize)]
struct DiffQuery {
    path: String,
    #[serde(default)]
    root: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct WorkspaceFileDiff {
    pub path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub root: Option<String>,
    pub diff: String,
    pub truncated: bool,
}

pub(crate) async fn run_git(root: &Path, args: &[&str]) -> Option<std::process::Output> {
    let fut = Command::new("git")
        .args(args)
        .current_dir(root)
        .env("GIT_OPTIONAL_LOCKS", "0")
        .output();
    tokio::time::timeout(GIT_TIMEOUT, fut).await.ok()?.ok()
}

/// `git <args>` in a root: locally, or on the machine of a remote root.
pub(crate) async fn git_for(root: &NamedLocalRoot, args: &[&str]) -> Option<std::process::Output> {
    match &root.remote {
        Some(remote) => remote.git(args, None, GIT_TIMEOUT).await,
        None => run_git(&root.path, args).await,
    }
}

pub(crate) fn parse_numstat(raw: &str) -> BTreeMap<String, (usize, usize)> {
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

/// The worktree base commit (#106) of the root at `root_path`, if the session's worktree
/// serves it.
fn worktree_base<'a>(lineage: &'a oort_agent::Lineage, root: &NamedLocalRoot) -> Option<&'a str> {
    lineage
        .worktree
        .as_ref()
        .filter(|w| !root.is_remote() && root.path == Path::new(&w.path))
        .map(|w| w.base_commit.as_str())
}

/// Changes of a worktree against its base commit: committed and uncommitted, plus untracked.
async fn worktree_files(
    root: &NamedLocalRoot,
    base: &str,
    root_opt: Option<String>,
) -> (Vec<WorkspaceChangedFile>, usize, usize) {
    let numstat = git_for(root, &["diff", "--numstat", "-M", base])
        .await
        .filter(|o| o.status.success())
        .map(|o| parse_numstat(&String::from_utf8_lossy(&o.stdout)))
        .unwrap_or_default();
    let names = git_for(root, &["diff", "--name-status", "-M", base])
        .await
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default();
    let mut files = Vec::new();
    let (mut ins, mut del) = (0usize, 0usize);
    for line in names.lines() {
        let mut parts = line.split('\t');
        let Some(code) = parts.next() else { continue };
        let Some(path) = parts.next_back() else {
            continue;
        };
        let status = code.chars().next().unwrap_or('M').to_string();
        // numstat names a rename `old => new`; the plain path matches everything else.
        let (a, d) = numstat
            .get(path)
            .copied()
            .or_else(|| {
                numstat
                    .iter()
                    .find(|(k, _)| {
                        k.ends_with(&format!("=> {path}")) || k.contains(&format!("=> {path}}}"))
                    })
                    .map(|(_, v)| *v)
            })
            .map(|(a, d)| (Some(a), Some(d)))
            .unwrap_or((None, None));
        ins += a.unwrap_or(0);
        del += d.unwrap_or(0);
        files.push(WorkspaceChangedFile {
            path: path.to_string(),
            status,
            staged: false,
            untracked: false,
            insertions: a,
            deletions: d,
            root: root_opt.clone(),
        });
    }
    let untracked = git_for(root, &["ls-files", "--others", "--exclude-standard"])
        .await
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default();
    for path in untracked.lines().filter(|l| !l.is_empty()) {
        files.push(WorkspaceChangedFile {
            path: path.to_string(),
            status: "?".into(),
            staged: false,
            untracked: true,
            insertions: None,
            deletions: None,
            root: root_opt.clone(),
        });
    }
    (files, ins, del)
}

pub(crate) async fn inspect_root_git(
    root: &NamedLocalRoot,
    base: Option<&str>,
) -> WorkspaceRootChanges {
    let alias = root.alias.clone();
    let path_str = root.path.display().to_string();
    let empty = |is_git_repo: bool, branch: Option<String>| WorkspaceRootChanges {
        alias: alias.clone(),
        path: path_str.clone(),
        is_primary: root.is_primary,
        read_only: root.read_only,
        is_git_repo,
        ssh_host: root.ssh_host(),
        remote_node: root.remote_node(),
        branch,
        base: base.map(short_sha),
        insertions: 0,
        deletions: 0,
        files: Vec::new(),
    };

    let Some(inside) = git_for(root, &["rev-parse", "--is-inside-work-tree"]).await else {
        return empty(false, None);
    };
    if !inside.status.success() {
        return empty(false, None);
    }

    let branch = git_for(root, &["rev-parse", "--abbrev-ref", "HEAD"])
        .await
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .filter(|s| !s.is_empty());

    if let Some(base) = base {
        let root_opt = (!alias.is_empty()).then(|| alias.clone());
        let (files, insertions, deletions) = worktree_files(root, base, root_opt).await;
        return WorkspaceRootChanges {
            alias,
            path: path_str,
            is_primary: root.is_primary,
            read_only: root.read_only,
            is_git_repo: true,
            ssh_host: root.ssh_host(),
            remote_node: root.remote_node(),
            branch,
            base: Some(short_sha(base)),
            insertions,
            deletions,
            files,
        };
    }

    let Some(status_out) = git_for(root, &["status", "--porcelain=v1", "-uall"]).await else {
        return empty(true, branch);
    };
    if !status_out.status.success() {
        return empty(true, branch);
    }

    let numstat = match git_for(root, &["diff", "--numstat", "HEAD"]).await {
        Some(o) if o.status.success() => parse_numstat(&String::from_utf8_lossy(&o.stdout)),
        _ => git_for(root, &["diff", "--numstat"])
            .await
            .filter(|o| o.status.success())
            .map(|o| parse_numstat(&String::from_utf8_lossy(&o.stdout)))
            .unwrap_or_default(),
    };

    let mut files = Vec::new();
    let mut total_ins = 0usize;
    let mut total_del = 0usize;
    let root_opt = (!alias.is_empty()).then(|| alias.clone());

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
            .map(|&(a, d)| {
                total_ins += a;
                total_del += d;
                (Some(a), Some(d))
            })
            .unwrap_or((None, None));
        files.push(WorkspaceChangedFile {
            path,
            status,
            staged,
            untracked,
            insertions,
            deletions,
            root: root_opt.clone(),
        });
    }

    WorkspaceRootChanges {
        alias,
        path: path_str,
        is_primary: root.is_primary,
        read_only: root.read_only,
        is_git_repo: true,
        ssh_host: root.ssh_host(),
        remote_node: root.remote_node(),
        branch,
        base: None,
        insertions: total_ins,
        deletions: total_del,
        files,
    }
}

fn short_sha(sha: &str) -> String {
    sha.chars().take(7).collect()
}

fn resolve_session_root<'a>(
    roots: &'a [NamedLocalRoot],
    explicit_root: Option<&str>,
    raw_path: &'a str,
) -> Result<(&'a NamedLocalRoot, &'a str), ApiError> {
    if roots.is_empty() {
        return Err(ApiError::BadRequest(
            "this session has no workspace_root".into(),
        ));
    }
    if let Some(alias) = explicit_root.map(str::trim).filter(|s| !s.is_empty()) {
        let target = roots
            .iter()
            .find(|r| r.alias == alias)
            .ok_or_else(|| ApiError::BadRequest(format!("unknown workspace root `{alias}`")))?;
        let rel = raw_path
            .strip_prefix(&target.alias)
            .and_then(|r| r.strip_prefix('/'))
            .unwrap_or(raw_path);
        return Ok((target, rel));
    }
    if roots.len() > 1
        && let Some((alias, rest)) = raw_path.split_once('/')
        && let Some(target) = roots.iter().find(|r| r.alias == alias)
    {
        return Ok((target, rest));
    }
    let primary = roots
        .iter()
        .find(|r| r.is_primary)
        .or_else(|| roots.first())
        .ok_or_else(|| ApiError::BadRequest("this session has no workspace_root".into()))?;
    Ok((primary, raw_path))
}

async fn list_changes(
    State(mgr): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> ApiResult<WorkspaceChangesResponse> {
    let local_roots = mgr.session_local_roots(&id).await?;
    if local_roots.is_empty() {
        return Ok(Json(WorkspaceChangesResponse {
            has_workspace: false,
            is_git_repo: false,
            ssh_host: None,
            remote_node: None,
            branch: None,
            base: None,
            files: Vec::new(),
            roots: Vec::new(),
        }));
    }
    let lineage = mgr.lineage(&id).await?;

    let root_results = futures_util::future::join_all(
        local_roots
            .iter()
            .map(|r| inspect_root_git(r, worktree_base(&lineage, r))),
    )
    .await;

    let is_git_repo = root_results.iter().any(|r| r.is_git_repo);
    let primary_branch = root_results
        .iter()
        .find(|r| r.is_primary && r.branch.is_some())
        .or_else(|| root_results.iter().find(|r| r.branch.is_some()))
        .and_then(|r| r.branch.clone());

    let multi = root_results.len() > 1;
    let mut flat_files = Vec::new();
    for rr in &root_results {
        for f in &rr.files {
            let mut item = f.clone();
            if multi && !rr.alias.is_empty() {
                item.path = format!("{}/{}", rr.alias, f.path);
                item.root = Some(rr.alias.clone());
            }
            flat_files.push(item);
        }
    }

    let include_roots = multi || root_results.iter().any(|r| !r.alias.is_empty());
    let only = (local_roots.len() == 1).then(|| &local_roots[0]);
    Ok(Json(WorkspaceChangesResponse {
        has_workspace: true,
        is_git_repo,
        ssh_host: only.and_then(NamedLocalRoot::ssh_host),
        remote_node: only.and_then(NamedLocalRoot::remote_node),
        branch: primary_branch,
        base: root_results.iter().find_map(|r| r.base.clone()),
        files: flat_files,
        roots: if include_roots {
            root_results
        } else {
            Vec::new()
        },
    }))
}

async fn file_diff(
    State(mgr): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Query(q): Query<DiffQuery>,
) -> ApiResult<WorkspaceFileDiff> {
    let local_roots = mgr.session_local_roots(&id).await?;
    let (target, rel_str) = resolve_session_root(&local_roots, q.root.as_deref(), &q.path)?;
    let rel = validate_rel_path(rel_str)?;
    let root = target.path.clone();

    let lineage = mgr.lineage(&id).await?;
    let base = worktree_base(&lineage, target)
        .unwrap_or("HEAD")
        .to_string();
    let mut diff_text = match git_for(target, &["diff", "-M", &base, "--", rel_str]).await {
        Some(o) if o.status.success() => String::from_utf8_lossy(&o.stdout).into_owned(),
        _ => git_for(target, &["diff", "--", rel_str])
            .await
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
            .unwrap_or_default(),
    };

    if diff_text.trim().is_empty() {
        let untracked = match &target.remote {
            Some(remote) => remote.read_bytes(rel_str).await.ok().map(|(_, b)| b),
            None => match root.join(&rel).canonicalize() {
                Ok(canon) if canon.starts_with(&root) && canon.is_file() => {
                    tokio::fs::read(&canon).await.ok()
                }
                _ => None,
            },
        };
        if let Some(bytes) = untracked {
            if bytes.iter().take(8192).any(|&b| b == 0) {
                diff_text = format!("Binary file {} (preview unavailable)", q.path);
            } else {
                let slice = &bytes[..bytes.len().min(MAX_UNTRACKED_BYTES)];
                let text = String::from_utf8_lossy(slice);
                let line_count = text.lines().count();
                let mut out = format!(
                    "--- /dev/null\n+++ b/{}\n@@ -0,0 +1,{} @@\n",
                    rel_str, line_count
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

    let root_alias = (!target.alias.is_empty()).then(|| target.alias.clone());
    Ok(Json(WorkspaceFileDiff {
        path: q.path,
        root: root_alias,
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
    #[serde(default)]
    root: Option<String>,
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
    #[serde(default)]
    root: Option<String>,
    content: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct WorkspaceFileWriteResponse {
    pub path: String,
    pub bytes: usize,
}

fn canonical_root(root: &Path) -> Result<PathBuf, ApiError> {
    root.canonicalize()
        .map_err(|_| ApiError::BadRequest("workspace_root is unavailable".into()))
}

async fn read_workspace_file(
    State(mgr): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Query(q): Query<WorkspaceFileQuery>,
) -> ApiResult<WorkspaceFileContent> {
    let local_roots = mgr.session_local_roots(&id).await?;
    let (target, rel_str) = resolve_session_root(&local_roots, q.root.as_deref(), &q.path)?;
    let rel = validate_rel_path(rel_str)?;
    if let Some(remote) = &target.remote {
        let (size, bytes) = remote
            .read_bytes(rel_str)
            .await
            .map_err(|e| ApiError::BadRequest(e.to_string()))?;
        if size as usize > MAX_WORKSPACE_READ_BYTES {
            return Err(ApiError::BadRequest(format!(
                "file exceeds the {} KiB canvas preview limit",
                MAX_WORKSPACE_READ_BYTES / 1024
            )));
        }
        if bytes.iter().take(8192).any(|&b| b == 0) {
            return Err(ApiError::BadRequest(
                "binary files cannot be previewed in Canvas".into(),
            ));
        }
        let content = String::from_utf8(bytes)
            .map_err(|_| ApiError::BadRequest("file is not valid UTF-8".into()))?;
        let size = content.len();
        return Ok(Json(WorkspaceFileContent {
            path: q.path,
            content,
            size,
        }));
    }
    let root = canonical_root(&target.path)?;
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
    let local_roots = mgr.session_local_roots(&id).await?;
    let (target, rel_str) = resolve_session_root(&local_roots, req.root.as_deref(), &req.path)?;
    if target.read_only {
        return Err(ApiError::BadRequest(format!(
            "root `{}` is read-only; writes are not permitted",
            target.alias
        )));
    }
    let rel = validate_rel_path(rel_str)?;
    if req.content.len() > MAX_WORKSPACE_WRITE_BYTES {
        return Err(ApiError::BadRequest(format!(
            "content exceeds the {} MiB limit",
            MAX_WORKSPACE_WRITE_BYTES / (1024 * 1024)
        )));
    }
    if let Some(remote) = &target.remote {
        remote
            .write_bytes(rel_str, req.content.as_bytes())
            .await
            .map_err(|e| ApiError::BadRequest(e.to_string()))?;
        return Ok(Json(WorkspaceFileWriteResponse {
            path: req.path,
            bytes: req.content.len(),
        }));
    }
    let root = canonical_root(&target.path)?;
    let full = root.join(&rel);
    if let Some(parent) = full.parent() {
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
    tokio::fs::write(&full, req.content.as_bytes())
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    Ok(Json(WorkspaceFileWriteResponse {
        path: req.path,
        bytes: req.content.len(),
    }))
}

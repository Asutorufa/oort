//! Git worktree isolated sessions (#106).
//!
//! - `GET  /api/git/repo?path=`                    — whether a local folder is in a Git repository
//!   (branches for the new-chat base branch picker)
//! - `GET  /api/sessions/{id}/worktree`            — the session's worktree and where it stands
//! - `POST /api/sessions/{id}/worktree/merge`      — squash / merge / ff-only / cherry-pick into
//!   the base branch, optionally removing the worktree afterwards
//! - `POST /api/sessions/{id}/worktree/discard`    — remove the worktree (and its branch)
//! - `GET  /api/worktrees`                         — every Oort-managed worktree, with disk usage
//! - `POST /api/worktrees/prune`                   — `git worktree prune` and mark vanished ones
//! - `DELETE /api/worktrees/{id}`                  — clean up an orphaned (or finished) worktree
//!
//! Worktrees live under `--worktree-dir` (default `~/.oort/worktrees`), one directory per
//! repository and session, so they never clutter the repository's parent directory.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use axum::Router;
use axum::extract::{Json, Path as AxumPath, Query, State};
use axum::routing::{delete, get, post};
use oort_agent::WorktreeBinding;
use oort_storage::worktrees::{NewSessionWorktree, SessionWorktree};
use oort_tools::worktree::{
    self as wt, MergeMode, MergeOutcome, RepoInfo, WorktreeError, WorktreeState,
};
use serde::{Deserialize, Serialize};

use crate::api::ApiError;
use crate::manager::SessionManager;
use crate::registry::Registry;
use oort_workbench::NamedLocalRoot;

type AppState = Arc<SessionManager>;
type ApiResult<T> = Result<Json<T>, ApiError>;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/git/repo", get(repo))
        .route("/sessions/{id}/worktree", get(session_worktree))
        .route("/sessions/{id}/worktree/merge", post(merge))
        .route("/sessions/{id}/worktree/discard", post(discard))
        .route("/worktrees", get(list))
        .route("/worktrees/prune", post(prune))
        .route("/worktrees/{id}", delete(remove_record))
}

/// Where Oort keeps worktrees unless `--worktree-dir` says otherwise: `~/.oort/worktrees`.
pub fn default_worktree_dir() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join(".oort")
        .join("worktrees")
}

/// `<repo-name>-<hash>`: one directory per repository (FNV-1a of its path).
fn repo_dir_name(repo: &Path) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in repo.as_os_str().as_encoded_bytes() {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    let name = wt::slug(
        &repo
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default(),
    );
    let name = if name.is_empty() { "repo".into() } else { name };
    format!("{name}-{:08x}", h as u32)
}

fn wt_err(e: WorktreeError) -> ApiError {
    match e {
        WorktreeError::Invalid(m) => ApiError::BadRequest(m),
        WorktreeError::Git(m) => ApiError::BadRequest(format!("git: {m}")),
        other => ApiError::Conflict(other.to_string()),
    }
}

/// The worktree a new session should get: which root it isolates and from where.
pub struct WorktreePlan {
    pub root_alias: String,
    /// The root's path as the session stores it (`workspace_root` / the Project root).
    pub source_path: String,
    pub base_ref: Option<String>,
    pub title_hint: String,
    pub project_id: Option<String>,
}

/// The root a worktree isolates: the one named `alias`, else the primary local one.
pub fn pick_root<'a>(
    roots: &'a [NamedLocalRoot],
    alias: Option<&str>,
) -> Result<&'a NamedLocalRoot, ApiError> {
    let target = match alias.map(str::trim).filter(|s| !s.is_empty()) {
        Some(alias) => roots
            .iter()
            .find(|r| r.alias == alias)
            .ok_or_else(|| ApiError::BadRequest(format!("unknown workspace root `{alias}`")))?,
        None => roots
            .iter()
            .filter(|r| !r.is_remote() && !r.read_only)
            .find(|r| r.is_primary)
            .or_else(|| roots.iter().find(|r| !r.is_remote() && !r.read_only))
            .ok_or_else(|| {
                ApiError::BadRequest(
                    "worktree isolation needs a local, writable workspace folder".into(),
                )
            })?,
    };
    if target.is_remote() {
        return Err(ApiError::BadRequest(
            "worktree isolation is only available for workspaces on this machine".into(),
        ));
    }
    if target.read_only {
        return Err(ApiError::BadRequest(format!(
            "root `{}` is read-only",
            target.alias
        )));
    }
    Ok(target)
}

/// Creates the session's worktree on disk and records it (#106). The caller removes it with
/// [`rollback`] if the session cannot be created after all.
pub async fn create_for_session(
    registry: &Registry,
    session_id: &str,
    plan: WorktreePlan,
) -> Result<SessionWorktree, ApiError> {
    let source = PathBuf::from(&plan.source_path);
    let info = wt::repo_info(&source).await.ok_or_else(|| {
        ApiError::BadRequest(format!(
            "{} is not inside a Git repository; worktree isolation needs one",
            plan.source_path
        ))
    })?;
    let top = PathBuf::from(&info.toplevel)
        .canonicalize()
        .unwrap_or_else(|_| PathBuf::from(&info.toplevel));
    let source_canon = source.canonicalize().unwrap_or(source.clone());
    if top != source_canon {
        return Err(ApiError::BadRequest(format!(
            "worktree isolation needs the repository's top-level folder ({})",
            info.toplevel
        )));
    }
    let base_ref = plan
        .base_ref
        .map(|r| r.trim().to_string())
        .filter(|r| !r.is_empty())
        .or_else(|| info.current_branch.clone())
        .unwrap_or_else(|| "HEAD".into());
    let short: String = session_id
        .chars()
        .rev()
        .filter(char::is_ascii_alphanumeric)
        .take(4)
        .collect::<String>()
        .chars()
        .rev()
        .collect();
    let branch = wt::branch_name(&plan.title_hint, &short);
    let base_dir = registry.worktree_dir.clone();
    let dest = base_dir.join(repo_dir_name(&top)).join(session_id);
    tokio::fs::create_dir_all(&base_dir)
        .await
        .map_err(|e| ApiError::Internal(format!("{}: {e}", base_dir.display())))?;
    if !wt::is_confined(&dest, &base_dir) {
        return Err(ApiError::BadRequest(
            "worktree path escapes the worktree directory".into(),
        ));
    }
    let base_commit = wt::create(&top, &dest, &branch, &base_ref)
        .await
        .map_err(wt_err)?;
    let dest_s = dest
        .canonicalize()
        .unwrap_or(dest)
        .to_string_lossy()
        .into_owned();
    let rec = registry
        .worktrees
        .create_worktree(NewSessionWorktree {
            id: crate::new_id(),
            session_id: session_id.to_string(),
            root_alias: plan.root_alias,
            project_id: plan.project_id,
            source_repo_path: plan.source_path,
            worktree_path: dest_s.clone(),
            branch_name: branch.clone(),
            base_ref,
            base_commit_sha: base_commit,
            ssh_host_id: None,
        })
        .await;
    match rec {
        Ok(r) => Ok(r),
        Err(e) => {
            let _ = wt::remove(&top, Path::new(&dest_s), true).await;
            let _ = wt::delete_branch(&top, &branch, true).await;
            Err(e.into())
        }
    }
}

/// Undoes [`create_for_session`].
pub async fn rollback(registry: &Registry, rec: &SessionWorktree) {
    let repo = Path::new(&rec.source_repo_path);
    let _ = wt::remove(repo, Path::new(&rec.worktree_path), true).await;
    let _ = wt::delete_branch(repo, &rec.branch_name, true).await;
    let _ = registry
        .worktrees
        .set_worktree_status(&rec.id, "removed")
        .await;
    let _ = registry.worktrees.delete_worktree(&rec.id).await;
}

/// The `<worktree>` note frozen into an isolated session's prompt.
pub fn prompt_note(w: &WorktreeBinding) -> String {
    let short = &w.base_commit[..w.base_commit.len().min(7)];
    format!(
        "<worktree>\nYou work in an isolated Git worktree at `{path}` on branch `{branch}`, \
         created from `{base}` ({short}). Other sessions may be working in the original \
         checkout at `{source}`: do not modify it or switch branches. Commit your work on \
         `{branch}`; the user reviews the diff and merges it into `{base}`.\n</worktree>",
        path = w.path,
        branch = w.branch,
        base = w.base_ref,
        source = w.source_path,
    )
}

// ----- repository probe ------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
struct RepoQuery {
    path: String,
}

#[derive(Debug, Serialize)]
struct RepoResponse {
    is_git_repo: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    repo: Option<RepoInfo>,
    /// The folder is the repository's top level (worktree isolation needs that).
    is_toplevel: bool,
    /// Where a new worktree for this repository would go.
    #[serde(skip_serializing_if = "Option::is_none")]
    worktree_dir: Option<String>,
}

async fn repo(State(mgr): State<AppState>, Query(q): Query<RepoQuery>) -> ApiResult<RepoResponse> {
    let path = crate::fs_api::expand_path(&q.path);
    if !path.is_dir() {
        return Ok(Json(RepoResponse {
            is_git_repo: false,
            repo: None,
            is_toplevel: false,
            worktree_dir: None,
        }));
    }
    let info = wt::repo_info(&path).await;
    let is_toplevel = info
        .as_ref()
        .is_some_and(|i| Path::new(&i.toplevel).canonicalize().ok() == path.canonicalize().ok());
    let worktree_dir = info.as_ref().map(|i| {
        mgr.registry()
            .worktree_dir
            .join(repo_dir_name(
                &Path::new(&i.toplevel)
                    .canonicalize()
                    .unwrap_or_else(|_| PathBuf::from(&i.toplevel)),
            ))
            .display()
            .to_string()
    });
    Ok(Json(RepoResponse {
        is_git_repo: info.is_some(),
        repo: info,
        is_toplevel,
        worktree_dir,
    }))
}

// ----- one session's worktree ----------------------------------------------------------------

#[derive(Debug, Serialize)]
pub struct WorktreeStatus {
    #[serde(flatten)]
    pub record: SessionWorktree,
    #[serde(flatten)]
    pub state: WorktreeState,
}

#[derive(Debug, Serialize)]
struct SessionWorktreeResponse {
    /// `None` when the session is not isolated (or its worktree was cleaned up).
    worktree: Option<WorktreeStatus>,
}

async fn status_of(rec: SessionWorktree) -> WorktreeStatus {
    let state = wt::state(
        Path::new(&rec.source_repo_path),
        Path::new(&rec.worktree_path),
        &rec.branch_name,
        &rec.base_ref,
    )
    .await;
    WorktreeStatus { record: rec, state }
}

async fn binding_of(mgr: &SessionManager, id: &str) -> Result<Option<WorktreeBinding>, ApiError> {
    Ok(mgr.lineage(id).await?.worktree)
}

async fn session_worktree(
    State(mgr): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> ApiResult<SessionWorktreeResponse> {
    let Some(b) = binding_of(&mgr, &id).await? else {
        return Ok(Json(SessionWorktreeResponse { worktree: None }));
    };
    let rec = mgr.registry().worktrees.get_worktree(&b.id).await?;
    Ok(Json(SessionWorktreeResponse {
        worktree: Some(status_of(rec).await),
    }))
}

#[derive(Debug, Deserialize)]
struct MergeRequest {
    #[serde(default)]
    mode: MergeMode,
    /// Default: the worktree's `base_ref`.
    #[serde(default)]
    target: Option<String>,
    #[serde(default)]
    commit_message: Option<String>,
    /// Commits uncommitted changes in the worktree first (otherwise they block the merge).
    #[serde(default)]
    commit_uncommitted: bool,
    /// Removes the worktree and its branch after a successful merge.
    #[serde(default)]
    cleanup_after: bool,
}

#[derive(Debug, Serialize)]
struct MergeResponse {
    #[serde(flatten)]
    outcome: MergeOutcome,
    /// The worktree was removed after merging.
    cleaned_up: bool,
    worktree: Option<WorktreeStatus>,
}

/// Every session that works in the worktree.
async fn users(mgr: &SessionManager, id: &str) -> Result<Vec<String>, ApiError> {
    Ok(mgr.registry().worktrees.worktree_sessions(id).await?)
}

async fn merge(
    State(mgr): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Json(req): Json<MergeRequest>,
) -> ApiResult<MergeResponse> {
    let b = binding_of(&mgr, &id)
        .await?
        .ok_or_else(|| ApiError::BadRequest("this session has no worktree".into()))?;
    let rec = mgr.registry().worktrees.get_worktree(&b.id).await?;
    let repo = PathBuf::from(&rec.source_repo_path);
    let target = req
        .target
        .map(|t| t.trim().to_string())
        .filter(|t| !t.is_empty())
        .unwrap_or_else(|| rec.base_ref.clone());
    let message = req
        .commit_message
        .map(|m| m.trim().to_string())
        .filter(|m| !m.is_empty())
        .unwrap_or_default();
    let message = if message.is_empty() {
        let title = mgr
            .lineage_title(&id)
            .await
            .filter(|t| !t.trim().is_empty())
            .unwrap_or_else(|| "Oort session".into());
        format!("{} ({})", title.trim(), rec.branch_name)
    } else {
        message
    };
    let scratch = mgr
        .registry()
        .worktree_dir
        .join(repo_dir_name(&repo))
        .join(format!("_merge-{}", crate::new_id()));
    let outcome = wt::merge(wt::MergeRequest {
        repo: &repo,
        worktree: Path::new(&rec.worktree_path),
        branch: &rec.branch_name,
        target: &target,
        mode: req.mode,
        message: &message,
        commit_uncommitted: req.commit_uncommitted,
        scratch: &scratch,
    })
    .await
    .map_err(wt_err)?;
    let mut cleaned_up = false;
    if outcome.merged {
        if req.cleanup_after {
            let sessions = users(&mgr, &rec.id).await?;
            mgr.stop_idle_loops(&sessions).await?;
            wt::remove(&repo, Path::new(&rec.worktree_path), false)
                .await
                .map_err(wt_err)?;
            // Squash and cherry-pick leave the branch's own commits unmerged in Git's eyes.
            let _ = wt::delete_branch(&repo, &rec.branch_name, true).await;
            mgr.registry()
                .worktrees
                .set_worktree_status(&rec.id, "merged")
                .await?;
            for s in &sessions {
                mgr.notify_updated(s).await;
            }
            cleaned_up = true;
        } else {
            mgr.notify_updated(&id).await;
        }
    }
    let worktree = if cleaned_up {
        None
    } else {
        Some(status_of(mgr.registry().worktrees.get_worktree(&rec.id).await?).await)
    };
    // The worktree moved on: Mission Control recomputes its diff stat.
    mgr.mission().forget_diff(&id);
    Ok(Json(MergeResponse {
        outcome,
        cleaned_up,
        worktree,
    }))
}

#[derive(Debug, Default, Deserialize)]
struct DiscardRequest {
    /// Drops uncommitted changes and unmerged commits (`git worktree remove --force`,
    /// `git branch -D`). Without it, a dirty worktree is refused.
    #[serde(default)]
    force: bool,
    /// Keeps the branch (only the worktree directory goes).
    #[serde(default)]
    keep_branch: bool,
}

#[derive(Debug, Serialize)]
struct DiscardResponse {
    removed: bool,
    branch_deleted: bool,
}

async fn discard_record(
    mgr: &SessionManager,
    rec: &SessionWorktree,
    force: bool,
    keep_branch: bool,
) -> Result<DiscardResponse, ApiError> {
    let repo = PathBuf::from(&rec.source_repo_path);
    let path = PathBuf::from(&rec.worktree_path);
    if !force && path.is_dir() {
        let st = wt::state(&repo, &path, &rec.branch_name, &rec.base_ref).await;
        if !st.dirty_files.is_empty() {
            return Err(ApiError::Conflict(format!(
                "the worktree has {} uncommitted change(s); discard with force to drop them",
                st.dirty_files.len()
            )));
        }
        if st.ahead > 0 && !keep_branch {
            return Err(ApiError::Conflict(format!(
                "branch `{}` has {} unmerged commit(s); discard with force to delete it",
                rec.branch_name, st.ahead
            )));
        }
    }
    let sessions = users(mgr, &rec.id).await?;
    mgr.stop_idle_loops(&sessions).await?;
    if repo.is_dir() {
        wt::remove(&repo, &path, force).await.map_err(wt_err)?;
    } else if path.is_dir() {
        // The repository is gone: only the directory is left to remove.
        let _ = tokio::fs::remove_dir_all(&path).await;
    }
    let branch_deleted = !keep_branch
        && repo.is_dir()
        && wt::delete_branch(&repo, &rec.branch_name, force)
            .await
            .is_ok();
    mgr.registry()
        .worktrees
        .set_worktree_status(&rec.id, "removed")
        .await?;
    for s in &sessions {
        mgr.notify_updated(s).await;
    }
    Ok(DiscardResponse {
        removed: true,
        branch_deleted,
    })
}

async fn discard(
    State(mgr): State<AppState>,
    AxumPath(id): AxumPath<String>,
    body: Option<Json<DiscardRequest>>,
) -> ApiResult<DiscardResponse> {
    let req = body.map(|b| b.0).unwrap_or_default();
    let b = binding_of(&mgr, &id)
        .await?
        .ok_or_else(|| ApiError::BadRequest("this session has no worktree".into()))?;
    let rec = mgr.registry().worktrees.get_worktree(&b.id).await?;
    Ok(Json(
        discard_record(&mgr, &rec, req.force, req.keep_branch).await?,
    ))
}

// ----- all worktrees -------------------------------------------------------------------------

#[derive(Debug, Serialize)]
struct WorktreeListItem {
    #[serde(flatten)]
    record: SessionWorktree,
    /// The directory exists.
    exists: bool,
    /// Bytes on disk (`0` when gone).
    disk_bytes: u64,
    /// Uncommitted changes (only checked for directories that exist).
    dirty: bool,
    /// Title of the session that created it (`None` once deleted).
    session_title: Option<String>,
    /// Sessions still working in it.
    session_count: usize,
}

#[derive(Debug, Serialize)]
struct WorktreeListResponse {
    worktrees: Vec<WorktreeListItem>,
    base_dir: String,
    total_bytes: u64,
}

async fn list(State(mgr): State<AppState>) -> ApiResult<WorktreeListResponse> {
    let recs = mgr.registry().worktrees.list_worktrees().await?;
    let mut out = Vec::with_capacity(recs.len());
    let mut total = 0u64;
    for rec in recs {
        let path = PathBuf::from(&rec.worktree_path);
        let exists = path.is_dir();
        let disk_bytes = if exists {
            let p = path.clone();
            tokio::task::spawn_blocking(move || wt::dir_size(&p))
                .await
                .unwrap_or(0)
        } else {
            0
        };
        total += disk_bytes;
        let dirty = exists
            && rec.status != "merged"
            && rec.status != "removed"
            && !wt::state(
                Path::new(&rec.source_repo_path),
                &path,
                &rec.branch_name,
                &rec.base_ref,
            )
            .await
            .dirty_files
            .is_empty();
        let session_title = mgr.lineage_title(&rec.session_id).await;
        let session_count = users(&mgr, &rec.id).await.map(|v| v.len()).unwrap_or(0);
        out.push(WorktreeListItem {
            record: rec,
            exists,
            disk_bytes,
            dirty,
            session_title,
            session_count,
        });
    }
    Ok(Json(WorktreeListResponse {
        worktrees: out,
        base_dir: mgr.registry().worktree_dir.display().to_string(),
        total_bytes: total,
    }))
}

#[derive(Debug, Serialize)]
struct PruneResponse {
    /// Worktrees newly marked `orphaned`.
    orphaned: usize,
    /// Repositories `git worktree prune` ran in.
    pruned_repos: usize,
}

/// Marks active worktrees whose directory or sessions are gone as `orphaned` (startup
/// reconciliation and `POST /api/worktrees/prune`). Never deletes anything.
pub async fn reconcile(registry: &Registry) -> usize {
    let Ok(recs) = registry.worktrees.list_worktrees().await else {
        return 0;
    };
    let mut n = 0;
    for rec in recs.iter().filter(|r| r.status == "active") {
        let gone = !Path::new(&rec.worktree_path).is_dir();
        let unused = registry
            .worktrees
            .worktree_sessions(&rec.id)
            .await
            .is_ok_and(|v| v.is_empty());
        if (gone || unused)
            && registry
                .worktrees
                .set_worktree_status(&rec.id, "orphaned")
                .await
                .is_ok()
        {
            tracing::info!(worktree = %rec.worktree_path, gone, "worktree marked orphaned");
            n += 1;
        }
    }
    n
}

async fn prune(State(mgr): State<AppState>) -> ApiResult<PruneResponse> {
    let orphaned = reconcile(mgr.registry()).await;
    let recs = mgr.registry().worktrees.list_worktrees().await?;
    let mut repos: Vec<&str> = recs.iter().map(|r| r.source_repo_path.as_str()).collect();
    repos.sort_unstable();
    repos.dedup();
    let mut pruned_repos = 0;
    for r in repos {
        if Path::new(r).is_dir() && wt::prune(Path::new(r)).await.is_ok() {
            pruned_repos += 1;
        }
    }
    Ok(Json(PruneResponse {
        orphaned,
        pruned_repos,
    }))
}

#[derive(Debug, Default, Deserialize)]
struct RemoveQuery {
    #[serde(default)]
    force: bool,
}

/// Cleans up a worktree from Settings: removes the directory and branch (when still there)
/// and forgets the record. A worktree some session still uses is refused.
async fn remove_record(
    State(mgr): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Query(q): Query<RemoveQuery>,
) -> ApiResult<DiscardResponse> {
    let rec = mgr.registry().worktrees.get_worktree(&id).await?;
    if !users(&mgr, &id).await?.is_empty() && rec.status == "active" {
        return Err(ApiError::Conflict(
            "a session still works in this worktree; discard it from that chat".into(),
        ));
    }
    let res = if Path::new(&rec.worktree_path).exists() {
        discard_record(&mgr, &rec, q.force, false).await?
    } else {
        if Path::new(&rec.source_repo_path).is_dir() {
            let _ = wt::prune(Path::new(&rec.source_repo_path)).await;
        }
        DiscardResponse {
            removed: true,
            branch_deleted: false,
        }
    };
    if mgr.registry().worktrees.get_worktree(&id).await?.status == "active" {
        mgr.registry()
            .worktrees
            .set_worktree_status(&id, "removed")
            .await?;
    }
    mgr.registry().worktrees.delete_worktree(&id).await?;
    Ok(Json(res))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repo_dirs_are_stable_and_safe() {
        let a = repo_dir_name(Path::new("/home/u/My Repo"));
        assert_eq!(a, repo_dir_name(Path::new("/home/u/My Repo")));
        assert!(a.starts_with("my-repo-"));
        assert_ne!(a, repo_dir_name(Path::new("/home/v/My Repo")));
        assert!(repo_dir_name(Path::new("/")).starts_with("repo-"));
    }

    #[test]
    fn prompt_note_names_branch_and_base() {
        let note = prompt_note(&WorktreeBinding {
            id: "w".into(),
            root_alias: String::new(),
            source_path: "/repo".into(),
            path: "/wt/s".into(),
            branch: "oort/x-1".into(),
            base_ref: "main".into(),
            base_commit: "0123456789abcdef".into(),
        });
        assert!(note.contains("`oort/x-1`"));
        assert!(note.contains("(0123456)"));
        assert!(note.contains("`/repo`"));
    }
}

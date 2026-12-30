//! Git Source Control operations (#166) routed through `NamedLocalRoot` (Local + SSH + Worktree).

use serde::{Deserialize, Serialize};

pub use super::git_parse::{DiffHunk, GitStatusEntry};
use super::git_parse::{parse_diff_hunks, parse_porcelain_v2};
use super::worktrees::{
    normalize_path_for_id, normalized_toplevel, resolve_target_root, worktree_id_for_path,
};
use super::{
    GIT_SYNC_TIMEOUT, GIT_TIMEOUT, MAX_DIFF_BYTES, Workbench, WorkbenchError, check_writable,
    git_error_msg, git_for, rel_to_unix, resolve_local_existing, validate_rel_path,
};

// ----- status --------------------------------------------------------------------------------

#[derive(Debug, Default, Deserialize)]
pub struct RootQuery {
    #[serde(default)]
    root: Option<String>,
    #[serde(default)]
    worktree: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct GitStatusResponse {
    pub root: String,
    pub is_git_repo: bool,
    pub read_only: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub upstream: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub head_sha: Option<String>,
    pub ahead: usize,
    pub behind: usize,
    pub staged: Vec<GitStatusEntry>,
    pub unstaged: Vec<GitStatusEntry>,
    pub untracked: Vec<GitStatusEntry>,
}

pub async fn git_status(ws: &Workbench, q: RootQuery) -> Result<GitStatusResponse, WorkbenchError> {
    let target = resolve_target_root(&ws.roots, q.root.as_deref(), q.worktree.as_deref()).await?;

    let inside = git_for(
        &target,
        &["rev-parse", "--is-inside-work-tree"],
        None,
        GIT_TIMEOUT,
    )
    .await
    .is_some_and(|o| o.status.success());
    if !inside {
        return Ok(GitStatusResponse {
            root: target.alias.clone(),
            is_git_repo: false,
            read_only: target.read_only,
            branch: None,
            upstream: None,
            head_sha: None,
            ahead: 0,
            behind: 0,
            staged: Vec::new(),
            unstaged: Vec::new(),
            untracked: Vec::new(),
        });
    }

    let out = git_for(
        &target,
        &["status", "--porcelain=v2", "--branch", "-uall"],
        None,
        GIT_TIMEOUT,
    )
    .await
    .ok_or_else(|| WorkbenchError::Internal("failed to run git status".into()))?;
    if !out.status.success() {
        return Err(WorkbenchError::BadRequest(git_error_msg(
            &out,
            "git status failed",
        )));
    }
    let parsed = parse_porcelain_v2(&String::from_utf8_lossy(&out.stdout));
    Ok(GitStatusResponse {
        root: target.alias.clone(),
        is_git_repo: true,
        read_only: target.read_only,
        branch: parsed.branch,
        upstream: parsed.upstream,
        head_sha: parsed.head_sha,
        ahead: parsed.ahead,
        behind: parsed.behind,
        staged: parsed.staged,
        unstaged: parsed.unstaged,
        untracked: parsed.untracked,
    })
}

// ----- structured diff & hunk parsing --------------------------------------------------------

#[derive(Debug, Deserialize)]
pub struct GitDiffQuery {
    #[serde(default)]
    root: Option<String>,
    #[serde(default)]
    worktree: Option<String>,
    path: String,
    #[serde(default)]
    staged: bool,
    /// Optional base branch/ref for cumulative comparison (`git diff <merge-base> -- <path>`).
    #[serde(default)]
    base: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct GitDiffResponse {
    pub root: String,
    pub path: String,
    pub staged: bool,
    pub diff: String,
    pub truncated: bool,
    pub hunks: Vec<DiffHunk>,
}

pub async fn git_diff(ws: &Workbench, q: GitDiffQuery) -> Result<GitDiffResponse, WorkbenchError> {
    let target = resolve_target_root(&ws.roots, q.root.as_deref(), q.worktree.as_deref()).await?;
    let rel = validate_rel_path(&q.path, false)?;
    let rel_str = rel_to_unix(&rel);

    let base_ref = match q.base.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(b) => {
            if b.starts_with('-')
                || b.contains('\0')
                || b.contains("..")
                || b.chars().any(char::is_whitespace)
            {
                return Err(WorkbenchError::BadRequest("invalid base ref".into()));
            }
            let mb = git_for(&target, &["merge-base", b, "HEAD"], None, GIT_TIMEOUT)
                .await
                .filter(|o| o.status.success())
                .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| b.to_string());
            Some(mb)
        }
        None => None,
    };

    let args: Vec<&str> = if let Some(ref mb) = base_ref {
        vec!["diff", "-M", mb.as_str(), "--", &rel_str]
    } else if q.staged {
        vec!["diff", "--cached", "-M", "--", &rel_str]
    } else {
        vec!["diff", "-M", "--", &rel_str]
    };

    let mut diff_text = git_for(&target, &args, None, GIT_TIMEOUT)
        .await
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default();

    // Synthesize a unified diff for untracked files when viewing working tree or base compare.
    if diff_text.trim().is_empty() && (!q.staged || base_ref.is_some()) {
        let bytes = match &target.remote {
            Some(remote) => remote.read_bytes(&rel_str).await.ok().map(|(_, b)| b),
            None => resolve_local_existing(&target.path, &rel)
                .ok()
                .filter(|(_, p)| p.is_file())
                .and_then(|(_, p)| std::fs::read(p).ok()),
        };
        if let Some(b) = bytes
            && let Ok(text) = std::str::from_utf8(&b)
        {
            let lines: Vec<&str> = text.lines().collect();
            let mut synth = format!(
                "diff --git a/{rel_str} b/{rel_str}\n--- /dev/null\n+++ b/{rel_str}\n@@ -0,0 +1,{} @@\n",
                lines.len()
            );
            for l in lines {
                synth.push('+');
                synth.push_str(l);
                synth.push('\n');
            }
            diff_text = synth;
        }
    }

    let truncated = diff_text.len() > MAX_DIFF_BYTES;
    if truncated {
        let mut end = MAX_DIFF_BYTES;
        while !diff_text.is_char_boundary(end) {
            end -= 1;
        }
        diff_text.truncate(end);
    }

    let hunks = parse_diff_hunks(&diff_text);
    Ok(GitDiffResponse {
        root: target.alias.clone(),
        path: rel_str,
        staged: q.staged,
        diff: diff_text,
        truncated,
        hunks,
    })
}

// ----- stage / unstage / discard -------------------------------------------------------------

#[derive(Debug, Deserialize)]
pub struct GitStageRequest {
    #[serde(default)]
    root: Option<String>,
    #[serde(default)]
    worktree: Option<String>,
    #[serde(default)]
    paths: Vec<String>,
    #[serde(default)]
    all: bool,
    /// Optional single-hunk unified patch to apply to the index.
    #[serde(default)]
    patch: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct GitOkResponse {
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub output: Option<String>,
}

pub async fn git_stage(
    ws: &Workbench,
    req: GitStageRequest,
) -> Result<GitOkResponse, WorkbenchError> {
    let target =
        resolve_target_root(&ws.roots, req.root.as_deref(), req.worktree.as_deref()).await?;
    check_writable(&target)?;

    if let Some(patch) = req.patch.as_deref().filter(|p| !p.trim().is_empty()) {
        let out = git_for(
            &target,
            &["apply", "--cached", "--unidiff-zero", "-"],
            Some(patch.as_bytes()),
            GIT_TIMEOUT,
        )
        .await
        .ok_or_else(|| WorkbenchError::Internal("failed to run git apply".into()))?;
        if !out.status.success() {
            return Err(WorkbenchError::BadRequest(git_error_msg(
                &out,
                "failed to stage hunk",
            )));
        }
        return Ok(GitOkResponse {
            ok: true,
            output: None,
        });
    }

    let out = if req.all {
        git_for(&target, &["add", "-A"], None, GIT_TIMEOUT).await
    } else {
        if req.paths.is_empty() {
            return Err(WorkbenchError::BadRequest(
                "specify `paths`, `patch`, or `all: true`".into(),
            ));
        }
        let mut clean_paths = Vec::with_capacity(req.paths.len());
        for p in &req.paths {
            clean_paths.push(rel_to_unix(&validate_rel_path(p, false)?));
        }
        let mut args = vec!["add", "--"];
        args.extend(clean_paths.iter().map(String::as_str));
        git_for(&target, &args, None, GIT_TIMEOUT).await
    }
    .ok_or_else(|| WorkbenchError::Internal("failed to run git add".into()))?;

    if !out.status.success() {
        return Err(WorkbenchError::BadRequest(git_error_msg(
            &out,
            "git add failed",
        )));
    }
    Ok(GitOkResponse {
        ok: true,
        output: None,
    })
}

pub async fn git_unstage(
    ws: &Workbench,
    req: GitStageRequest,
) -> Result<GitOkResponse, WorkbenchError> {
    let target =
        resolve_target_root(&ws.roots, req.root.as_deref(), req.worktree.as_deref()).await?;
    check_writable(&target)?;

    if let Some(patch) = req.patch.as_deref().filter(|p| !p.trim().is_empty()) {
        let out = git_for(
            &target,
            &["apply", "--cached", "--reverse", "--unidiff-zero", "-"],
            Some(patch.as_bytes()),
            GIT_TIMEOUT,
        )
        .await
        .ok_or_else(|| WorkbenchError::Internal("failed to run git apply".into()))?;
        if !out.status.success() {
            return Err(WorkbenchError::BadRequest(git_error_msg(
                &out,
                "failed to unstage hunk",
            )));
        }
        return Ok(GitOkResponse {
            ok: true,
            output: None,
        });
    }

    let out = if req.all {
        git_for(&target, &["reset", "HEAD"], None, GIT_TIMEOUT).await
    } else {
        if req.paths.is_empty() {
            return Err(WorkbenchError::BadRequest(
                "specify `paths`, `patch`, or `all: true`".into(),
            ));
        }
        let mut clean_paths = Vec::with_capacity(req.paths.len());
        for p in &req.paths {
            clean_paths.push(rel_to_unix(&validate_rel_path(p, false)?));
        }
        let mut args = vec!["reset", "HEAD", "--"];
        args.extend(clean_paths.iter().map(String::as_str));
        git_for(&target, &args, None, GIT_TIMEOUT).await
    }
    .ok_or_else(|| WorkbenchError::Internal("failed to run git reset".into()))?;

    if !out.status.success() {
        return Err(WorkbenchError::BadRequest(git_error_msg(
            &out,
            "git reset failed",
        )));
    }
    Ok(GitOkResponse {
        ok: true,
        output: None,
    })
}

#[derive(Debug, Deserialize)]
pub struct GitDiscardRequest {
    #[serde(default)]
    root: Option<String>,
    #[serde(default)]
    worktree: Option<String>,
    #[serde(default)]
    paths: Vec<String>,
    #[serde(default)]
    patch: Option<String>,
    #[serde(default)]
    untracked: bool,
}

pub async fn git_discard(
    ws: &Workbench,
    req: GitDiscardRequest,
) -> Result<GitOkResponse, WorkbenchError> {
    let target =
        resolve_target_root(&ws.roots, req.root.as_deref(), req.worktree.as_deref()).await?;
    check_writable(&target)?;

    if let Some(patch) = req.patch.as_deref().filter(|p| !p.trim().is_empty()) {
        let out = git_for(
            &target,
            &["apply", "--reverse", "--unidiff-zero", "-"],
            Some(patch.as_bytes()),
            GIT_TIMEOUT,
        )
        .await
        .ok_or_else(|| WorkbenchError::Internal("failed to run git apply".into()))?;
        if !out.status.success() {
            return Err(WorkbenchError::BadRequest(git_error_msg(
                &out,
                "failed to discard hunk",
            )));
        }
        ws.files_changed(&target).await;
        return Ok(GitOkResponse {
            ok: true,
            output: None,
        });
    }

    if req.paths.is_empty() {
        return Err(WorkbenchError::BadRequest(
            "specify `paths` or `patch` to discard".into(),
        ));
    }
    let mut clean_paths = Vec::with_capacity(req.paths.len());
    for p in &req.paths {
        clean_paths.push(rel_to_unix(&validate_rel_path(p, false)?));
    }

    if req.untracked {
        let mut args = vec!["clean", "-f", "-d", "--"];
        args.extend(clean_paths.iter().map(String::as_str));
        let out = git_for(&target, &args, None, GIT_TIMEOUT)
            .await
            .ok_or_else(|| WorkbenchError::Internal("failed to run git clean".into()))?;
        if !out.status.success() {
            return Err(WorkbenchError::BadRequest(git_error_msg(
                &out,
                "git clean failed",
            )));
        }
    } else {
        let mut args = vec!["checkout", "--"];
        args.extend(clean_paths.iter().map(String::as_str));
        let out = git_for(&target, &args, None, GIT_TIMEOUT)
            .await
            .ok_or_else(|| WorkbenchError::Internal("failed to run git checkout".into()))?;
        if !out.status.success() {
            return Err(WorkbenchError::BadRequest(git_error_msg(
                &out,
                "git checkout failed",
            )));
        }
    }

    ws.files_changed(&target).await;
    Ok(GitOkResponse {
        ok: true,
        output: None,
    })
}

// ----- commit & AI commit message ------------------------------------------------------------

#[derive(Debug, Deserialize)]
pub struct GitCommitRequest {
    #[serde(default)]
    root: Option<String>,
    #[serde(default)]
    worktree: Option<String>,
    message: String,
    #[serde(default)]
    amend: bool,
}

#[derive(Debug, Serialize)]
pub struct GitCommitResponse {
    pub ok: bool,
    pub sha: Option<String>,
    pub output: String,
}

pub async fn git_commit(
    ws: &Workbench,
    req: GitCommitRequest,
) -> Result<GitCommitResponse, WorkbenchError> {
    let target =
        resolve_target_root(&ws.roots, req.root.as_deref(), req.worktree.as_deref()).await?;
    check_writable(&target)?;
    let msg = req.message.trim();
    if msg.is_empty() {
        return Err(WorkbenchError::BadRequest("commit message is empty".into()));
    }

    let mut args = vec!["commit", "-m", msg];
    if req.amend {
        args.push("--amend");
    }
    let out = git_for(&target, &args, None, GIT_TIMEOUT)
        .await
        .ok_or_else(|| WorkbenchError::Internal("failed to run git commit".into()))?;
    if !out.status.success() {
        return Err(WorkbenchError::BadRequest(git_error_msg(
            &out,
            "git commit failed",
        )));
    }
    let sha = git_for(
        &target,
        &["rev-parse", "--short", "HEAD"],
        None,
        GIT_TIMEOUT,
    )
    .await
    .filter(|o| o.status.success())
    .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
    .filter(|s| !s.is_empty());

    Ok(GitCommitResponse {
        ok: true,
        sha,
        output: String::from_utf8_lossy(&out.stdout).trim().to_string(),
    })
}

/// What a commit message is written from.
pub struct CommitDiff {
    /// `git diff --stat` of what is staged.
    pub stat: String,
    /// The staged changes, or else the unstaged ones.
    pub diff: String,
}

impl CommitDiff {
    /// A message for when no model writes one.
    pub fn fallback_message(&self) -> String {
        let first_file = self
            .stat
            .lines()
            .next()
            .and_then(|l| l.split('|').next())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("workspace");
        format!("chore: update {first_file}")
    }
}

pub async fn commit_diff(ws: &Workbench, q: RootQuery) -> Result<CommitDiff, WorkbenchError> {
    let target = resolve_target_root(&ws.roots, q.root.as_deref(), q.worktree.as_deref()).await?;

    let staged_stat = git_for(&target, &["diff", "--cached", "--stat"], None, GIT_TIMEOUT)
        .await
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default();
    let mut diff_text = git_for(&target, &["diff", "--cached"], None, GIT_TIMEOUT)
        .await
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default();
    // Fall back to unstaged diff if nothing is staged yet.
    if diff_text.trim().is_empty() {
        diff_text = git_for(&target, &["diff"], None, GIT_TIMEOUT)
            .await
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
            .unwrap_or_default();
    }
    if diff_text.trim().is_empty() {
        return Err(WorkbenchError::BadRequest(
            "no staged or modified changes to summarize".into(),
        ));
    }
    Ok(CommitDiff {
        stat: staged_stat,
        diff: diff_text,
    })
}

// ----- branches, checkout, sync, log, show ---------------------------------------------------

#[derive(Debug, Clone, Serialize)]
pub struct GitBranchEntry {
    pub name: String,
    pub current: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub worktree_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub worktree_path: Option<String>,
    pub is_other_worktree: bool,
}

#[derive(Debug, Serialize)]
pub struct GitBranchesResponse {
    pub current: Option<String>,
    pub branches: Vec<GitBranchEntry>,
}

pub async fn git_branches(
    ws: &Workbench,
    q: RootQuery,
) -> Result<GitBranchesResponse, WorkbenchError> {
    let target = resolve_target_root(&ws.roots, q.root.as_deref(), q.worktree.as_deref()).await?;
    let is_remote = target.is_remote();
    let current_top = normalized_toplevel(&target).await;
    let out = git_for(
        &target,
        &[
            "for-each-ref",
            "--format=%(HEAD)\t%(refname:short)\t%(worktreepath)",
            "refs/heads",
        ],
        None,
        GIT_TIMEOUT,
    )
    .await
    .ok_or_else(|| WorkbenchError::Internal("failed to list git branches".into()))?;
    if !out.status.success() {
        return Err(WorkbenchError::BadRequest(git_error_msg(
            &out,
            "failed to list branches",
        )));
    }
    let mut current = None;
    let mut branches = Vec::new();
    for line in String::from_utf8_lossy(&out.stdout).lines() {
        let mut parts = line.splitn(3, '\t');
        let (Some(head), Some(name)) = (parts.next(), parts.next()) else {
            continue;
        };
        let raw_wt = parts.next().map(str::trim).unwrap_or("");
        let is_cur = head.trim() == "*";
        if is_cur {
            current = Some(name.to_string());
        }
        let (worktree_id, worktree_path, is_other_worktree) = if !raw_wt.is_empty() {
            let norm = normalize_path_for_id(raw_wt, is_remote);
            let wt_id = worktree_id_for_path(&norm);
            let other = !is_cur && norm != current_top;
            (Some(wt_id), Some(norm), other)
        } else {
            (None, None, false)
        };
        branches.push(GitBranchEntry {
            name: name.to_string(),
            current: is_cur,
            worktree_id,
            worktree_path,
            is_other_worktree,
        });
    }
    Ok(GitBranchesResponse { current, branches })
}

#[derive(Debug, Deserialize)]
pub struct GitCheckoutRequest {
    #[serde(default)]
    root: Option<String>,
    #[serde(default)]
    worktree: Option<String>,
    branch: String,
    #[serde(default)]
    create: bool,
}

pub async fn git_checkout(
    ws: &Workbench,
    req: GitCheckoutRequest,
) -> Result<GitOkResponse, WorkbenchError> {
    let target =
        resolve_target_root(&ws.roots, req.root.as_deref(), req.worktree.as_deref()).await?;
    check_writable(&target)?;
    let branch = req.branch.trim();
    if branch.is_empty() || branch.starts_with('-') || branch.contains("..") {
        return Err(WorkbenchError::BadRequest("invalid branch name".into()));
    }
    let args: Vec<&str> = if req.create {
        vec!["checkout", "-b", branch]
    } else {
        vec!["checkout", branch]
    };
    let out = git_for(&target, &args, None, GIT_TIMEOUT)
        .await
        .ok_or_else(|| WorkbenchError::Internal("failed to run git checkout".into()))?;
    if !out.status.success() {
        return Err(WorkbenchError::BadRequest(git_error_msg(
            &out,
            "git checkout failed",
        )));
    }
    ws.files_changed(&target).await;
    Ok(GitOkResponse {
        ok: true,
        output: Some(String::from_utf8_lossy(&out.stderr).trim().to_string()),
    })
}

#[derive(Debug, Deserialize)]
pub struct GitSyncRequest {
    #[serde(default)]
    root: Option<String>,
    #[serde(default)]
    worktree: Option<String>,
    /// `"fetch"`, `"pull"`, or `"push"`.
    action: String,
}

pub async fn git_sync(
    ws: &Workbench,
    req: GitSyncRequest,
) -> Result<GitOkResponse, WorkbenchError> {
    let target =
        resolve_target_root(&ws.roots, req.root.as_deref(), req.worktree.as_deref()).await?;
    if req.action != "fetch" {
        check_writable(&target)?;
    }
    let args: &[&str] = match req.action.as_str() {
        "fetch" => &["fetch", "--prune"],
        "pull" => &["pull", "--ff-only"],
        "push" => &["push"],
        other => {
            return Err(WorkbenchError::BadRequest(format!(
                "unsupported sync action `{other}`"
            )));
        }
    };
    let out = git_for(&target, args, None, GIT_SYNC_TIMEOUT)
        .await
        .ok_or_else(|| WorkbenchError::Internal("git sync timed out".into()))?;
    if !out.status.success() {
        return Err(WorkbenchError::BadRequest(git_error_msg(
            &out,
            "git sync failed",
        )));
    }
    let combined = format!(
        "{}\n{}",
        String::from_utf8_lossy(&out.stdout).trim(),
        String::from_utf8_lossy(&out.stderr).trim()
    )
    .trim()
    .to_string();
    ws.files_changed(&target).await;
    Ok(GitOkResponse {
        ok: true,
        output: (!combined.is_empty()).then_some(combined),
    })
}

//! Git Source Control endpoints (#166) routed through `NamedLocalRoot` (Local + SSH + Worktree).

use std::time::Duration;

use axum::extract::{Json, Path as AxumPath, Query, State};
use oort_llm::{ChatRequest, Message, ThinkingConfig, collect_stream};
use serde::{Deserialize, Serialize};

pub use super::git_parse::{DiffHunk, GitStatusEntry};
use super::git_parse::{parse_diff_hunks, parse_porcelain_v2};
use super::{
    ApiResult, AppState, GIT_SYNC_TIMEOUT, GIT_TIMEOUT, MAX_DIFF_BYTES, check_writable,
    git_error_msg, git_for, rel_to_unix, resolve_local_existing, resolve_root, validate_rel_path,
};
use crate::api::ApiError;

const COMMIT_MSG_SYSTEM: &str = "You write concise Git commit messages in Conventional Commits \
format (e.g., `feat(scope): summary`, `fix(scope): summary`, `refactor: summary`). Reply with \
ONLY the commit subject line (max 72 chars), no quotes, no backticks, no markdown fences, and \
no trailing period.";
const COMMIT_MSG_TIMEOUT: Duration = Duration::from_secs(20);

// ----- status --------------------------------------------------------------------------------

#[derive(Debug, Default, Deserialize)]
pub(super) struct RootQuery {
    #[serde(default)]
    root: Option<String>,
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

pub(super) async fn git_status(
    State(mgr): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Query(q): Query<RootQuery>,
) -> ApiResult<GitStatusResponse> {
    let local_roots = mgr.session_local_roots(&id).await?;
    let target = resolve_root(&local_roots, q.root.as_deref())?;

    let inside = git_for(
        target,
        &["rev-parse", "--is-inside-work-tree"],
        None,
        GIT_TIMEOUT,
    )
    .await
    .is_some_and(|o| o.status.success());
    if !inside {
        return Ok(Json(GitStatusResponse {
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
        }));
    }

    let out = git_for(
        target,
        &["status", "--porcelain=v2", "--branch", "-uall"],
        None,
        GIT_TIMEOUT,
    )
    .await
    .ok_or_else(|| ApiError::Internal("failed to run git status".into()))?;
    if !out.status.success() {
        return Err(ApiError::BadRequest(git_error_msg(
            &out,
            "git status failed",
        )));
    }
    let parsed = parse_porcelain_v2(&String::from_utf8_lossy(&out.stdout));
    Ok(Json(GitStatusResponse {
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
    }))
}

// ----- structured diff & hunk parsing --------------------------------------------------------

#[derive(Debug, Deserialize)]
pub(super) struct GitDiffQuery {
    #[serde(default)]
    root: Option<String>,
    path: String,
    #[serde(default)]
    staged: bool,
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

pub(super) async fn git_diff(
    State(mgr): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Query(q): Query<GitDiffQuery>,
) -> ApiResult<GitDiffResponse> {
    let local_roots = mgr.session_local_roots(&id).await?;
    let target = resolve_root(&local_roots, q.root.as_deref())?;
    let rel = validate_rel_path(&q.path, false)?;
    let rel_str = rel_to_unix(&rel);

    let args: Vec<&str> = if q.staged {
        vec!["diff", "--cached", "-M", "--", &rel_str]
    } else {
        vec!["diff", "-M", "--", &rel_str]
    };

    let mut diff_text = git_for(target, &args, None, GIT_TIMEOUT)
        .await
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default();

    // Synthesize a unified diff for untracked files when viewing working tree.
    if diff_text.trim().is_empty() && !q.staged {
        let bytes = match &target.ssh {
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
    Ok(Json(GitDiffResponse {
        root: target.alias.clone(),
        path: rel_str,
        staged: q.staged,
        diff: diff_text,
        truncated,
        hunks,
    }))
}

// ----- stage / unstage / discard -------------------------------------------------------------

#[derive(Debug, Deserialize)]
pub(super) struct GitStageRequest {
    #[serde(default)]
    root: Option<String>,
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

pub(super) async fn git_stage(
    State(mgr): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Json(req): Json<GitStageRequest>,
) -> ApiResult<GitOkResponse> {
    let local_roots = mgr.session_local_roots(&id).await?;
    let target = resolve_root(&local_roots, req.root.as_deref())?;
    check_writable(target)?;

    if let Some(patch) = req.patch.as_deref().filter(|p| !p.trim().is_empty()) {
        let out = git_for(
            target,
            &["apply", "--cached", "--unidiff-zero", "-"],
            Some(patch.as_bytes()),
            GIT_TIMEOUT,
        )
        .await
        .ok_or_else(|| ApiError::Internal("failed to run git apply".into()))?;
        if !out.status.success() {
            return Err(ApiError::BadRequest(git_error_msg(
                &out,
                "failed to stage hunk",
            )));
        }
        return Ok(Json(GitOkResponse {
            ok: true,
            output: None,
        }));
    }

    let out = if req.all {
        git_for(target, &["add", "-A"], None, GIT_TIMEOUT).await
    } else {
        if req.paths.is_empty() {
            return Err(ApiError::BadRequest(
                "specify `paths`, `patch`, or `all: true`".into(),
            ));
        }
        let mut clean_paths = Vec::with_capacity(req.paths.len());
        for p in &req.paths {
            clean_paths.push(rel_to_unix(&validate_rel_path(p, false)?));
        }
        let mut args = vec!["add", "--"];
        args.extend(clean_paths.iter().map(String::as_str));
        git_for(target, &args, None, GIT_TIMEOUT).await
    }
    .ok_or_else(|| ApiError::Internal("failed to run git add".into()))?;

    if !out.status.success() {
        return Err(ApiError::BadRequest(git_error_msg(&out, "git add failed")));
    }
    Ok(Json(GitOkResponse {
        ok: true,
        output: None,
    }))
}

pub(super) async fn git_unstage(
    State(mgr): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Json(req): Json<GitStageRequest>,
) -> ApiResult<GitOkResponse> {
    let local_roots = mgr.session_local_roots(&id).await?;
    let target = resolve_root(&local_roots, req.root.as_deref())?;
    check_writable(target)?;

    if let Some(patch) = req.patch.as_deref().filter(|p| !p.trim().is_empty()) {
        let out = git_for(
            target,
            &["apply", "--cached", "--reverse", "--unidiff-zero", "-"],
            Some(patch.as_bytes()),
            GIT_TIMEOUT,
        )
        .await
        .ok_or_else(|| ApiError::Internal("failed to run git apply".into()))?;
        if !out.status.success() {
            return Err(ApiError::BadRequest(git_error_msg(
                &out,
                "failed to unstage hunk",
            )));
        }
        return Ok(Json(GitOkResponse {
            ok: true,
            output: None,
        }));
    }

    let out = if req.all {
        git_for(target, &["reset", "HEAD"], None, GIT_TIMEOUT).await
    } else {
        if req.paths.is_empty() {
            return Err(ApiError::BadRequest(
                "specify `paths`, `patch`, or `all: true`".into(),
            ));
        }
        let mut clean_paths = Vec::with_capacity(req.paths.len());
        for p in &req.paths {
            clean_paths.push(rel_to_unix(&validate_rel_path(p, false)?));
        }
        let mut args = vec!["reset", "HEAD", "--"];
        args.extend(clean_paths.iter().map(String::as_str));
        git_for(target, &args, None, GIT_TIMEOUT).await
    }
    .ok_or_else(|| ApiError::Internal("failed to run git reset".into()))?;

    if !out.status.success() {
        return Err(ApiError::BadRequest(git_error_msg(
            &out,
            "git reset failed",
        )));
    }
    Ok(Json(GitOkResponse {
        ok: true,
        output: None,
    }))
}

#[derive(Debug, Deserialize)]
pub(super) struct GitDiscardRequest {
    #[serde(default)]
    root: Option<String>,
    #[serde(default)]
    paths: Vec<String>,
    #[serde(default)]
    patch: Option<String>,
    #[serde(default)]
    untracked: bool,
}

pub(super) async fn git_discard(
    State(mgr): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Json(req): Json<GitDiscardRequest>,
) -> ApiResult<GitOkResponse> {
    let local_roots = mgr.session_local_roots(&id).await?;
    let target = resolve_root(&local_roots, req.root.as_deref())?;
    check_writable(target)?;

    if let Some(patch) = req.patch.as_deref().filter(|p| !p.trim().is_empty()) {
        let out = git_for(
            target,
            &["apply", "--reverse", "--unidiff-zero", "-"],
            Some(patch.as_bytes()),
            GIT_TIMEOUT,
        )
        .await
        .ok_or_else(|| ApiError::Internal("failed to run git apply".into()))?;
        if !out.status.success() {
            return Err(ApiError::BadRequest(git_error_msg(
                &out,
                "failed to discard hunk",
            )));
        }
        return Ok(Json(GitOkResponse {
            ok: true,
            output: None,
        }));
    }

    if req.paths.is_empty() {
        return Err(ApiError::BadRequest(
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
        let out = git_for(target, &args, None, GIT_TIMEOUT)
            .await
            .ok_or_else(|| ApiError::Internal("failed to run git clean".into()))?;
        if !out.status.success() {
            return Err(ApiError::BadRequest(git_error_msg(
                &out,
                "git clean failed",
            )));
        }
    } else {
        let mut args = vec!["checkout", "--"];
        args.extend(clean_paths.iter().map(String::as_str));
        let out = git_for(target, &args, None, GIT_TIMEOUT)
            .await
            .ok_or_else(|| ApiError::Internal("failed to run git checkout".into()))?;
        if !out.status.success() {
            return Err(ApiError::BadRequest(git_error_msg(
                &out,
                "git checkout failed",
            )));
        }
    }

    Ok(Json(GitOkResponse {
        ok: true,
        output: None,
    }))
}

// ----- commit & AI commit message ------------------------------------------------------------

#[derive(Debug, Deserialize)]
pub(super) struct GitCommitRequest {
    #[serde(default)]
    root: Option<String>,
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

pub(super) async fn git_commit(
    State(mgr): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Json(req): Json<GitCommitRequest>,
) -> ApiResult<GitCommitResponse> {
    let local_roots = mgr.session_local_roots(&id).await?;
    let target = resolve_root(&local_roots, req.root.as_deref())?;
    check_writable(target)?;
    let msg = req.message.trim();
    if msg.is_empty() {
        return Err(ApiError::BadRequest("commit message is empty".into()));
    }

    let mut args = vec!["commit", "-m", msg];
    if req.amend {
        args.push("--amend");
    }
    let out = git_for(target, &args, None, GIT_TIMEOUT)
        .await
        .ok_or_else(|| ApiError::Internal("failed to run git commit".into()))?;
    if !out.status.success() {
        return Err(ApiError::BadRequest(git_error_msg(
            &out,
            "git commit failed",
        )));
    }
    let sha = git_for(target, &["rev-parse", "--short", "HEAD"], None, GIT_TIMEOUT)
        .await
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .filter(|s| !s.is_empty());

    Ok(Json(GitCommitResponse {
        ok: true,
        sha,
        output: String::from_utf8_lossy(&out.stdout).trim().to_string(),
    }))
}

#[derive(Debug, Serialize)]
pub struct CommitMessageResponse {
    pub message: String,
    pub source: &'static str,
}

pub(super) async fn git_commit_message(
    State(mgr): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Json(q): Json<RootQuery>,
) -> ApiResult<CommitMessageResponse> {
    let local_roots = mgr.session_local_roots(&id).await?;
    let target = resolve_root(&local_roots, q.root.as_deref())?;

    let staged_stat = git_for(target, &["diff", "--cached", "--stat"], None, GIT_TIMEOUT)
        .await
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default();
    let mut diff_text = git_for(target, &["diff", "--cached"], None, GIT_TIMEOUT)
        .await
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default();
    // Fall back to unstaged diff if nothing is staged yet.
    if diff_text.trim().is_empty() {
        diff_text = git_for(target, &["diff"], None, GIT_TIMEOUT)
            .await
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
            .unwrap_or_default();
    }
    if diff_text.trim().is_empty() {
        return Err(ApiError::BadRequest(
            "no staged or modified changes to summarize".into(),
        ));
    }

    let snippet: String = diff_text.chars().take(6000).collect();
    if let Ok((model, model_id)) = mgr.side_ask_model(&id).await {
        let user_prompt = format!("Diff summary:\n{staged_stat}\nDiff:\n{snippet}");
        let mut request = ChatRequest::new(vec![Message::user(user_prompt)])
            .with_model(model_id)
            .with_system(COMMIT_MSG_SYSTEM)
            .with_max_tokens(256);
        request.thinking = Some(ThinkingConfig::disabled());
        if let Ok(Ok(stream)) =
            tokio::time::timeout(COMMIT_MSG_TIMEOUT, model.stream(request)).await
            && let Ok(Ok(resp)) =
                tokio::time::timeout(COMMIT_MSG_TIMEOUT, collect_stream(stream)).await
        {
            let text = resp
                .content
                .lines()
                .next()
                .unwrap_or_default()
                .trim()
                .trim_matches(['"', '\'', '`'])
                .trim_end_matches('.')
                .to_string();
            if !text.is_empty() {
                return Ok(Json(CommitMessageResponse {
                    message: text,
                    source: "ai",
                }));
            }
        }
    }

    // Deterministic fallback when no LLM is available.
    let first_file = staged_stat
        .lines()
        .next()
        .and_then(|l| l.split('|').next())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("workspace");
    Ok(Json(CommitMessageResponse {
        message: format!("chore: update {first_file}"),
        source: "fallback",
    }))
}

// ----- branches, checkout, sync, log, show ---------------------------------------------------

#[derive(Debug, Clone, Serialize)]
pub struct GitBranchEntry {
    pub name: String,
    pub current: bool,
}

#[derive(Debug, Serialize)]
pub struct GitBranchesResponse {
    pub current: Option<String>,
    pub branches: Vec<GitBranchEntry>,
}

pub(super) async fn git_branches(
    State(mgr): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Query(q): Query<RootQuery>,
) -> ApiResult<GitBranchesResponse> {
    let local_roots = mgr.session_local_roots(&id).await?;
    let target = resolve_root(&local_roots, q.root.as_deref())?;
    let out = git_for(
        target,
        &[
            "for-each-ref",
            "--format=%(HEAD)\t%(refname:short)",
            "refs/heads",
        ],
        None,
        GIT_TIMEOUT,
    )
    .await
    .ok_or_else(|| ApiError::Internal("failed to list git branches".into()))?;
    if !out.status.success() {
        return Err(ApiError::BadRequest(git_error_msg(
            &out,
            "failed to list branches",
        )));
    }
    let mut current = None;
    let mut branches = Vec::new();
    for line in String::from_utf8_lossy(&out.stdout).lines() {
        let mut parts = line.splitn(2, '\t');
        let (Some(head), Some(name)) = (parts.next(), parts.next()) else {
            continue;
        };
        let is_cur = head.trim() == "*";
        if is_cur {
            current = Some(name.to_string());
        }
        branches.push(GitBranchEntry {
            name: name.to_string(),
            current: is_cur,
        });
    }
    Ok(Json(GitBranchesResponse { current, branches }))
}

#[derive(Debug, Deserialize)]
pub(super) struct GitCheckoutRequest {
    #[serde(default)]
    root: Option<String>,
    branch: String,
    #[serde(default)]
    create: bool,
}

pub(super) async fn git_checkout(
    State(mgr): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Json(req): Json<GitCheckoutRequest>,
) -> ApiResult<GitOkResponse> {
    let local_roots = mgr.session_local_roots(&id).await?;
    let target = resolve_root(&local_roots, req.root.as_deref())?;
    check_writable(target)?;
    let branch = req.branch.trim();
    if branch.is_empty() || branch.starts_with('-') || branch.contains("..") {
        return Err(ApiError::BadRequest("invalid branch name".into()));
    }
    let args: Vec<&str> = if req.create {
        vec!["checkout", "-b", branch]
    } else {
        vec!["checkout", branch]
    };
    let out = git_for(target, &args, None, GIT_TIMEOUT)
        .await
        .ok_or_else(|| ApiError::Internal("failed to run git checkout".into()))?;
    if !out.status.success() {
        return Err(ApiError::BadRequest(git_error_msg(
            &out,
            "git checkout failed",
        )));
    }
    Ok(Json(GitOkResponse {
        ok: true,
        output: Some(String::from_utf8_lossy(&out.stderr).trim().to_string()),
    }))
}

#[derive(Debug, Deserialize)]
pub(super) struct GitSyncRequest {
    #[serde(default)]
    root: Option<String>,
    /// `"fetch"`, `"pull"`, or `"push"`.
    action: String,
}

pub(super) async fn git_sync(
    State(mgr): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Json(req): Json<GitSyncRequest>,
) -> ApiResult<GitOkResponse> {
    let local_roots = mgr.session_local_roots(&id).await?;
    let target = resolve_root(&local_roots, req.root.as_deref())?;
    if req.action != "fetch" {
        check_writable(target)?;
    }
    let args: &[&str] = match req.action.as_str() {
        "fetch" => &["fetch", "--prune"],
        "pull" => &["pull", "--ff-only"],
        "push" => &["push"],
        other => {
            return Err(ApiError::BadRequest(format!(
                "unsupported sync action `{other}`"
            )));
        }
    };
    let out = git_for(target, args, None, GIT_SYNC_TIMEOUT)
        .await
        .ok_or_else(|| ApiError::Internal("git sync timed out".into()))?;
    if !out.status.success() {
        return Err(ApiError::BadRequest(git_error_msg(&out, "git sync failed")));
    }
    let combined = format!(
        "{}\n{}",
        String::from_utf8_lossy(&out.stdout).trim(),
        String::from_utf8_lossy(&out.stderr).trim()
    )
    .trim()
    .to_string();
    Ok(Json(GitOkResponse {
        ok: true,
        output: (!combined.is_empty()).then_some(combined),
    }))
}

#[derive(Debug, Default, Deserialize)]
pub(super) struct GitLogQuery {
    #[serde(default)]
    root: Option<String>,
    #[serde(default = "default_log_limit")]
    limit: usize,
}

fn default_log_limit() -> usize {
    30
}

#[derive(Debug, Clone, Serialize)]
pub struct GitLogEntry {
    pub sha: String,
    pub short_sha: String,
    pub subject: String,
    pub author: String,
    pub relative_date: String,
}

#[derive(Debug, Serialize)]
pub struct GitLogResponse {
    pub commits: Vec<GitLogEntry>,
}

pub(super) async fn git_log(
    State(mgr): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Query(q): Query<GitLogQuery>,
) -> ApiResult<GitLogResponse> {
    let local_roots = mgr.session_local_roots(&id).await?;
    let target = resolve_root(&local_roots, q.root.as_deref())?;
    let limit = q.limit.clamp(1, 100).to_string();
    let out = git_for(
        target,
        &["log", "-n", &limit, "--format=%H\x1f%h\x1f%s\x1f%an\x1f%ar"],
        None,
        GIT_TIMEOUT,
    )
    .await
    .ok_or_else(|| ApiError::Internal("failed to run git log".into()))?;
    if !out.status.success() {
        return Ok(Json(GitLogResponse {
            commits: Vec::new(),
        }));
    }
    let commits = String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|line| {
            let mut parts = line.split('\x1f');
            Some(GitLogEntry {
                sha: parts.next()?.to_string(),
                short_sha: parts.next()?.to_string(),
                subject: parts.next()?.to_string(),
                author: parts.next()?.to_string(),
                relative_date: parts.next()?.to_string(),
            })
        })
        .collect();
    Ok(Json(GitLogResponse { commits }))
}

#[derive(Debug, Deserialize)]
pub(super) struct GitShowQuery {
    #[serde(default)]
    root: Option<String>,
    sha: String,
}

#[derive(Debug, Serialize)]
pub struct GitShowResponse {
    pub sha: String,
    pub diff: String,
    pub truncated: bool,
}

pub(super) async fn git_show(
    State(mgr): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Query(q): Query<GitShowQuery>,
) -> ApiResult<GitShowResponse> {
    let local_roots = mgr.session_local_roots(&id).await?;
    let target = resolve_root(&local_roots, q.root.as_deref())?;
    let sha = q.sha.trim();
    if sha.is_empty() || !sha.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err(ApiError::BadRequest("invalid commit sha".into()));
    }
    let out = git_for(
        target,
        &["show", "--stat", "--patch", sha],
        None,
        GIT_TIMEOUT,
    )
    .await
    .ok_or_else(|| ApiError::Internal("failed to run git show".into()))?;
    if !out.status.success() {
        return Err(ApiError::BadRequest(git_error_msg(
            &out,
            "git show failed",
        )));
    }
    let mut diff = String::from_utf8_lossy(&out.stdout).into_owned();
    let truncated = diff.len() > MAX_DIFF_BYTES;
    if truncated {
        let mut end = MAX_DIFF_BYTES;
        while !diff.is_char_boundary(end) {
            end -= 1;
        }
        diff.truncate(end);
    }
    Ok(Json(GitShowResponse {
        sha: sha.to_string(),
        diff,
        truncated,
    }))
}

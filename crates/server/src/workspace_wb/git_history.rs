//! Git commit history endpoints (#166): commit log with per-commit stats, commit detail with
//! changed files, and per-file diffs inside a commit (Stitch "Git Commit History & File Diff").

use axum::extract::{Json, Path as AxumPath, Query, State};
use serde::{Deserialize, Serialize};

use super::git_parse::{DiffHunk, parse_diff_hunks};
use super::worktrees::resolve_target_root;
use super::{
    ApiResult, AppState, GIT_TIMEOUT, MAX_DIFF_BYTES, git_error_msg, git_for, rel_to_unix,
    validate_rel_path,
};
use crate::api::ApiError;
use crate::mentions::NamedLocalRoot;

const LOG_FORMAT: &str = "--format=%x1e%H%x1f%h%x1f%s%x1f%an%x1f%ar";
const SHOW_FORMAT: &str = "--format=%H%x1f%h%x1f%s%x1f%an%x1f%ar%x1f%P%x1f%b";

fn valid_sha(sha: &str) -> Result<&str, ApiError> {
    let sha = sha.trim();
    if sha.len() < 4 || sha.len() > 64 || !sha.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err(ApiError::BadRequest("invalid commit sha".into()));
    }
    Ok(sha)
}

fn valid_ref_name(r: &str) -> Result<&str, ApiError> {
    let r = r.trim();
    if r.is_empty()
        || r.starts_with('-')
        || r.contains('\0')
        || r.contains("..")
        || r.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return Err(ApiError::BadRequest("invalid git ref name".into()));
    }
    Ok(r)
}

fn truncate_diff(diff: &mut String) -> bool {
    if diff.len() <= MAX_DIFF_BYTES {
        return false;
    }
    let mut end = MAX_DIFF_BYTES;
    while !diff.is_char_boundary(end) {
        end -= 1;
    }
    diff.truncate(end);
    true
}

// ----- log ------------------------------------------------------------------------------------

#[derive(Debug, Default, Deserialize)]
pub(super) struct GitLogQuery {
    #[serde(default)]
    root: Option<String>,
    #[serde(default)]
    worktree: Option<String>,
    #[serde(default = "default_log_limit")]
    limit: usize,
    /// Optional branch/ref name (e.g. `main`, `origin/main`, or `"__all__"` for all branches).
    #[serde(default)]
    ref_name: Option<String>,
}

fn default_log_limit() -> usize {
    30
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct GitLogEntry {
    pub sha: String,
    pub short_sha: String,
    pub subject: String,
    pub author: String,
    pub relative_date: String,
    pub files_changed: usize,
    pub insertions: usize,
    pub deletions: usize,
}

#[derive(Debug, Serialize)]
pub struct GitLogResponse {
    pub commits: Vec<GitLogEntry>,
}

/// Parses ` 3 files changed, 28 insertions(+), 9 deletions(-)` into `(files, ins, del)`.
pub(super) fn parse_shortstat(text: &str) -> (usize, usize, usize) {
    let (mut files, mut ins, mut del) = (0, 0, 0);
    for part in text.split(',') {
        let mut words = part.split_whitespace();
        let Some(n) = words.next().and_then(|w| w.parse::<usize>().ok()) else {
            continue;
        };
        match words.next() {
            Some(w) if w.starts_with("file") => files = n,
            Some(w) if w.starts_with("insertion") => ins = n,
            Some(w) if w.starts_with("deletion") => del = n,
            _ => {}
        }
    }
    (files, ins, del)
}

/// Parses `git log --shortstat` output produced with [`LOG_FORMAT`].
pub(super) fn parse_log_records(raw: &str) -> Vec<GitLogEntry> {
    raw.split('\x1e')
        .filter(|rec| !rec.trim().is_empty())
        .filter_map(|rec| {
            let (head, rest) = rec.split_once('\n').unwrap_or((rec, ""));
            let mut parts = head.split('\x1f');
            let sha = parts.next()?.to_string();
            let short_sha = parts.next()?.to_string();
            let subject = parts.next()?.to_string();
            let author = parts.next()?.to_string();
            let relative_date = parts.next()?.to_string();
            let (files_changed, insertions, deletions) = parse_shortstat(rest);
            Some(GitLogEntry {
                sha,
                short_sha,
                subject,
                author,
                relative_date,
                files_changed,
                insertions,
                deletions,
            })
        })
        .collect()
}

pub(super) async fn git_log(
    State(mgr): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Query(q): Query<GitLogQuery>,
) -> ApiResult<GitLogResponse> {
    let local_roots = mgr.session_local_roots(&id).await?;
    let target =
        resolve_target_root(&local_roots, q.root.as_deref(), q.worktree.as_deref()).await?;
    let limit = q.limit.clamp(1, 100).to_string();
    let mut args: Vec<&str> = vec!["log", "-n", &limit, "--shortstat", LOG_FORMAT];
    if let Some(raw_ref) = q
        .ref_name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        if raw_ref == "__all__" {
            args.push("--all");
        } else {
            let valid = valid_ref_name(raw_ref)?;
            args.push(valid);
        }
    }
    let out = git_for(&target, &args, None, GIT_TIMEOUT)
        .await
        .ok_or_else(|| ApiError::Internal("failed to run git log".into()))?;
    if !out.status.success() {
        return Ok(Json(GitLogResponse {
            commits: Vec::new(),
        }));
    }
    let commits = parse_log_records(&String::from_utf8_lossy(&out.stdout));
    Ok(Json(GitLogResponse { commits }))
}

// ----- commit detail --------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
pub(super) struct GitShowQuery {
    #[serde(default)]
    root: Option<String>,
    #[serde(default)]
    worktree: Option<String>,
    sha: String,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct GitCommitFile {
    pub path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub orig_path: Option<String>,
    /// Single-letter status: `M`, `A`, `D`, `R`, `C`, `T`.
    pub status: String,
    pub additions: usize,
    pub deletions: usize,
    pub binary: bool,
}

#[derive(Debug, Serialize)]
pub struct GitShowResponse {
    pub sha: String,
    pub short_sha: String,
    pub subject: String,
    pub body: String,
    pub author: String,
    pub relative_date: String,
    pub parents: Vec<String>,
    pub files: Vec<GitCommitFile>,
    pub additions: usize,
    pub deletions: usize,
}

/// Parses `--name-status -z` output into `(status, orig_path, path)`.
pub(super) fn parse_name_status_z(raw: &str) -> Vec<(String, Option<String>, String)> {
    let mut out = Vec::new();
    let mut it = raw.split('\0').filter(|s| !s.is_empty());
    while let Some(code) = it.next() {
        let letter = code.chars().next().unwrap_or('M');
        if matches!(letter, 'R' | 'C') {
            let (Some(old), Some(new)) = (it.next(), it.next()) else {
                break;
            };
            out.push((letter.to_string(), Some(old.to_string()), new.to_string()));
        } else {
            let Some(path) = it.next() else { break };
            out.push((letter.to_string(), None, path.to_string()));
        }
    }
    out
}

/// Parses `--numstat -z` output into `path -> (additions, deletions, binary)`.
pub(super) fn parse_numstat_z(raw: &str) -> Vec<(String, usize, usize, bool)> {
    let mut out = Vec::new();
    let mut it = raw.split('\0');
    while let Some(rec) = it.next() {
        let rec = rec.trim_start_matches('\n');
        if rec.is_empty() {
            continue;
        }
        let mut cols = rec.splitn(3, '\t');
        let (Some(a), Some(d), Some(path)) = (cols.next(), cols.next(), cols.next()) else {
            continue;
        };
        let binary = a == "-" || d == "-";
        let add = a.parse().unwrap_or(0);
        let del = d.parse().unwrap_or(0);
        let path = if path.is_empty() {
            // Rename/copy: `add\tdel\t\0old\0new\0`.
            let _old = it.next();
            match it.next() {
                Some(new) => new.to_string(),
                None => break,
            }
        } else {
            path.to_string()
        };
        out.push((path, add, del, binary));
    }
    out
}

pub(super) fn merge_commit_files(name_status: &str, numstat: &str) -> Vec<GitCommitFile> {
    let stats = parse_numstat_z(numstat);
    parse_name_status_z(name_status)
        .into_iter()
        .map(|(status, orig_path, path)| {
            let (additions, deletions, binary) = stats
                .iter()
                .find(|(p, ..)| *p == path)
                .map(|(_, a, d, b)| (*a, *d, *b))
                .unwrap_or((0, 0, false));
            GitCommitFile {
                path,
                orig_path,
                status,
                additions,
                deletions,
                binary,
            }
        })
        .collect()
}

/// Arguments that diff `sha` against its first parent, or against the empty tree for a root commit.
fn commit_diff_args<'a>(sha: &'a str, parent: Option<&'a str>, extra: &[&'a str]) -> Vec<&'a str> {
    let mut args = match parent {
        Some(p) => vec!["diff", "-M", p, sha],
        None => vec!["diff-tree", "--root", "-r", "-M", "--no-commit-id", sha],
    };
    args.extend_from_slice(extra);
    args
}

async fn run_ok(target: &NamedLocalRoot, args: &[&str], what: &str) -> Result<String, ApiError> {
    let out = git_for(target, args, None, GIT_TIMEOUT)
        .await
        .ok_or_else(|| ApiError::Internal(format!("failed to run {what}")))?;
    if !out.status.success() {
        return Err(ApiError::BadRequest(git_error_msg(
            &out,
            &format!("{what} failed"),
        )));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

async fn first_parent(target: &NamedLocalRoot, sha: &str) -> Result<Option<String>, ApiError> {
    let raw = run_ok(
        target,
        &["rev-list", "--parents", "-n", "1", sha],
        "git rev-list",
    )
    .await?;
    Ok(raw.split_whitespace().nth(1).map(str::to_string))
}

pub(super) async fn git_show(
    State(mgr): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Query(q): Query<GitShowQuery>,
) -> ApiResult<GitShowResponse> {
    let local_roots = mgr.session_local_roots(&id).await?;
    let target =
        resolve_target_root(&local_roots, q.root.as_deref(), q.worktree.as_deref()).await?;
    let sha = valid_sha(&q.sha)?;

    let meta = run_ok(&target, &["show", "-s", SHOW_FORMAT, sha], "git show").await?;
    let mut parts = meta.splitn(7, '\x1f');
    let full_sha = parts.next().unwrap_or(sha).trim().to_string();
    let short_sha = parts.next().unwrap_or_default().to_string();
    let subject = parts.next().unwrap_or_default().to_string();
    let author = parts.next().unwrap_or_default().to_string();
    let relative_date = parts.next().unwrap_or_default().to_string();
    let parents: Vec<String> = parts
        .next()
        .unwrap_or_default()
        .split_whitespace()
        .map(str::to_string)
        .collect();
    let body = parts.next().unwrap_or_default().trim().to_string();

    let parent = parents.first().map(String::as_str);
    let name_status = run_ok(
        &target,
        &commit_diff_args(&full_sha, parent, &["--name-status", "-z"]),
        "git diff --name-status",
    )
    .await?;
    let numstat = run_ok(
        &target,
        &commit_diff_args(&full_sha, parent, &["--numstat", "-z"]),
        "git diff --numstat",
    )
    .await?;
    let files = merge_commit_files(&name_status, &numstat);
    let additions = files.iter().map(|f| f.additions).sum();
    let deletions = files.iter().map(|f| f.deletions).sum();

    Ok(Json(GitShowResponse {
        sha: full_sha,
        short_sha,
        subject,
        body,
        author,
        relative_date,
        parents,
        files,
        additions,
        deletions,
    }))
}

// ----- per-file diff inside a commit ---------------------------------------------------------

#[derive(Debug, Deserialize)]
pub(super) struct GitCommitFileDiffQuery {
    #[serde(default)]
    root: Option<String>,
    #[serde(default)]
    worktree: Option<String>,
    sha: String,
    path: String,
    #[serde(default)]
    orig_path: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct GitCommitFileDiffResponse {
    pub sha: String,
    pub path: String,
    pub diff: String,
    pub truncated: bool,
    pub hunks: Vec<DiffHunk>,
}

pub(super) async fn git_commit_file_diff(
    State(mgr): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Query(q): Query<GitCommitFileDiffQuery>,
) -> ApiResult<GitCommitFileDiffResponse> {
    let local_roots = mgr.session_local_roots(&id).await?;
    let target =
        resolve_target_root(&local_roots, q.root.as_deref(), q.worktree.as_deref()).await?;
    let sha = valid_sha(&q.sha)?;
    let rel = rel_to_unix(&validate_rel_path(&q.path, false)?);
    let orig = match q.orig_path.as_deref().filter(|p| !p.is_empty()) {
        Some(p) => Some(rel_to_unix(&validate_rel_path(p, false)?)),
        None => None,
    };

    let parent = first_parent(&target, sha).await?;
    let mut extra: Vec<&str> = vec!["-p", "--"];
    if let Some(o) = orig.as_deref() {
        extra.push(o);
    }
    extra.push(&rel);
    let mut diff = run_ok(
        &target,
        &commit_diff_args(sha, parent.as_deref(), &extra),
        "git diff",
    )
    .await?;
    let truncated = truncate_diff(&mut diff);
    let hunks = parse_diff_hunks(&diff);
    Ok(Json(GitCommitFileDiffResponse {
        sha: sha.to_string(),
        path: rel,
        diff,
        truncated,
        hunks,
    }))
}

// ----- branch comparison (committed + uncommitted vs. base) ----------------------------------

#[derive(Debug, Default, Deserialize)]
pub(super) struct GitCompareQuery {
    #[serde(default)]
    root: Option<String>,
    #[serde(default)]
    worktree: Option<String>,
    /// Base branch or ref to compare against (auto-detects default branch if omitted).
    #[serde(default)]
    base: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct GitCompareResponse {
    pub root: String,
    pub base: String,
    pub merge_base: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub head_branch: Option<String>,
    pub commits_ahead: usize,
    pub files: Vec<GitCommitFile>,
    pub additions: usize,
    pub deletions: usize,
}

async fn detect_default_base(target: &NamedLocalRoot) -> Option<String> {
    // 1. origin/HEAD symbolic ref
    if let Some(out) = git_for(
        target,
        &[
            "symbolic-ref",
            "--quiet",
            "--short",
            "refs/remotes/origin/HEAD",
        ],
        None,
        GIT_TIMEOUT,
    )
    .await
        && out.status.success()
    {
        let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
        if let Some(short) = s.strip_prefix("origin/")
            && git_for(
                target,
                &[
                    "rev-parse",
                    "--verify",
                    "--quiet",
                    &format!("refs/heads/{short}"),
                ],
                None,
                GIT_TIMEOUT,
            )
            .await
            .is_some_and(|o| o.status.success())
        {
            return Some(short.to_string());
        }
        if !s.is_empty() {
            return Some(s);
        }
    }
    // 2. Fallback to common default branch names.
    for candidate in ["main", "master", "develop"] {
        if git_for(
            target,
            &[
                "rev-parse",
                "--verify",
                "--quiet",
                &format!("refs/heads/{candidate}"),
            ],
            None,
            GIT_TIMEOUT,
        )
        .await
        .is_some_and(|o| o.status.success())
        {
            return Some(candidate.to_string());
        }
    }
    None
}

pub(super) async fn git_compare(
    State(mgr): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Query(q): Query<GitCompareQuery>,
) -> ApiResult<GitCompareResponse> {
    let local_roots = mgr.session_local_roots(&id).await?;
    let target =
        resolve_target_root(&local_roots, q.root.as_deref(), q.worktree.as_deref()).await?;

    let base = match q.base.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(b) => valid_ref_name(b)?.to_string(),
        None => detect_default_base(&target).await.ok_or_else(|| {
            ApiError::BadRequest("could not determine a default base branch".into())
        })?,
    };

    let merge_base = run_ok(&target, &["merge-base", &base, "HEAD"], "git merge-base")
        .await?
        .trim()
        .to_string();

    let head_branch = git_for(
        &target,
        &["rev-parse", "--abbrev-ref", "HEAD"],
        None,
        GIT_TIMEOUT,
    )
    .await
    .filter(|o| o.status.success())
    .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
    .filter(|s| !s.is_empty());

    let range = format!("{merge_base}..HEAD");
    let commits_ahead = git_for(&target, &["rev-list", "--count", &range], None, GIT_TIMEOUT)
        .await
        .filter(|o| o.status.success())
        .and_then(|o| {
            String::from_utf8_lossy(&o.stdout)
                .trim()
                .parse::<usize>()
                .ok()
        })
        .unwrap_or(0);

    // Compare merge_base against working tree (includes committed + staged + unstaged changes).
    let name_status = run_ok(
        &target,
        &["diff", "-M", "--name-status", "-z", &merge_base],
        "git diff --name-status",
    )
    .await?;
    let numstat = run_ok(
        &target,
        &["diff", "-M", "--numstat", "-z", &merge_base],
        "git diff --numstat",
    )
    .await?;
    let mut files = merge_commit_files(&name_status, &numstat);

    // Include untracked files so the review covers everything in the worktree.
    if let Some(out) = git_for(
        &target,
        &["ls-files", "--others", "--exclude-standard", "-z"],
        None,
        GIT_TIMEOUT,
    )
    .await
        && out.status.success()
    {
        for raw in String::from_utf8_lossy(&out.stdout).split('\0') {
            if raw.is_empty() || files.iter().any(|f| f.path == raw) {
                continue;
            }
            files.push(GitCommitFile {
                path: raw.to_string(),
                orig_path: None,
                status: "U".to_string(),
                additions: 0,
                deletions: 0,
                binary: false,
            });
        }
    }

    let additions = files.iter().map(|f| f.additions).sum();
    let deletions = files.iter().map(|f| f.deletions).sum();

    Ok(Json(GitCompareResponse {
        root: target.alias.clone(),
        base,
        merge_base: merge_base.chars().take(7).collect(),
        head_branch,
        commits_ahead,
        files,
        additions,
        deletions,
    }))
}

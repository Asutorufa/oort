//! Git worktree isolation for sessions (#106): create a worktree on its own branch, report how
//! far it has moved, merge it back into its base branch and remove it.
//!
//! Everything runs the system `git` (no libgit2). Operations never leave a repository half
//! merged: a merge that hits conflicts is aborted and the conflicting paths are reported.

mod carry;

pub use carry::copy_changes;

use std::path::{Path, PathBuf};
use std::process::Output;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::process::Command;

const GIT_TIMEOUT: Duration = Duration::from_secs(120);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorktreeError {
    /// `git` could not run or timed out.
    Git(String),
    /// The request does not make sense for this repository (bad ref, not a repository, …).
    Invalid(String),
    /// The worktree has uncommitted changes.
    Dirty(Vec<String>),
    /// The target branch is checked out in a working tree with uncommitted changes.
    TargetDirty { path: String, files: Vec<String> },
    /// Nothing to merge: the branch has no commits the target lacks.
    NothingToMerge,
}

impl std::fmt::Display for WorktreeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Git(e) => write!(f, "git: {e}"),
            Self::Invalid(e) => f.write_str(e),
            Self::Dirty(files) => {
                write!(f, "the worktree has {} uncommitted change(s)", files.len())
            }
            Self::TargetDirty { path, files } => write!(
                f,
                "the target branch is checked out at {path} with {} uncommitted change(s)",
                files.len()
            ),
            Self::NothingToMerge => f.write_str("the branch has no commits to merge"),
        }
    }
}

impl std::error::Error for WorktreeError {}

type Result<T> = std::result::Result<T, WorktreeError>;

async fn git_raw(dir: &Path, args: &[&str]) -> Result<Output> {
    let fut = Command::new("git")
        .args(args)
        .current_dir(dir)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_OPTIONAL_LOCKS", "0")
        // Never open an editor (merge commit messages are always given).
        .env("GIT_EDITOR", "true")
        .env("GIT_MERGE_AUTOEDIT", "no")
        .kill_on_drop(true)
        .output();
    match tokio::time::timeout(GIT_TIMEOUT, fut).await {
        Ok(Ok(o)) => Ok(o),
        Ok(Err(e)) => Err(WorktreeError::Git(e.to_string())),
        Err(_) => Err(WorktreeError::Git(format!(
            "`git {}` timed out",
            args.join(" ")
        ))),
    }
}

/// `git <args>` in `dir`: stdout (trimmed) on success, stderr as the error otherwise.
async fn git(dir: &Path, args: &[&str]) -> Result<String> {
    let o = git_raw(dir, args).await?;
    if o.status.success() {
        Ok(String::from_utf8_lossy(&o.stdout).trim_end().to_string())
    } else {
        let err = String::from_utf8_lossy(&o.stderr).trim().to_string();
        Err(WorktreeError::Git(if err.is_empty() {
            format!("`git {}` failed", args.join(" "))
        } else {
            err
        }))
    }
}

/// Identity flags for commits Oort makes, when the repository has none configured.
async fn identity(dir: &Path) -> Vec<String> {
    let has = |key: &'static str| async move {
        git(dir, &["config", "--get", key])
            .await
            .is_ok_and(|v| !v.trim().is_empty())
    };
    let mut out = Vec::new();
    if !has("user.name").await {
        out.extend(["-c".to_string(), "user.name=Oort".to_string()]);
    }
    if !has("user.email").await {
        out.extend(["-c".to_string(), "user.email=oort@localhost".to_string()]);
    }
    out
}

async fn git_with_identity(dir: &Path, args: &[&str]) -> Result<Output> {
    let id = identity(dir).await;
    let mut all: Vec<&str> = id.iter().map(String::as_str).collect();
    all.extend_from_slice(args);
    git_raw(dir, &all).await
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BranchInfo {
    pub name: String,
    /// Abbreviated commit.
    pub sha: String,
}

/// What the new-chat picker needs to offer worktree isolation for a folder.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RepoInfo {
    /// Top level of the working tree that contains the folder.
    pub toplevel: String,
    /// The branch checked out there (`None` when detached).
    pub current_branch: Option<String>,
    /// Abbreviated `HEAD` (`None` in a repository without commits).
    pub head: Option<String>,
    /// Local branches, the current one first.
    pub branches: Vec<BranchInfo>,
    /// Whether the folder is itself a linked worktree.
    pub is_linked_worktree: bool,
}

/// `None` when `path` is not inside a Git working tree.
pub async fn repo_info(path: &Path) -> Option<RepoInfo> {
    let toplevel = git(path, &["rev-parse", "--show-toplevel"]).await.ok()?;
    let top = PathBuf::from(&toplevel);
    let current_branch = git(&top, &["symbolic-ref", "--quiet", "--short", "HEAD"])
        .await
        .ok()
        .filter(|s| !s.is_empty());
    let head = git(&top, &["rev-parse", "--short", "HEAD"]).await.ok();
    let mut branches: Vec<BranchInfo> = git(
        &top,
        &[
            "for-each-ref",
            "--sort=-committerdate",
            "--format=%(refname:short)\t%(objectname:short)",
            "refs/heads",
        ],
    )
    .await
    .unwrap_or_default()
    .lines()
    .filter_map(|l| {
        let (name, sha) = l.split_once('\t')?;
        Some(BranchInfo {
            name: name.to_string(),
            sha: sha.to_string(),
        })
    })
    .collect();
    if let Some(cur) = &current_branch
        && let Some(i) = branches.iter().position(|b| &b.name == cur)
    {
        let b = branches.remove(i);
        branches.insert(0, b);
    }
    let git_dir = git(&top, &["rev-parse", "--absolute-git-dir"])
        .await
        .unwrap_or_default();
    let common = git(
        &top,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
    )
    .await
    .unwrap_or_default();
    Some(RepoInfo {
        toplevel,
        current_branch,
        head,
        branches,
        is_linked_worktree: !git_dir.is_empty() && !common.is_empty() && git_dir != common,
    })
}

/// Lowercase ASCII words joined by `-` (at most 32 characters): safe in a branch name and a
/// directory name.
pub fn slug(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
        } else if !out.ends_with('-') && !out.is_empty() {
            out.push('-');
        }
        if out.len() >= 32 {
            break;
        }
    }
    out.trim_matches('-').to_string()
}

/// `oort/<slug>-<short>`, or `oort/session-<short>` without a usable slug.
pub fn branch_name(title: &str, short_id: &str) -> String {
    let s = slug(title);
    if s.is_empty() {
        format!("oort/session-{short_id}")
    } else {
        format!("oort/{s}-{short_id}")
    }
}

/// Fails unless `name` is a valid new branch name in `repo`.
pub async fn check_branch_name(repo: &Path, name: &str) -> Result<()> {
    if name.trim().is_empty() || name.starts_with('-') {
        return Err(WorktreeError::Invalid(format!(
            "invalid branch name `{name}`"
        )));
    }
    git(repo, &["check-ref-format", "--branch", name])
        .await
        .map_err(|_| WorktreeError::Invalid(format!("invalid branch name `{name}`")))?;
    if git(
        repo,
        &[
            "rev-parse",
            "--verify",
            "--quiet",
            &format!("refs/heads/{name}"),
        ],
    )
    .await
    .is_ok()
    {
        return Err(WorktreeError::Invalid(format!(
            "branch `{name}` already exists"
        )));
    }
    Ok(())
}

/// Full commit of `rev` in `repo`.
pub async fn resolve_commit(repo: &Path, rev: &str) -> Result<String> {
    if rev.starts_with('-') {
        return Err(WorktreeError::Invalid(format!("unknown revision `{rev}`")));
    }
    git(
        repo,
        &[
            "rev-parse",
            "--verify",
            "--quiet",
            &format!("{rev}^{{commit}}"),
        ],
    )
    .await
    .map_err(|_| WorktreeError::Invalid(format!("unknown revision `{rev}`")))
}

/// Creates `dest` as a worktree of `repo` on the new branch `branch`, starting at `base_ref`.
/// Returns the full base commit.
pub async fn create(repo: &Path, dest: &Path, branch: &str, base_ref: &str) -> Result<String> {
    check_branch_name(repo, branch).await?;
    let base = resolve_commit(repo, base_ref).await?;
    if dest.exists() {
        return Err(WorktreeError::Invalid(format!(
            "{} already exists",
            dest.display()
        )));
    }
    if let Some(parent) = dest.parent() {
        tokio::fs::create_dir_all(parent)
            .await
            .map_err(|e| WorktreeError::Git(format!("{}: {e}", parent.display())))?;
    }
    let dest_s = dest.to_string_lossy();
    git(repo, &["worktree", "add", "-b", branch, &dest_s, &base]).await?;
    Ok(base)
}

/// One line of `git status --porcelain` per changed path (untracked included).
async fn dirty_files(dir: &Path, untracked: bool) -> Result<Vec<String>> {
    let flag = if untracked {
        "--untracked-files=all"
    } else {
        "--untracked-files=no"
    };
    Ok(git(dir, &["status", "--porcelain=v1", flag])
        .await?
        .lines()
        .filter(|l| l.len() > 3)
        .map(|l| l[3..].to_string())
        .collect())
}

/// Where a worktree stands against its target branch.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorktreeState {
    /// The directory still exists and is a working tree.
    pub exists: bool,
    /// Paths with uncommitted changes (untracked included).
    pub dirty_files: Vec<String>,
    /// Commits on the branch that the target lacks.
    pub ahead: u32,
    /// Commits on the target that the branch lacks.
    pub behind: u32,
    /// Abbreviated `HEAD` of the worktree.
    pub head: Option<String>,
    /// The target branch still exists.
    pub target_exists: bool,
}

pub async fn state(repo: &Path, worktree: &Path, branch: &str, target: &str) -> WorktreeState {
    let exists = worktree.is_dir()
        && git(worktree, &["rev-parse", "--is-inside-work-tree"])
            .await
            .is_ok_and(|s| s == "true");
    let dirty_files = if exists {
        dirty_files(worktree, true).await.unwrap_or_default()
    } else {
        Vec::new()
    };
    let head = if exists {
        git(worktree, &["rev-parse", "--short", "HEAD"]).await.ok()
    } else {
        None
    };
    let target_exists = resolve_commit(repo, target).await.is_ok();
    let (ahead, behind) = if target_exists {
        git(
            repo,
            &[
                "rev-list",
                "--left-right",
                "--count",
                &format!("{target}...refs/heads/{branch}"),
            ],
        )
        .await
        .ok()
        .and_then(|s| {
            let mut it = s.split_whitespace().map(|n| n.parse::<u32>().ok());
            Some((it.next()??, it.next()??))
        })
        .map(|(behind, ahead)| (ahead, behind))
        .unwrap_or((0, 0))
    } else {
        (0, 0)
    };
    WorktreeState {
        exists,
        dirty_files,
        ahead,
        behind,
        head,
        target_exists,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum MergeMode {
    /// One commit on the target with every change of the branch.
    #[default]
    Squash,
    /// A merge commit (`--no-ff`).
    Merge,
    /// Fast-forward only.
    FfOnly,
    /// Replays the branch's commits onto the target.
    CherryPick,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MergeOutcome {
    pub merged: bool,
    /// Paths that conflicted (the merge was aborted).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub conflicts: Vec<String>,
    /// The target's new head (abbreviated) after a merge.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
    /// Git's message when the merge did not happen.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

pub struct MergeRequest<'a> {
    pub repo: &'a Path,
    pub worktree: &'a Path,
    pub branch: &'a str,
    /// The branch to merge into.
    pub target: &'a str,
    pub mode: MergeMode,
    pub message: &'a str,
    /// Commits the worktree's uncommitted changes first (otherwise they block the merge).
    pub commit_uncommitted: bool,
    /// A directory for a temporary checkout of `target` when no working tree has it.
    pub scratch: &'a Path,
}

/// Where each branch is checked out: `(worktree path, branch)`.
async fn checkouts(repo: &Path) -> Result<Vec<(PathBuf, Option<String>)>> {
    let raw = git(repo, &["worktree", "list", "--porcelain"]).await?;
    let mut out = Vec::new();
    let mut path: Option<PathBuf> = None;
    let mut branch: Option<String> = None;
    for line in raw.lines().chain(std::iter::once("")) {
        if let Some(p) = line.strip_prefix("worktree ") {
            path = Some(PathBuf::from(p));
        } else if let Some(b) = line.strip_prefix("branch ") {
            branch = Some(b.strip_prefix("refs/heads/").unwrap_or(b).to_string());
        } else if line.is_empty() {
            if let Some(p) = path.take() {
                out.push((p, branch.take()));
            }
            branch = None;
        }
    }
    Ok(out)
}

/// Merges `branch` into `target` (#106). Pre-flight: the worktree is clean (or its changes are
/// committed first) and the working tree that has `target` checked out is clean. A merge that
/// conflicts is aborted, so neither tree is left mid-merge.
pub async fn merge(req: MergeRequest<'_>) -> Result<MergeOutcome> {
    let target = req.target;
    if target.starts_with('-') || req.branch.starts_with('-') {
        return Err(WorktreeError::Invalid("invalid branch".into()));
    }
    git(
        req.repo,
        &[
            "rev-parse",
            "--verify",
            "--quiet",
            &format!("refs/heads/{target}"),
        ],
    )
    .await
    .map_err(|_| WorktreeError::Invalid(format!("target branch `{target}` does not exist")))?;

    if req.worktree.is_dir() {
        let dirty = dirty_files(req.worktree, true).await?;
        if !dirty.is_empty() {
            if !req.commit_uncommitted {
                return Err(WorktreeError::Dirty(dirty));
            }
            git(req.worktree, &["add", "-A"]).await?;
            let o = git_with_identity(req.worktree, &["commit", "-q", "-m", req.message]).await?;
            if !o.status.success() {
                return Err(WorktreeError::Git(
                    String::from_utf8_lossy(&o.stderr).trim().to_string(),
                ));
            }
        }
    }

    let ahead = git(
        req.repo,
        &[
            "rev-list",
            "--count",
            &format!("refs/heads/{target}..refs/heads/{}", req.branch),
        ],
    )
    .await?;
    if ahead.trim() == "0" {
        return Err(WorktreeError::NothingToMerge);
    }

    let existing = checkouts(req.repo)
        .await?
        .into_iter()
        .find(|(_, b)| b.as_deref() == Some(target))
        .map(|(p, _)| p);
    let (dir, temporary) = match existing {
        Some(p) => {
            let files = dirty_files(&p, false).await?;
            if !files.is_empty() {
                return Err(WorktreeError::TargetDirty {
                    path: p.display().to_string(),
                    files,
                });
            }
            (p, false)
        }
        None => {
            let scratch = req.scratch.to_string_lossy();
            if let Some(parent) = req.scratch.parent() {
                let _ = tokio::fs::create_dir_all(parent).await;
            }
            git(req.repo, &["worktree", "add", &scratch, target]).await?;
            (req.scratch.to_path_buf(), true)
        }
    };

    let outcome = merge_in(&dir, &req).await;
    if temporary {
        let scratch = req.scratch.to_string_lossy();
        let _ = git(req.repo, &["worktree", "remove", "--force", &scratch]).await;
    }
    outcome
}

async fn merge_in(dir: &Path, req: &MergeRequest<'_>) -> Result<MergeOutcome> {
    let branch = req.branch;
    let range = format!("HEAD..refs/heads/{branch}");
    let o = match req.mode {
        MergeMode::FfOnly => git_raw(dir, &["merge", "--ff-only", branch]).await?,
        MergeMode::Merge => {
            git_with_identity(dir, &["merge", "--no-ff", "-m", req.message, branch]).await?
        }
        MergeMode::Squash => {
            let o = git_with_identity(dir, &["merge", "--squash", branch]).await?;
            if o.status.success() {
                git_with_identity(dir, &["commit", "-q", "-m", req.message]).await?
            } else {
                o
            }
        }
        MergeMode::CherryPick => {
            git_with_identity(dir, &["cherry-pick", "--allow-empty", &range]).await?
        }
    };
    if o.status.success() {
        return Ok(MergeOutcome {
            merged: true,
            conflicts: Vec::new(),
            commit: git(dir, &["rev-parse", "--short", "HEAD"]).await.ok(),
            detail: None,
        });
    }
    let detail = {
        let err = String::from_utf8_lossy(&o.stderr).trim().to_string();
        let out = String::from_utf8_lossy(&o.stdout).trim().to_string();
        if err.is_empty() { out } else { err }
    };
    let conflicts: Vec<String> = git(dir, &["diff", "--name-only", "--diff-filter=U"])
        .await
        .unwrap_or_default()
        .lines()
        .map(str::to_string)
        .collect();
    // Back to where the target was: the pre-flight check made sure nothing else was pending.
    let _ = match req.mode {
        MergeMode::Merge => git(dir, &["merge", "--abort"]).await,
        MergeMode::Squash => git(dir, &["reset", "--merge"]).await,
        MergeMode::CherryPick => git(dir, &["cherry-pick", "--abort"]).await,
        MergeMode::FfOnly => Ok(String::new()),
    };
    Ok(MergeOutcome {
        merged: false,
        conflicts,
        commit: None,
        detail: Some(detail),
    })
}

/// `git worktree remove` (`--force` drops uncommitted changes), then prunes stale metadata.
/// A directory that is already gone only needs the prune.
pub async fn remove(repo: &Path, worktree: &Path, force: bool) -> Result<()> {
    if worktree.exists() {
        let path = worktree.to_string_lossy();
        let mut args = vec!["worktree", "remove"];
        if force {
            args.push("--force");
        }
        args.push(&path);
        git(repo, &args).await?;
    }
    git(repo, &["worktree", "prune"]).await?;
    Ok(())
}

/// Deletes the session branch: `-d` refuses unmerged commits, `-D` (`force`) does not.
pub async fn delete_branch(repo: &Path, branch: &str, force: bool) -> Result<()> {
    if branch.starts_with('-') {
        return Err(WorktreeError::Invalid("invalid branch".into()));
    }
    if git(
        repo,
        &[
            "rev-parse",
            "--verify",
            "--quiet",
            &format!("refs/heads/{branch}"),
        ],
    )
    .await
    .is_err()
    {
        return Ok(());
    }
    git(repo, &["branch", if force { "-D" } else { "-d" }, branch]).await?;
    Ok(())
}

/// `git worktree prune` in `repo`.
pub async fn prune(repo: &Path) -> Result<()> {
    git(repo, &["worktree", "prune"]).await.map(|_| ())
}

/// Total size of the regular files under `dir` (symlinks are not followed).
pub fn dir_size(dir: &Path) -> u64 {
    let mut total = 0u64;
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else {
            continue;
        };
        for e in rd.flatten() {
            let Ok(ft) = e.file_type() else { continue };
            if ft.is_dir() {
                stack.push(e.path());
            } else if ft.is_file() {
                total += e.metadata().map(|m| m.len()).unwrap_or(0);
            }
        }
    }
    total
}

/// Whether `path` is strictly inside `root` once symlinks are resolved (a path that does not
/// exist yet is checked through its nearest existing ancestor).
pub fn is_confined(path: &Path, root: &Path) -> bool {
    let Ok(root) = root.canonicalize() else {
        return false;
    };
    let mut probe = path.to_path_buf();
    let mut rest = Vec::new();
    loop {
        if let Ok(c) = probe.canonicalize() {
            let full = rest.iter().rev().fold(c, |acc: PathBuf, p| acc.join(p));
            return full != root
                && full.starts_with(&root)
                && !full
                    .components()
                    .any(|c| matches!(c, std::path::Component::ParentDir));
        }
        let Some(name) = probe.file_name().map(|n| n.to_os_string()) else {
            return false;
        };
        rest.push(name);
        if !probe.pop() {
            return false;
        }
    }
}

/// The directories Git writes to when committing in the linked worktree at `root`: its own
/// `.git/worktrees/<name>` directory plus the shared objects, refs and logs. Empty for a
/// folder that is not a linked worktree. Hooks and config stay outside.
pub fn linked_worktree_git_dirs(root: &Path) -> Vec<PathBuf> {
    let Ok(text) = std::fs::read_to_string(root.join(".git")) else {
        return Vec::new();
    };
    let Some(gitdir) = text.lines().find_map(|l| l.strip_prefix("gitdir:")) else {
        return Vec::new();
    };
    let gitdir = {
        let p = PathBuf::from(gitdir.trim());
        if p.is_absolute() { p } else { root.join(p) }
    };
    let Ok(gitdir) = gitdir.canonicalize() else {
        return Vec::new();
    };
    let common = std::fs::read_to_string(gitdir.join("commondir"))
        .ok()
        .map(|c| {
            let p = PathBuf::from(c.trim());
            if p.is_absolute() { p } else { gitdir.join(p) }
        })
        .and_then(|p| p.canonicalize().ok());
    let mut out = vec![gitdir];
    if let Some(common) = common {
        for sub in ["objects", "refs", "logs"] {
            let p = common.join(sub);
            if p.is_dir() {
                out.push(p);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn sh(dir: &Path, args: &[&str]) {
        let o = git_raw(dir, args).await.unwrap();
        assert!(
            o.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&o.stderr)
        );
    }

    async fn repo() -> (tempdir::Dir, PathBuf) {
        let t = tempdir::Dir::new();
        let r = t.path().join("repo");
        std::fs::create_dir_all(&r).unwrap();
        sh(&r, &["init", "-q", "-b", "main"]).await;
        sh(&r, &["config", "user.name", "t"]).await;
        sh(&r, &["config", "user.email", "t@t"]).await;
        std::fs::write(r.join("a.txt"), "one\n").unwrap();
        sh(&r, &["add", "."]).await;
        sh(&r, &["commit", "-q", "-m", "init"]).await;
        (t, r)
    }

    mod tempdir {
        pub struct Dir(std::path::PathBuf);
        impl Dir {
            pub fn new() -> Self {
                let p = std::env::temp_dir().join(format!("oort-wt-{}", uuid::Uuid::now_v7()));
                std::fs::create_dir_all(&p).unwrap();
                Self(p.canonicalize().unwrap())
            }
            pub fn path(&self) -> &std::path::Path {
                &self.0
            }
        }
        impl Drop for Dir {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
    }

    #[test]
    fn slugs_and_branch_names() {
        assert_eq!(slug("Fix auth token refresh!"), "fix-auth-token-refresh");
        assert_eq!(slug("日本語"), "");
        assert_eq!(branch_name("日本語", "a1b2"), "oort/session-a1b2");
        assert_eq!(
            branch_name(" Add  rate limiter ", "9c3d"),
            "oort/add-rate-limiter-9c3d"
        );
        assert!(slug(&"x".repeat(80)).len() <= 32);
    }

    #[tokio::test]
    async fn create_state_squash_and_remove() {
        let (t, r) = repo().await;
        let info = repo_info(&r).await.unwrap();
        assert_eq!(info.current_branch.as_deref(), Some("main"));
        assert_eq!(info.branches[0].name, "main");
        assert!(!info.is_linked_worktree);

        let wt = t.path().join("wts/s1");
        let base = create(&r, &wt, "oort/s1", "main").await.unwrap();
        assert_eq!(base.len(), 40);
        assert!(
            create(&r, &t.path().join("wts/s2"), "oort/s1", "main")
                .await
                .is_err()
        );
        assert!(
            create(&r, &t.path().join("wts/s3"), "oort/s3", "nope")
                .await
                .is_err()
        );
        assert!(repo_info(&wt).await.unwrap().is_linked_worktree);

        let dirs = linked_worktree_git_dirs(&wt);
        assert!(dirs[0].ends_with(".git/worktrees/s1"), "{dirs:?}");
        assert!(dirs.iter().any(|d| d.ends_with(".git/objects")));
        assert!(!dirs.iter().any(|d| d.ends_with("hooks")));
        assert!(linked_worktree_git_dirs(&r).is_empty());

        std::fs::write(wt.join("a.txt"), "two\n").unwrap();
        let st = state(&r, &wt, "oort/s1", "main").await;
        assert!(st.exists);
        assert_eq!(st.dirty_files, ["a.txt"]);
        assert_eq!(st.ahead, 0);

        let scratch = t.path().join("wts/_merge");
        let req = |commit_uncommitted| MergeRequest {
            repo: &r,
            worktree: &wt,
            branch: "oort/s1",
            target: "main",
            mode: MergeMode::Squash,
            message: "squash s1",
            commit_uncommitted,
            scratch: &scratch,
        };
        assert!(matches!(
            merge(req(false)).await,
            Err(WorktreeError::Dirty(_))
        ));
        let out = merge(req(true)).await.unwrap();
        assert!(out.merged, "{out:?}");
        assert_eq!(std::fs::read_to_string(r.join("a.txt")).unwrap(), "two\n");
        assert_eq!(
            git(&r, &["log", "-1", "--format=%s"]).await.unwrap(),
            "squash s1"
        );
        // A squash leaves the branch "ahead" by commit count but with no diff.
        remove(&r, &wt, false).await.unwrap();
        assert!(!wt.exists());
        delete_branch(&r, "oort/s1", true).await.unwrap();
        delete_branch(&r, "oort/s1", true).await.unwrap();
    }

    #[tokio::test]
    async fn conflicts_are_aborted_and_reported() {
        let (t, r) = repo().await;
        let wt = t.path().join("wts/c");
        create(&r, &wt, "oort/c", "main").await.unwrap();
        std::fs::write(wt.join("a.txt"), "branch\n").unwrap();
        sh(&wt, &["commit", "-q", "-am", "branch"]).await;
        std::fs::write(r.join("a.txt"), "main\n").unwrap();
        sh(&r, &["commit", "-q", "-am", "main"]).await;
        let st = state(&r, &wt, "oort/c", "main").await;
        assert_eq!((st.ahead, st.behind), (1, 1));

        let scratch = t.path().join("wts/_merge");
        for mode in [MergeMode::Merge, MergeMode::Squash, MergeMode::CherryPick] {
            let out = merge(MergeRequest {
                repo: &r,
                worktree: &wt,
                branch: "oort/c",
                target: "main",
                mode,
                message: "m",
                commit_uncommitted: false,
                scratch: &scratch,
            })
            .await
            .unwrap();
            assert!(!out.merged, "{mode:?}");
            assert_eq!(out.conflicts, ["a.txt"], "{mode:?}");
            assert!(dirty_files(&r, true).await.unwrap().is_empty(), "{mode:?}");
        }
        // The target dirty: refused before touching anything.
        std::fs::write(r.join("a.txt"), "local edit\n").unwrap();
        let err = merge(MergeRequest {
            repo: &r,
            worktree: &wt,
            branch: "oort/c",
            target: "main",
            mode: MergeMode::FfOnly,
            message: "m",
            commit_uncommitted: false,
            scratch: &scratch,
        })
        .await
        .unwrap_err();
        assert!(matches!(err, WorktreeError::TargetDirty { .. }));
    }

    #[tokio::test]
    async fn merges_into_a_branch_nobody_has_checked_out() {
        let (t, r) = repo().await;
        sh(&r, &["branch", "develop"]).await;
        let wt = t.path().join("wts/d");
        create(&r, &wt, "oort/d", "develop").await.unwrap();
        std::fs::write(wt.join("b.txt"), "new\n").unwrap();
        sh(&wt, &["add", "."]).await;
        sh(&wt, &["commit", "-q", "-m", "add b"]).await;
        let scratch = t.path().join("wts/_merge-d");
        let out = merge(MergeRequest {
            repo: &r,
            worktree: &wt,
            branch: "oort/d",
            target: "develop",
            mode: MergeMode::FfOnly,
            message: "m",
            commit_uncommitted: false,
            scratch: &scratch,
        })
        .await
        .unwrap();
        assert!(out.merged);
        assert!(!scratch.exists());
        assert_eq!(
            git(&r, &["rev-parse", "develop"]).await.unwrap(),
            git(&r, &["rev-parse", "oort/d"]).await.unwrap()
        );
        assert!(matches!(
            merge(MergeRequest {
                repo: &r,
                worktree: &wt,
                branch: "oort/d",
                target: "develop",
                mode: MergeMode::Merge,
                message: "m",
                commit_uncommitted: false,
                scratch: &scratch,
            })
            .await,
            Err(WorktreeError::NothingToMerge)
        ));
    }

    #[test]
    fn confinement_rejects_escapes() {
        let t = tempdir::Dir::new();
        let root = t.path().join("root");
        std::fs::create_dir_all(root.join("a")).unwrap();
        assert!(is_confined(&root.join("a"), &root));
        assert!(is_confined(&root.join("a/new/deeper"), &root));
        assert!(!is_confined(&root, &root));
        assert!(!is_confined(&t.path().join("elsewhere"), &root));
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(t.path(), root.join("link")).unwrap();
            assert!(!is_confined(&root.join("link/x"), &root));
        }
    }
}

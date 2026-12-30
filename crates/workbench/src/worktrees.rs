//! Git worktree discovery, opaque ID resolution, and Oort session linkage (#234).
//!
//! Sibling worktrees are never addressed by raw client paths: clients pass an opaque
//! `wt:<sha256_prefix_12>` identifier that is strictly validated against the live
//! `git worktree list --porcelain` output of a session-owned [`NamedLocalRoot`].

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::{GIT_TIMEOUT, Workbench, WorkbenchError, git_error_msg, git_for, resolve_root};
use crate::NamedLocalRoot;

/// Computes a stable opaque worktree identifier (`wt:<12-hex-chars>`) from a normalized path.
pub(crate) fn worktree_id_for_path(normalized_path: &str) -> String {
    let digest = Sha256::digest(normalized_path.as_bytes());
    let mut out = String::with_capacity(3 + 12);
    out.push_str("wt:");
    for b in &digest[..6] {
        use std::fmt::Write;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

/// Normalizes a worktree path consistently across `git worktree list --porcelain`,
/// `git for-each-ref %(worktreepath)`, and `NamedLocalRoot.path`.
pub fn normalize_path_for_id(path: &str, is_remote: bool) -> String {
    let trimmed = path.trim();
    if is_remote {
        // Git for Windows prints `C:/repo` where the root was given as `C:\repo`.
        let windows = trimmed.as_bytes().get(1) == Some(&b':');
        let path = if windows {
            trimmed.replace('\\', "/")
        } else {
            trimmed.to_string()
        };
        let stripped = path.trim_end_matches('/');
        return if stripped.is_empty() && !trimmed.is_empty() {
            "/".to_string()
        } else {
            stripped.to_string()
        };
    }
    let pb = PathBuf::from(trimmed);
    let canon = pb.canonicalize().unwrap_or(pb);
    let s = canon.to_string_lossy().into_owned();
    let stripped = s.trim_end_matches(['/', '\\']);
    if stripped.is_empty() && !s.is_empty() {
        s
    } else {
        stripped.to_string()
    }
}

/// Raw entry parsed from `git worktree list --porcelain`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedWorktree {
    pub path: String,
    pub head_sha: Option<String>,
    pub branch: Option<String>,
    pub detached: bool,
    pub bare: bool,
    pub locked: bool,
    pub prunable: bool,
}

/// Parses `git worktree list --porcelain` output into structured entries.
pub(crate) fn parse_worktree_porcelain(raw: &str) -> Vec<ParsedWorktree> {
    let mut entries = Vec::new();
    let mut cur: Option<ParsedWorktree> = None;

    for line in raw.lines() {
        if line.trim().is_empty() {
            if let Some(wt) = cur.take() {
                entries.push(wt);
            }
            continue;
        }
        if let Some(path) = line.strip_prefix("worktree ") {
            if let Some(wt) = cur.take() {
                entries.push(wt);
            }
            cur = Some(ParsedWorktree {
                path: path.trim().to_string(),
                head_sha: None,
                branch: None,
                detached: false,
                bare: false,
                locked: false,
                prunable: false,
            });
        } else if let Some(ref mut wt) = cur {
            if let Some(sha) = line.strip_prefix("HEAD ") {
                let s = sha.trim();
                if !s.is_empty() && s.chars().any(|c| c != '0') {
                    wt.head_sha = Some(s.chars().take(7).collect());
                }
            } else if let Some(branch) = line.strip_prefix("branch ") {
                let b = branch.trim();
                let short = b.strip_prefix("refs/heads/").unwrap_or(b);
                if !short.is_empty() {
                    wt.branch = Some(short.to_string());
                }
            } else if line == "detached" {
                wt.detached = true;
            } else if line == "bare" {
                wt.bare = true;
            } else if line == "locked" || line.starts_with("locked ") {
                wt.locked = true;
            } else if line == "prunable" || line.starts_with("prunable ") {
                wt.prunable = true;
            }
        }
    }
    if let Some(wt) = cur {
        entries.push(wt);
    }
    entries
}

/// Lists live Git worktrees for a session-owned root via `git_for` (local and remote).
pub(crate) async fn list_git_worktrees(
    base: &NamedLocalRoot,
) -> Result<Vec<ParsedWorktree>, WorkbenchError> {
    let out = git_for(
        base,
        &["worktree", "list", "--porcelain"],
        None,
        GIT_TIMEOUT,
    )
    .await
    .ok_or_else(|| WorkbenchError::Internal("failed to run git worktree list".into()))?;
    if !out.status.success() {
        return Err(WorkbenchError::BadRequest(git_error_msg(
            &out,
            "git worktree list failed",
        )));
    }
    Ok(parse_worktree_porcelain(&String::from_utf8_lossy(
        &out.stdout,
    )))
}

/// Resolves the target [`NamedLocalRoot`] for a Workbench request, optionally switching to a
/// sibling Git worktree identified by its opaque `wt:<hash>` ID.
///
/// Security: `worktree_id` is strictly validated against the live `git worktree list --porcelain`
/// output of a valid session-owned `NamedLocalRoot`. Raw client paths are never accepted.
pub(crate) async fn resolve_target_root(
    roots: &[NamedLocalRoot],
    explicit_root: Option<&str>,
    worktree_id: Option<&str>,
) -> Result<NamedLocalRoot, WorkbenchError> {
    let base = resolve_root(roots, explicit_root)?;
    let Some(wt_id) = worktree_id.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(base.clone());
    };
    if !wt_id.starts_with("wt:") {
        return Err(WorkbenchError::BadRequest(format!(
            "invalid worktree identifier `{wt_id}`"
        )));
    }

    let is_remote = base.is_remote();
    let entries = list_git_worktrees(base).await?;
    let matched = entries
        .into_iter()
        .find(|e| {
            let norm = normalize_path_for_id(&e.path, is_remote);
            worktree_id_for_path(&norm) == wt_id
        })
        .ok_or_else(|| {
            WorkbenchError::NotFound(format!(
                "worktree `{wt_id}` not found in repository worktree list"
            ))
        })?;

    if matched.bare {
        return Err(WorkbenchError::BadRequest(
            "cannot inspect a bare Git repository as a worktree".into(),
        ));
    }

    let target_path = if is_remote {
        PathBuf::from(&matched.path)
    } else {
        let p = PathBuf::from(&matched.path);
        if !p.is_dir() {
            return Err(WorkbenchError::NotFound(
                "target worktree directory no longer exists on disk".into(),
            ));
        }
        p.canonicalize().unwrap_or(p)
    };

    let remote = base
        .remote
        .as_ref()
        .map(|remote| remote.with_root(matched.path.clone()));

    Ok(NamedLocalRoot {
        alias: base.alias.clone(),
        path: target_path,
        is_primary: base.is_primary,
        read_only: base.read_only,
        remote,
    })
}

/// Computes the normalized Git toplevel path for a root (falling back to `root.path`).
pub(crate) async fn normalized_toplevel(root: &NamedLocalRoot) -> String {
    let is_remote = root.is_remote();
    if let Some(out) = git_for(root, &["rev-parse", "--show-toplevel"], None, GIT_TIMEOUT).await
        && out.status.success()
    {
        let top = String::from_utf8_lossy(&out.stdout).trim().to_string();
        if !top.is_empty() {
            return normalize_path_for_id(&top, is_remote);
        }
    }
    normalize_path_for_id(&root.path.to_string_lossy(), is_remote)
}

// ----- GET /sessions/{id}/workspace/git/worktrees --------------------------------------------

#[derive(Debug, Default, Deserialize)]
pub struct WorktreesQuery {
    #[serde(default)]
    root: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct GitWorktreeEntry {
    pub id: String,
    pub path: String,
    pub label: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub head_sha: Option<String>,
    pub detached: bool,
    pub is_main: bool,
    pub is_current_session: bool,
    pub locked: bool,
    pub prunable: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub oort_session_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub oort_session_title: Option<String>,
    pub oort_session_running: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base_ref: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct GitWorktreesResponse {
    pub root: String,
    pub worktrees: Vec<GitWorktreeEntry>,
}

fn dir_basename(path: &str) -> String {
    Path::new(path)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| path.to_string())
}

/// The repository's worktrees. Which chats they belong to (`oort_*`, `base_ref`) is left for the
/// caller to fill in.
pub async fn git_worktrees(
    ws: &Workbench,
    q: WorktreesQuery,
) -> Result<GitWorktreesResponse, WorkbenchError> {
    let base = resolve_root(&ws.roots, q.root.as_deref())?;

    let inside = git_for(
        base,
        &["rev-parse", "--is-inside-work-tree"],
        None,
        GIT_TIMEOUT,
    )
    .await
    .is_some_and(|o| o.status.success());
    if !inside {
        return Ok(GitWorktreesResponse {
            root: base.alias.clone(),
            worktrees: Vec::new(),
        });
    }

    let is_remote = base.is_remote();
    let current_top = normalized_toplevel(base).await;
    let parsed = list_git_worktrees(base).await?;

    let mut out = Vec::with_capacity(parsed.len());
    for (idx, wt) in parsed.into_iter().enumerate() {
        if wt.bare {
            continue;
        }
        let norm = normalize_path_for_id(&wt.path, is_remote);
        let wt_id = worktree_id_for_path(&norm);
        let is_current_session = norm == current_top;
        out.push(GitWorktreeEntry {
            id: wt_id,
            label: dir_basename(&norm),
            path: norm,
            branch: wt.branch,
            head_sha: wt.head_sha,
            detached: wt.detached,
            is_main: idx == 0,
            is_current_session,
            locked: wt.locked,
            prunable: wt.prunable,
            oort_session_id: None,
            oort_session_title: None,
            oort_session_running: false,
            base_ref: None,
        });
    }

    Ok(GitWorktreesResponse {
        root: base.alias.clone(),
        worktrees: out,
    })
}

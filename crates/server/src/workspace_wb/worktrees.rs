//! Git worktree discovery, opaque ID resolution, and Oort session linkage (#234).
//!
//! Sibling worktrees are never addressed by raw client paths: clients pass an opaque
//! `wt:<sha256_prefix_12>` identifier that is strictly validated against the live
//! `git worktree list --porcelain` output of a session-owned [`NamedLocalRoot`].

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use axum::extract::{Json, Path as AxumPath, Query, State};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::{ApiResult, AppState, GIT_TIMEOUT, git_error_msg, git_for, resolve_root};
use crate::api::ApiError;
use crate::mentions::NamedLocalRoot;

/// Computes a stable opaque worktree identifier (`wt:<12-hex-chars>`) from a normalized path.
pub(super) fn worktree_id_for_path(normalized_path: &str) -> String {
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
pub(super) fn normalize_path_for_id(path: &str, is_ssh: bool) -> String {
    let trimmed = path.trim();
    if is_ssh {
        let stripped = trimmed.trim_end_matches('/');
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
pub(super) struct ParsedWorktree {
    pub path: String,
    pub head_sha: Option<String>,
    pub branch: Option<String>,
    pub detached: bool,
    pub bare: bool,
    pub locked: bool,
    pub prunable: bool,
}

/// Parses `git worktree list --porcelain` output into structured entries.
pub(super) fn parse_worktree_porcelain(raw: &str) -> Vec<ParsedWorktree> {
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

/// Lists live Git worktrees for a session-owned root via `git_for` (supports both Local & SSH).
pub(super) async fn list_git_worktrees(
    base: &NamedLocalRoot,
) -> Result<Vec<ParsedWorktree>, ApiError> {
    let out = git_for(
        base,
        &["worktree", "list", "--porcelain"],
        None,
        GIT_TIMEOUT,
    )
    .await
    .ok_or_else(|| ApiError::Internal("failed to run git worktree list".into()))?;
    if !out.status.success() {
        return Err(ApiError::BadRequest(git_error_msg(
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
pub(super) async fn resolve_target_root(
    roots: &[NamedLocalRoot],
    explicit_root: Option<&str>,
    worktree_id: Option<&str>,
) -> Result<NamedLocalRoot, ApiError> {
    let base = resolve_root(roots, explicit_root)?;
    let Some(wt_id) = worktree_id.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(base.clone());
    };
    if !wt_id.starts_with("wt:") {
        return Err(ApiError::BadRequest(format!(
            "invalid worktree identifier `{wt_id}`"
        )));
    }

    let is_ssh = base.ssh.is_some();
    let entries = list_git_worktrees(base).await?;
    let matched = entries
        .into_iter()
        .find(|e| {
            let norm = normalize_path_for_id(&e.path, is_ssh);
            worktree_id_for_path(&norm) == wt_id
        })
        .ok_or_else(|| {
            ApiError::NotFound(format!(
                "worktree `{wt_id}` not found in repository worktree list"
            ))
        })?;

    if matched.bare {
        return Err(ApiError::BadRequest(
            "cannot inspect a bare Git repository as a worktree".into(),
        ));
    }

    let target_path = if is_ssh {
        PathBuf::from(&matched.path)
    } else {
        let p = PathBuf::from(&matched.path);
        if !p.is_dir() {
            return Err(ApiError::NotFound(
                "target worktree directory no longer exists on disk".into(),
            ));
        }
        p.canonicalize().unwrap_or(p)
    };

    let ssh = base
        .ssh
        .as_ref()
        .map(|remote| Arc::new(remote.with_root(matched.path.clone())));

    Ok(NamedLocalRoot {
        alias: base.alias.clone(),
        path: target_path,
        is_primary: base.is_primary,
        read_only: base.read_only,
        ssh,
    })
}

/// Computes the normalized Git toplevel path for a root (falling back to `root.path`).
pub(super) async fn normalized_toplevel(root: &NamedLocalRoot) -> String {
    let is_ssh = root.ssh.is_some();
    if let Some(out) = git_for(root, &["rev-parse", "--show-toplevel"], None, GIT_TIMEOUT).await
        && out.status.success()
    {
        let top = String::from_utf8_lossy(&out.stdout).trim().to_string();
        if !top.is_empty() {
            return normalize_path_for_id(&top, is_ssh);
        }
    }
    normalize_path_for_id(&root.path.to_string_lossy(), is_ssh)
}

// ----- GET /sessions/{id}/workspace/git/worktrees --------------------------------------------

#[derive(Debug, Default, Deserialize)]
pub(super) struct WorktreesQuery {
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

pub(super) async fn git_worktrees(
    State(mgr): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Query(q): Query<WorktreesQuery>,
) -> ApiResult<GitWorktreesResponse> {
    let local_roots = mgr.session_local_roots(&id).await?;
    let base = resolve_root(&local_roots, q.root.as_deref())?;

    let inside = git_for(
        base,
        &["rev-parse", "--is-inside-work-tree"],
        None,
        GIT_TIMEOUT,
    )
    .await
    .is_some_and(|o| o.status.success());
    if !inside {
        return Ok(Json(GitWorktreesResponse {
            root: base.alias.clone(),
            worktrees: Vec::new(),
        }));
    }

    let is_ssh = base.ssh.is_some();
    let current_top = normalized_toplevel(base).await;
    let parsed = list_git_worktrees(base).await?;

    // Cross-reference Oort-managed worktrees and active sessions for local repositories.
    struct OortLink {
        session_id: String,
        title: Option<String>,
        running: bool,
        base_ref: Option<String>,
    }
    let mut oort_by_path: HashMap<String, OortLink> = HashMap::new();
    if !is_ssh
        && let Ok(wt_rows) = mgr.registry().worktrees.list_worktrees().await
        && let Ok(sessions) = mgr.list().await
    {
        let session_by_id: HashMap<&str, (&str, bool)> = sessions
            .iter()
            .map(|s| (s.meta.id.as_str(), (s.meta.title.as_str(), s.active)))
            .collect();
        for row in wt_rows {
            if row.status != "active" {
                continue;
            }
            let norm = normalize_path_for_id(&row.worktree_path, false);
            let (title, creator_running) = session_by_id
                .get(row.session_id.as_str())
                .map(|(t, active)| (Some((*t).to_string()), *active))
                .unwrap_or((None, false));
            // Also check if any forked/subagent session attached to this worktree is running.
            let any_running = if creator_running {
                true
            } else {
                mgr.registry()
                    .worktrees
                    .worktree_sessions(&row.id)
                    .await
                    .unwrap_or_default()
                    .iter()
                    .any(|sid| {
                        session_by_id
                            .get(sid.as_str())
                            .is_some_and(|(_, active)| *active)
                    })
            };
            oort_by_path.entry(norm).or_insert(OortLink {
                session_id: row.session_id,
                title,
                running: any_running,
                base_ref: Some(row.base_ref),
            });
        }
    }

    let mut out = Vec::with_capacity(parsed.len());
    for (idx, wt) in parsed.into_iter().enumerate() {
        if wt.bare {
            continue;
        }
        let norm = normalize_path_for_id(&wt.path, is_ssh);
        let wt_id = worktree_id_for_path(&norm);
        let is_current_session = norm == current_top;
        let link = oort_by_path.remove(&norm);
        let (oort_session_id, oort_session_title, oort_session_running, base_ref) = match link {
            Some(l) => (Some(l.session_id), l.title, l.running, l.base_ref),
            None => (None, None, false, None),
        };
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
            oort_session_id,
            oort_session_title,
            oort_session_running,
            base_ref,
        });
    }

    Ok(Json(GitWorktreesResponse {
        root: base.alias.clone(),
        worktrees: out,
    }))
}

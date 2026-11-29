//! Explicit workspace `@file` context references: listing files inside a session's
//! `workspace_root` and rendering selected files into `<referenced_file>` blocks.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::api::ApiError;

pub const MAX_MENTIONS_PER_MESSAGE: usize = 6;
const MAX_MENTION_BYTES: usize = 64 * 1024;
const MAX_WALK_VISITS: usize = 4_000;
const IGNORED_DIRS: &[&str] = &[
    ".git",
    "node_modules",
    "target",
    "dist",
    "build",
    ".next",
    ".nuxt",
    "__pycache__",
    ".venv",
    "venv",
    ".cargo",
];

#[derive(Debug, Clone, Serialize)]
pub struct WorkspaceFileEntry {
    pub path: String,
    pub size_bytes: u64,
}

/// Lists regular files under `root` whose relative path matches `query` (case-insensitive substring).
pub fn list_workspace_files(
    root: &Path,
    query: &str,
    limit: usize,
) -> Result<Vec<WorkspaceFileEntry>, ApiError> {
    let canon_root = root
        .canonicalize()
        .map_err(|e| ApiError::BadRequest(format!("workspace_root: {e}")))?;
    let limit = limit.clamp(1, 100);
    let needle = query.trim().to_ascii_lowercase();
    let include_hidden = needle.starts_with('.') || needle.contains("/.");

    let mut queue = VecDeque::new();
    queue.push_back(canon_root.clone());
    let mut visited = 0usize;
    let mut matches = Vec::new();

    while let Some(dir) = queue.pop_front() {
        if visited >= MAX_WALK_VISITS {
            break;
        }
        let Ok(rd) = std::fs::read_dir(&dir) else {
            continue;
        };
        let mut entries: Vec<_> = rd.filter_map(Result::ok).collect();
        entries.sort_by_key(|e| e.file_name());

        for entry in entries {
            visited += 1;
            if visited > MAX_WALK_VISITS {
                break;
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            if !include_hidden && name.starts_with('.') {
                continue;
            }
            let Ok(ft) = entry.file_type() else {
                continue;
            };
            // Do not follow symlinks while walking to avoid loops and escapes.
            if ft.is_symlink() {
                continue;
            }
            let path = entry.path();
            if ft.is_dir() {
                if !IGNORED_DIRS.contains(&name.as_str()) {
                    queue.push_back(path);
                }
                continue;
            }
            if !ft.is_file() {
                continue;
            }
            let Ok(rel) = path.strip_prefix(&canon_root) else {
                continue;
            };
            let rel_str = rel.to_string_lossy().replace('\\', "/");
            if !needle.is_empty() && !rel_str.to_ascii_lowercase().contains(&needle) {
                continue;
            }
            let size_bytes = entry.metadata().map(|m| m.len()).unwrap_or(0);
            matches.push(WorkspaceFileEntry {
                path: rel_str,
                size_bytes,
            });
            if matches.len() >= limit * 4 {
                break;
            }
        }
    }

    // Prefer filename / prefix matches first, then shorter paths.
    matches.sort_by(|a, b| {
        let rank = |p: &str| {
            if needle.is_empty() {
                return 0u8;
            }
            let low = p.to_ascii_lowercase();
            let base = low.rsplit('/').next().unwrap_or(&low);
            if base.starts_with(&needle) {
                0
            } else if low.starts_with(&needle) {
                1
            } else if base.contains(&needle) {
                2
            } else {
                3
            }
        };
        rank(&a.path)
            .cmp(&rank(&b.path))
            .then_with(|| a.path.len().cmp(&b.path.len()))
            .then_with(|| a.path.cmp(&b.path))
    });
    matches.truncate(limit);
    Ok(matches)
}

/// Resolves `rel` strictly inside `root`, rejecting `..`, absolute paths and symlink escapes.
fn resolve_inside(root: &Path, rel: &str) -> Result<PathBuf, ApiError> {
    let trimmed = rel.trim();
    if trimmed.is_empty() || Path::new(trimmed).is_absolute() {
        return Err(ApiError::BadRequest(format!(
            "mentioned file `{rel}` must be a relative path inside the workspace"
        )));
    }
    let canon_root = root
        .canonicalize()
        .map_err(|e| ApiError::BadRequest(format!("workspace_root: {e}")))?;
    let canon = canon_root
        .join(trimmed)
        .canonicalize()
        .map_err(|e| ApiError::BadRequest(format!("mentioned file `{rel}`: {e}")))?;
    if !canon.starts_with(&canon_root) {
        return Err(ApiError::BadRequest(format!(
            "mentioned file `{rel}` is outside the workspace"
        )));
    }
    if !canon.is_file() {
        return Err(ApiError::BadRequest(format!(
            "mentioned file `{rel}` is not a regular file"
        )));
    }
    Ok(canon)
}

/// Reads up to [`MAX_MENTIONS_PER_MESSAGE`] workspace files and formats them as
/// `<referenced_file path="...">` blocks to prepend to a user message.
pub async fn render_mentions(
    workspace_root: Option<&str>,
    paths: &[String],
) -> Result<Vec<String>, ApiError> {
    if paths.is_empty() {
        return Ok(Vec::new());
    }
    if paths.len() > MAX_MENTIONS_PER_MESSAGE {
        return Err(ApiError::BadRequest(format!(
            "at most {MAX_MENTIONS_PER_MESSAGE} referenced files per message"
        )));
    }
    let root_str = workspace_root.ok_or_else(|| {
        ApiError::BadRequest("referenced files require a workspace_root on the session".into())
    })?;
    let root = Path::new(root_str);

    let mut seen = std::collections::BTreeSet::new();
    let mut blocks = Vec::with_capacity(paths.len());
    for rel in paths {
        let norm = rel.trim().replace('\\', "/");
        if !seen.insert(norm.clone()) {
            continue;
        }
        let abs = resolve_inside(root, &norm)?;
        let bytes = tokio::fs::read(&abs)
            .await
            .map_err(|e| ApiError::BadRequest(format!("mentioned file `{norm}`: {e}")))?;
        if bytes.iter().take(8192).any(|&b| b == 0) {
            return Err(ApiError::BadRequest(format!(
                "mentioned file `{norm}` appears to be binary"
            )));
        }
        let truncated = bytes.len() > MAX_MENTION_BYTES;
        let slice = &bytes[..bytes.len().min(MAX_MENTION_BYTES)];
        let mut content = String::from_utf8_lossy(slice).into_owned();
        if truncated {
            content.push_str(&format!(
                "\n…[truncated at {} KiB; total {} bytes]…",
                MAX_MENTION_BYTES / 1024,
                bytes.len()
            ));
        }
        let safe_path = norm.replace('"', "&quot;");
        blocks.push(format!(
            "<referenced_file path=\"{safe_path}\">\n{content}\n</referenced_file>"
        ));
    }
    Ok(blocks)
}

//! Explicit workspace `@file` and `@mcp:<server>/<resource>` context references: listing files
//! inside a session's `workspace_root` alongside MCP resources, and rendering selected items into
//! `<referenced_file>` or `<referenced_resource>` blocks.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use oort_mcp::ReadResourceResult;
use oort_storage::project_docs::ProjectDocStore;
use oort_workbench::NamedLocalRoot;
use serde::Serialize;

use crate::api::ApiError;
use crate::registry::Registry;

pub const MAX_MENTIONS_PER_MESSAGE: usize = 6;
pub const MAX_MENTION_BYTES: usize = 64 * 1024;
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
    /// `"file"` (workspace file), `"mcp_resource"`, `"session"`, `"project_doc"` (#109) or
    /// `"context"` (#252).
    pub kind: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub root: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub server: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub uri: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mime_type: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Populated when `kind == "session"` (#113).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session: Option<crate::session_mentions::SessionMentionCandidate>,
    /// Number of indexed chunks when `kind == "project_doc"` (#109).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub chunk_count: Option<i64>,
    /// Populated when `kind == "context"`: an item of a plugin context provider (#252).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub context: Option<crate::plugins::context::ContextMentionMeta>,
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
                kind: "file",
                root: None,
                server: None,
                uri: None,
                mime_type: None,
                description: None,
                session: None,
                chunk_count: None,
                context: None,
            });
            if matches.len() >= limit * 4 {
                break;
            }
        }
    }

    // Prefer filename / prefix matches first, then shorter paths.
    sort_matches(&mut matches, &needle);
    matches.truncate(limit);
    Ok(matches)
}

/// Lists files of a remote root matching `query` (paths prefixed with a non-empty alias).
pub async fn list_remote_root_files(
    root: &NamedLocalRoot,
    query: &str,
    limit: usize,
) -> Vec<WorkspaceFileEntry> {
    let Some(backend) = &root.remote else {
        return Vec::new();
    };
    let needle = query.trim().trim_start_matches('@').to_ascii_lowercase();
    let include_hidden = needle.starts_with('.') || needle.contains("/.");
    let files = match backend.list_files(".", MAX_WALK_VISITS).await {
        Ok(f) => f,
        Err(e) => {
            tracing::debug!(root = %root.alias, error = %e, "remote file listing failed");
            return Vec::new();
        }
    };
    let mut out: Vec<WorkspaceFileEntry> = files
        .into_iter()
        .filter(|f| include_hidden || !f.split('/').any(|c| c.starts_with('.')))
        .filter(|f| !f.split('/').any(|c| IGNORED_DIRS.contains(&c)))
        .map(|f| {
            if root.alias.is_empty() {
                f
            } else {
                format!("{}/{f}", root.alias)
            }
        })
        .filter(|p| needle.is_empty() || p.to_ascii_lowercase().contains(&needle))
        .map(|path| WorkspaceFileEntry {
            path,
            size_bytes: 0,
            kind: "file",
            root: (!root.alias.is_empty()).then(|| root.alias.clone()),
            server: None,
            uri: None,
            mime_type: None,
            description: None,
            session: None,
            chunk_count: None,
            context: None,
        })
        .collect();
    sort_matches(&mut out, &needle);
    out.truncate(limit.clamp(1, 100));
    out
}

/// Best matches first: basename prefix, path prefix, basename substring, then shorter paths.
pub fn sort_matches(matches: &mut [WorkspaceFileEntry], needle: &str) {
    let needle = needle.trim().trim_start_matches('@').to_ascii_lowercase();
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
}

/// Lists regular files across one or more named local roots.
/// Single-root sessions preserve unprefixed relative paths; multi-root projects prefix `<alias>/`.
pub fn list_multi_root_files(
    roots: &[NamedLocalRoot],
    query: &str,
    limit: usize,
) -> Result<Vec<WorkspaceFileEntry>, ApiError> {
    if roots.is_empty() {
        return Ok(Vec::new());
    }
    if roots.len() == 1 && roots[0].alias.is_empty() {
        return list_workspace_files(&roots[0].path, query, limit);
    }

    let limit = limit.clamp(1, 100);
    let needle = query.trim().trim_start_matches('@').to_ascii_lowercase();
    let include_hidden = needle.starts_with('.') || needle.contains("/.");
    let per_root_budget = (MAX_WALK_VISITS / roots.len().max(1)).max(500);
    let mut matches = Vec::new();

    for root in roots {
        let Ok(canon_root) = root.path.canonicalize() else {
            continue;
        };
        let mut queue = VecDeque::new();
        queue.push_back(canon_root.clone());
        let mut visited = 0usize;

        while let Some(dir) = queue.pop_front() {
            if visited >= per_root_budget {
                break;
            }
            let Ok(rd) = std::fs::read_dir(&dir) else {
                continue;
            };
            let mut entries: Vec<_> = rd.filter_map(Result::ok).collect();
            entries.sort_by_key(|e| e.file_name());

            for entry in entries {
                visited += 1;
                if visited > per_root_budget {
                    break;
                }
                let name = entry.file_name().to_string_lossy().into_owned();
                if !include_hidden && name.starts_with('.') {
                    continue;
                }
                let Ok(ft) = entry.file_type() else {
                    continue;
                };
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
                let display_path = if root.alias.is_empty() {
                    rel_str
                } else {
                    format!("{}/{rel_str}", root.alias)
                };
                if !needle.is_empty() && !display_path.to_ascii_lowercase().contains(&needle) {
                    continue;
                }
                let size_bytes = entry.metadata().map(|m| m.len()).unwrap_or(0);
                matches.push(WorkspaceFileEntry {
                    path: display_path,
                    size_bytes,
                    kind: "file",
                    root: (!root.alias.is_empty()).then(|| root.alias.clone()),
                    server: None,
                    uri: None,
                    mime_type: None,
                    description: None,
                    session: None,
                    chunk_count: None,
                    context: None,
                });
                if matches.len() >= limit * 4 {
                    break;
                }
            }
        }
    }

    sort_matches(&mut matches, &needle);
    matches.truncate(limit);
    Ok(matches)
}

/// Lists cached MCP resources across enabled servers matching `query`.
pub async fn list_mcp_resource_entries(
    registry: &Registry,
    server_ids: Option<&[String]>,
    query: &str,
    limit: usize,
) -> Vec<WorkspaceFileEntry> {
    let Ok(all_servers) = registry.config.list_mcp_servers().await else {
        return Vec::new();
    };
    let needle = query.trim().to_ascii_lowercase();
    let mut out = Vec::new();
    for rec in all_servers.into_iter().filter(|s| s.is_enabled) {
        if let Some(ids) = server_ids
            && !ids.is_empty()
            && !ids.iter().any(|id| id == &rec.id)
        {
            continue;
        }
        // Never waits on a server: one not connected yet starts connecting and shows up in a
        // later listing.
        let Some(ex) = registry.pool.cached(&rec) else {
            registry.pool.warm(&rec);
            continue;
        };
        let client = ex.client();
        if !client.server_info().supports_resources() {
            continue;
        }
        let Ok(resources) = client.cached_resources().await else {
            continue;
        };
        for r in resources {
            let mention_path = format!("mcp:{}/{}", rec.name, r.name);
            let matches = needle.is_empty()
                || mention_path.to_ascii_lowercase().contains(&needle)
                || r.uri.to_ascii_lowercase().contains(&needle)
                || r.description
                    .as_deref()
                    .is_some_and(|d| d.to_ascii_lowercase().contains(&needle));
            if !matches {
                continue;
            }
            out.push(WorkspaceFileEntry {
                path: mention_path,
                size_bytes: r.size.unwrap_or(0),
                kind: "mcp_resource",
                root: None,
                server: Some(rec.name.clone()),
                uri: Some(r.uri),
                mime_type: r.mime_type,
                description: r.description,
                session: None,
                chunk_count: None,
                context: None,
            });
            if out.len() >= limit {
                return out;
            }
        }
    }
    out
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

/// Formats a [`ReadResourceResult`] into `<referenced_resource>` blocks with `MAX_MENTION_BYTES`
/// truncation for text and safe summaries for binary blobs.
pub fn format_resource_blocks(result: &ReadResourceResult) -> Vec<String> {
    result
        .contents
        .iter()
        .map(|item| {
            let safe_uri = item.uri.replace('"', "&quot;");
            let mime = item
                .mime_type
                .as_deref()
                .unwrap_or("text/plain")
                .replace('"', "&quot;");
            let body = if let Some(text) = &item.text {
                let bytes = text.as_bytes();
                if bytes.len() > MAX_MENTION_BYTES {
                    let slice = &bytes[..MAX_MENTION_BYTES];
                    let mut truncated = String::from_utf8_lossy(slice).into_owned();
                    truncated.push_str(&format!(
                        "\n…[truncated at {} KiB; total {} bytes]…",
                        MAX_MENTION_BYTES / 1024,
                        bytes.len()
                    ));
                    truncated
                } else {
                    text.clone()
                }
            } else if let Some(blob) = &item.blob {
                let decoded_len = STANDARD.decode(blob).map(|b| b.len()).unwrap_or(0);
                format!("[binary resource ({mime}), {decoded_len} bytes]")
            } else {
                "[empty resource]".to_string()
            };
            format!(
                "<referenced_resource uri=\"{safe_uri}\" mime_type=\"{mime}\">\n{body}\n</referenced_resource>"
            )
        })
        .collect()
}

/// Reads up to [`MAX_MENTIONS_PER_MESSAGE`] workspace files and formats them as
/// `<referenced_file path="...">` blocks to prepend to a user message.
pub async fn render_mentions(
    workspace_root: Option<&str>,
    paths: &[String],
) -> Result<Vec<String>, ApiError> {
    render_mentions_with_mcp(workspace_root, paths, None).await
}

/// Reads up to [`MAX_MENTIONS_PER_MESSAGE`] workspace files and/or `@mcp:<server>/<resource>`
/// mentions and formats them as `<referenced_file>` / `<referenced_resource>` blocks.
pub async fn render_mentions_with_mcp(
    workspace_root: Option<&str>,
    paths: &[String],
    registry: Option<&Registry>,
) -> Result<Vec<String>, ApiError> {
    let single: Vec<NamedLocalRoot> = workspace_root
        .map(|r| NamedLocalRoot::local(String::new(), PathBuf::from(r), true, false))
        .into_iter()
        .collect();
    render_mentions_multi_root(&single, paths, registry).await
}

/// Multi-root variant of [`render_mentions_with_mcp`], resolving `<alias>/<path>` across named roots.
pub async fn render_mentions_multi_root(
    roots: &[NamedLocalRoot],
    paths: &[String],
    registry: Option<&Registry>,
) -> Result<Vec<String>, ApiError> {
    render_mentions_multi_root_with_sessions(roots, paths, registry, None).await
}

/// Renders workspace `@file`, `@mcp:<server>/<resource>`, and cross-session
/// `@session:<id>[:<mode>]` mentions (#113) into structured XML context blocks.
pub async fn render_mentions_multi_root_with_sessions(
    roots: &[NamedLocalRoot],
    paths: &[String],
    registry: Option<&Registry>,
    session_ctx: Option<&crate::session_mentions::SessionMentionContext>,
) -> Result<Vec<String>, ApiError> {
    if paths.is_empty() {
        return Ok(Vec::new());
    }
    if paths.len() > MAX_MENTIONS_PER_MESSAGE {
        return Err(ApiError::BadRequest(format!(
            "at most {MAX_MENTIONS_PER_MESSAGE} referenced items per message"
        )));
    }

    let mut seen = std::collections::BTreeSet::new();
    let mut session_refs = Vec::new();
    let mut non_session_paths = Vec::new();
    for rel in paths {
        let norm = rel.trim().replace('\\', "/");
        if !seen.insert(norm.clone()) {
            continue;
        }
        if let Some(sref) = crate::session_mentions::SessionMentionRef::parse(&norm)? {
            session_refs.push(sref);
        } else {
            non_session_paths.push(norm);
        }
    }

    let mut blocks = Vec::with_capacity(paths.len());
    if !session_refs.is_empty() {
        let ctx = session_ctx.ok_or_else(|| {
            ApiError::BadRequest("@session mentions require an active session store".into())
        })?;
        blocks.extend(crate::session_mentions::render_session_mentions(ctx, &session_refs).await?);
    }

    for norm in non_session_paths {
        if let Some(lib_ref) = norm
            .strip_prefix('@')
            .unwrap_or(&norm)
            .strip_prefix("library:")
            .or_else(|| {
                norm.strip_prefix('@')
                    .unwrap_or(&norm)
                    .strip_prefix("note:")
            })
        {
            let reg = registry.ok_or_else(|| {
                ApiError::BadRequest("@library mentions require an active registry".into())
            })?;
            blocks
                .push(crate::library::render_library_mention(reg.library.as_ref(), lib_ref).await?);
            continue;
        }
        if let Some(doc_ref) = norm.strip_prefix("@").unwrap_or(&norm).strip_prefix("doc:") {
            let ctx = session_ctx
                .ok_or_else(|| ApiError::BadRequest("@doc mentions require a session".into()))?;
            let scope = ctx.project_docs.as_ref().ok_or_else(|| {
                ApiError::BadRequest("@doc mentions need a session in a project".into())
            })?;
            blocks.push(
                oort_project_docs::render_doc_mention(scope, doc_ref, ctx.project_doc_tools)
                    .await?,
            );
            continue;
        }
        if let Some(reg) = registry
            && let Some((provider, reference)) = reg.plugins.match_context(&norm)
        {
            let scope = oort_plugins::ContextScope {
                project_id: session_ctx
                    .and_then(|c| c.project_docs.as_ref())
                    .map(|d| d.project_id.clone()),
                session_id: session_ctx.and_then(|c| c.current_session_id.clone()),
            };
            let resolved = reg
                .plugins
                .resolve_context(&provider, &reference, &scope, false)
                .await?;
            blocks.push(crate::plugins::context::render(&resolved));
            continue;
        }
        if let Some(mcp_rest) = norm.strip_prefix("mcp:") {
            let reg = registry.ok_or_else(|| {
                ApiError::BadRequest("MCP resource mentions require an active MCP registry".into())
            })?;
            let Some((server_name, resource_ref)) = mcp_rest.split_once('/') else {
                return Err(ApiError::BadRequest(format!(
                    "invalid MCP resource mention `{norm}` (expected `mcp:<server>/<resource>`)"
                )));
            };
            let servers = reg.config.list_mcp_servers().await?;
            let rec = servers
                .into_iter()
                .find(|s| s.name == server_name && s.is_enabled)
                .ok_or_else(|| {
                    ApiError::BadRequest(format!("enabled MCP server `{server_name}` not found"))
                })?;
            let ex = reg
                .pool
                .executor(&rec)
                .await
                .map_err(|e| ApiError::BadRequest(format!("MCP `{server_name}`: {e}")))?;
            let client = ex.client();
            let resources = client.cached_resources().await.unwrap_or_default();
            let uri = resources
                .iter()
                .find(|r| r.name == resource_ref || r.uri == resource_ref)
                .map(|r| r.uri.clone())
                .unwrap_or_else(|| resource_ref.to_string());
            let res = client
                .read_resource(&uri, &tokio_util::sync::CancellationToken::new())
                .await
                .map_err(|e| ApiError::BadRequest(format!("MCP resource `{norm}`: {e}")))?;
            blocks.extend(format_resource_blocks(&res));
            continue;
        }

        if roots.is_empty() {
            return Err(ApiError::BadRequest(
                "referenced files require a workspace_root on the session".into(),
            ));
        }
        let unprefixed = norm.strip_prefix('@').unwrap_or(&norm);
        let (target_root, rel_inside) = if let Some((alias, rest)) = unprefixed.split_once('/')
            && let Some(found) = roots
                .iter()
                .find(|r| !r.alias.is_empty() && r.alias == alias)
        {
            (found, rest)
        } else {
            let primary = roots
                .iter()
                .find(|r| r.is_primary)
                .or_else(|| roots.first())
                .ok_or_else(|| {
                    ApiError::BadRequest(
                        "referenced files require a workspace_root on the session".into(),
                    )
                })?;
            (primary, unprefixed)
        };
        let (total, bytes) = match &target_root.remote {
            Some(remote) => remote
                .read_bytes(rel_inside)
                .await
                .map_err(|e| ApiError::BadRequest(format!("mentioned file `{norm}`: {e}")))?,
            None => {
                let abs = resolve_inside(&target_root.path, rel_inside)?;
                let b = tokio::fs::read(&abs)
                    .await
                    .map_err(|e| ApiError::BadRequest(format!("mentioned file `{norm}`: {e}")))?;
                (b.len() as u64, b)
            }
        };
        if bytes.iter().take(8192).any(|&b| b == 0) {
            return Err(ApiError::BadRequest(format!(
                "mentioned file `{norm}` appears to be binary"
            )));
        }
        let truncated = total as usize > MAX_MENTION_BYTES || bytes.len() > MAX_MENTION_BYTES;
        let slice = &bytes[..bytes.len().min(MAX_MENTION_BYTES)];
        let mut content = String::from_utf8_lossy(slice).into_owned();
        if truncated {
            content.push_str(&format!(
                "\n…[truncated at {} KiB; total {} bytes]…",
                MAX_MENTION_BYTES / 1024,
                total
            ));
        }
        let safe_path = norm.replace('"', "&quot;");
        blocks.push(format!(
            "<referenced_file path=\"{safe_path}\">\n{content}\n</referenced_file>"
        ));
    }
    Ok(blocks)
}

/// Ready documents of a project matching an `@` query, as `@doc:<filename>` candidates.
pub async fn project_doc_entries(
    store: &dyn ProjectDocStore,
    project_id: &str,
    query: &str,
    limit: usize,
) -> Vec<WorkspaceFileEntry> {
    oort_project_docs::matching_documents(store, project_id, query, limit)
        .await
        .into_iter()
        .map(|d| WorkspaceFileEntry {
            path: format!("doc:{}", d.filename),
            size_bytes: d.size_bytes.max(0) as u64,
            kind: "project_doc",
            root: None,
            server: None,
            uri: Some(d.id),
            mime_type: Some(d.mime_type),
            description: Some(d.title),
            session: None,
            chunk_count: Some(d.chunk_count),
            context: None,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use oort_project_docs::{Ingested, Upload, ingest};
    use oort_storage::SqliteSessionStore;
    use oort_storage::projects::{NewProject, ProjectStore};

    use super::*;

    #[tokio::test]
    async fn project_documents_are_doc_candidates() {
        let store = std::sync::Arc::new(SqliteSessionStore::in_memory().await.unwrap());
        let project = store
            .create_project(NewProject {
                name: "Core".into(),
                ..Default::default()
            })
            .await
            .unwrap();
        let upload = Upload {
            filename: "auth-spec.md".into(),
            bytes: b"# Auth\n\nTokens rotate.\n".to_vec(),
            note_title: None,
        };
        let Ingested::Started(_, task) = ingest(store.clone(), &project.id, upload).await.unwrap()
        else {
            panic!("a new document");
        };
        task.await.unwrap();

        let found = project_doc_entries(store.as_ref(), &project.id, "@doc:auth", 10).await;
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].path, "doc:auth-spec.md");
        assert_eq!(found[0].kind, "project_doc");
        assert!(found[0].chunk_count.is_some_and(|n| n > 0));
    }
}

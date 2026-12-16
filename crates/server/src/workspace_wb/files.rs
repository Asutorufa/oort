//! Workspace File Explorer & Lightweight Editor endpoints (#166):
//! lazy directory tree, ETag-guarded file read/write, CRUD, upload, and download.

use std::collections::BTreeMap;
use std::path::Path;
use std::time::UNIX_EPOCH;

use axum::body::Body;
use axum::extract::{Json, Path as AxumPath, Query, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde::{Deserialize, Serialize};

use super::worktrees::resolve_target_root;
use super::{
    ApiResult, AppState, GIT_TIMEOUT, MAX_EDITOR_BYTES, MAX_UPLOAD_BYTES, check_writable, etag_hex,
    git_for, rel_to_unix, resolve_local_existing, resolve_local_writable, validate_rel_path,
};
use crate::api::ApiError;
use crate::manager::SessionManager;
use crate::mentions::NamedLocalRoot;

const DEFAULT_IGNORED_DIRS: &[&str] = &[
    ".git",
    "node_modules",
    "target",
    "dist",
    "build",
    ".next",
    ".nuxt",
    "__pycache__",
    ".venv",
    ".cargo",
];

// ----- tree listing --------------------------------------------------------------------------

#[derive(Debug, Default, Deserialize)]
pub(super) struct TreeQuery {
    #[serde(default)]
    root: Option<String>,
    #[serde(default)]
    worktree: Option<String>,
    #[serde(default)]
    path: String,
    #[serde(default)]
    include_hidden: bool,
    #[serde(default = "default_true")]
    include_git: bool,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize)]
pub struct TreeEntry {
    pub name: String,
    pub path: String,
    pub is_dir: bool,
    pub size_bytes: u64,
    pub ignored: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub git_status: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct TreeResponse {
    pub root: String,
    pub path: String,
    pub read_only: bool,
    pub entries: Vec<TreeEntry>,
}

async fn git_status_overlay(root: &NamedLocalRoot) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    let Some(out) = git_for(
        root,
        &["status", "--porcelain=v1", "-uall"],
        None,
        GIT_TIMEOUT,
    )
    .await
    else {
        return map;
    };
    if !out.status.success() {
        return map;
    }
    for line in String::from_utf8_lossy(&out.stdout).lines() {
        if line.len() < 4 {
            continue;
        }
        let b = line.as_bytes();
        let x = b[0] as char;
        let y = b[1] as char;
        let raw_path = line[3..].trim();
        let path = raw_path
            .split(" -> ")
            .last()
            .unwrap_or(raw_path)
            .trim_matches('"')
            .to_string();
        let code = if x == '?' && y == '?' {
            "U".to_string()
        } else if y != ' ' {
            y.to_string()
        } else {
            x.to_string()
        };
        map.insert(path.clone(), code.clone());
        // Propagate badge to parent directories if not already set.
        let mut cur = Path::new(&path);
        while let Some(parent) = cur.parent() {
            let pstr = rel_to_unix(parent);
            if pstr.is_empty() {
                break;
            }
            map.entry(pstr).or_insert_with(|| "M".to_string());
            cur = parent;
        }
    }
    map
}

pub(super) async fn list_tree(
    State(mgr): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Query(q): Query<TreeQuery>,
) -> ApiResult<TreeResponse> {
    let local_roots = mgr.session_local_roots(&id).await?;
    let target =
        resolve_target_root(&local_roots, q.root.as_deref(), q.worktree.as_deref()).await?;
    let rel = validate_rel_path(&q.path, true)?;
    let rel_str = rel_to_unix(&rel);

    let git_map = if q.include_git {
        git_status_overlay(&target).await
    } else {
        BTreeMap::new()
    };

    let raw_entries: Vec<(String, bool, u64)> = match &target.ssh {
        Some(remote) => {
            let dir_arg = if rel_str.is_empty() { "." } else { &rel_str };
            remote
                .list_dir_entries(dir_arg, q.include_hidden)
                .await
                .map_err(|e| ApiError::BadRequest(e.to_string()))?
        }
        None => {
            let (_, dir) = resolve_local_existing(&target.path, &rel)?;
            if !dir.is_dir() {
                return Err(ApiError::BadRequest(
                    "target path is not a directory".into(),
                ));
            }
            let mut rd = tokio::fs::read_dir(&dir)
                .await
                .map_err(|e| ApiError::BadRequest(format!("read_dir: {e}")))?;
            let mut items = Vec::new();
            while let Some(entry) = rd
                .next_entry()
                .await
                .map_err(|e| ApiError::Internal(e.to_string()))?
            {
                let name = entry.file_name().to_string_lossy().into_owned();
                if !q.include_hidden && name.starts_with('.') {
                    continue;
                }
                let Ok(ft) = entry.file_type().await else {
                    continue;
                };
                if ft.is_symlink() {
                    continue;
                }
                let is_dir = ft.is_dir();
                if !is_dir && !ft.is_file() {
                    continue;
                }
                let size_bytes = if is_dir {
                    0
                } else {
                    entry.metadata().await.map(|m| m.len()).unwrap_or(0)
                };
                items.push((name, is_dir, size_bytes));
            }
            items
        }
    };

    let mut entries: Vec<TreeEntry> = raw_entries
        .into_iter()
        .map(|(name, is_dir, size_bytes)| {
            let entry_path = if rel_str.is_empty() {
                name.clone()
            } else {
                format!("{rel_str}/{name}")
            };
            let ignored = is_dir && DEFAULT_IGNORED_DIRS.contains(&name.as_str());
            let git_status = git_map.get(&entry_path).cloned();
            TreeEntry {
                name,
                path: entry_path,
                is_dir,
                size_bytes,
                ignored,
                git_status,
            }
        })
        .collect();

    entries.sort_by(|a, b| {
        b.is_dir
            .cmp(&a.is_dir)
            .then_with(|| a.ignored.cmp(&b.ignored))
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });

    Ok(Json(TreeResponse {
        root: target.alias.clone(),
        path: rel_str,
        read_only: target.read_only,
        entries,
    }))
}

// ----- read & write with optimistic concurrency (ETag) ---------------------------------------

#[derive(Debug, Deserialize)]
pub(super) struct FileQuery {
    #[serde(default)]
    root: Option<String>,
    #[serde(default)]
    worktree: Option<String>,
    path: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct WorkbenchFileResponse {
    pub root: String,
    pub path: String,
    pub content: String,
    pub etag: String,
    pub size_bytes: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mtime_ms: Option<u64>,
    pub is_binary: bool,
    pub truncated: bool,
    pub read_only: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub image_data_url: Option<String>,
}

fn image_mime_for(path: &str) -> Option<&'static str> {
    let ext = path.rsplit('.').next()?.to_ascii_lowercase();
    match ext.as_str() {
        "png" => Some("image/png"),
        "jpg" | "jpeg" => Some("image/jpeg"),
        "gif" => Some("image/gif"),
        "webp" => Some("image/webp"),
        "svg" => Some("image/svg+xml"),
        "ico" => Some("image/x-icon"),
        _ => None,
    }
}

fn is_probably_binary(bytes: &[u8]) -> bool {
    let sample = &bytes[..bytes.len().min(8192)];
    if sample.contains(&0) {
        return true;
    }
    std::str::from_utf8(sample).is_err() && std::str::from_utf8(bytes).is_err()
}

async fn read_raw_file(
    target: &NamedLocalRoot,
    rel: &Path,
) -> Result<(Vec<u8>, u64, Option<u64>), ApiError> {
    let rel_str = rel_to_unix(rel);
    match &target.ssh {
        Some(remote) => {
            let (size, bytes) = remote
                .read_bytes(&rel_str)
                .await
                .map_err(|e| ApiError::NotFound(e.to_string()))?;
            Ok((bytes, size, None))
        }
        None => {
            let (_, canon) = resolve_local_existing(&target.path, rel)?;
            let meta = tokio::fs::metadata(&canon)
                .await
                .map_err(|e| ApiError::BadRequest(e.to_string()))?;
            if !meta.is_file() {
                return Err(ApiError::BadRequest("target is not a regular file".into()));
            }
            let size = meta.len();
            let mtime_ms = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_millis() as u64);
            let bytes = tokio::fs::read(&canon)
                .await
                .map_err(|e| ApiError::BadRequest(e.to_string()))?;
            Ok((bytes, size, mtime_ms))
        }
    }
}

pub(super) async fn read_file(
    State(mgr): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Query(q): Query<FileQuery>,
) -> ApiResult<WorkbenchFileResponse> {
    // Read-only external stdlib / third-party library files explicitly authorized by an LSP server.
    if q.root.as_deref() == Some(super::definition::EXTERNAL_ROOT_ALIAS) {
        let _ = mgr.session_local_roots(&id).await?;
        let canon = Path::new(q.path.trim())
            .canonicalize()
            .map_err(|_| ApiError::NotFound("external file not found".into()))?;
        if !mgr.lsp_pool().is_authorized_external(&canon) {
            return Err(ApiError::Forbidden(
                "external file is not authorized by an active language server".into(),
            ));
        }
        let meta = tokio::fs::metadata(&canon)
            .await
            .map_err(|e| ApiError::BadRequest(e.to_string()))?;
        if !meta.is_file() {
            return Err(ApiError::BadRequest("path is not a file".into()));
        }
        let size_bytes = meta.len();
        let mtime_ms = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_millis() as u64);
        let bytes = tokio::fs::read(&canon)
            .await
            .map_err(|e| ApiError::BadRequest(e.to_string()))?;
        let etag = etag_hex(&bytes);
        let truncated = bytes.len() > MAX_EDITOR_BYTES || size_bytes > MAX_EDITOR_BYTES as u64;
        let slice = if bytes.len() > MAX_EDITOR_BYTES {
            &bytes[..MAX_EDITOR_BYTES]
        } else {
            &bytes
        };
        let content = String::from_utf8_lossy(slice).into_owned();
        return Ok(Json(WorkbenchFileResponse {
            root: super::definition::EXTERNAL_ROOT_ALIAS.to_string(),
            path: canon.to_string_lossy().into_owned(),
            content,
            etag,
            size_bytes,
            mtime_ms,
            is_binary: false,
            truncated,
            read_only: true,
            image_data_url: None,
        }));
    }

    let local_roots = mgr.session_local_roots(&id).await?;
    let target =
        resolve_target_root(&local_roots, q.root.as_deref(), q.worktree.as_deref()).await?;
    let rel = validate_rel_path(&q.path, false)?;
    let rel_str = rel_to_unix(&rel);
    let (bytes, size_bytes, mtime_ms) = read_raw_file(&target, &rel).await?;
    let etag = etag_hex(&bytes);

    let img_mime = image_mime_for(&rel_str);
    let is_binary = img_mime.is_some_and(|m| m != "image/svg+xml") || is_probably_binary(&bytes);
    let image_data_url = if let Some(mime) = img_mime
        && bytes.len() <= MAX_EDITOR_BYTES
    {
        Some(format!("data:{mime};base64,{}", STANDARD.encode(&bytes)))
    } else {
        None
    };

    if is_binary {
        return Ok(Json(WorkbenchFileResponse {
            root: target.alias.clone(),
            path: rel_str,
            content: String::new(),
            etag,
            size_bytes,
            mtime_ms,
            is_binary: true,
            truncated: false,
            read_only: target.read_only,
            image_data_url,
        }));
    }

    let truncated = bytes.len() > MAX_EDITOR_BYTES || size_bytes > MAX_EDITOR_BYTES as u64;
    let slice = if bytes.len() > MAX_EDITOR_BYTES {
        &bytes[..MAX_EDITOR_BYTES]
    } else {
        &bytes
    };
    let content = String::from_utf8_lossy(slice).into_owned();

    // Background pre-warm any plugin LSP matching this local file so initial indexing runs
    // before the user triggers their first go-to-definition.
    if target.ssh.is_none()
        && !truncated
        && let Ok((_, full_path)) = resolve_local_existing(&target.path, &rel)
    {
        super::definition::warm_up_lsp(
            std::sync::Arc::clone(&mgr),
            target.path.clone(),
            full_path,
            content.clone(),
        );
    }

    Ok(Json(WorkbenchFileResponse {
        root: target.alias.clone(),
        path: rel_str,
        content,
        etag,
        size_bytes,
        mtime_ms,
        is_binary: false,
        truncated,
        read_only: target.read_only || truncated,
        image_data_url,
    }))
}

#[derive(Debug, Deserialize)]
pub(super) struct WriteFileRequest {
    #[serde(default)]
    root: Option<String>,
    #[serde(default)]
    worktree: Option<String>,
    path: String,
    content: String,
    /// When present, the write fails with `409 Conflict` if the current file hash differs.
    #[serde(default)]
    expected_etag: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct WriteFileResponse {
    pub root: String,
    pub path: String,
    pub etag: String,
    pub size_bytes: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mtime_ms: Option<u64>,
}

pub(super) async fn write_file(
    State(mgr): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Json(req): Json<WriteFileRequest>,
) -> Response {
    match write_file_inner(&mgr, &id, req).await {
        Ok(res) => (StatusCode::OK, Json(res)).into_response(),
        Err(WriteOutcome::Conflict {
            current_etag,
            current_content,
            mtime_ms,
        }) => (
            StatusCode::CONFLICT,
            Json(serde_json::json!({
                "error": "file was modified externally; reload or compare before saving",
                "conflict": {
                    "current_etag": current_etag,
                    "current_content": current_content,
                    "mtime_ms": mtime_ms,
                }
            })),
        )
            .into_response(),
        Err(WriteOutcome::Api(err)) => err.into_response(),
    }
}

enum WriteOutcome {
    Conflict {
        current_etag: String,
        current_content: String,
        mtime_ms: Option<u64>,
    },
    Api(ApiError),
}

impl From<ApiError> for WriteOutcome {
    fn from(e: ApiError) -> Self {
        Self::Api(e)
    }
}

async fn write_file_inner(
    mgr: &SessionManager,
    id: &str,
    req: WriteFileRequest,
) -> Result<WriteFileResponse, WriteOutcome> {
    let local_roots = mgr.session_local_roots(id).await?;
    let target =
        resolve_target_root(&local_roots, req.root.as_deref(), req.worktree.as_deref()).await?;
    check_writable(&target)?;
    let rel = validate_rel_path(&req.path, false)?;
    let rel_str = rel_to_unix(&rel);
    if req.content.len() > MAX_EDITOR_BYTES {
        return Err(
            ApiError::BadRequest("file exceeds maximum editable size (2 MiB)".into()).into(),
        );
    }

    if let Some(expected) = req.expected_etag.as_deref().filter(|s| !s.is_empty())
        && let Ok((cur_bytes, _, mtime_ms)) = read_raw_file(&target, &rel).await
    {
        let current_etag = etag_hex(&cur_bytes);
        if current_etag != expected {
            return Err(WriteOutcome::Conflict {
                current_etag,
                current_content: String::from_utf8_lossy(&cur_bytes).into_owned(),
                mtime_ms,
            });
        }
    }

    let bytes = req.content.as_bytes();
    let new_etag = etag_hex(bytes);
    let mtime_ms = match &target.ssh {
        Some(remote) => {
            remote
                .write_bytes(&rel_str, bytes)
                .await
                .map_err(|e| ApiError::BadRequest(e.to_string()))?;
            None
        }
        None => {
            let (_, full) = resolve_local_writable(&target.path, &rel)?;
            if let Some(parent) = full.parent() {
                tokio::fs::create_dir_all(parent)
                    .await
                    .map_err(|e| ApiError::Internal(e.to_string()))?;
            }
            tokio::fs::write(&full, bytes)
                .await
                .map_err(|e| ApiError::Internal(e.to_string()))?;
            tokio::fs::metadata(&full)
                .await
                .ok()
                .and_then(|m| m.modified().ok())
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_millis() as u64)
        }
    };

    Ok(WriteFileResponse {
        root: target.alias.clone(),
        path: rel_str,
        etag: new_etag,
        size_bytes: bytes.len() as u64,
        mtime_ms,
    })
}

// ----- CRUD: create_file, mkdir, rename, delete ----------------------------------------------

#[derive(Debug, Deserialize)]
pub(super) struct CreateFileRequest {
    #[serde(default)]
    root: Option<String>,
    #[serde(default)]
    worktree: Option<String>,
    path: String,
    #[serde(default)]
    content: String,
}

pub(super) async fn create_file(
    State(mgr): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Json(req): Json<CreateFileRequest>,
) -> ApiResult<WriteFileResponse> {
    let local_roots = mgr.session_local_roots(&id).await?;
    let target =
        resolve_target_root(&local_roots, req.root.as_deref(), req.worktree.as_deref()).await?;
    check_writable(&target)?;
    let rel = validate_rel_path(&req.path, false)?;
    let rel_str = rel_to_unix(&rel);

    let bytes = req.content.as_bytes();
    let etag = etag_hex(bytes);
    match &target.ssh {
        Some(remote) => {
            if remote.read_bytes(&rel_str).await.is_ok() {
                return Err(ApiError::Conflict(format!("`{rel_str}` already exists")));
            }
            remote
                .write_bytes(&rel_str, bytes)
                .await
                .map_err(|e| ApiError::BadRequest(e.to_string()))?;
        }
        None => {
            let (_, full) = resolve_local_writable(&target.path, &rel)?;
            if full.exists() {
                return Err(ApiError::Conflict(format!("`{rel_str}` already exists")));
            }
            if let Some(parent) = full.parent() {
                tokio::fs::create_dir_all(parent)
                    .await
                    .map_err(|e| ApiError::Internal(e.to_string()))?;
            }
            tokio::fs::write(&full, bytes)
                .await
                .map_err(|e| ApiError::Internal(e.to_string()))?;
        }
    }

    Ok(Json(WriteFileResponse {
        root: target.alias.clone(),
        path: rel_str,
        etag,
        size_bytes: bytes.len() as u64,
        mtime_ms: None,
    }))
}

#[derive(Debug, Deserialize)]
pub(super) struct MkdirRequest {
    #[serde(default)]
    root: Option<String>,
    #[serde(default)]
    worktree: Option<String>,
    path: String,
}

#[derive(Debug, Serialize)]
pub struct OkPathResponse {
    pub ok: bool,
    pub path: String,
}

pub(super) async fn mkdir(
    State(mgr): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Json(req): Json<MkdirRequest>,
) -> ApiResult<OkPathResponse> {
    let local_roots = mgr.session_local_roots(&id).await?;
    let target =
        resolve_target_root(&local_roots, req.root.as_deref(), req.worktree.as_deref()).await?;
    check_writable(&target)?;
    let rel = validate_rel_path(&req.path, false)?;
    let rel_str = rel_to_unix(&rel);

    match &target.ssh {
        Some(remote) => {
            remote
                .mkdir(&rel_str)
                .await
                .map_err(|e| ApiError::BadRequest(e.to_string()))?;
        }
        None => {
            let (_, full) = resolve_local_writable(&target.path, &rel)?;
            tokio::fs::create_dir_all(&full)
                .await
                .map_err(|e| ApiError::Internal(e.to_string()))?;
        }
    }

    Ok(Json(OkPathResponse {
        ok: true,
        path: rel_str,
    }))
}

#[derive(Debug, Deserialize)]
pub(super) struct RenameRequest {
    #[serde(default)]
    root: Option<String>,
    #[serde(default)]
    worktree: Option<String>,
    from: String,
    to: String,
}

pub(super) async fn rename_entry(
    State(mgr): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Json(req): Json<RenameRequest>,
) -> ApiResult<OkPathResponse> {
    let local_roots = mgr.session_local_roots(&id).await?;
    let target =
        resolve_target_root(&local_roots, req.root.as_deref(), req.worktree.as_deref()).await?;
    check_writable(&target)?;
    let from_rel = validate_rel_path(&req.from, false)?;
    let to_rel = validate_rel_path(&req.to, false)?;
    let from_str = rel_to_unix(&from_rel);
    let to_str = rel_to_unix(&to_rel);

    match &target.ssh {
        Some(remote) => {
            remote
                .rename_entry(&from_str, &to_str)
                .await
                .map_err(|e| ApiError::BadRequest(e.to_string()))?;
        }
        None => {
            let (canon_root, src) = resolve_local_existing(&target.path, &from_rel)?;
            if src == canon_root {
                return Err(ApiError::Forbidden("cannot rename workspace root".into()));
            }
            let (_, dst) = resolve_local_writable(&target.path, &to_rel)?;
            if let Some(parent) = dst.parent() {
                tokio::fs::create_dir_all(parent)
                    .await
                    .map_err(|e| ApiError::Internal(e.to_string()))?;
            }
            tokio::fs::rename(&src, &dst)
                .await
                .map_err(|e| ApiError::Internal(e.to_string()))?;
        }
    }

    Ok(Json(OkPathResponse {
        ok: true,
        path: to_str,
    }))
}

pub(super) async fn copy_entry(
    State(mgr): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Json(req): Json<RenameRequest>,
) -> ApiResult<OkPathResponse> {
    let local_roots = mgr.session_local_roots(&id).await?;
    let target =
        resolve_target_root(&local_roots, req.root.as_deref(), req.worktree.as_deref()).await?;
    check_writable(&target)?;
    let from_rel = validate_rel_path(&req.from, false)?;
    let to_rel = validate_rel_path(&req.to, false)?;
    let to_str = rel_to_unix(&to_rel);

    if target.ssh.is_some() {
        return Err(ApiError::BadRequest(
            "copying entries is not supported on remote SSH workspaces yet".into(),
        ));
    }

    let (canon_root, src) = resolve_local_existing(&target.path, &from_rel)?;
    if src == canon_root {
        return Err(ApiError::Forbidden("cannot copy workspace root".into()));
    }
    let (_, dst) = resolve_local_writable(&target.path, &to_rel)?;
    if dst.exists() {
        return Err(ApiError::BadRequest(format!(
            "destination `{to_str}` already exists"
        )));
    }
    if src.is_dir() && dst.starts_with(&src) {
        return Err(ApiError::BadRequest(
            "cannot copy a directory into itself".into(),
        ));
    }

    tokio::task::spawn_blocking(move || copy_path_recursive(&src, &dst))
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?
        .map_err(|e| ApiError::Internal(e.to_string()))?;

    Ok(Json(OkPathResponse {
        ok: true,
        path: to_str,
    }))
}

fn copy_path_recursive(src: &Path, dst: &Path) -> std::io::Result<()> {
    let meta = std::fs::symlink_metadata(src)?;
    if meta.file_type().is_symlink() {
        return Ok(());
    }
    if meta.is_file() {
        if let Some(parent) = dst.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::copy(src, dst)?;
        return Ok(());
    }
    if meta.is_dir() {
        std::fs::create_dir_all(dst)?;
        for entry in std::fs::read_dir(src)? {
            let entry = entry?;
            let child_src = entry.path();
            let child_dst = dst.join(entry.file_name());
            copy_path_recursive(&child_src, &child_dst)?;
        }
    }
    Ok(())
}

#[derive(Debug, Deserialize)]
pub(super) struct DeleteQuery {
    #[serde(default)]
    root: Option<String>,
    #[serde(default)]
    worktree: Option<String>,
    path: String,
    #[serde(default)]
    recursive: bool,
}

pub(super) async fn delete_entry(
    State(mgr): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Query(q): Query<DeleteQuery>,
) -> ApiResult<OkPathResponse> {
    let local_roots = mgr.session_local_roots(&id).await?;
    let target =
        resolve_target_root(&local_roots, q.root.as_deref(), q.worktree.as_deref()).await?;
    check_writable(&target)?;
    let rel = validate_rel_path(&q.path, false)?;
    let rel_str = rel_to_unix(&rel);

    match &target.ssh {
        Some(remote) => {
            remote
                .delete_entry(&rel_str, q.recursive)
                .await
                .map_err(|e| ApiError::BadRequest(e.to_string()))?;
        }
        None => {
            let (canon_root, full) = resolve_local_existing(&target.path, &rel)?;
            if full == canon_root {
                return Err(ApiError::Forbidden("cannot delete workspace root".into()));
            }
            if full.is_dir() {
                if q.recursive {
                    tokio::fs::remove_dir_all(&full)
                        .await
                        .map_err(|e| ApiError::Internal(e.to_string()))?;
                } else {
                    tokio::fs::remove_dir(&full)
                        .await
                        .map_err(|e| ApiError::BadRequest(e.to_string()))?;
                }
            } else {
                tokio::fs::remove_file(&full)
                    .await
                    .map_err(|e| ApiError::Internal(e.to_string()))?;
            }
        }
    }

    Ok(Json(OkPathResponse {
        ok: true,
        path: rel_str,
    }))
}

// ----- download & upload (for SSH / remote workflows) ----------------------------------------

pub(super) async fn download_file(
    State(mgr): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Query(q): Query<FileQuery>,
) -> Result<Response, ApiError> {
    let local_roots = mgr.session_local_roots(&id).await?;
    let target =
        resolve_target_root(&local_roots, q.root.as_deref(), q.worktree.as_deref()).await?;
    let rel = validate_rel_path(&q.path, false)?;
    let (bytes, _, _) = read_raw_file(&target, &rel).await?;
    let filename = rel
        .file_name()
        .map(|n| n.to_string_lossy().replace('"', "_"))
        .unwrap_or_else(|| "download".to_string());
    let disp = format!("attachment; filename=\"{filename}\"");
    let mut res = Response::new(Body::from(bytes));
    res.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/octet-stream"),
    );
    if let Ok(v) = HeaderValue::from_str(&disp) {
        res.headers_mut().insert(header::CONTENT_DISPOSITION, v);
    }
    Ok(res)
}

#[derive(Debug, Deserialize)]
pub(super) struct UploadFileRequest {
    #[serde(default)]
    root: Option<String>,
    #[serde(default)]
    worktree: Option<String>,
    path: String,
    content_base64: String,
}

pub(super) async fn upload_file(
    State(mgr): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Json(req): Json<UploadFileRequest>,
) -> ApiResult<WriteFileResponse> {
    let local_roots = mgr.session_local_roots(&id).await?;
    let target =
        resolve_target_root(&local_roots, req.root.as_deref(), req.worktree.as_deref()).await?;
    check_writable(&target)?;
    let rel = validate_rel_path(&req.path, false)?;
    let rel_str = rel_to_unix(&rel);
    let bytes = STANDARD
        .decode(req.content_base64.trim())
        .map_err(|e| ApiError::BadRequest(format!("invalid base64 payload: {e}")))?;
    if bytes.len() > MAX_UPLOAD_BYTES {
        return Err(ApiError::BadRequest(
            "uploaded file exceeds 10 MiB limit".into(),
        ));
    }
    let etag = etag_hex(&bytes);
    match &target.ssh {
        Some(remote) => {
            remote
                .write_bytes(&rel_str, &bytes)
                .await
                .map_err(|e| ApiError::BadRequest(e.to_string()))?;
        }
        None => {
            let (_, full) = resolve_local_writable(&target.path, &rel)?;
            if let Some(parent) = full.parent() {
                tokio::fs::create_dir_all(parent)
                    .await
                    .map_err(|e| ApiError::Internal(e.to_string()))?;
            }
            tokio::fs::write(&full, &bytes)
                .await
                .map_err(|e| ApiError::Internal(e.to_string()))?;
        }
    }

    Ok(Json(WriteFileResponse {
        root: target.alias.clone(),
        path: rel_str,
        etag,
        size_bytes: bytes.len() as u64,
        mtime_ms: None,
    }))
}

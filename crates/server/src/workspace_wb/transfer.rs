//! Streaming download & upload of whole files for the workspace file explorer (#247).
//!
//! Neither direction buffers the file in memory: downloads stream from disk (or `cat` over the
//! shared ssh connection) with a `Content-Length`, and uploads take the raw request body
//! (`application/octet-stream`, target in the query string) and pipe it into a temp file that
//! is renamed over the destination only once every declared byte arrived.

use std::io;
use std::path::Path;
use std::pin::Pin;
use std::task::{Context, Poll};
use std::time::UNIX_EPOCH;

use axum::body::Body;
use axum::extract::{Json, Path as AxumPath, Query, State};
use axum::http::{HeaderMap, HeaderValue, header};
use axum::response::Response;
use futures_util::TryStreamExt;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use tokio::io::{AsyncRead, AsyncReadExt, ReadBuf};
use tokio_util::io::{ReaderStream, StreamReader};

use super::files::WriteFileResponse;
use super::worktrees::resolve_target_root;
use super::{
    ApiResult, AppState, check_writable, rel_to_unix, resolve_local_existing,
    resolve_local_writable, validate_rel_path,
};
use crate::api::ApiError;

#[derive(Debug, Deserialize)]
pub(super) struct TransferQuery {
    #[serde(default)]
    root: Option<String>,
    #[serde(default)]
    worktree: Option<String>,
    path: String,
}

// ----- download ------------------------------------------------------------------------------

pub(super) async fn download_file(
    State(mgr): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Query(q): Query<TransferQuery>,
) -> Result<Response, ApiError> {
    let local_roots = mgr.session_local_roots(&id).await?;
    let target =
        resolve_target_root(&local_roots, q.root.as_deref(), q.worktree.as_deref()).await?;
    let rel = validate_rel_path(&q.path, false)?;
    let (size, body) = match &target.ssh {
        Some(remote) => {
            let dl = remote
                .open_download(&rel_to_unix(&rel))
                .await
                .map_err(|e| ApiError::NotFound(e.to_string()))?;
            (dl.size, Body::from_stream(ReaderStream::new(dl)))
        }
        None => {
            let (_, canon) = resolve_local_existing(&target.path, &rel)?;
            let file = tokio::fs::File::open(&canon)
                .await
                .map_err(|e| ApiError::BadRequest(e.to_string()))?;
            let meta = file
                .metadata()
                .await
                .map_err(|e| ApiError::BadRequest(e.to_string()))?;
            if !meta.is_file() {
                return Err(ApiError::BadRequest("target is not a regular file".into()));
            }
            (meta.len(), Body::from_stream(ReaderStream::new(file)))
        }
    };
    let filename = rel
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "download".to_string());
    let mut res = Response::new(body);
    let headers = res.headers_mut();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/octet-stream"),
    );
    headers.insert(header::CONTENT_LENGTH, HeaderValue::from(size));
    if let Ok(v) = HeaderValue::from_str(&content_disposition(&filename)) {
        headers.insert(header::CONTENT_DISPOSITION, v);
    }
    Ok(res)
}

/// `attachment` with an ASCII fallback name and the exact UTF-8 name (RFC 6266 / 5987).
pub(super) fn content_disposition(name: &str) -> String {
    let fallback: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_graphic() && c != '"' && c != '\\' || c == ' ' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let mut encoded = String::with_capacity(name.len());
    for b in name.bytes() {
        if b.is_ascii_alphanumeric() || b"!#$&+-.^_`|~".contains(&b) {
            encoded.push(b as char);
        } else {
            encoded.push_str(&format!("%{b:02X}"));
        }
    }
    format!("attachment; filename=\"{fallback}\"; filename*=UTF-8''{encoded}")
}

// ----- upload --------------------------------------------------------------------------------

pub(super) async fn upload_file(
    State(mgr): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Query(q): Query<TransferQuery>,
    headers: HeaderMap,
    body: Body,
) -> ApiResult<WriteFileResponse> {
    let local_roots = mgr.session_local_roots(&id).await?;
    let target =
        resolve_target_root(&local_roots, q.root.as_deref(), q.worktree.as_deref()).await?;
    check_writable(&target)?;
    let rel = validate_rel_path(&q.path, false)?;
    let rel_str = rel_to_unix(&rel);
    let size = declared_length(&headers)?;
    let limit = mgr.registry().workspace_upload_max_bytes;
    if size > limit {
        return Err(ApiError::BadRequest(format!(
            "uploaded file ({size} bytes) exceeds the {limit}-byte limit (--workspace-upload-max-bytes)"
        )));
    }

    let stream = body.into_data_stream().map_err(io::Error::other);
    let mut src = HashingReader::new(StreamReader::new(stream).take(size));
    let mtime_ms = match &target.ssh {
        Some(remote) => {
            remote
                .upload_stream(&rel_str, size, &mut src, true)
                .await
                .map_err(|e| ApiError::BadRequest(e.to_string()))?;
            None
        }
        None => {
            let (_, full) = resolve_local_writable(&target.path, &rel)?;
            write_local_atomic(&full, size, &mut src).await?
        }
    };

    super::lsp_target::files_changed(&mgr, &target).await;
    Ok(Json(WriteFileResponse {
        root: target.alias.clone(),
        path: rel_str,
        etag: src.hex_digest(),
        size_bytes: size,
        mtime_ms,
    }))
}

/// The upload's byte size from `Content-Length` (required: it bounds the stream and lets an
/// interrupted transfer be told apart from a complete one).
fn declared_length(headers: &HeaderMap) -> Result<u64, ApiError> {
    headers
        .get(header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.trim().parse::<u64>().ok())
        .ok_or_else(|| {
            ApiError::BadRequest("upload requires a Content-Length header (raw file body)".into())
        })
}

/// Streams `src` over `full` atomically; returns the new modification time.
async fn write_local_atomic<R: AsyncRead + Unpin>(
    full: &Path,
    size: u64,
    src: &mut R,
) -> Result<Option<u64>, ApiError> {
    oort_tools::write_local_atomic(full, size, src, true)
        .await
        .map_err(|e| match e.kind() {
            io::ErrorKind::IsADirectory
            | io::ErrorKind::InvalidInput
            | io::ErrorKind::UnexpectedEof => ApiError::BadRequest(e.to_string()),
            _ => ApiError::Internal(e.to_string()),
        })?;
    Ok(tokio::fs::metadata(full)
        .await
        .ok()
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as u64))
}

/// Computes the SHA-256 ETag of everything read through it.
struct HashingReader<R> {
    inner: R,
    hasher: Sha256,
}

impl<R> HashingReader<R> {
    fn new(inner: R) -> Self {
        Self {
            inner,
            hasher: Sha256::new(),
        }
    }

    fn hex_digest(&self) -> String {
        use std::fmt::Write;
        let mut out = String::with_capacity(64);
        for b in self.hasher.clone().finalize() {
            let _ = write!(&mut out, "{b:02x}");
        }
        out
    }
}

impl<R: AsyncRead + Unpin> AsyncRead for HashingReader<R> {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        let before = buf.filled().len();
        let res = Pin::new(&mut this.inner).poll_read(cx, buf);
        if let Poll::Ready(Ok(())) = &res {
            this.hasher.update(&buf.filled()[before..]);
        }
        res
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn content_disposition_escapes_names() {
        assert_eq!(
            content_disposition("a b.txt"),
            "attachment; filename=\"a b.txt\"; filename*=UTF-8''a%20b.txt"
        );
        assert_eq!(
            content_disposition("報告\".pdf"),
            "attachment; filename=\"___.pdf\"; filename*=UTF-8''%E5%A0%B1%E5%91%8A%22.pdf"
        );
    }

    #[tokio::test]
    async fn local_upload_is_atomic_and_cleans_up() {
        let dir = std::env::temp_dir().join(format!("oort-upload-{}", uuid::Uuid::now_v7()));
        let dest = dir.join("sub/out.bin");
        let data = vec![7u8; 5 * 1024 * 1024];

        let mut src = HashingReader::new(&data[..]);
        let mtime = write_local_atomic(&dest, data.len() as u64, &mut src)
            .await
            .unwrap();
        assert!(mtime.is_some());
        assert_eq!(std::fs::read(&dest).unwrap(), data);
        assert_eq!(src.hex_digest(), super::super::etag_hex(&data));

        // A short body (interrupted upload) leaves the old file and no temp file behind.
        let err = write_local_atomic(&dest, 10, &mut &b"abc"[..])
            .await
            .unwrap_err();
        assert!(err.to_string().contains("incomplete"), "{err}");
        assert_eq!(std::fs::read(&dest).unwrap(), data);
        let names: Vec<_> = std::fs::read_dir(dest.parent().unwrap())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(names, [std::ffi::OsString::from("out.bin")]);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

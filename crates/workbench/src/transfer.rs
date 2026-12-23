//! Streaming download & upload of whole files for the workspace file explorer (#247).
//!
//! Neither direction buffers the file in memory: downloads stream from disk (or `cat` over the
//! shared ssh connection) with a `Content-Length`, and uploads take the raw request body
//! (`application/octet-stream`, target in the query string) and pipe it into a temp file that
//! is renamed over the destination only once every declared byte arrived.

use std::io;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::task::{Context, Poll};
use std::time::UNIX_EPOCH;

use serde::Deserialize;
use sha2::{Digest, Sha256};
use tokio::io::{AsyncRead, AsyncReadExt, ReadBuf};

use super::files::WriteFileResponse;
use super::worktrees::resolve_target_root;
use super::{
    NamedLocalRoot, Workbench, WorkbenchError, check_writable, rel_to_unix, resolve_local_existing,
    resolve_local_writable, validate_rel_path,
};

#[derive(Debug, Deserialize)]
pub struct TransferQuery {
    #[serde(default)]
    root: Option<String>,
    #[serde(default)]
    worktree: Option<String>,
    path: String,
}

// ----- download ------------------------------------------------------------------------------

/// A file on its way out.
pub struct Download {
    pub size: u64,
    pub filename: String,
    pub reader: Pin<Box<dyn AsyncRead + Send>>,
}

pub async fn download(ws: &Workbench, q: TransferQuery) -> Result<Download, WorkbenchError> {
    let target = resolve_target_root(&ws.roots, q.root.as_deref(), q.worktree.as_deref()).await?;
    let rel = validate_rel_path(&q.path, false)?;
    let (size, reader): (u64, Pin<Box<dyn AsyncRead + Send>>) = match &target.ssh {
        Some(remote) => {
            let dl = remote
                .open_download(&rel_to_unix(&rel))
                .await
                .map_err(|e| WorkbenchError::NotFound(e.to_string()))?;
            (dl.size, Box::pin(dl))
        }
        None => {
            let (_, canon) = resolve_local_existing(&target.path, &rel)?;
            let file = tokio::fs::File::open(&canon)
                .await
                .map_err(|e| WorkbenchError::BadRequest(e.to_string()))?;
            let meta = file
                .metadata()
                .await
                .map_err(|e| WorkbenchError::BadRequest(e.to_string()))?;
            if !meta.is_file() {
                return Err(WorkbenchError::BadRequest(
                    "target is not a regular file".into(),
                ));
            }
            (meta.len(), Box::pin(file))
        }
    };
    let filename = rel
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "download".to_string());
    Ok(Download {
        size,
        filename,
        reader,
    })
}

// ----- upload --------------------------------------------------------------------------------

/// Where an upload goes, checked to be writable.
pub struct UploadTarget {
    root: NamedLocalRoot,
    rel: PathBuf,
}

pub async fn upload_target(
    ws: &Workbench,
    q: TransferQuery,
) -> Result<UploadTarget, WorkbenchError> {
    let root = resolve_target_root(&ws.roots, q.root.as_deref(), q.worktree.as_deref()).await?;
    check_writable(&root)?;
    let rel = validate_rel_path(&q.path, false)?;
    Ok(UploadTarget { root, rel })
}

impl UploadTarget {
    /// Streams `size` bytes of `src` into the file.
    pub async fn write<R: AsyncRead + Unpin + Send>(
        self,
        ws: &Workbench,
        size: u64,
        src: R,
    ) -> Result<WriteFileResponse, WorkbenchError> {
        let Self { root: target, rel } = self;
        let rel_str = rel_to_unix(&rel);
        let mut src = HashingReader::new(src.take(size));
        let mtime_ms = match &target.ssh {
            Some(remote) => {
                remote
                    .upload_stream(&rel_str, size, &mut src, true)
                    .await
                    .map_err(|e| WorkbenchError::BadRequest(e.to_string()))?;
                None
            }
            None => {
                let (_, full) = resolve_local_writable(&target.path, &rel)?;
                write_local_atomic(&full, size, &mut src).await?
            }
        };

        ws.files_changed(&target).await;
        Ok(WriteFileResponse {
            root: target.alias.clone(),
            path: rel_str,
            etag: src.hex_digest(),
            size_bytes: size,
            mtime_ms,
        })
    }
}

/// Streams `src` over `full` atomically; returns the new modification time.
async fn write_local_atomic<R: AsyncRead + Unpin>(
    full: &Path,
    size: u64,
    src: &mut R,
) -> Result<Option<u64>, WorkbenchError> {
    oort_tools::write_local_atomic(full, size, src, true)
        .await
        .map_err(|e| match e.kind() {
            io::ErrorKind::IsADirectory
            | io::ErrorKind::InvalidInput
            | io::ErrorKind::UnexpectedEof => WorkbenchError::BadRequest(e.to_string()),
            _ => WorkbenchError::Internal(e.to_string()),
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

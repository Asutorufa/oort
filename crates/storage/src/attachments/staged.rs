//! Uploads received into a temporary file of the attachment directory, so that a large one is
//! never held in memory. The file is removed again unless it is committed.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use oort_agent::StoreError;
use sha2::{Digest, Sha256};
use tokio::io::{AsyncWriteExt, BufWriter};

use super::{detect, hex};
use crate::backend;

const PREFIX: &str = "upload-";
const SUFFIX: &str = ".part";

/// Removes the file when dropped (a committed one has been renamed away).
#[derive(Debug)]
struct TempFile(PathBuf);

impl Drop for TempFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// An upload being received.
#[derive(Debug)]
pub struct StagedUpload {
    file: BufWriter<tokio::fs::File>,
    tmp: TempFile,
    hasher: Sha256,
    size: u64,
}

/// A completely received upload and what its content tells.
#[derive(Debug)]
pub struct StagedFile {
    tmp: TempFile,
    pub sha256: String,
    pub size_bytes: u64,
    pub filename: Option<String>,
    pub mime_type: String,
    pub(super) extension: String,
    pub(super) width: Option<u32>,
    pub(super) height: Option<u32>,
}

impl StagedUpload {
    pub(super) async fn create(dir: &Path) -> std::io::Result<Self> {
        tokio::fs::create_dir_all(dir).await?;
        let path = dir.join(format!("{PREFIX}{}{SUFFIX}", uuid::Uuid::now_v7()));
        let file = tokio::fs::File::create_new(&path).await?;
        Ok(Self {
            file: BufWriter::with_capacity(256 * 1024, file),
            tmp: TempFile(path),
            hasher: Sha256::new(),
            size: 0,
        })
    }

    /// Bytes received so far.
    pub fn size(&self) -> u64 {
        self.size
    }

    pub async fn write(&mut self, chunk: &[u8]) -> Result<(), StoreError> {
        self.file.write_all(chunk).await.map_err(backend)?;
        self.hasher.update(chunk);
        self.size += chunk.len() as u64;
        Ok(())
    }

    /// Ends the upload and determines its type.
    pub async fn finish(mut self, filename: Option<String>) -> Result<StagedFile, StoreError> {
        self.file.flush().await.map_err(backend)?;
        drop(self.file);
        let tmp = self.tmp;
        let (sha256, size_bytes) = (hex(self.hasher.finalize()), self.size);
        tokio::task::spawn_blocking(move || {
            let mut file = std::fs::File::open(&tmp.0)?;
            let (mime_type, extension) = detect::detect_upload(&mut file, filename.as_deref())?;
            let dimensions = mime_type
                .starts_with("image/")
                .then(|| imagesize::size(&tmp.0).ok())
                .flatten();
            Ok(StagedFile {
                tmp,
                sha256,
                size_bytes,
                filename,
                mime_type,
                extension,
                width: dimensions.and_then(|d| u32::try_from(d.width).ok()),
                height: dimensions.and_then(|d| u32::try_from(d.height).ok()),
            })
        })
        .await
        .map_err(backend)?
        .map_err(|e: std::io::Error| backend(e))
    }
}

impl StagedFile {
    pub(super) fn path(&self) -> &Path {
        &self.tmp.0
    }
}

/// Removes temporary files a stopped server left behind.
pub(super) async fn remove_abandoned(dir: &Path, max_age_ms: i64) {
    let Ok(mut entries) = tokio::fs::read_dir(dir).await else {
        return;
    };
    let max_age = Duration::from_millis(max_age_ms.max(0).unsigned_abs());
    while let Ok(Some(entry)) = entries.next_entry().await {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if !name.starts_with(PREFIX) || !name.ends_with(SUFFIX) {
            continue;
        }
        let old = entry.metadata().await.is_ok_and(|m| {
            m.modified()
                .is_ok_and(|t| SystemTime::now().duration_since(t).unwrap_or_default() >= max_age)
        });
        if old && let Err(e) = tokio::fs::remove_file(entry.path()).await {
            tracing::warn!(file = %name, error = %e, "abandoned upload not removed");
        }
    }
}

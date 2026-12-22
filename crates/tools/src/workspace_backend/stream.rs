//! Atomic, streamed writes of whole files on the local disk (#247, #270).

use std::io;
use std::path::{Path, PathBuf};

use tokio::io::{AsyncRead, AsyncWriteExt};

/// Removes the temp file unless the write was committed (also on cancellation).
struct TempGuard(Option<PathBuf>);

impl Drop for TempGuard {
    fn drop(&mut self) {
        if let Some(p) = self.0.take() {
            let _ = std::fs::remove_file(p);
        }
    }
}

/// Streams `src` into a temp file beside `full`, then renames it to `full` once exactly `size`
/// bytes were written (keeping an existing file's permissions). Without `overwrite` an existing
/// file is an [`io::ErrorKind::AlreadyExists`] error; a source that fails or ends early is
/// [`io::ErrorKind::UnexpectedEof`].
pub async fn write_local_atomic<R: AsyncRead + Unpin + ?Sized>(
    full: &Path,
    size: u64,
    src: &mut R,
    overwrite: bool,
) -> io::Result<()> {
    let check = || {
        if full.is_dir() {
            return Err(io::Error::new(
                io::ErrorKind::IsADirectory,
                "target is a directory",
            ));
        }
        if !overwrite && full.symlink_metadata().is_ok() {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "the file already exists",
            ));
        }
        Ok(())
    };
    check()?;
    let (Some(parent), Some(name)) = (full.parent(), full.file_name()) else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid file path",
        ));
    };
    tokio::fs::create_dir_all(parent).await?;
    let tmp = parent.join(format!(
        ".{}.oort-upload-{}",
        name.to_string_lossy(),
        uuid::Uuid::now_v7().simple()
    ));
    let mut guard = TempGuard(Some(tmp.clone()));
    let mut file = tokio::fs::File::create_new(&tmp).await?;
    let eof = |m: String| io::Error::new(io::ErrorKind::UnexpectedEof, m);
    let written = tokio::io::copy(src, &mut file)
        .await
        .map_err(|e| eof(format!("upload interrupted: {e}")))?;
    if written != size {
        return Err(eof(format!(
            "upload incomplete ({written} of {size} bytes)"
        )));
    }
    file.flush().await?;
    drop(file);
    if let Ok(meta) = tokio::fs::metadata(full).await {
        let _ = tokio::fs::set_permissions(&tmp, meta.permissions()).await;
    }
    // It may have appeared while the bytes were copied.
    check()?;
    tokio::fs::rename(&tmp, full).await?;
    guard.0 = None;
    Ok(())
}

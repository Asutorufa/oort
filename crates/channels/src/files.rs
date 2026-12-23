//! Files between channels and Oort (#282).
//!
//! A channel process and Oort hand each other files through a folder of the channel's own, the
//! `staging_dir` of its `init`, named by path; small ones may come inline as base64. Whatever is
//! in the folder is short-lived: received files are deleted once they were taken in, and what
//! Oort put there goes with its [`Staged`].

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};

/// Most a file sent inline (`data`) may hold.
pub const MAX_INLINE_BYTES: usize = 1024 * 1024;
/// Files left in a staging folder go after this long.
const STALE: Duration = Duration::from_secs(3600);

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MediaKind {
    Image,
    #[default]
    File,
    Audio,
    /// Recorded speech.
    Voice,
    Video,
}

/// A file of a message, either way. Exactly one of `path` (in the channel's `staging_dir`) and
/// `data` (base64, small files) carries it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ChannelAttachment {
    pub kind: MediaKind,
    #[serde(default)]
    pub mime: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filename: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caption: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_secs: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<String>,
}

/// An empty staging folder, for a channel process about to start.
pub fn reset_staging(dir: &Path) -> std::io::Result<()> {
    remove_staging(dir);
    std::fs::create_dir_all(dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

pub fn remove_staging(dir: &Path) {
    if let Err(e) = std::fs::remove_dir_all(dir)
        && e.kind() != std::io::ErrorKind::NotFound
    {
        tracing::warn!(dir = %dir.display(), error = %e, "channel files not removed");
    }
}

/// Removes what nobody took (a process that died half-way).
pub fn sweep(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for e in entries.flatten() {
        let old = e
            .metadata()
            .and_then(|m| m.modified())
            .is_ok_and(|t| t.elapsed().is_ok_and(|age| age > STALE));
        if !old {
            continue;
        }
        let _ = match e.file_type() {
            Ok(t) if t.is_dir() => std::fs::remove_dir_all(e.path()),
            _ => std::fs::remove_file(e.path()),
        };
    }
}

/// The real path of a file a channel named: a regular file inside its staging folder, with
/// every link followed.
pub fn confined(staging: &Path, path: &str) -> Result<PathBuf, String> {
    let root = staging
        .canonicalize()
        .map_err(|_| "the channel has no staging folder".to_string())?;
    let real = root
        .join(path)
        .canonicalize()
        .map_err(|_| "no such file in the staging folder".to_string())?;
    if !real.starts_with(&root) {
        return Err("the path is outside the channel's staging folder".into());
    }
    if !real.is_file() {
        return Err("not a regular file".into());
    }
    Ok(real)
}

/// Deletes received files once they were taken in, or refused.
pub struct Received(pub Vec<PathBuf>);

impl Drop for Received {
    fn drop(&mut self) {
        for p in &self.0 {
            let _ = std::fs::remove_file(p);
        }
    }
}

/// Deletes the files of a message that is not taken in.
pub fn discard(staging: Option<&Path>, files: &[ChannelAttachment]) {
    let Some(staging) = staging else { return };
    drop(Received(
        files
            .iter()
            .filter_map(|a| confined(staging, a.path.as_deref()?).ok())
            .collect(),
    ));
}

/// Files Oort put into a staging folder; removed when dropped.
#[derive(Debug)]
pub struct Staged(PathBuf);

impl Drop for Staged {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

impl Staged {
    pub async fn create(staging: &Path) -> std::io::Result<Self> {
        let dir = staging.join(format!("out-{}", crate::new_id()));
        tokio::fs::create_dir_all(&dir).await?;
        Ok(Self(dir))
    }

    pub fn dir(&self) -> &Path {
        &self.0
    }
}

/// Recorded speech as a channel sends it.
pub async fn hand_over_speech(
    staging: &Path,
    bytes: &[u8],
) -> std::io::Result<(ChannelAttachment, Staged)> {
    let dir = Staged::create(staging).await?;
    let path = dir.0.join("voice.mp3");
    tokio::fs::write(&path, bytes).await?;
    let a = ChannelAttachment {
        kind: MediaKind::Voice,
        mime: "audio/mpeg".into(),
        filename: Some("voice.mp3".into()),
        size: Some(bytes.len() as u64),
        path: Some(path.to_string_lossy().into_owned()),
        ..Default::default()
    };
    Ok((a, dir))
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Dir(PathBuf);
    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn dir() -> Dir {
        let d = std::env::temp_dir().join(format!("oort-files-{}", crate::new_id()));
        std::fs::create_dir_all(d.join("staging")).unwrap();
        Dir(d)
    }

    #[cfg(unix)]
    #[test]
    fn only_files_inside_the_staging_folder_are_read() {
        let d = dir();
        let staging = d.0.join("staging");
        std::fs::write(staging.join("ok.txt"), "x").unwrap();
        std::fs::write(d.0.join("secret"), "x").unwrap();
        std::os::unix::fs::symlink(d.0.join("secret"), staging.join("link")).unwrap();
        std::fs::create_dir(staging.join("sub")).unwrap();
        let ok = confined(&staging, "ok.txt").unwrap();
        assert_eq!(confined(&staging, ok.to_str().unwrap()).unwrap(), ok);
        let secret = d.0.join("secret");
        for bad in ["../secret", "link", secret.to_str().unwrap()] {
            let e = confined(&staging, bad).unwrap_err();
            assert!(e.contains("outside"), "{bad}: {e}");
        }
        assert!(confined(&staging, "sub").unwrap_err().contains("regular"));
        assert!(confined(&staging, "gone").unwrap_err().contains("no such"));
    }
}

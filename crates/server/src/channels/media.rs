//! Files between channels and the attachment store (#282): what a channel received is copied into
//! the store, what a session delivers into the channel's staging folder ([`oort_channels::files`]).

use std::path::{Path, PathBuf};

use base64::Engine;
use oort_channels::files::{
    ChannelAttachment, MAX_INLINE_BYTES, MediaKind, Received, Staged, confined, sweep,
};
use oort_storage::attachments::{Attachment, AttachmentStore};
use tokio::io::AsyncReadExt;

use crate::attachments::{MAX_PER_MESSAGE, clean_filename, is_model_image, store_reader};
use crate::manager::SessionManager;

/// The staging folder of a channel.
pub fn staging_dir(m: &SessionManager, channel: &str) -> PathBuf {
    let root = m.registry().attachments.channel_staging_dir();
    // The process may run in another folder.
    let root = std::path::absolute(&root).unwrap_or(root);
    root.join(channel)
}

/// A received recording, for the transcription.
#[derive(Debug, Clone)]
pub struct Clip {
    pub attachment: Attachment,
    pub duration_secs: Option<f64>,
}

/// What became of the files of a received message.
#[derive(Debug, Default)]
pub struct Absorbed {
    pub ids: Vec<String>,
    pub clips: Vec<Clip>,
    /// Captions, in order.
    pub captions: Vec<String>,
    /// Why files were left out, for the sender.
    pub refused: Vec<String>,
}

/// Copies the files of a received message into the attachment store.
pub async fn absorb(
    m: &SessionManager,
    staging: Option<&Path>,
    files: Vec<ChannelAttachment>,
) -> Absorbed {
    let mut out = Absorbed::default();
    if let Some(dir) = staging {
        sweep(dir);
    }
    let paths: Vec<_> = files
        .iter()
        .map(|a| {
            a.path
                .as_deref()
                .map(|p| confined(staging.ok_or("this channel hands files over inline")?, p))
        })
        .collect();
    let _received = Received(paths.iter().flatten().flatten().cloned().collect());
    if files.len() > MAX_PER_MESSAGE {
        out.refused.push(format!(
            "only the first {MAX_PER_MESSAGE} of {} files were taken",
            files.len()
        ));
    }
    let store = m.registry().attachments.as_ref();
    for (a, path) in files.into_iter().zip(paths).take(MAX_PER_MESSAGE) {
        if let Some(c) = a
            .caption
            .as_deref()
            .map(str::trim)
            .filter(|c| !c.is_empty())
        {
            out.captions.push(c.to_string());
        }
        let name = filename(&a);
        match take_in(store, &a, path, &name).await {
            Ok(stored) => {
                out.ids.push(stored.id.clone());
                if matches!(a.kind, MediaKind::Voice | MediaKind::Audio) {
                    out.clips.push(Clip {
                        attachment: stored,
                        duration_secs: a.duration_secs.filter(|d| d.is_finite() && *d > 0.0),
                    });
                }
            }
            // The store's messages name the file themselves.
            Err(e) if e.starts_with(&name) => out.refused.push(e),
            Err(e) => out.refused.push(format!("{name}: {e}")),
        }
    }
    out
}

async fn take_in(
    store: &dyn AttachmentStore,
    a: &ChannelAttachment,
    path: Option<Result<PathBuf, String>>,
    name: &str,
) -> Result<Attachment, String> {
    match (path, a.data.as_deref()) {
        (Some(path), None) => {
            let file = tokio::fs::File::open(path?)
                .await
                .map_err(|e| e.to_string())?;
            store_reader(store, file, name)
                .await
                .map_err(|e| e.to_string())
        }
        (None, Some(data)) => {
            if data.len() > MAX_INLINE_BYTES.div_ceil(3) * 4 {
                return Err("too large to send inline; use the staging folder".into());
            }
            let bytes = base64::engine::general_purpose::STANDARD
                .decode(data)
                .map_err(|_| "`data` is not base64".to_string())?;
            store_reader(store, bytes.as_slice(), name)
                .await
                .map_err(|e| e.to_string())
        }
        _ => Err("exactly one of `path` and `data` carries a file".into()),
    }
}

/// The file's name: the platform's, else the staged file's, else made up from its kind and type.
fn filename(a: &ChannelAttachment) -> String {
    let staged = || Path::new(a.path.as_deref()?).file_name()?.to_str();
    if let Some(n) = a.filename.as_deref().and_then(clean_filename) {
        return n;
    }
    if let Some(n) = staged().and_then(clean_filename) {
        return n;
    }
    let kind = match a.kind {
        MediaKind::Image => "image",
        MediaKind::File => "file",
        MediaKind::Audio => "audio",
        MediaKind::Voice => "voice",
        MediaKind::Video => "video",
    };
    let mime = a.mime.split(';').next().unwrap_or_default().trim();
    let ext = match (mime, a.kind) {
        ("image/jpeg", _) => "jpg",
        ("image/png", _) => "png",
        ("image/gif", _) => "gif",
        ("image/webp", _) => "webp",
        ("audio/ogg" | "audio/opus" | "application/ogg", _) => "ogg",
        ("audio/mpeg" | "audio/mp3", _) => "mp3",
        ("audio/mp4" | "audio/m4a" | "audio/x-m4a", _) => "m4a",
        ("audio/wav" | "audio/x-wav", _) => "wav",
        ("audio/flac", _) => "flac",
        ("audio/webm" | "video/webm", _) => "webm",
        ("video/mp4", _) => "mp4",
        ("application/pdf", _) => "pdf",
        ("text/plain", _) => "txt",
        _ => return kind.into(),
    };
    format!("{kind}.{ext}")
}

pub fn kind_of(mime: &str) -> MediaKind {
    match mime {
        m if is_model_image(m) => MediaKind::Image,
        m if m.starts_with("audio/") => MediaKind::Audio,
        m if m.starts_with("video/") => MediaKind::Video,
        _ => MediaKind::File,
    }
}

/// A stored file as a channel sends it: copied into its staging folder, or inline when it has
/// none and the file is small.
pub async fn hand_over(
    m: &SessionManager,
    staging: Option<&Path>,
    a: &Attachment,
) -> Result<(ChannelAttachment, Option<Staged>), String> {
    let fail = |e: std::io::Error| e.to_string();
    let store = &m.registry().attachments;
    let mut file = store.open_attachment(a).await.map_err(|e| e.to_string())?;
    let name = a.filename.as_deref().and_then(clean_filename);
    let mut out = ChannelAttachment {
        kind: kind_of(&a.mime_type),
        mime: a.mime_type.clone(),
        filename: name.clone(),
        size: Some(a.size_bytes),
        ..Default::default()
    };
    let Some(staging) = staging else {
        if a.size_bytes as usize <= MAX_INLINE_BYTES {
            let mut bytes = Vec::new();
            file.read_to_end(&mut bytes).await.map_err(fail)?;
            out.data = Some(base64::engine::general_purpose::STANDARD.encode(bytes));
        }
        return Ok((out, None));
    };
    let dir = Staged::create(staging).await.map_err(fail)?;
    // `.` and `..` are no file names.
    let name = name
        .filter(|n| !n.chars().all(|c| c == '.'))
        .unwrap_or_else(|| filename(&out));
    let path = dir.dir().join(name);
    let mut to = tokio::fs::File::create_new(&path).await.map_err(fail)?;
    tokio::io::copy(&mut file, &mut to).await.map_err(fail)?;
    tokio::io::AsyncWriteExt::flush(&mut to)
        .await
        .map_err(fail)?;
    out.path = Some(path.to_string_lossy().into_owned());
    Ok((out, Some(dir)))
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
        let d = std::env::temp_dir().join(format!("oort-media-{}", crate::new_id()));
        std::fs::create_dir_all(d.join("staging")).unwrap();
        Dir(d)
    }

    async fn manager() -> std::sync::Arc<SessionManager> {
        let store =
            std::sync::Arc::new(oort_storage::SqliteSessionStore::in_memory().await.unwrap());
        let reg = std::sync::Arc::new(crate::registry::Registry::new(
            store.clone(),
            std::sync::Arc::new(oort_agent::LocalToolExecutor::new()),
        ));
        SessionManager::new(store, reg)
    }

    fn at(path: impl Into<String>) -> ChannelAttachment {
        ChannelAttachment {
            path: Some(path.into()),
            ..Default::default()
        }
    }

    #[tokio::test]
    async fn received_files_are_stored_checked_and_deleted() {
        let (m, d) = (manager().await, dir());
        let staging = d.0.join("staging");
        std::fs::write(staging.join("a.txt"), "hello").unwrap();
        std::fs::write(d.0.join("secret"), "x").unwrap();
        // Larger than what a model takes whole.
        let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
        png.resize(11 * 1024 * 1024, 0);
        std::fs::write(staging.join("big.png"), png).unwrap();
        let both = ChannelAttachment {
            data: Some("aGk=".into()),
            ..at("a.txt")
        };
        let inline = |data: String| ChannelAttachment {
            data: Some(data),
            caption: Some(" look ".into()),
            mime: "text/plain".into(),
            ..Default::default()
        };
        let files = vec![
            at("a.txt"),
            at("../secret"),
            at("big.png"),
            both,
            inline("aGk=".into()),
            inline("A".repeat(MAX_INLINE_BYTES * 2)),
            inline("aGk=".into()),
        ];
        let got = absorb(&m, Some(&staging), files).await;
        assert_eq!(got.ids.len(), 2, "{:?}", got.refused);
        assert_eq!(got.captions, ["look", "look"]);
        let refused = got.refused.join("\n");
        for part in [
            "only the first 6 of 7",
            "outside",
            "larger than 10 MB",
            "exactly one",
            "too large to send inline",
        ] {
            assert!(refused.contains(part), "{part}: {refused}");
        }
        assert_eq!(std::fs::read_dir(&staging).unwrap().count(), 0);
        assert!(d.0.join("secret").exists());
        // Without a staging folder a path means nothing.
        let got = absorb(&m, None, vec![at("/etc/hostname")]).await;
        assert!(got.ids.is_empty() && got.refused[0].contains("inline"));
    }

    #[tokio::test]
    async fn a_file_handed_over_goes_when_it_was_sent() {
        let (m, d) = (manager().await, dir());
        let staging = d.0.join("staging");
        let store = &m.registry().attachments;
        let a = store_reader(store.as_ref(), &b"report"[..], "../r.txt")
            .await
            .unwrap();
        let (sent, guard) = hand_over(&m, Some(&staging), &a).await.unwrap();
        let path = PathBuf::from(sent.path.unwrap());
        assert_eq!(std::fs::read(&path).unwrap(), b"report");
        assert!(path.starts_with(&staging) && path.ends_with("r.txt"));
        drop(guard);
        assert_eq!(std::fs::read_dir(&staging).unwrap().count(), 0);
        let (inline, _) = hand_over(&m, None, &a).await.unwrap();
        assert_eq!(inline.data.as_deref(), Some("cmVwb3J0"));
    }
}

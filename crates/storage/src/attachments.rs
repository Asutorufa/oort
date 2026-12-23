//! Attachments (user uploads and files the assistant delivers): content-addressed files next to
//! the database plus one row each.
//!
//! A file is named after the SHA-256 of its bytes and never rewritten, so the same attachment
//! always encodes to the same bytes in later requests (the provider's prefix cache survives).

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use async_trait::async_trait;
use chrono::{DateTime, SecondsFormat, Utc};
use oort_agent::StoreError;
use sha2::{Digest, Sha256};
use sqlx::sqlite::SqliteRow;
use sqlx::{Row, SqliteConnection};

use crate::{SqliteSessionStore, backend, classify, now_ms};

mod detect;
mod staged;
pub use detect::detect_file;
pub use staged::{StagedFile, StagedUpload};

/// Files of private chats (#278) are told apart by their id.
pub const PRIVATE_ATTACHMENT_PREFIX: &str = "att_private_";

/// Whether `id` names a file of a private chat.
pub fn is_private_attachment(id: &str) -> bool {
    id.starts_with(PRIVATE_ATTACHMENT_PREFIX)
}

/// Who put a file into the chat.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    User,
    Assistant,
}

impl Direction {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::User => "user",
            Self::Assistant => "assistant",
        }
    }
}

/// A file to store.
#[derive(Debug, Clone)]
pub struct NewAttachment {
    pub session_id: Option<String>,
    pub bytes: Vec<u8>,
    pub filename: Option<String>,
}

/// A file the assistant delivers into a session. Any format is accepted.
#[derive(Debug, Clone)]
pub struct NewDeliverable {
    pub session_id: String,
    pub bytes: Vec<u8>,
    pub filename: String,
    /// Workspace-relative path it was copied from.
    pub source_path: Option<String>,
}

/// One stored attachment. Several may share a file (same content).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Attachment {
    pub id: String,
    pub session_id: Option<String>,
    pub sha256: String,
    pub mime_type: String,
    pub filename: Option<String>,
    pub size_bytes: u64,
    pub width: Option<u32>,
    pub height: Option<u32>,
    /// File name inside the attachment directory.
    pub storage_path: String,
    pub created_at: String,
    pub direction: Direction,
    pub source_path: Option<String>,
    /// Format-specific metadata (JSON object).
    pub meta_json: Option<String>,
}

#[async_trait]
pub trait AttachmentStore: Send + Sync {
    /// Stores the bytes (once per content) and a new row. Any file is accepted; its type is
    /// judged by the content first.
    async fn save_attachment(&self, new: NewAttachment) -> Result<Attachment, StoreError>;

    /// Starts receiving an upload into a temporary file, without holding it in memory.
    async fn stage_upload(&self) -> Result<StagedUpload, StoreError>;

    /// Stores a received upload, as [`Self::save_attachment`] does.
    async fn commit_upload(
        &self,
        file: StagedFile,
        session_id: Option<String>,
    ) -> Result<Attachment, StoreError>;

    /// A new row for the same stored file, belonging to `session_id`.
    async fn clone_attachment(
        &self,
        attachment: &Attachment,
        session_id: &str,
    ) -> Result<Attachment, StoreError>;

    /// Snapshots a delivered file; it is bound to its session from the start.
    async fn save_deliverable(&self, new: NewDeliverable) -> Result<Attachment, StoreError>;

    async fn get_attachment(&self, id: &str) -> Result<Option<Attachment>, StoreError>;

    async fn read_attachment(&self, attachment: &Attachment) -> Result<Vec<u8>, StoreError>;

    /// The stored file, to stream it.
    async fn open_attachment(&self, attachment: &Attachment)
    -> Result<tokio::fs::File, StoreError>;

    /// Binds unbound uploads to a session, all or none, and returns them in the given order.
    /// Fails if one is unknown or already belongs to another session.
    async fn claim_attachments(
        &self,
        session_id: &str,
        ids: &[String],
    ) -> Result<Vec<Attachment>, StoreError>;

    /// Where the files of private chats go while they exist (#278).
    fn private_dir(&self) -> PathBuf;

    /// Where channel plugins and Oort hand each other files (#282): one folder per channel.
    fn channel_staging_dir(&self) -> PathBuf;

    /// What the assistant delivered in a session since `since_ms` (Unix ms), oldest first.
    async fn deliverables_since(
        &self,
        session_id: &str,
        since_ms: i64,
    ) -> Result<Vec<Attachment>, StoreError>;

    /// Removes uploads older than `max_age_ms` that were never sent. Returns how many.
    async fn sweep_unsent_attachments(&self, max_age_ms: i64) -> Result<usize, StoreError>;
}

/// Recognized text/code extensions mapped to `(mime_type, ext)`.
fn text_mime_for_filename(filename: Option<&str>) -> Option<(&'static str, &'static str)> {
    let name = filename?.rsplit(['/', '\\']).next()?.trim();
    let lower = name.to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        "makefile" | "dockerfile" | "readme" | "license" | "changelog" | ".gitignore" | ".env"
    ) {
        return Some(("text/plain", "txt"));
    }
    let ext = lower.rsplit_once('.')?.1;
    Some(match ext {
        "txt" | "log" | "env" | "ini" | "cfg" | "conf" | "gitignore" | "editorconfig" => {
            ("text/plain", "txt")
        }
        "md" | "markdown" | "mdx" => ("text/markdown", "md"),
        "csv" => ("text/csv", "csv"),
        "tsv" => ("text/tab-separated-values", "tsv"),
        "json" | "jsonl" | "ndjson" => ("application/json", "json"),
        "yaml" | "yml" => ("text/yaml", "yaml"),
        "toml" => ("text/plain", "toml"),
        "xml" | "svg" => ("application/xml", "xml"),
        "html" | "htm" => ("text/html", "html"),
        "css" | "scss" | "less" => ("text/css", "css"),
        "js" | "mjs" | "cjs" | "jsx" => ("text/javascript", "js"),
        "ts" | "mts" | "cts" | "tsx" => ("text/typescript", "ts"),
        "py" => ("text/x-python", "py"),
        "rs" => ("text/x-rust", "rs"),
        "go" => ("text/x-go", "go"),
        "java" => ("text/x-java", "java"),
        "kt" | "kts" => ("text/x-kotlin", "kt"),
        "c" | "h" => ("text/x-c", "c"),
        "cc" | "cpp" | "cxx" | "hpp" => ("text/x-c++", "cpp"),
        "cs" => ("text/x-csharp", "cs"),
        "rb" => ("text/x-ruby", "rb"),
        "php" => ("text/x-php", "php"),
        "swift" => ("text/x-swift", "swift"),
        "sh" | "bash" | "zsh" => ("text/x-shellscript", "sh"),
        "sql" => ("application/sql", "sql"),
        _ => return None,
    })
}

/// `(mime type, file extension)` from the magic bytes.
pub fn sniff_image(bytes: &[u8]) -> Option<(&'static str, &'static str)> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some(("image/png", "png"))
    } else if bytes.starts_with(&[0xff, 0xd8, 0xff]) {
        Some(("image/jpeg", "jpg"))
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        Some(("image/gif", "gif"))
    } else if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        Some(("image/webp", "webp"))
    } else {
        None
    }
}

fn timestamp(ms: i64) -> String {
    DateTime::<Utc>::from_timestamp_millis(ms)
        .unwrap_or_default()
        .to_rfc3339_opts(SecondsFormat::Millis, true)
}

fn from_row(r: &SqliteRow) -> Attachment {
    let dim = |name: &str| {
        r.get::<Option<i64>, _>(name)
            .and_then(|v| u32::try_from(v).ok())
    };
    Attachment {
        id: r.get("id"),
        session_id: r.get("session_id"),
        sha256: r.get("sha256"),
        mime_type: r.get("mime_type"),
        filename: r.get("filename"),
        size_bytes: r.get::<i64, _>("size_bytes").max(0) as u64,
        width: dim("width"),
        height: dim("height"),
        storage_path: r.get("storage_path"),
        created_at: r.get("created_at"),
        direction: match r.get::<String, _>("direction").as_str() {
            "assistant" => Direction::Assistant,
            _ => Direction::User,
        },
        source_path: r.get("source_path"),
        meta_json: r.get("meta_json"),
    }
}

async fn has_size(path: &Path, size: u64) -> bool {
    tokio::fs::metadata(path)
        .await
        .is_ok_and(|m| m.len() == size)
}

/// Writes `bytes` to `path` unless it is already there; readers never see a partial file.
async fn write_once(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if has_size(path, bytes.len() as u64).await {
        return Ok(());
    }
    let tmp = path.with_extension(format!("{}.tmp", uuid::Uuid::now_v7()));
    tokio::fs::write(&tmp, bytes).await?;
    tokio::fs::rename(&tmp, path).await
}

/// Deletes the rows of a session, returning the files they used. A row that another session's
/// history still refers to (a fork copies messages, not files) moves to that session instead.
/// Sessions being deleted are already marked `deleting`.
pub(crate) async fn delete_session_rows(
    conn: &mut SqliteConnection,
    session_id: &str,
) -> Result<Vec<String>, StoreError> {
    const KEEPER: &str = "SELECT m.session_id FROM messages m JOIN sessions s ON s.id = m.session_id \
         WHERE s.deleting = 0 AND instr(m.content_json, attachments.id) > 0 LIMIT 1";
    sqlx::query(&format!(
        "UPDATE attachments SET session_id = ({KEEPER}) \
         WHERE session_id = ? AND EXISTS ({KEEPER})"
    ))
    .bind(session_id)
    .execute(&mut *conn)
    .await
    .map_err(classify)?;
    sqlx::query_scalar("DELETE FROM attachments WHERE session_id = ? RETURNING storage_path")
        .bind(session_id)
        .fetch_all(conn)
        .await
        .map_err(classify)
}

impl SqliteSessionStore {
    /// Where attachment files are kept.
    pub fn attachments_dir(&self) -> &Path {
        &self.attachments_dir
    }

    /// Keeps attachment files in `dir` instead of next to the database.
    pub fn with_attachments_dir(mut self, dir: impl Into<PathBuf>) -> Self {
        self.attachments_dir = dir.into();
        self
    }

    /// Removes the files no row refers to any more. The caller holds `files_lock`.
    pub(crate) async fn remove_unreferenced(
        &self,
        paths: impl IntoIterator<Item = String>,
    ) -> Result<(), StoreError> {
        for path in paths.into_iter().collect::<BTreeSet<_>>() {
            let used: Option<i64> =
                sqlx::query_scalar("SELECT 1 FROM attachments WHERE storage_path = ? LIMIT 1")
                    .bind(&path)
                    .fetch_optional(&self.read_pool)
                    .await
                    .map_err(backend)?;
            if used.is_none()
                && let Err(e) = tokio::fs::remove_file(self.attachments_dir.join(&path)).await
                && e.kind() != std::io::ErrorKind::NotFound
            {
                tracing::warn!(file = %path, error = %e, "attachment file not removed");
            }
        }
        Ok(())
    }
}

fn hex(digest: impl AsRef<[u8]>) -> String {
    digest.as_ref().iter().map(|b| format!("{b:02x}")).collect()
}

/// A file about to be stored, without what follows from the bytes.
struct FileRow {
    session_id: Option<String>,
    filename: Option<String>,
    direction: Direction,
    source_path: Option<String>,
    mime_type: String,
    extension: String,
}

/// Where the bytes of a new row are.
enum Content<'a> {
    Bytes(&'a [u8]),
    /// A temporary file in the attachment directory.
    Staged(&'a Path),
    /// Another row's file.
    Stored,
}

impl SqliteSessionStore {
    async fn insert_file(&self, row: FileRow, bytes: &[u8]) -> Result<Attachment, StoreError> {
        let sha256 = hex(Sha256::digest(bytes));
        let size = row
            .mime_type
            .starts_with("image/")
            .then(|| imagesize::blob_size(bytes).ok())
            .flatten();
        let attachment = Attachment {
            id: String::new(),
            session_id: row.session_id,
            storage_path: format!("{sha256}.{}", row.extension),
            sha256,
            mime_type: row.mime_type,
            filename: row.filename,
            size_bytes: bytes.len() as u64,
            width: size.and_then(|s| u32::try_from(s.width).ok()),
            height: size.and_then(|s| u32::try_from(s.height).ok()),
            created_at: String::new(),
            direction: row.direction,
            source_path: row.source_path,
            meta_json: None,
        };
        self.insert_row(attachment, Content::Bytes(bytes)).await
    }

    /// Puts the content in place and writes the row, with a new id and time.
    async fn insert_row(
        &self,
        mut attachment: Attachment,
        content: Content<'_>,
    ) -> Result<Attachment, StoreError> {
        let prefix = if self.private {
            PRIVATE_ATTACHMENT_PREFIX
        } else {
            "att_"
        };
        attachment.id = format!("{prefix}{}", uuid::Uuid::now_v7().simple());
        attachment.created_at = timestamp(now_ms());
        let path = self.attachments_dir.join(&attachment.storage_path);
        // Held so a concurrent delete cannot remove the file before its new row exists.
        let _files = self.files_lock.lock().await;
        tokio::fs::create_dir_all(&self.attachments_dir)
            .await
            .map_err(backend)?;
        match content {
            Content::Bytes(bytes) => write_once(&path, bytes).await.map_err(backend)?,
            Content::Staged(tmp) => {
                if !has_size(&path, attachment.size_bytes).await {
                    tokio::fs::rename(tmp, &path).await.map_err(backend)?;
                }
            }
            Content::Stored => {
                tokio::fs::metadata(&path).await.map_err(|e| {
                    StoreError::Backend(format!("attachment {}: {e}", attachment.sha256))
                })?;
            }
        }
        sqlx::query(
            "INSERT INTO attachments (id, session_id, sha256, mime_type, filename, size_bytes, \
             width, height, storage_path, created_at, direction, source_path, meta_json) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(&attachment.id)
        .bind(&attachment.session_id)
        .bind(&attachment.sha256)
        .bind(&attachment.mime_type)
        .bind(&attachment.filename)
        .bind(attachment.size_bytes as i64)
        .bind(attachment.width.map(i64::from))
        .bind(attachment.height.map(i64::from))
        .bind(&attachment.storage_path)
        .bind(&attachment.created_at)
        .bind(attachment.direction.as_str())
        .bind(&attachment.source_path)
        .bind(&attachment.meta_json)
        .execute(&self.write_pool)
        .await
        .map_err(classify)?;
        Ok(attachment)
    }
}

#[async_trait]
impl AttachmentStore for SqliteSessionStore {
    async fn save_attachment(&self, new: NewAttachment) -> Result<Attachment, StoreError> {
        let (mime_type, extension) = detect::detect_upload(
            &mut std::io::Cursor::new(&new.bytes),
            new.filename.as_deref(),
        )
        .map_err(backend)?;
        self.insert_file(
            FileRow {
                session_id: new.session_id,
                filename: new.filename,
                direction: Direction::User,
                source_path: None,
                mime_type,
                extension,
            },
            &new.bytes,
        )
        .await
    }

    async fn stage_upload(&self) -> Result<StagedUpload, StoreError> {
        StagedUpload::create(&self.attachments_dir)
            .await
            .map_err(backend)
    }

    async fn commit_upload(
        &self,
        file: StagedFile,
        session_id: Option<String>,
    ) -> Result<Attachment, StoreError> {
        let attachment = Attachment {
            id: String::new(),
            session_id,
            storage_path: format!("{}.{}", file.sha256, file.extension),
            sha256: file.sha256.clone(),
            mime_type: file.mime_type.clone(),
            filename: file.filename.clone(),
            size_bytes: file.size_bytes,
            width: file.width,
            height: file.height,
            created_at: String::new(),
            direction: Direction::User,
            source_path: None,
            meta_json: None,
        };
        self.insert_row(attachment, Content::Staged(file.path()))
            .await
    }

    async fn clone_attachment(
        &self,
        attachment: &Attachment,
        session_id: &str,
    ) -> Result<Attachment, StoreError> {
        let copy = Attachment {
            session_id: Some(session_id.to_string()),
            ..attachment.clone()
        };
        self.insert_row(copy, Content::Stored).await
    }

    async fn save_deliverable(&self, new: NewDeliverable) -> Result<Attachment, StoreError> {
        let (mime_type, extension) = detect_file(&new.bytes, &new.filename);
        self.insert_file(
            FileRow {
                session_id: Some(new.session_id),
                filename: Some(new.filename),
                direction: Direction::Assistant,
                source_path: new.source_path,
                mime_type,
                extension,
            },
            &new.bytes,
        )
        .await
    }

    async fn get_attachment(&self, id: &str) -> Result<Option<Attachment>, StoreError> {
        let row = sqlx::query("SELECT * FROM attachments WHERE id = ?")
            .bind(id)
            .fetch_optional(&self.read_pool)
            .await
            .map_err(backend)?;
        Ok(row.as_ref().map(from_row))
    }

    async fn read_attachment(&self, attachment: &Attachment) -> Result<Vec<u8>, StoreError> {
        tokio::fs::read(self.attachments_dir.join(&attachment.storage_path))
            .await
            .map_err(|e| StoreError::Backend(format!("attachment {}: {e}", attachment.id)))
    }

    async fn open_attachment(
        &self,
        attachment: &Attachment,
    ) -> Result<tokio::fs::File, StoreError> {
        tokio::fs::File::open(self.attachments_dir.join(&attachment.storage_path))
            .await
            .map_err(|e| StoreError::Backend(format!("attachment {}: {e}", attachment.id)))
    }

    async fn claim_attachments(
        &self,
        session_id: &str,
        ids: &[String],
    ) -> Result<Vec<Attachment>, StoreError> {
        let mut tx = self
            .write_pool
            .begin_with("BEGIN IMMEDIATE")
            .await
            .map_err(backend)?;
        let mut out = Vec::with_capacity(ids.len());
        for id in ids {
            let row = sqlx::query(
                "UPDATE attachments SET session_id = ? \
                 WHERE id = ? AND direction = 'user' AND (session_id IS NULL OR session_id = ?) \
                 RETURNING *",
            )
            .bind(session_id)
            .bind(id)
            .bind(session_id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(classify)?
            .ok_or_else(|| StoreError::Conflict(format!("unknown attachment {id}")))?;
            out.push(from_row(&row));
        }
        tx.commit().await.map_err(backend)?;
        Ok(out)
    }

    fn private_dir(&self) -> PathBuf {
        let mut dir = self.attachments_dir.clone().into_os_string();
        dir.push("-private");
        dir.into()
    }

    fn channel_staging_dir(&self) -> PathBuf {
        let mut dir = self.attachments_dir.clone().into_os_string();
        dir.push("-channels");
        dir.into()
    }

    async fn deliverables_since(
        &self,
        session_id: &str,
        since_ms: i64,
    ) -> Result<Vec<Attachment>, StoreError> {
        let rows = sqlx::query(
            "SELECT * FROM attachments WHERE session_id = ? AND direction = 'assistant' \
             AND created_at >= ? ORDER BY created_at, id",
        )
        .bind(session_id)
        .bind(timestamp(since_ms))
        .fetch_all(&self.read_pool)
        .await
        .map_err(backend)?;
        Ok(rows.iter().map(from_row).collect())
    }

    async fn sweep_unsent_attachments(&self, max_age_ms: i64) -> Result<usize, StoreError> {
        let _files = self.files_lock.lock().await;
        let paths: Vec<String> = sqlx::query_scalar(
            "DELETE FROM attachments WHERE session_id IS NULL AND created_at < ? \
             RETURNING storage_path",
        )
        .bind(timestamp(now_ms().saturating_sub(max_age_ms)))
        .fetch_all(&self.write_pool)
        .await
        .map_err(classify)?;
        let removed = paths.len();
        self.remove_unreferenced(paths).await?;
        staged::remove_abandoned(&self.attachments_dir, max_age_ms).await;
        Ok(removed)
    }
}

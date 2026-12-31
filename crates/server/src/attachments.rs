//! Attachments: upload and download endpoints (both streamed), binding them to messages, and
//! turning the references kept in history into what the model gets ([`model`]).

use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::extract::multipart::{Field, Multipart, MultipartError};
use axum::extract::{DefaultBodyLimit, Json, Path, Query, State};
use axum::http::{HeaderMap, HeaderName, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use oort_llm::{ContentPart, DocumentSource, ImageSource, Message};
use oort_storage::attachments::{
    Attachment, AttachmentStore, StagedFile, StagedUpload, is_private_attachment,
};
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncSeekExt};
use tokio_util::io::ReaderStream;

use crate::api::ApiError;
use crate::manager::SessionManager;

mod model;
pub mod note;
pub use model::AttachmentModel;

pub const MAX_PER_MESSAGE: usize = 6;
/// Most of an image or a PDF, which are sent to the model whole.
pub const MAX_MODEL_FILE_BYTES: u64 = 10 * 1024 * 1024;
/// Most of any other file (the model gets a note about it, or the start of a text).
pub const MAX_FILE_BYTES: u64 = 100 * 1024 * 1024;
const MAX_REQUEST_BYTES: usize = MAX_PER_MESSAGE * MAX_FILE_BYTES as usize + 1024 * 1024;
const MAX_FILENAME_CHARS: usize = 200;

/// Appended to a provider's rejection of a request that carried images (the web client matches
/// it to show a translated explanation).
pub const IMAGE_HINT: &str = "The current model may not support image input.";

#[derive(Debug, Serialize)]
pub struct AttachmentView {
    pub id: String,
    pub url: String,
    pub mime_type: String,
    pub filename: Option<String>,
    pub size_bytes: u64,
    pub width: Option<u32>,
    pub height: Option<u32>,
}

impl From<Attachment> for AttachmentView {
    fn from(a: Attachment) -> Self {
        Self {
            url: format!("/api/attachments/{}", a.id),
            id: a.id,
            mime_type: a.mime_type,
            filename: a.filename,
            size_bytes: a.size_bytes,
            width: a.width,
            height: a.height,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct Uploaded {
    pub attachments: Vec<AttachmentView>,
}

pub(crate) fn routes() -> Router<Arc<SessionManager>> {
    Router::new()
        .route(
            "/attachments",
            post(upload).layer(DefaultBodyLimit::max(MAX_REQUEST_BYTES)),
        )
        .route("/attachments/{id}", get(download))
}

fn bad_upload(e: MultipartError) -> ApiError {
    ApiError::BadRequest(format!("invalid upload: {}", e.body_text()))
}

/// The base name without control characters.
pub(crate) fn clean_filename(name: &str) -> Option<String> {
    let base = name.rsplit(['/', '\\']).next().unwrap_or_default();
    let clean: String = base
        .chars()
        .filter(|c| !c.is_control())
        .take(MAX_FILENAME_CHARS)
        .collect();
    Some(clean.trim().to_string()).filter(|n| !n.is_empty())
}

fn too_large(label: &str, max: u64) -> ApiError {
    ApiError::BadRequest(format!("{label}: larger than {} MB", max / 1024 / 1024))
}

/// Receives one file into the store's temporary area, up to its size limit.
async fn receive(
    store: &dyn AttachmentStore,
    mut field: Field<'_>,
) -> Result<StagedFile, ApiError> {
    let filename = field.file_name().and_then(clean_filename);
    let label = filename.clone().unwrap_or_else(|| "file".into());
    let mut staged = store.stage_upload().await?;
    while let Some(chunk) = field.chunk().await.map_err(bad_upload)? {
        if staged.size() + chunk.len() as u64 > MAX_FILE_BYTES {
            return Err(too_large(&label, MAX_FILE_BYTES));
        }
        staged.write(&chunk).await?;
    }
    checked(staged, filename).await
}

/// Ends an upload; what the model gets whole has a limit of its own.
async fn checked(staged: StagedUpload, filename: Option<String>) -> Result<StagedFile, ApiError> {
    let label = filename.clone().unwrap_or_else(|| "file".into());
    let file = staged.finish(filename).await?;
    let whole = is_model_image(&file.mime_type) || file.mime_type == "application/pdf";
    if whole && file.size_bytes > MAX_MODEL_FILE_BYTES {
        return Err(too_large(&label, MAX_MODEL_FILE_BYTES));
    }
    Ok(file)
}

/// Stores a file read from elsewhere (a channel, #282) under the limits of an upload.
pub(crate) async fn store_reader(
    store: &dyn AttachmentStore,
    mut from: impl AsyncRead + Unpin,
    filename: &str,
) -> Result<Attachment, ApiError> {
    let filename = clean_filename(filename);
    let label = filename.clone().unwrap_or_else(|| "file".into());
    let mut staged = store.stage_upload().await?;
    let mut buf = vec![0; 256 * 1024];
    loop {
        let n = from
            .read(&mut buf)
            .await
            .map_err(|e| ApiError::BadRequest(format!("{label}: {e}")))?;
        if n == 0 {
            break;
        }
        if staged.size() + n as u64 > MAX_FILE_BYTES {
            return Err(too_large(&label, MAX_FILE_BYTES));
        }
        staged.write(&buf[..n]).await?;
    }
    if staged.size() == 0 {
        return Err(ApiError::BadRequest(format!("{label}: the file is empty")));
    }
    Ok(store
        .commit_upload(checked(staged, filename).await?, None)
        .await?)
}

/// Reads what is left of a refused upload (the body limit bounds it), so that the client gets
/// the reason instead of a closed connection.
async fn drain(mut form: Multipart) {
    while let Ok(Some(mut field)) = form.next_field().await {
        while let Ok(Some(_)) = field.chunk().await {}
    }
}

/// `multipart/form-data` with one or more `file` / `files` parts. Everything is checked before
/// anything is stored.
///
/// With `?ephemeral=true` the files are for a private chat (#278) and go when it does.
async fn upload(
    State(manager): State<Arc<SessionManager>>,
    Query(params): Query<UploadParams>,
    headers: HeaderMap,
    mut form: Multipart,
) -> Result<Json<Uploaded>, ApiError> {
    // A multipart POST needs no CORS preflight, so refuse other sites explicitly.
    if headers
        .get("sec-fetch-site")
        .is_some_and(|v| v == "cross-site")
    {
        return Err(ApiError::BadRequest("cross-site upload refused".into()));
    }
    let store: Arc<dyn AttachmentStore> = if params.ephemeral {
        manager.registry().private.open().await?.clone()
    } else {
        manager.registry().attachments.clone()
    };
    let mut files = Vec::new();
    while let Some(field) = form.next_field().await.map_err(bad_upload)? {
        if !matches!(field.name(), Some("file" | "files" | "files[]")) {
            continue;
        }
        let received = if files.len() == MAX_PER_MESSAGE {
            drop(field);
            Err(ApiError::BadRequest(format!(
                "at most {MAX_PER_MESSAGE} files per upload"
            )))
        } else {
            receive(store.as_ref(), field).await
        };
        match received {
            Ok(file) => files.push(file),
            Err(e) => {
                drain(form).await;
                return Err(e);
            }
        }
    }
    if files.is_empty() {
        return Err(ApiError::BadRequest("no `file` part in the upload".into()));
    }
    let mut attachments = Vec::with_capacity(files.len());
    for file in files {
        attachments.push(store.commit_upload(file, None).await?.into());
    }
    Ok(Json(Uploaded { attachments }))
}

#[derive(Debug, Default, Deserialize)]
struct UploadParams {
    #[serde(default)]
    ephemeral: bool,
}

#[derive(Debug, Default, Deserialize)]
struct DownloadParams {
    /// `1`: show it in the browser, if the type is safe to.
    inline: Option<String>,
}

/// Types a browser can show without running anything from the file. SVG, HTML and unknown
/// types are only ever downloaded: shown on this origin they could script it.
fn inline_safe(mime: &str) -> bool {
    is_model_image(mime)
        || mime == "application/pdf"
        || mime.starts_with("audio/")
        || mime.starts_with("video/")
}

fn content_disposition(kind: &str, filename: Option<&str>) -> String {
    let Some(name) = filename.filter(|n| !n.is_empty()) else {
        return kind.to_string();
    };
    let plain: String = name
        .chars()
        .map(|c| match c {
            '"' | '\\' => '_',
            c if c.is_ascii_graphic() || c == ' ' => c,
            _ => '_',
        })
        .collect();
    let encoded: String = name
        .bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
                char::from(b).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect();
    format!("{kind}; filename=\"{plain}\"; filename*=UTF-8''{encoded}")
}

/// The single `bytes=a-b` range asked for, as inclusive bounds. `Err` if it starts past the
/// end; anything else that is not understood is served whole.
pub(crate) fn byte_range(headers: &HeaderMap, len: u64) -> Option<Result<(u64, u64), ()>> {
    let spec = headers.get(header::RANGE)?.to_str().ok()?;
    let (first, last) = spec.strip_prefix("bytes=")?.split_once('-')?;
    let end = len.checked_sub(1)?;
    let (from, to) = if first.is_empty() {
        let suffix: u64 = last.parse().ok()?;
        if suffix == 0 {
            return Some(Err(()));
        }
        (len.saturating_sub(suffix), end)
    } else {
        let from: u64 = first.parse().ok()?;
        let to = match last {
            "" => end,
            last => last.parse::<u64>().ok()?.min(end),
        };
        if from >= len {
            return Some(Err(()));
        }
        (from, to)
    };
    (from <= to).then_some(Ok((from, to)))
}

async fn download(
    State(manager): State<Arc<SessionManager>>,
    Path(id): Path<String>,
    Query(params): Query<DownloadParams>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let store = &manager.registry().attachments;
    let attachment = store
        .get_attachment(&id)
        .await?
        .ok_or_else(|| ApiError::NotFound(format!("attachment {id} not found")))?;
    let mut file = store.open_attachment(&attachment).await?;
    let len = attachment.size_bytes;
    let mime = attachment.mime_type;
    let inline = params.inline.as_deref() == Some("1") && inline_safe(&mime);
    // The browser's PDF viewer needs styles and an embed of its own; media needs itself.
    let policy = if !inline {
        "default-src 'none'; sandbox"
    } else if mime == "application/pdf" {
        "default-src 'none'; style-src 'unsafe-inline'; object-src 'self'; frame-ancestors 'self'"
    } else {
        "default-src 'none'; img-src 'self'; media-src 'self'; style-src 'unsafe-inline'"
    };
    let common: [(HeaderName, String); 6] = [
        (
            header::CACHE_CONTROL,
            if is_private_attachment(&id) {
                "no-store"
            } else {
                "private, max-age=31536000, immutable"
            }
            .to_string(),
        ),
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff".to_string()),
        (
            header::CONTENT_DISPOSITION,
            content_disposition(
                if inline { "inline" } else { "attachment" },
                attachment.filename.as_deref(),
            ),
        ),
        (header::CONTENT_SECURITY_POLICY, policy.to_string()),
        (header::ACCEPT_RANGES, "bytes".to_string()),
        (header::CONTENT_TYPE, mime),
    ];
    Ok(match byte_range(&headers, len) {
        None => (
            common,
            [(header::CONTENT_LENGTH, len.to_string())],
            Body::from_stream(ReaderStream::new(file)),
        )
            .into_response(),
        Some(Ok((from, to))) => {
            file.seek(std::io::SeekFrom::Start(from))
                .await
                .map_err(|e| ApiError::Internal(e.to_string()))?;
            let size = to - from + 1;
            (
                StatusCode::PARTIAL_CONTENT,
                common,
                [
                    (header::CONTENT_RANGE, format!("bytes {from}-{to}/{len}")),
                    (header::CONTENT_LENGTH, size.to_string()),
                ],
                Body::from_stream(ReaderStream::new(file.take(size))),
            )
                .into_response()
        }
        Some(Err(())) => (
            StatusCode::RANGE_NOT_SATISFIABLE,
            [(header::CONTENT_RANGE, format!("bytes */{len}"))],
        )
            .into_response(),
    })
}

/// Count and duplicate checks of the ids sent with a message.
pub fn check_ids(ids: &[String]) -> Result<(), ApiError> {
    if ids.len() > MAX_PER_MESSAGE {
        return Err(ApiError::BadRequest(format!(
            "at most {MAX_PER_MESSAGE} files per message"
        )));
    }
    if ids.iter().enumerate().any(|(i, id)| ids[..i].contains(id)) {
        return Err(ApiError::BadRequest("an attachment is listed twice".into()));
    }
    Ok(())
}

/// The picture formats models take; any other picture is a file like the rest.
pub(crate) fn is_model_image(mime: &str) -> bool {
    matches!(
        mime,
        "image/png" | "image/jpeg" | "image/gif" | "image/webp"
    )
}

/// A user message: the attachments first, then the text (omitted when blank next to them).
pub fn user_message(attachments: &[Attachment], text: String) -> Message {
    let mut parts: Vec<ContentPart> = attachments
        .iter()
        .map(|a| {
            if is_model_image(&a.mime_type) {
                ContentPart::Image {
                    source: ImageSource::Attachment {
                        attachment_id: a.id.clone(),
                        media_type: a.mime_type.clone(),
                        filename: a.filename.clone(),
                        width: a.width,
                        height: a.height,
                    },
                }
            } else {
                ContentPart::Document {
                    source: DocumentSource::FileId {
                        file_id: format!("oort-attachment:{}", a.id),
                        media_type: Some(a.mime_type.clone()),
                        size_bytes: Some(a.size_bytes),
                    },
                    filename: a.filename.clone(),
                }
            }
        })
        .collect();
    if parts.is_empty() || !text.trim().is_empty() {
        parts.push(ContentPart::text(text));
    }
    Message::user_parts(parts)
}

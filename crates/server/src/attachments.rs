//! Attachments: upload and download endpoints, binding them to messages, and turning the
//! references kept in history into Base64 right before a request leaves.

use std::collections::BTreeMap;
use std::sync::Arc;

use async_trait::async_trait;
use axum::Router;
use axum::extract::multipart::{Multipart, MultipartError};
use axum::extract::{DefaultBodyLimit, Json, Path, Query, State};
use axum::http::{HeaderMap, HeaderName, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use oort_agent::ModelClient;
use oort_llm::{ChatRequest, ChatStream, ContentPart, DocumentSource, ImageSource, Message};
use oort_storage::attachments::{Attachment, AttachmentStore, NewAttachment, sniff_attachment};
use serde::{Deserialize, Serialize};

use crate::api::ApiError;
use crate::manager::SessionManager;

pub const MAX_PER_MESSAGE: usize = 6;
pub const MAX_FILE_BYTES: usize = 10 * 1024 * 1024;
const MAX_REQUEST_BYTES: usize = MAX_PER_MESSAGE * MAX_FILE_BYTES + 1024 * 1024;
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

/// `multipart/form-data` with one or more `file` / `files` parts. Everything is checked before
/// anything is stored.
async fn upload(
    State(manager): State<Arc<SessionManager>>,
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
    let mut files = Vec::new();
    while let Some(field) = form.next_field().await.map_err(bad_upload)? {
        if !matches!(field.name(), Some("file" | "files" | "files[]")) {
            continue;
        }
        if files.len() == MAX_PER_MESSAGE {
            return Err(ApiError::BadRequest(format!(
                "at most {MAX_PER_MESSAGE} images per upload"
            )));
        }
        let filename = field.file_name().and_then(clean_filename);
        let bytes = field.bytes().await.map_err(bad_upload)?.to_vec();
        let label = filename.clone().unwrap_or_else(|| "file".into());
        if bytes.len() > MAX_FILE_BYTES {
            return Err(ApiError::BadRequest(format!(
                "{label}: larger than {} MB",
                MAX_FILE_BYTES / 1024 / 1024
            )));
        }
        if sniff_attachment(&bytes, filename.as_deref()).is_none() {
            return Err(ApiError::BadRequest(format!(
                "{label}: only PNG, JPEG, WebP, GIF images, PDF and UTF-8 text/code files are supported"
            )));
        }
        files.push(NewAttachment {
            session_id: None,
            bytes,
            filename,
        });
    }
    if files.is_empty() {
        return Err(ApiError::BadRequest("no `file` part in the upload".into()));
    }
    let store = &manager.registry().attachments;
    let mut attachments = Vec::with_capacity(files.len());
    for file in files {
        attachments.push(store.save_attachment(file).await?.into());
    }
    Ok(Json(Uploaded { attachments }))
}

#[derive(Debug, Default, Deserialize)]
struct DownloadParams {
    /// `1`: show it in the browser, if the type is safe to.
    inline: Option<String>,
}

/// Types a browser can show without running anything from the file. SVG, HTML and unknown
/// types are only ever downloaded: shown on this origin they could script it.
fn inline_safe(mime: &str) -> bool {
    matches!(
        mime,
        "image/png" | "image/jpeg" | "image/gif" | "image/webp" | "application/pdf"
    ) || mime.starts_with("audio/")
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
fn byte_range(headers: &HeaderMap, len: usize) -> Option<Result<(usize, usize), ()>> {
    let spec = headers.get(header::RANGE)?.to_str().ok()?;
    let (first, last) = spec.strip_prefix("bytes=")?.split_once('-')?;
    let end = len.checked_sub(1)?;
    let (from, to) = if first.is_empty() {
        let suffix: usize = last.parse().ok()?;
        if suffix == 0 {
            return Some(Err(()));
        }
        (len.saturating_sub(suffix), end)
    } else {
        let from: usize = first.parse().ok()?;
        let to = match last {
            "" => end,
            last => last.parse::<usize>().ok()?.min(end),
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
    let bytes = store.read_attachment(&attachment).await?;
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
            "private, max-age=31536000, immutable".to_string(),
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
    let len = bytes.len();
    Ok(match byte_range(&headers, len) {
        None => (common, bytes).into_response(),
        Some(Ok((from, to))) => (
            StatusCode::PARTIAL_CONTENT,
            common,
            [(header::CONTENT_RANGE, format!("bytes {from}-{to}/{len}"))],
            bytes[from..=to].to_vec(),
        )
            .into_response(),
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
            "at most {MAX_PER_MESSAGE} images per message"
        )));
    }
    if ids.iter().enumerate().any(|(i, id)| ids[..i].contains(id)) {
        return Err(ApiError::BadRequest("an attachment is listed twice".into()));
    }
    Ok(())
}

/// A user message: the images first, then the text (omitted when blank next to images).
pub fn user_message(attachments: &[Attachment], text: String) -> Message {
    let mut parts: Vec<ContentPart> = attachments
        .iter()
        .map(|a| {
            if a.mime_type.starts_with("image/") {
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

/// Replaces attachment references with the file's Base64 on a copy of the request, so history
/// and the database only ever hold the reference. The encoding is deterministic: earlier turns
/// reach the provider byte for byte as before.
pub struct AttachmentModel {
    inner: Arc<dyn ModelClient>,
    store: Arc<dyn AttachmentStore>,
}

impl AttachmentModel {
    pub fn wrap(
        inner: Arc<dyn ModelClient>,
        store: Arc<dyn AttachmentStore>,
    ) -> Arc<dyn ModelClient> {
        Arc::new(Self { inner, store })
    }

    /// Returns whether the request carries images or binary documents (PDF).
    async fn inline(&self, request: &mut ChatRequest) -> Result<bool, oort_llm::Error> {
        const MAX_INLINE_TEXT_BYTES: usize = 256 * 1024;
        let mut encoded: BTreeMap<String, String> = BTreeMap::new();
        let mut multimodal = false;
        for msg in &mut request.messages {
            let mut notes: Vec<String> = Vec::new();
            for part in &mut msg.content {
                match part {
                    ContentPart::Image { source } => {
                        multimodal = true;
                        if msg.role == oort_llm::Role::User
                            && let ImageSource::Attachment {
                                attachment_id,
                                media_type,
                                filename,
                                width,
                                height,
                            } = source
                        {
                            let mut meta =
                                format!("attachment_id={attachment_id}, media_type={media_type}");
                            if let Some(name) = filename.as_deref().filter(|s| !s.is_empty()) {
                                meta.push_str(&format!(", filename={name:?}"));
                            }
                            if let (Some(w), Some(h)) = (width, height) {
                                meta.push_str(&format!(", {w}x{h}"));
                            }
                            notes.push(format!("[Attached image: {meta}]"));
                        }
                        self.inline_image(source, &mut encoded).await?;
                    }
                    // Pictures a tool showed the model (`view_image`, an MCP screenshot).
                    ContentPart::ToolResult(result) if !result.images.is_empty() => {
                        multimodal = true;
                        for source in &mut result.images {
                            self.inline_image(source, &mut encoded).await?;
                        }
                    }
                    ContentPart::Document { source, filename } => {
                        let DocumentSource::FileId {
                            file_id,
                            media_type,
                        } = source
                        else {
                            multimodal = true;
                            continue;
                        };
                        let Some(attachment_id) = file_id.strip_prefix("oort-attachment:") else {
                            multimodal = true;
                            continue;
                        };
                        let attachment_id = attachment_id.to_string();
                        let mime = media_type
                            .clone()
                            .unwrap_or_else(|| "application/octet-stream".into());
                        if mime == "application/pdf" {
                            multimodal = true;
                            if msg.role == oort_llm::Role::User {
                                let mut meta =
                                    format!("attachment_id={attachment_id}, media_type={mime}");
                                if let Some(name) = filename.as_deref().filter(|s| !s.is_empty()) {
                                    meta.push_str(&format!(", filename={name:?}"));
                                }
                                notes.push(format!("[Attached document: {meta}]"));
                            }
                            let data = match encoded.get(&attachment_id) {
                                Some(data) => data.clone(),
                                None => {
                                    let data = STANDARD.encode(self.load(&attachment_id).await?);
                                    encoded.insert(attachment_id.clone(), data.clone());
                                    data
                                }
                            };
                            *source = DocumentSource::Base64 {
                                media_type: mime,
                                data,
                            };
                        } else {
                            // Text/code/data files are inlined as structured text blocks so every
                            // provider can read them without native document API support.
                            let bytes = self.load(&attachment_id).await?;
                            let truncated = bytes.len() > MAX_INLINE_TEXT_BYTES;
                            let slice = &bytes[..bytes.len().min(MAX_INLINE_TEXT_BYTES)];
                            let mut body = String::from_utf8_lossy(slice).into_owned();
                            if truncated {
                                body.push_str(&format!(
                                    "\n…[truncated at {} KiB; total {} bytes]…",
                                    MAX_INLINE_TEXT_BYTES / 1024,
                                    bytes.len()
                                ));
                            }
                            let name = filename.as_deref().unwrap_or("file").replace('"', "&quot;");
                            *part = ContentPart::text(format!(
                                "<attached_file attachment_id=\"{attachment_id}\" name=\"{name}\" media_type=\"{mime}\">\n{body}\n</attached_file>"
                            ));
                        }
                    }
                    _ => {}
                }
            }
            if !notes.is_empty() {
                msg.content.push(ContentPart::text(notes.join("\n")));
            }
        }
        Ok(multimodal)
    }

    /// Replaces a stored picture with its bytes; other sources are left as they are.
    async fn inline_image(
        &self,
        source: &mut ImageSource,
        encoded: &mut BTreeMap<String, String>,
    ) -> Result<(), oort_llm::Error> {
        let ImageSource::Attachment {
            attachment_id,
            media_type,
            ..
        } = source
        else {
            return Ok(());
        };
        let data = match encoded.get(attachment_id) {
            Some(data) => data.clone(),
            None => {
                let data = STANDARD.encode(self.load(attachment_id).await?);
                encoded.insert(attachment_id.clone(), data.clone());
                data
            }
        };
        *source = ImageSource::Base64 {
            media_type: std::mem::take(media_type),
            data,
        };
        Ok(())
    }

    async fn load(&self, id: &str) -> Result<Vec<u8>, oort_llm::Error> {
        let missing = |why: String| oort_llm::Error::InvalidConfig(why);
        let attachment = self
            .store
            .get_attachment(id)
            .await
            .map_err(|e| missing(e.to_string()))?
            .ok_or_else(|| missing(format!("attachment {id} no longer exists")))?;
        self.store
            .read_attachment(&attachment)
            .await
            .map_err(|e| missing(e.to_string()))
    }
}

#[async_trait]
impl ModelClient for AttachmentModel {
    async fn stream(&self, mut request: ChatRequest) -> Result<ChatStream, oort_llm::Error> {
        let images = self.inline(&mut request).await?;
        self.inner.stream(request).await.map_err(|e| match e {
            oort_llm::Error::Api {
                status: status @ Some(400 | 415 | 422),
                message,
                body,
            } if images => oort_llm::Error::Api {
                status,
                message: format!("{message} — {IMAGE_HINT}"),
                body,
            },
            other => other,
        })
    }
}

#[cfg(test)]
mod tests {
    use oort_llm::{Message, Role, ToolResult};
    use oort_storage::SqliteSessionStore;

    use super::*;

    struct Unused;

    #[async_trait]
    impl ModelClient for Unused {
        async fn stream(&self, _: ChatRequest) -> Result<ChatStream, oort_llm::Error> {
            unreachable!()
        }
    }

    /// A 1×1 PNG.
    const PIXEL: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==";

    #[tokio::test]
    async fn tool_result_images_are_inlined() {
        let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
        let saved = store
            .save_attachment(NewAttachment {
                session_id: None,
                bytes: STANDARD.decode(PIXEL).unwrap(),
                filename: Some("pixel.png".into()),
            })
            .await
            .unwrap();
        let model = AttachmentModel {
            inner: Arc::new(Unused),
            store,
        };
        let result = ToolResult {
            images: vec![ImageSource::Attachment {
                attachment_id: saved.id,
                media_type: "image/png".into(),
                filename: None,
                width: Some(1),
                height: Some(1),
            }],
            ..ToolResult::ok("c", Some("view_image"), "pixel.png")
        };
        let mut request = ChatRequest::new(vec![Message::new(
            Role::Tool,
            vec![ContentPart::ToolResult(result)],
        )]);
        assert!(model.inline(&mut request).await.unwrap());
        let ContentPart::ToolResult(r) = &request.messages[0].content[0] else {
            panic!()
        };
        assert_eq!(
            r.images,
            vec![ImageSource::Base64 {
                media_type: "image/png".into(),
                data: PIXEL.into()
            }]
        );
        // A text-only request stays text-only.
        let mut plain = ChatRequest::new(vec![Message::tool_result("c", Some("t"), "ok", false)]);
        assert!(!model.inline(&mut plain).await.unwrap());
    }
}

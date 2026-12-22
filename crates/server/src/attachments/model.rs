//! What the model gets of attachments: references kept in history become Base64 (images, PDF),
//! inlined text, or a short note (any other file) right before a request leaves.

use std::collections::BTreeMap;
use std::sync::Arc;

use async_trait::async_trait;
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use oort_agent::ModelClient;
use oort_llm::{
    ChatRequest, ChatStream, ContentPart, DocumentSource, ImageSource, is_text_media_type,
};
use oort_storage::attachments::{Attachment, AttachmentStore};
use tokio::io::AsyncReadExt;

use super::{IMAGE_HINT, note};
use crate::save_attachment::SAVE_ATTACHMENT;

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
        // Part of the frozen catalog, so a note says the same in every request of an epoch.
        let how_to_open = if request.tools.iter().any(|t| t.name == SAVE_ATTACHMENT) {
            note::USE_SAVE_ATTACHMENT
        } else {
            note::NOT_AVAILABLE
        };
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
                            ..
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
                        } else if !is_text_media_type(&mime) {
                            let attachment = self.find(&attachment_id).await?;
                            *part = ContentPart::text(note::opaque(
                                &attachment,
                                filename.as_deref(),
                                how_to_open,
                            ));
                        } else {
                            // Text/code/data files are inlined as structured text blocks so every
                            // provider can read them without native document API support.
                            let (bytes, total) = self
                                .load_start(&attachment_id, MAX_INLINE_TEXT_BYTES)
                                .await?;
                            let mut body = String::from_utf8_lossy(&bytes).into_owned();
                            if total > bytes.len() as u64 {
                                body.push_str(&format!(
                                    "\n…[truncated at {} KiB; total {} bytes]…",
                                    MAX_INLINE_TEXT_BYTES / 1024,
                                    total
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

    async fn find(&self, id: &str) -> Result<Attachment, oort_llm::Error> {
        self.store
            .get_attachment(id)
            .await
            .map_err(unreadable)?
            .ok_or_else(|| unreadable(format!("attachment {id} no longer exists")))
    }

    async fn load(&self, id: &str) -> Result<Vec<u8>, oort_llm::Error> {
        let attachment = self.find(id).await?;
        self.store
            .read_attachment(&attachment)
            .await
            .map_err(unreadable)
    }

    /// At most the first `max` bytes of a file, and its full size.
    async fn load_start(&self, id: &str, max: usize) -> Result<(Vec<u8>, u64), oort_llm::Error> {
        let attachment = self.find(id).await?;
        let file = self
            .store
            .open_attachment(&attachment)
            .await
            .map_err(unreadable)?;
        let mut bytes = Vec::new();
        file.take(max as u64)
            .read_to_end(&mut bytes)
            .await
            .map_err(unreadable)?;
        Ok((bytes, attachment.size_bytes))
    }
}

fn unreadable(e: impl std::fmt::Display) -> oort_llm::Error {
    oort_llm::Error::InvalidConfig(e.to_string())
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
    use oort_storage::attachments::NewAttachment;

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

    /// Binary content never reaches a request: a note says what the file is and how to open it.
    #[tokio::test]
    async fn opaque_files_become_a_note() {
        let store = Arc::new(SqliteSessionStore::in_memory().await.unwrap());
        let saved = store
            .save_attachment(NewAttachment {
                session_id: None,
                bytes: b"\x1f\x8b\x08\0secret-bytes".to_vec(),
                filename: Some("trace.tar.gz".into()),
            })
            .await
            .unwrap();
        let id = saved.id.clone();
        let model = AttachmentModel {
            inner: Arc::new(Unused),
            store,
        };
        let request = ChatRequest::new(vec![super::super::user_message(&[saved], "why?".into())]);

        let mut without = request.clone();
        assert!(!model.inline(&mut without).await.unwrap());
        let text = without.messages[0].text();
        assert!(
            !text.contains("secret-bytes") && !text.contains(SAVE_ATTACHMENT),
            "{text}"
        );

        let mut with = request;
        with.tools = vec![oort_llm::ToolDefinition::new(
            SAVE_ATTACHMENT,
            "",
            serde_json::json!({}),
        )];
        assert!(!model.inline(&mut with).await.unwrap());
        assert_eq!(
            with.messages[0].content[0],
            ContentPart::text(format!(
                "[Attached file: attachment_id={id}, filename=\"trace.tar.gz\", \
                 media_type=application/gzip, size=16 bytes. Use save_attachment to copy it \
                 into the workspace.]"
            ))
        );
    }
}

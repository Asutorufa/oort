//! Oort's user messages as backend-agnostic external-agent input blocks (#126, #176):
//! `@file` mentions as embedded text resources, attachments as image, audio or binary (`blob`)
//! blocks, as the agent's [`ExternalPromptCapabilities`] allow.

use base64::Engine;
use oort_llm::{ContentPart, DocumentSource, ImageSource, Message, is_text_media_type};

use crate::attachments::{MAX_MODEL_FILE_BYTES, note};

use super::driver::{ExternalInputBlock, ExternalPromptCapabilities};
use super::runner::Runner;

/// Largest attachment sent to the agent as a binary (`blob`) or audio block.
const MAX_BLOB_BYTES: usize = 20 * 1024 * 1024;

impl Runner {
    /// Oort's user message as normalized external-agent input blocks. `@file` mentions become
    /// embedded text resources and attachments go in as images, audio or binary resources, as far
    /// as the agent's prompt capabilities allow; everything else is sent as text.
    pub(super) async fn to_blocks(
        &self,
        m: &Message,
        caps: ExternalPromptCapabilities,
    ) -> Vec<ExternalInputBlock> {
        let (image_ok, embed_ok, audio_ok) = (caps.image, caps.embedded_context, caps.audio);
        let mut out = Vec::new();
        for part in &m.content {
            match part {
                ContentPart::Text { text, .. } if embed_ok => {
                    let text = self.expand_stickers(text).await;
                    out.extend(self.mention_blocks(&text));
                }
                ContentPart::Text { text, .. } => {
                    let text = self.expand_stickers(text).await;
                    out.push(ExternalInputBlock::text(text));
                }
                ContentPart::Image { source } => {
                    let loaded = match source {
                        ImageSource::Base64 { media_type, data } => {
                            Some((media_type.clone(), data.clone()))
                        }
                        ImageSource::Attachment {
                            attachment_id,
                            media_type,
                            ..
                        } => self.attachment(attachment_id).await.map(|(b, _)| {
                            (
                                media_type.clone(),
                                base64::engine::general_purpose::STANDARD.encode(b),
                            )
                        }),
                        ImageSource::Url { url } => {
                            out.push(ExternalInputBlock::text(format!("[image: {url}]")));
                            None
                        }
                    };
                    match loaded {
                        Some((mime_type, data_base64)) if image_ok => {
                            out.push(ExternalInputBlock::Image {
                                data_base64,
                                mime_type,
                            });
                        }
                        Some(_) => out.push(ExternalInputBlock::text(
                            "[an image was attached, but this agent does not accept images]",
                        )),
                        None => {}
                    }
                }
                ContentPart::Document { source, filename } => {
                    let name = filename.clone().unwrap_or_else(|| "attachment".into());
                    if let Some(note) = self.opaque_note(source, filename.as_deref(), caps).await {
                        out.push(ExternalInputBlock::text(note));
                        continue;
                    }
                    let (bytes, mime) = match source {
                        DocumentSource::FileId {
                            file_id,
                            media_type,
                            ..
                        } => match file_id.strip_prefix("oort-attachment:") {
                            Some(id) => match self.attachment(id).await {
                                Some((b, mime)) => (Some(b), Some(mime)),
                                None => (None, media_type.clone()),
                            },
                            None => (None, media_type.clone()),
                        },
                        DocumentSource::Base64 { data, media_type } => (
                            base64::engine::general_purpose::STANDARD.decode(data).ok(),
                            Some(media_type.clone()),
                        ),
                        DocumentSource::Url { .. } => (None, None),
                    };
                    let mime = mime.unwrap_or_else(|| "application/octet-stream".into());
                    let Some(bytes) = bytes else {
                        out.push(ExternalInputBlock::text(format!(
                            "[attachment `{name}` could not be read and was not sent]"
                        )));
                        continue;
                    };
                    let uri = format!("file:///{name}");
                    let is_text =
                        !mime.starts_with("audio/") && !bytes.iter().take(8192).any(|&b| b == 0);
                    match String::from_utf8(bytes) {
                        // Without `embeddedContext`, a text file goes in as plain text.
                        Ok(text) if is_text && !embed_ok => out.push(ExternalInputBlock::text(
                            format!("<file name=\"{name}\">\n{text}\n</file>"),
                        )),
                        Ok(text) if is_text => out.push(ExternalInputBlock::TextResource {
                            uri,
                            mime_type: Some(mime),
                            text,
                        }),
                        other => {
                            let bytes = match other {
                                Ok(t) => t.into_bytes(),
                                Err(e) => e.into_bytes(),
                            };
                            if bytes.len() > MAX_BLOB_BYTES {
                                out.push(ExternalInputBlock::text(format!(
                                    "[attachment `{name}` is too large to send to this agent]"
                                )));
                            } else if mime.starts_with("audio/") && audio_ok {
                                let data_base64 =
                                    base64::engine::general_purpose::STANDARD.encode(bytes);
                                out.push(ExternalInputBlock::Audio {
                                    data_base64,
                                    mime_type: mime,
                                });
                            } else if embed_ok {
                                let data_base64 =
                                    base64::engine::general_purpose::STANDARD.encode(bytes);
                                out.push(ExternalInputBlock::BlobResource {
                                    uri,
                                    mime_type: Some(mime),
                                    data_base64,
                                });
                            } else {
                                out.push(ExternalInputBlock::text(format!(
                                    "[attachment `{name}` ({mime}) is not text, and this agent \
                                     does not accept binary attachments]"
                                )));
                            }
                        }
                    }
                }
                _ => {}
            }
        }
        out
    }

    /// The note sent instead of a file the agent cannot take in a prompt: an archive or another
    /// opaque file, one of a kind it does not accept, or a very large text. `None`: send it.
    async fn opaque_note(
        &self,
        source: &DocumentSource,
        filename: Option<&str>,
        caps: ExternalPromptCapabilities,
    ) -> Option<String> {
        let DocumentSource::FileId { file_id, .. } = source else {
            return None;
        };
        let id = file_id.strip_prefix("oort-attachment:")?;
        let file = self
            .registry
            .attachments
            .get_attachment(id)
            .await
            .ok()
            .flatten()?;
        let mime = file.mime_type.as_str();
        let sent = if is_text_media_type(mime) {
            file.size_bytes <= MAX_MODEL_FILE_BYTES
        } else if mime == "application/pdf" {
            caps.embedded_context
        } else {
            mime.starts_with("audio/") && caps.audio && file.size_bytes <= MAX_BLOB_BYTES as u64
        };
        if sent {
            return None;
        }
        let how = if self
            .registry
            .agent_saves_attachments(&self.session_id, &self.lineage)
            .await
        {
            note::USE_OORT_MCP
        } else {
            note::NOT_AVAILABLE
        };
        Some(note::opaque(&file, filename, how))
    }

    async fn expand_stickers(&self, text: &str) -> String {
        if !text.contains(crate::stickers::markers::PREFIX) {
            return text.to_string();
        }
        match self.registry.stickers.catalog().await {
            Ok(catalog) => crate::stickers::StickerService::expand(&catalog, text)
                .unwrap_or_else(|| text.to_string()),
            Err(e) => {
                tracing::warn!(error = %e, "sticker markers not expanded");
                text.to_string()
            }
        }
    }

    /// Text with `@file` mentions (`<referenced_file path="…">` blocks) split out as embedded
    /// text resources (`file://` URIs in the session workspace).
    pub(super) fn mention_blocks(&self, text: &str) -> Vec<ExternalInputBlock> {
        const OPEN: &str = "<referenced_file path=\"";
        const CLOSE: &str = "</referenced_file>";
        let root = self.fs_root().ok();
        let mut out = Vec::new();
        let mut rest = text;
        while let Some(start) = rest.find(OPEN) {
            let after = &rest[start + OPEN.len()..];
            let Some(q) = after.find("\">\n") else { break };
            let Some(end) = after.find(CLOSE) else { break };
            if end < q {
                break;
            }
            let before = rest[..start].trim();
            if !before.is_empty() {
                out.push(ExternalInputBlock::text(before.to_string()));
            }
            let path = after[..q].replace("&quot;", "\"");
            let body = after[q + 3..end]
                .strip_suffix('\n')
                .unwrap_or(&after[q + 3..end]);
            let uri = match &root {
                Some(r) => format!("file://{}", r.join(&path).display()),
                None => format!("file:///{}", path.trim_start_matches('/')),
            };
            out.push(ExternalInputBlock::TextResource {
                uri,
                mime_type: None,
                text: body.to_string(),
            });
            rest = &after[end + CLOSE.len()..];
        }
        let tail = rest.trim();
        if !tail.is_empty() || out.is_empty() {
            out.push(ExternalInputBlock::text(if out.is_empty() {
                text.to_string()
            } else {
                tail.to_string()
            }));
        }
        out
    }
}

//! Auto-tagging with a vision model.
//!
//! The browser extracts frames locally (no ffmpeg on the server): a single clean image for static
//! stickers, or a left-to-right multi-frame filmstrip for animated stickers (WebM, TGS, animated
//! GIF/WebP). Stickers are sent in small multi-image batches (each sticker paired with its own
//! numbered header) to avoid grid misalignment and low per-sticker resolution. Legacy single
//! contact-sheet requests remain accepted for compatibility.

use std::sync::Arc;
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use oort_agent::ModelClient;
use oort_llm::{ChatRequest, ContentPart, ImageSource, Message, ThinkingConfig, collect_stream};
use oort_storage::stickers::{Sticker, StickerEdit};
use serde::Deserialize;
use serde_json::Value;

use crate::StickerError;
use crate::StickerService;

/// Maximum stickers accepted per tagging request.
pub const SHEET_CELLS: usize = 16;
const MAX_IMAGE_BYTES: usize = 6 * 1024 * 1024;
const MAX_BATCH_BYTES: usize = 8 * 1024 * 1024;
const TIMEOUT: Duration = Duration::from_secs(120);

#[derive(Debug, Deserialize)]
pub struct TagItem {
    /// Sticker id in the pack.
    pub id: String,
    /// Single sticker image or multi-frame filmstrip (`data:image/...;base64,` or bare Base64).
    pub image: String,
    /// True when `image` is a chronological multi-frame filmstrip of an animated sticker.
    #[serde(default)]
    pub animated: bool,
    /// Number of frames in the filmstrip when `animated` is true.
    #[serde(default)]
    pub frames: Option<u8>,
}

#[derive(Debug, Deserialize)]
pub struct TagRequest {
    #[serde(default)]
    pub provider_id: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    /// Preferred: one image (or filmstrip) per sticker in a small batch.
    #[serde(default)]
    pub items: Vec<TagItem>,
    /// Legacy contact sheet: a `data:image/...;base64,` URL or bare Base64 (JPEG or PNG).
    #[serde(default)]
    pub image: Option<String>,
    /// Legacy sticker ids in cell order (#01 first).
    #[serde(default)]
    pub stickers: Vec<String>,
    /// UI language for the labels (`en`, `ja`, `ko`, `zh`).
    #[serde(default)]
    pub lang: Option<String>,
    /// When true, allow the model's emoji to replace an existing emoji on the sticker.
    #[serde(default)]
    pub overwrite_emoji: bool,
}

fn language(code: Option<&str>) -> &'static str {
    match code.unwrap_or("en").split('-').next().unwrap_or("en") {
        "ja" => "Japanese",
        "ko" => "Korean",
        "zh" => "Chinese",
        _ => "English",
    }
}

fn multi_item_system_prompt(lang: &str) -> String {
    format!(
        "You tag chat stickers so they can be searched and picked in a conversation.\n\
         Each sticker is sent as its own image immediately following its header (`Sticker #1`, \
         `Sticker #2`, ...).\n\
         Images marked `animated (N-frame sequence, left to right)` show key frames of an animated \
         sticker in chronological order from left to right: read the motion and transition across \
         frames (e.g. nodding, shaking head, crying, waving, clapping, blinking vs winking, \
         slapping table, or text appearing) rather than judging only one static pose.\n\n\
         Reply with a JSON array ONLY (no extra prose), one object per sticker:\n\
         {{\"n\": 1, \"emoji\": \"😒\", \"label\": \"...\", \"text\": \"...\", \
         \"mood\": [\"...\", \"...\"], \"when\": \"...\"}}\n\n\
         Rules:\n\
         - label: 1-4 words naming the conversational emotion, reaction, or intent \
         (e.g. \"speechless\", \"begging\", \"cheering\", \"facepalm\", \"nodding yes\"). \
         Do NOT describe physical appearance, hair/eye color, clothing, or generic poses \
         (never write things like \"red eyes looking up\" or \"hand on mouth\").\n\
         - text: exact words written inside the sticker (OCR), or \"\" if there is no text.\n\
         - mood: 2-4 short emotion or intent search tags.\n\
         - when: one short phrase saying when to send this sticker in chat.\n\
         - emoji: the single emoji that best fits the sticker's actual expression/emotion. \
         If a hint emoji is given, treat it only as a rough clue and replace it if it does not \
         match what the image shows.\n\
         - Write label, mood, and when in {lang}. Keep text in the original language shown in the \
         sticker."
    )
}

fn sheet_system_prompt(lang: &str) -> String {
    format!(
        "You tag chat stickers so they can be searched and picked in a conversation. The image is \
         a contact sheet: each sticker sits in a numbered cell (#01, #02, ...) in its top-left \
         corner (unnumbered cells are empty). Reply with a JSON array only, one object per \
         numbered cell: {{\"n\": 1, \"emoji\": \"😒\", \"label\": \"...\", \"text\": \"...\", \
         \"mood\": [\"...\", \"...\"], \"when\": \"...\"}}. label: 1-4 words naming the \
         conversational emotion, reaction, or intent (do NOT describe physical appearance like \
         hair/eye color). text: exact words written in the sticker, or \"\". mood: 2-4 short \
         emotion or intent tags for search. when: one short phrase saying when to send it in a \
         chat. emoji: the single emoji that fits best (treat any hint emoji only as a rough clue \
         and replace it when it does not match). Write label, mood and when in {lang}."
    )
}

/// `(media type, base64, decoded_bytes_len)` of an uploaded image.
fn decode_image(image: &str) -> Result<(String, String, usize), StickerError> {
    let (media_type, data) = match image.strip_prefix("data:") {
        Some(rest) => {
            let (head, data) = rest
                .split_once(',')
                .ok_or_else(|| StickerError::BadRequest("invalid data URL".into()))?;
            let mt = head
                .strip_suffix(";base64")
                .ok_or_else(|| StickerError::BadRequest("the image must be Base64".into()))?;
            (mt.to_string(), data.to_string())
        }
        None => ("image/jpeg".to_string(), image.to_string()),
    };
    if !matches!(
        media_type.as_str(),
        "image/jpeg" | "image/png" | "image/webp"
    ) {
        return Err(StickerError::BadRequest(format!(
            "unsupported image type {media_type}"
        )));
    }
    let bytes = STANDARD
        .decode(data.trim())
        .map_err(|_| StickerError::BadRequest("the image is not valid Base64".into()))?;
    if bytes.len() > MAX_IMAGE_BYTES {
        return Err(StickerError::BadRequest("the image is too large".into()));
    }
    Ok((media_type, data, bytes.len()))
}

#[derive(Debug, Default, Deserialize)]
struct Tag {
    n: u32,
    #[serde(default)]
    emoji: String,
    #[serde(default)]
    label: String,
    #[serde(default)]
    text: String,
    #[serde(default)]
    mood: Vec<String>,
    #[serde(default)]
    when: String,
}

/// The tags of a reply: the outermost JSON array, wherever the model put it.
fn parse(reply: &str) -> Result<Vec<Tag>, StickerError> {
    let reply = match reply.trim_start().strip_prefix("<think>") {
        Some(rest) => rest.split_once("</think>").map_or(rest, |(_, r)| r),
        None => reply,
    };
    let (start, end) = reply
        .find('[')
        .zip(reply.rfind(']'))
        .filter(|(s, e)| s < e)
        .ok_or_else(|| StickerError::BadGateway("the model did not return a JSON array".into()))?;
    let items: Vec<Value> = serde_json::from_str(&reply[start..=end])
        .map_err(|e| StickerError::BadGateway(format!("the model returned invalid JSON: {e}")))?;
    Ok(items
        .into_iter()
        .filter_map(|v| serde_json::from_value::<Tag>(v).ok())
        .collect())
}

struct PreparedItem {
    sticker: Sticker,
    media_type: String,
    data: String,
    animated: bool,
    frames: Option<u8>,
}

enum JobPayload {
    Items(Vec<PreparedItem>),
    Sheet {
        cells: Vec<Sticker>,
        media_type: String,
        data: String,
    },
}

/// A checked [`TagRequest`]: up to 16 stickers of a pack and their images.
pub struct TagJob {
    pack_id: String,
    payload: JobPayload,
    lang: Option<String>,
    overwrite_emoji: bool,
}

/// Checks a request before a model is looked up for it.
pub async fn prepare(
    service: &StickerService,
    pack_id: &str,
    req: TagRequest,
) -> Result<TagJob, StickerError> {
    let catalog = service.catalog().await?;
    let payload =
        if !req.items.is_empty() {
            if req.items.len() > SHEET_CELLS {
                return Err(StickerError::BadRequest(format!(
                    "a tagging batch holds 1 to {SHEET_CELLS} stickers"
                )));
            }
            let mut prepared = Vec::with_capacity(req.items.len());
            let mut total_bytes = 0usize;
            for item in req.items {
                let sticker = catalog.get(pack_id, &item.id).cloned().ok_or_else(|| {
                    StickerError::NotFound(format!("sticker {pack_id}/{}", item.id))
                })?;
                let (media_type, data, len) = decode_image(&item.image)?;
                total_bytes = total_bytes.saturating_add(len);
                if total_bytes > MAX_BATCH_BYTES {
                    return Err(StickerError::BadRequest(
                        "the tagging batch images are too large".into(),
                    ));
                }
                prepared.push(PreparedItem {
                    sticker,
                    media_type,
                    data,
                    animated: item.animated,
                    frames: item.frames,
                });
            }
            JobPayload::Items(prepared)
        } else {
            if req.stickers.is_empty() || req.stickers.len() > SHEET_CELLS {
                return Err(StickerError::BadRequest(format!(
                    "a contact sheet holds 1 to {SHEET_CELLS} stickers"
                )));
            }
            let image = req.image.as_deref().ok_or_else(|| {
                StickerError::BadRequest("missing image for sticker tagging".into())
            })?;
            let mut cells = Vec::with_capacity(req.stickers.len());
            for id in &req.stickers {
                cells.push(
                    catalog
                        .get(pack_id, id)
                        .cloned()
                        .ok_or_else(|| StickerError::NotFound(format!("sticker {pack_id}/{id}")))?,
                );
            }
            let (media_type, data, _) = decode_image(image)?;
            JobPayload::Sheet {
                cells,
                media_type,
                data,
            }
        };
    Ok(TagJob {
        pack_id: pack_id.to_string(),
        payload,
        lang: req.lang,
        overwrite_emoji: req.overwrite_emoji,
    })
}

fn build_chat_request(
    payload: &JobPayload,
    model_id: String,
    lang: &str,
) -> (ChatRequest, Vec<Sticker>) {
    match payload {
        JobPayload::Items(items) => {
            let mut parts = Vec::with_capacity(items.len() * 2 + 1);
            parts.push(ContentPart::text(format!(
                "Tag these {} sticker(s) and return a JSON array with n = 1..={}:",
                items.len(),
                items.len()
            )));
            for (i, item) in items.iter().enumerate() {
                let kind = if item.animated {
                    let n = item.frames.unwrap_or(4);
                    format!("animated ({n}-frame sequence, left to right)")
                } else {
                    "static".to_string()
                };
                let hint = match item.sticker.emoji.as_str() {
                    "" => String::new(),
                    e => format!(" · hint emoji: {e}"),
                };
                parts.push(ContentPart::text(format!(
                    "Sticker #{} [{kind}]{hint}",
                    i + 1
                )));
                parts.push(ContentPart::Image {
                    source: ImageSource::Base64 {
                        media_type: item.media_type.clone(),
                        data: item.data.clone(),
                    },
                });
            }
            let mut req = ChatRequest::new(vec![Message::user_parts(parts)])
                .with_model(model_id)
                .with_system(multi_item_system_prompt(lang))
                .with_max_tokens(4096);
            req.thinking = Some(ThinkingConfig::disabled());
            let cells = items.iter().map(|it| it.sticker.clone()).collect();
            (req, cells)
        }
        JobPayload::Sheet {
            cells,
            media_type,
            data,
        } => {
            let hints: Vec<String> = cells
                .iter()
                .enumerate()
                .map(|(i, s)| match s.emoji.as_str() {
                    "" => format!("#{:02}", i + 1),
                    e => format!("#{:02} hint emoji: {e}", i + 1),
                })
                .collect();
            let mut req = ChatRequest::new(vec![Message::user_parts(vec![
                ContentPart::Image {
                    source: ImageSource::Base64 {
                        media_type: media_type.clone(),
                        data: data.clone(),
                    },
                },
                ContentPart::text(format!(
                    "{} numbered cells:\n{}",
                    cells.len(),
                    hints.join("\n")
                )),
            ])])
            .with_model(model_id)
            .with_system(sheet_system_prompt(lang))
            .with_max_tokens(4096);
            req.thinking = Some(ThinkingConfig::disabled());
            (req, cells.clone())
        }
    }
}

/// Tags the job's stickers and stores the result. `model` is a vision model and its id, or
/// `None` for the offline provider.
pub async fn tag(
    service: &StickerService,
    job: TagJob,
    model: Option<(Arc<dyn ModelClient>, String)>,
) -> Result<Vec<Sticker>, StickerError> {
    let TagJob {
        pack_id,
        payload,
        lang,
        overwrite_emoji,
    } = job;
    let (tags, cells): (Vec<Tag>, Vec<Sticker>) = if let Some((model, model_id)) = model {
        let (request, cells) = build_chat_request(&payload, model_id, language(lang.as_deref()));
        let call = async { collect_stream(model.stream(request).await?).await };
        let response = tokio::time::timeout(TIMEOUT, call)
            .await
            .map_err(|_| StickerError::BadGateway("the tagging model timed out".into()))?
            .map_err(|e| StickerError::BadGateway(format!("tagging model: {e}")))?;
        (parse(&response.content)?, cells)
    } else {
        let cells: Vec<Sticker> = match payload {
            JobPayload::Items(items) => items.into_iter().map(|it| it.sticker).collect(),
            JobPayload::Sheet { cells, .. } => cells,
        };
        // The offline provider cannot see: name each sticker after its id.
        let tags = (1..=cells.len() as u32)
            .map(|n| Tag {
                n,
                label: cells[n as usize - 1].id.replace(['_', '-'], " "),
                ..Default::default()
            })
            .collect();
        (tags, cells)
    };

    let mut updated = Vec::new();
    for t in tags {
        let Some(cell) = (t.n as usize).checked_sub(1).and_then(|i| cells.get(i)) else {
            continue;
        };
        let keep = |cur: &str, new: String| -> Option<String> {
            let new = new.trim().to_string();
            (!new.is_empty() || cur.is_empty()).then_some(new)
        };
        let new_emoji: String = t.emoji.trim().chars().take(8).collect();
        let edit = StickerEdit {
            emoji: if cell.emoji.is_empty() || (overwrite_emoji && !new_emoji.is_empty()) {
                Some(new_emoji)
            } else {
                None
            },
            label: keep(&cell.label, t.label),
            text: Some(t.text.trim().to_string()),
            mood: Some(t.mood).filter(|m| !m.is_empty()),
            when: keep(&cell.when, t.when),
            starred: None,
            tagged: Some(true),
        };
        updated.push(
            service
                .store
                .update_sticker(&pack_id, &cell.id, edit)
                .await?,
        );
    }
    service.invalidate();
    if updated.is_empty() {
        return Err(StickerError::BadGateway(
            "the model returned no tags for these stickers".into(),
        ));
    }
    Ok(updated)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_arrays_wherever_they_are() {
        let tags = parse(
            "Sure!\n```json\n[{\"n\":1,\"label\":\"Hi\",\"mood\":[\"a\",\"b\"]},{\"n\":\"bad\"}]\n```",
        )
        .unwrap();
        assert_eq!(tags.len(), 1);
        assert_eq!(tags[0].label, "Hi");
        assert!(parse("no json").is_err());
        assert!(decode_image("data:image/svg+xml;base64,AAAA").is_err());
        assert!(decode_image("data:image/png;base64,iVBORw0KGgo=").is_ok());
    }

    #[test]
    fn multi_item_request_interleaves_headers_and_images() {
        let s1 = Sticker {
            pack_id: "p".into(),
            id: "a".into(),
            file: "a.webm".into(),
            format: "webm".into(),
            label: String::new(),
            emoji: "😒".into(),
            text: String::new(),
            mood: vec![],
            when: String::new(),
            tagged: false,
            starred: false,
            position: 0,
            use_count: 0,
            last_used_at: None,
            updated_at: 0,
        };
        let payload = JobPayload::Items(vec![PreparedItem {
            sticker: s1,
            media_type: "image/jpeg".into(),
            data: "AAAA".into(),
            animated: true,
            frames: Some(4),
        }]);
        let (req, cells) = build_chat_request(&payload, "test-model".into(), "Japanese");
        assert_eq!(cells.len(), 1);
        assert!(req.system.as_deref().unwrap().contains("Japanese"));
        assert!(req.system.as_deref().unwrap().contains("left to right"));
        assert_eq!(req.messages.len(), 1);
        assert_eq!(req.messages[0].content.len(), 3);
    }
}

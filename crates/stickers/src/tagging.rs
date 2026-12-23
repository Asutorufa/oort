//! Auto-tagging with a vision model. The browser extracts one representative frame per sticker
//! (no ffmpeg on the server), lays 16 of them out as a numbered 4×4 contact sheet
//! (1024×1024) and sends it here; one request tags all 16, which keeps hundreds of stickers
//! cheap and their wording consistent. Telegram's own emoji are passed along as hints.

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

/// Stickers per contact sheet.
pub const SHEET_CELLS: usize = 16;
const MAX_SHEET_BYTES: usize = 6 * 1024 * 1024;
const TIMEOUT: Duration = Duration::from_secs(120);

#[derive(Debug, Deserialize)]
pub struct TagRequest {
    #[serde(default)]
    pub provider_id: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    /// The contact sheet: a `data:image/...;base64,` URL or bare Base64 (JPEG or PNG).
    pub image: String,
    /// Sticker ids in cell order (#01 first).
    pub stickers: Vec<String>,
    /// UI language for the labels (`en`, `ja`, `ko`).
    #[serde(default)]
    pub lang: Option<String>,
}

fn language(code: Option<&str>) -> &'static str {
    match code.unwrap_or("en").split('-').next().unwrap_or("en") {
        "ja" => "Japanese",
        "ko" => "Korean",
        "zh" => "Chinese",
        _ => "English",
    }
}

fn system_prompt(lang: &str) -> String {
    format!(
        "You tag chat stickers so they can be searched and picked by an assistant. The image is \
         a 4x4 contact sheet: each sticker sits in a cell numbered #01 to #16 in its top-left \
         corner (unnumbered cells are empty). Reply with a JSON array only, one object per \
         numbered cell: {{\"n\": 1, \"emoji\": \"😒\", \"label\": \"...\", \"text\": \"...\", \
         \"mood\": [\"...\", \"...\"], \"when\": \"...\"}}. label: 1-3 words naming the emotion or \
         action. text: the words written in the sticker exactly as shown, or \"\". mood: 2-4 \
         short emotion or intent tags for search. when: one short phrase saying when to send it \
         in a chat. emoji: the one emoji that fits best (keep the hint emoji when a cell has \
         one). Write label, mood and when in {lang}."
    )
}

/// `(media type, base64)` of the uploaded sheet.
fn sheet(image: &str) -> Result<(String, String), StickerError> {
    let (media_type, data) = match image.strip_prefix("data:") {
        Some(rest) => {
            let (head, data) = rest
                .split_once(',')
                .ok_or_else(|| StickerError::BadRequest("invalid data URL".into()))?;
            let mt = head.strip_suffix(";base64").ok_or_else(|| {
                StickerError::BadRequest("the contact sheet must be Base64".into())
            })?;
            (mt.to_string(), data.to_string())
        }
        None => ("image/jpeg".to_string(), image.to_string()),
    };
    if !matches!(
        media_type.as_str(),
        "image/jpeg" | "image/png" | "image/webp"
    ) {
        return Err(StickerError::BadRequest(format!(
            "unsupported contact sheet type {media_type}"
        )));
    }
    let bytes = STANDARD
        .decode(data.trim())
        .map_err(|_| StickerError::BadRequest("the contact sheet is not valid Base64".into()))?;
    if bytes.len() > MAX_SHEET_BYTES {
        return Err(StickerError::BadRequest(
            "the contact sheet is too large".into(),
        ));
    }
    Ok((media_type, data))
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

/// A checked [`TagRequest`]: up to 16 stickers of a pack and their contact sheet.
pub struct TagJob {
    pack_id: String,
    cells: Vec<Sticker>,
    media_type: String,
    data: String,
    lang: Option<String>,
}

/// Checks a request before a model is looked up for it.
pub async fn prepare(
    service: &StickerService,
    pack_id: &str,
    req: TagRequest,
) -> Result<TagJob, StickerError> {
    if req.stickers.is_empty() || req.stickers.len() > SHEET_CELLS {
        return Err(StickerError::BadRequest(format!(
            "a contact sheet holds 1 to {SHEET_CELLS} stickers"
        )));
    }
    let catalog = service.catalog().await?;
    let mut cells = Vec::new();
    for id in &req.stickers {
        cells.push(
            catalog
                .get(pack_id, id)
                .cloned()
                .ok_or_else(|| StickerError::NotFound(format!("sticker {pack_id}/{id}")))?,
        );
    }
    let (media_type, data) = sheet(&req.image)?;
    Ok(TagJob {
        pack_id: pack_id.to_string(),
        cells,
        media_type,
        data,
        lang: req.lang,
    })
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
        cells,
        media_type,
        data,
        lang,
    } = job;
    let tags: Vec<Tag> = if let Some((model, model_id)) = model {
        let hints: Vec<String> = cells
            .iter()
            .enumerate()
            .map(|(i, s)| match s.emoji.as_str() {
                "" => format!("#{:02}", i + 1),
                e => format!("#{:02} hint emoji: {e}", i + 1),
            })
            .collect();
        let mut request = ChatRequest::new(vec![Message::user_parts(vec![
            ContentPart::Image {
                source: ImageSource::Base64 { media_type, data },
            },
            ContentPart::text(format!(
                "{} numbered cells:\n{}",
                cells.len(),
                hints.join("\n")
            )),
        ])])
        .with_model(model_id)
        .with_system(system_prompt(language(lang.as_deref())))
        .with_max_tokens(4096);
        request.thinking = Some(ThinkingConfig::disabled());
        let call = async { collect_stream(model.stream(request).await?).await };
        let response = tokio::time::timeout(TIMEOUT, call)
            .await
            .map_err(|_| StickerError::BadGateway("the tagging model timed out".into()))?
            .map_err(|e| StickerError::BadGateway(format!("tagging model: {e}")))?;
        parse(&response.content)?
    } else {
        // The offline provider cannot see: name each sticker after its id.
        (1..=cells.len() as u32)
            .map(|n| Tag {
                n,
                label: cells[n as usize - 1].id.replace(['_', '-'], " "),
                ..Default::default()
            })
            .collect()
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
        let edit = StickerEdit {
            // Telegram's own emoji wins over a guess.
            emoji: if cell.emoji.is_empty() {
                Some(t.emoji.trim().chars().take(8).collect())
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
        let tags = parse("Sure!\n```json\n[{\"n\":1,\"label\":\"Hi\",\"mood\":[\"a\",\"b\"]},{\"n\":\"bad\"}]\n```").unwrap();
        assert_eq!(tags.len(), 1);
        assert_eq!(tags[0].label, "Hi");
        assert!(parse("no json").is_err());
        assert!(sheet("data:image/svg+xml;base64,AAAA").is_err());
        assert!(sheet("data:image/png;base64,iVBORw0KGgo=").is_ok());
    }
}

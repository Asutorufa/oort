//! Pictures a tool shows the model: `view_image`, and the image answers of `web_fetch` and
//! `read_file`. Bytes are checked by their signature, never by the name or a header, and go
//! out as [`ToolOutput::images`] (the host stores them; the history keeps a reference).

use std::sync::Arc;

use async_trait::async_trait;
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use oort_agent::{LocalTool, ToolContext, ToolError, ToolOutput};
use oort_llm::ImageSource;
use serde_json::Value;

use super::{BuiltinContext, missing, opt_str, tool_def, utilities};

/// Largest picture shown to the model (providers refuse bigger ones, e.g. Anthropic's 5 MB).
pub const MAX_IMAGE_BYTES: usize = 5 * 1024 * 1024;

/// Resolves local `/api/...` image paths (such as `/api/stickers/<pack>/<id>/file`) for `view_image`.
#[async_trait]
pub trait LocalImageReader: Send + Sync {
    async fn read(&self, api_path: &str) -> Result<Vec<u8>, ToolError>;
}

async fn view_local_api_image(
    ctx: &BuiltinContext,
    api_path: &str,
    label: &str,
) -> Result<ToolOutput, ToolError> {
    let reader = ctx
        .local_images
        .as_ref()
        .ok_or_else(|| missing("local image files"))?;
    let bytes = reader.read(api_path).await?;
    if bytes.len() > MAX_IMAGE_BYTES {
        return Err(too_large(label));
    }
    image_output(label, &bytes)
}

/// The image format of `bytes`, by signature: PNG, JPEG, WebP or GIF.
pub fn sniff_image(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("image/png")
    } else if bytes.starts_with(&[0xff, 0xd8, 0xff]) {
        Some("image/jpeg")
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        Some("image/gif")
    } else if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        Some("image/webp")
    } else {
        None
    }
}

/// Whether a file name looks like a picture (so `read_file` hands it over as one).
pub fn has_image_extension(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    [".png", ".jpg", ".jpeg", ".gif", ".webp"]
        .iter()
        .any(|ext| lower.ends_with(ext))
}

pub(super) fn too_large(label: &str) -> ToolError {
    ToolError::Failed(format!(
        "{label} is larger than {} MB, too large to view",
        MAX_IMAGE_BYTES / (1024 * 1024)
    ))
}

/// A tool output that shows `bytes` to the model, after checking them.
pub fn image_output(label: &str, bytes: &[u8]) -> Result<ToolOutput, ToolError> {
    if bytes.len() > MAX_IMAGE_BYTES {
        return Err(too_large(label));
    }
    let mime = sniff_image(bytes).ok_or_else(|| {
        ToolError::Failed(format!("{label} is not a PNG, JPEG, WebP or GIF image"))
    })?;
    let mut out = ToolOutput::ok(format!(
        "Image {label} ({mime}, {} KB) is attached below.",
        bytes.len().div_ceil(1024)
    ));
    out.images.push(ImageSource::Base64 {
        media_type: mime.to_string(),
        data: STANDARD.encode(bytes),
    });
    Ok(out)
}

/// Reads a workspace picture (local or SSH) and shows it to the model.
pub async fn view_workspace_image(
    ctx: &BuiltinContext,
    root: Option<&str>,
    raw_path: &str,
) -> Result<ToolOutput, ToolError> {
    let ws = ctx.workspace_set()?;
    let (target, rel) = ws.resolve_target(root, raw_path)?;
    let (size, bytes) = target
        .backend
        .read_bytes(rel, MAX_IMAGE_BYTES as u64)
        .await?;
    if size > MAX_IMAGE_BYTES as u64 {
        return Err(too_large(rel));
    }
    image_output(rel, &bytes)
}

pub struct ViewImage {
    pub(super) ctx: BuiltinContext,
}

tool_def!(ViewImage, "view_image", true,
"Look at an image: a PNG, JPEG, WebP or GIF from an http(s) URL, a local `/api/stickers/...` path, a file in the workspace, or a Named Bot's avatar (at most 5 MB). Give exactly one of `url`, `path`, or `bot_id`. The picture is attached to the result for you to see.",
{
    "type": "object",
    "properties": {
        "url": { "type": "string", "description": "http:// or https:// URL of the image, or a local `/api/stickers/<pack>/<id>/file` path" },
        "path": { "type": "string", "description": "image file relative to the workspace root (or `<root>/<path>` in multi-root projects)" },
        "root": { "type": "string", "description": "optional root alias for `path` in a multi-root project" },
        "bot_id": { "type": "string", "description": "Named Bot ID to view its avatar image, or `self` to view your own avatar in a bot session" }
    }
});

async fn view_bot_avatar(ctx: &BuiltinContext, raw_id: &str) -> Result<ToolOutput, ToolError> {
    let trimmed = raw_id.trim();
    let id = if trimmed.eq_ignore_ascii_case("self") {
        ctx.bot_id.as_deref().ok_or_else(|| {
            ToolError::Failed(
                "this session is not a Named Bot session, so `bot_id: \"self\"` has no avatar"
                    .into(),
            )
        })?
    } else {
        trimmed
    };
    let config = ctx
        .config
        .as_ref()
        .ok_or_else(|| missing("bot configuration"))?;
    let preset = config
        .get_preset(id)
        .await
        .map_err(|_| ToolError::Failed(format!("unknown bot `{id}`")))?;
    if !preset.bot.is_bot {
        return Err(ToolError::Failed(format!("`{id}` is not a Named Bot")));
    }
    let name = preset
        .bot
        .display_name
        .as_deref()
        .filter(|n| !n.trim().is_empty())
        .unwrap_or(&preset.name);
    match (
        preset.bot.avatar_kind.as_deref(),
        preset.bot.avatar_ref.as_deref(),
    ) {
        (Some("image"), Some(r)) if r.starts_with("data:") => {
            let (_head, b64) = r.split_once(";base64,").ok_or_else(|| {
                ToolError::Failed(format!("bot `{name}` has an invalid avatar data URL"))
            })?;
            let bytes = STANDARD.decode(b64.trim()).map_err(|_| {
                ToolError::Failed(format!("bot `{name}` has invalid base64 avatar data"))
            })?;
            image_output(&format!("bot avatar ({name})"), &bytes)
        }
        (Some("image"), Some(r)) if r.starts_with("http://") || r.starts_with("https://") => {
            let got = utilities::get(&ctx.web, r, "image/*").await?;
            let (bytes, cut) = utilities::read_body(got.response, MAX_IMAGE_BYTES).await?;
            if cut {
                return Err(too_large(got.url.as_str()));
            }
            image_output(&format!("bot avatar ({name})"), &bytes)
        }
        (Some("image"), Some(r)) if r.trim().starts_with("/api/") => {
            view_local_api_image(ctx, r.trim(), &format!("bot avatar ({name})")).await
        }
        (Some(kind), Some(r)) if !r.trim().is_empty() => Ok(ToolOutput::ok(format!(
            "Bot `{name}` uses a {kind} avatar (`{r}`) rather than an image."
        ))),
        _ => Ok(ToolOutput::ok(format!(
            "Bot `{name}` does not have an avatar configured."
        ))),
    }
}

#[async_trait]
impl LocalTool for ViewImage {
    async fn run(&self, args: Value, ctx: ToolContext) -> Result<ToolOutput, ToolError> {
        let url = opt_str(&args, "url").filter(|s| !s.trim().is_empty());
        let path = opt_str(&args, "path").filter(|s| !s.trim().is_empty());
        let bot_id = opt_str(&args, "bot_id").filter(|s| !s.trim().is_empty());
        let work = async {
            match (url, path, bot_id) {
                (Some(url), None, None) => {
                    let trimmed = url.trim();
                    if trimmed.starts_with("/api/") {
                        view_local_api_image(&self.ctx, trimmed, trimmed).await
                    } else {
                        let got = utilities::get(&self.ctx.web, trimmed, "image/*").await?;
                        let (bytes, cut) =
                            utilities::read_body(got.response, MAX_IMAGE_BYTES).await?;
                        if cut {
                            return Err(too_large(got.url.as_str()));
                        }
                        image_output(got.url.as_str(), &bytes)
                    }
                }
                (None, Some(path), None) => {
                    view_workspace_image(&self.ctx, opt_str(&args, "root"), path).await
                }
                (None, None, Some(bot_id)) => view_bot_avatar(&self.ctx, bot_id).await,
                _ => Err(ToolError::InvalidArguments(
                    "give exactly one of `url`, `path`, or `bot_id`".into(),
                )),
            }
        };
        tokio::select! {
            _ = ctx.cancel.cancelled() => Err(ToolError::Cancelled),
            r = work => r,
        }
    }
}

pub(super) fn tool(ctx: &BuiltinContext) -> Arc<ViewImage> {
    Arc::new(ViewImage { ctx: ctx.clone() })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sniffs_by_signature() {
        assert_eq!(sniff_image(b"\x89PNG\r\n\x1a\nrest"), Some("image/png"));
        assert_eq!(sniff_image(&[0xff, 0xd8, 0xff, 0xe0]), Some("image/jpeg"));
        assert_eq!(sniff_image(b"GIF89a..."), Some("image/gif"));
        assert_eq!(sniff_image(b"RIFF\0\0\0\0WEBPVP8 "), Some("image/webp"));
        assert_eq!(sniff_image(b"<svg xmlns=..."), None);
        assert_eq!(sniff_image(b"RIFF\0\0\0\0WAVE"), None);
    }

    #[test]
    fn image_output_checks_size_and_format() {
        let out = image_output("a.png", b"\x89PNG\r\n\x1a\nrest").unwrap();
        assert!(
            matches!(&out.images[..], [ImageSource::Base64 { media_type, .. }] if media_type == "image/png")
        );
        assert!(
            image_output("a.png", b"text")
                .unwrap_err()
                .to_string()
                .contains("not a PNG")
        );
        let big = vec![0u8; MAX_IMAGE_BYTES + 1];
        assert!(
            image_output("b.png", &big)
                .unwrap_err()
                .to_string()
                .contains("too large")
        );
    }
}

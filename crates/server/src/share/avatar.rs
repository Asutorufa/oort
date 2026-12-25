//! A bot's picture for something that leaves the server: small, and in the file itself. A shared
//! page loads nothing, so a picture at a web address is fetched here, with the same guard as
//! `web_fetch` (no local or private addresses).

use std::io::Cursor;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use image::codecs::jpeg::JpegEncoder;
use image::imageops::FilterType;
use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader, Limits};
use oort_agent::PresetRecord;
use oort_tools::builtin::utilities::{WebFetchOptions, fetch_image};

use crate::bots::{MAX_AVATAR_REF, check_avatar};
use crate::manager::SessionManager;

/// Largest picture read; it is made small afterwards.
const MAX_BYTES: usize = 8 * 1024 * 1024;
/// An SVG cannot be made smaller.
const MAX_SVG_BYTES: usize = 128 * 1024;
const TIMEOUT: Duration = Duration::from_secs(6);
/// The dialog asks for a new preview on every change: the last answer of a site is kept.
const KEEP: Duration = Duration::from_secs(600);
const KEEP_FAILED: Duration = Duration::from_secs(30);

struct Fetched {
    url: String,
    until: Instant,
    picture: Option<String>,
}
static LAST: Mutex<Option<Fetched>> = Mutex::new(None);

/// `avatar_ref` of a bot, with a picture kept elsewhere as a data URL. `None`: it cannot be read.
pub(super) async fn portable(m: &SessionManager, p: &PresetRecord) -> Option<String> {
    let r = p.bot.avatar_ref.as_deref()?.trim();
    if p.bot.avatar_kind.as_deref() != Some("image") || oort_share::is_image_data_url(r) {
        return Some(r.to_string());
    }
    let reg = m.registry();
    if let Some(rest) = r.strip_prefix("/api/attachments/") {
        let id = rest.split(['/', '?']).next()?;
        let a = reg.attachments.get_attachment(id).await.ok()??;
        if a.size_bytes > MAX_BYTES as u64 {
            return None;
        }
        let bytes = reg.attachments.read_attachment(&a).await.ok()?;
        return embed(a.mime_type, bytes).await;
    }
    if let Some(f) = LAST.lock().ok()?.as_ref()
        && f.url == r
        && f.until > Instant::now()
    {
        return f.picture.clone();
    }
    let web = WebFetchOptions {
        timeout: TIMEOUT,
        ..reg.web_fetch().clone()
    };
    let picture = match fetch_image(&web, r, MAX_BYTES).await {
        Ok((media_type, bytes)) => embed(media_type, bytes).await,
        Err(e) => {
            tracing::warn!(error = %e, "a bot's picture cannot be read for sharing");
            None
        }
    };
    let keep = if picture.is_some() { KEEP } else { KEEP_FAILED };
    *LAST.lock().ok()? = Some(Fetched {
        url: r.to_string(),
        until: Instant::now() + keep,
        picture: picture.clone(),
    });
    picture
}

/// Whether importing a file takes this picture: only one in the file itself.
pub(super) fn importable(data_url: &str) -> bool {
    oort_share::is_image_data_url(data_url) && check_avatar(Some("image"), Some(data_url)).is_ok()
}

async fn embed(media_type: String, bytes: Vec<u8>) -> Option<String> {
    if media_type.starts_with("image/svg+xml") {
        return (bytes.len() <= MAX_SVG_BYTES)
            .then(|| oort_share::image_data_url("image/svg+xml", &bytes))?;
    }
    tokio::task::spawn_blocking(move || shrink(&bytes))
        .await
        .ok()?
}

/// The centred square, as small as the app stores uploaded ones (`lib/avatarImage.ts`).
fn shrink(bytes: &[u8]) -> Option<String> {
    let mut reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(12_000);
    limits.max_image_height = Some(12_000);
    limits.max_alloc = Some(256 * 1024 * 1024);
    reader.limits(limits);
    let mut decoder = reader.into_decoder().ok()?;
    // Photos of phones are stored lying on their side.
    let orientation = decoder.orientation().ok();
    let mut img = DynamicImage::from_decoder(decoder).ok()?;
    if let Some(o) = orientation {
        img.apply_orientation(o);
    }
    let side = img.width().min(img.height());
    [256, 128].into_iter().find_map(|max| {
        let size = side.min(max);
        let small = img.resize_to_fill(size, size, FilterType::CatmullRom);
        let mut out = Vec::new();
        let media_type = if small.color().has_alpha() {
            small
                .to_rgba8()
                .write_to(&mut Cursor::new(&mut out), ImageFormat::Png)
                .ok()?;
            "image/png"
        } else {
            let jpeg = JpegEncoder::new_with_quality(&mut out, 90);
            small.to_rgb8().write_with_encoder(jpeg).ok()?;
            "image/jpeg"
        };
        oort_share::image_data_url(media_type, &out).filter(|url| url.len() <= MAX_AVATAR_REF)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{Rgb, RgbImage, Rgba, RgbaImage};

    fn png(img: DynamicImage) -> Vec<u8> {
        let mut out = Vec::new();
        img.write_to(&mut Cursor::new(&mut out), ImageFormat::Png)
            .unwrap();
        out
    }

    #[test]
    fn pictures_become_small_squares() {
        // Noise, so that it does not compress.
        let noise = |x: u32, y: u32| (x.wrapping_mul(2_654_435_761) ^ y.wrapping_mul(40_503)) as u8;
        let wide = RgbImage::from_fn(900, 600, |x, y| Rgb([noise(x, y), noise(y, x), 9]));
        let url = shrink(&png(wide.into())).unwrap();
        assert!(url.starts_with("data:image/jpeg;base64,") && importable(&url));
        let clear = RgbaImage::from_fn(700, 700, |x, y| {
            Rgba([noise(x, y), noise(y, x), noise(x + y, x), noise(y, y)])
        });
        let url = shrink(&png(clear.into())).unwrap();
        assert!(url.starts_with("data:image/png;base64,") && importable(&url));
        assert_eq!(shrink(b"<html>not a picture</html>"), None);
    }
}

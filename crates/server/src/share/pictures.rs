//! Pictures for something that leaves the server: small, and in the file itself. A shared page
//! loads nothing, and a browser may not copy what another site shows, so a picture at a web
//! address is fetched here, with the same guard as `web_fetch` (no local or private addresses).

use std::collections::BTreeMap;
use std::io::Cursor;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use axum::extract::{Json, State};
use image::codecs::jpeg::JpegEncoder;
use image::imageops::FilterType;
use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader, Limits};
use oort_agent::PresetRecord;
use oort_tools::builtin::utilities::{WebFetchOptions, fetch_image};
use serde::{Deserialize, Serialize};
use tokio::sync::Semaphore;

use super::AppState;
use crate::bots::{MAX_AVATAR_REF, check_avatar};
use crate::manager::SessionManager;

/// Largest picture read; it is made small afterwards.
const MAX_BYTES: usize = 8 * 1024 * 1024;
/// An SVG cannot be made smaller.
const MAX_SVG_BYTES: usize = 128 * 1024;
const TIMEOUT: Duration = Duration::from_secs(6);
/// The dialog asks again on every change: the last answers of other sites are kept.
const KEEP: Duration = Duration::from_secs(600);
const KEEP_FAILED: Duration = Duration::from_secs(30);
const KEPT: usize = 32;
/// Unpacked, a picture can take a lot of memory.
static UNPACKING: Semaphore = Semaphore::const_new(2);

/// What a picture is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Use {
    /// The centred square, as small as the app stores uploaded ones (`lib/avatarImage.ts`).
    Face,
    /// All of it, sharp enough for a card at 2x.
    Card,
}

struct Fetched {
    url: String,
    usage: Use,
    until: Instant,
    picture: Option<String>,
}
static FETCHED: Mutex<Vec<Fetched>> = Mutex::new(Vec::new());

/// `avatar_ref` of a bot, with a picture kept elsewhere as a data URL. `None`: it cannot be read.
pub(crate) async fn avatar(m: &SessionManager, p: &PresetRecord) -> Option<String> {
    let r = p.bot.avatar_ref.as_deref()?.trim();
    if p.bot.avatar_kind.as_deref() != Some("image") || oort_share::is_image_data_url(r) {
        return Some(r.to_string());
    }
    portable(m, r, Use::Face).await
}

/// Whether importing a file takes this picture: only one in the file itself.
pub(super) fn importable(data_url: &str) -> bool {
    oort_share::is_image_data_url(data_url) && check_avatar(Some("image"), Some(data_url)).is_ok()
}

#[derive(Debug, Deserialize)]
pub(super) struct Wanted {
    url: String,
}

#[derive(Debug, Serialize)]
pub(super) struct Picture {
    /// `null`: it cannot be read.
    data_url: Option<String>,
}

/// A picture of a card (`media_cards`), which the browser draws.
pub(super) async fn picture(
    State(m): State<AppState>,
    Json(wanted): Json<Wanted>,
) -> Json<Picture> {
    let data_url = portable(&m, wanted.url.trim(), Use::Card).await;
    Json(Picture { data_url })
}

/// Resolves unique non-`data:` Markdown images across `texts` as embedded data URLs within `budget`.
pub(super) async fn markdown_images(
    m: &SessionManager,
    texts: &[&str],
    mut budget: usize,
) -> BTreeMap<String, String> {
    let mut urls = Vec::new();
    for text in texts {
        for url in oort_share::richtext::image_urls(text) {
            if !urls.contains(&url) {
                urls.push(url);
            }
        }
    }
    let mut out = BTreeMap::new();
    for url in urls {
        if let Some(data_url) = portable(m, url.trim(), Use::Card).await
            && data_url.len() <= budget
        {
            budget -= data_url.len();
            out.insert(url, data_url);
        }
    }
    out
}

/// The picture at a web address, among the attachments, in a sticker pack or an avatar pack as a
/// data URL.
async fn portable(m: &SessionManager, r: &str, usage: Use) -> Option<String> {
    let reg = m.registry();
    if let Some(rest) = r.strip_prefix("/api/attachments/") {
        let id = rest.split(['/', '?', '#']).next()?;
        let a = reg.attachments.get_attachment(id).await.ok()??;
        if a.size_bytes > MAX_BYTES as u64 {
            return None;
        }
        let bytes = reg.attachments.read_attachment(&a).await.ok()?;
        return embed(a.mime_type, bytes, usage).await;
    }
    let path = r.split(['?', '#']).next().unwrap_or(r);
    if let Some(bot) = crate::bots::avatar::anchor_bot(path) {
        let anchor = reg.bot_avatars.anchor(bot).await.ok()?;
        return embed(anchor.mime.to_string(), anchor.bytes, usage).await;
    }
    if let Some(rest) = path.strip_prefix("/api/stickers/")
        && let Some(stem) = rest.strip_suffix("/file")
        && let Some((pack, id)) = stem.split_once('/')
        && !pack.is_empty()
        && !id.is_empty()
        && !id.contains('/')
    {
        let (bytes, mime) = reg.stickers.file(pack, id).await.ok()?;
        if bytes.len() > MAX_BYTES {
            return None;
        }
        return embed(mime.to_string(), bytes, usage).await;
    }
    if !r.starts_with("http://") && !r.starts_with("https://") {
        return None;
    }
    if let Ok(mut kept) = FETCHED.lock() {
        kept.retain(|f| f.until > Instant::now());
        if let Some(f) = kept.iter().find(|f| f.url == r && f.usage == usage) {
            return f.picture.clone();
        }
    }
    let web = WebFetchOptions {
        timeout: TIMEOUT,
        ..reg.web_fetch().clone()
    };
    let picture = match fetch_image(&web, r, MAX_BYTES).await {
        Ok((media_type, bytes)) => embed(media_type, bytes, usage).await,
        Err(e) => {
            tracing::warn!(error = %e, "a picture cannot be read for sharing");
            None
        }
    };
    let keep = if picture.is_some() { KEEP } else { KEEP_FAILED };
    if let Ok(mut kept) = FETCHED.lock() {
        if kept.len() >= KEPT {
            kept.remove(0);
        }
        kept.push(Fetched {
            url: r.to_string(),
            usage,
            until: Instant::now() + keep,
            picture: picture.clone(),
        });
    }
    picture
}

async fn embed(media_type: String, bytes: Vec<u8>, usage: Use) -> Option<String> {
    if media_type.starts_with("image/svg+xml") {
        return (bytes.len() <= MAX_SVG_BYTES)
            .then(|| oort_share::image_data_url("image/svg+xml", &bytes))?;
    }
    let _turn = UNPACKING.acquire().await.ok()?;
    tokio::task::spawn_blocking(move || shrink(&bytes, usage))
        .await
        .ok()?
}

fn shrink(bytes: &[u8], usage: Use) -> Option<String> {
    let img = unpack(bytes)?;
    match usage {
        Use::Face => {
            let side = img.width().min(img.height());
            [256, 128].into_iter().find_map(|max| {
                let size = side.min(max);
                let small = img.resize_to_fill(size, size, FilterType::CatmullRom);
                pack(&small).filter(|url| url.len() <= MAX_AVATAR_REF)
            })
        }
        Use::Card if img.width().max(img.height()) > 1000 => {
            pack(&img.resize(1000, 1000, FilterType::CatmullRom))
        }
        Use::Card => pack(&img),
    }
}

fn unpack(bytes: &[u8]) -> Option<DynamicImage> {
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
    Some(img)
}

fn pack(img: &DynamicImage) -> Option<String> {
    let mut out = Vec::new();
    let media_type = if img.color().has_alpha() {
        img.to_rgba8()
            .write_to(&mut Cursor::new(&mut out), ImageFormat::Png)
            .ok()?;
        "image/png"
    } else {
        let jpeg = JpegEncoder::new_with_quality(&mut out, 90);
        img.to_rgb8().write_with_encoder(jpeg).ok()?;
        "image/jpeg"
    };
    oort_share::image_data_url(media_type, &out)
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
        let url = shrink(&png(wide.clone().into()), Use::Face).unwrap();
        assert!(url.starts_with("data:image/jpeg;base64,") && importable(&url));
        let clear = RgbaImage::from_fn(700, 700, |x, y| {
            Rgba([noise(x, y), noise(y, x), noise(x + y, x), noise(y, y)])
        });
        let url = shrink(&png(clear.into()), Use::Face).unwrap();
        assert!(url.starts_with("data:image/png;base64,") && importable(&url));
        assert_eq!(shrink(b"<html>not a picture</html>", Use::Face), None);
    }

    #[test]
    fn pictures_of_cards_keep_their_shape() {
        use base64::Engine as _;
        let size = |w: u32, h: u32| {
            let url = shrink(&png(RgbImage::new(w, h).into()), Use::Card).unwrap();
            let data = url.split_once(";base64,").unwrap().1;
            let bytes = base64::engine::general_purpose::STANDARD
                .decode(data)
                .unwrap();
            let img = unpack(&bytes).unwrap();
            (img.width(), img.height())
        };
        assert_eq!(size(2000, 1000), (1000, 500));
        assert_eq!(size(300, 400), (300, 400));
    }
}

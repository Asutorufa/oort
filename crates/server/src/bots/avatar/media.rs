//! What a file of an avatar pack may be: checked by its bytes, never by its name.

use std::io::Cursor;

use image::ImageReader;
use oort_stickers::pack::{MAX_WEBM_SECONDS, check_webm};
use oort_tools::builtin::images::sniff_image;

/// Largest width or height of a picture.
const MAX_SIDE: u32 = 4096;

/// A checked file: what it is, and how long it plays when it says so.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Media {
    pub ext: &'static str,
    pub mime: &'static str,
    pub duration_ms: Option<u64>,
}

/// The types a pack's files have, by extension.
const TYPES: [(&str, &str); 6] = [
    ("png", "image/png"),
    ("jpg", "image/jpeg"),
    ("webp", "image/webp"),
    ("gif", "image/gif"),
    ("webm", "video/webm"),
    ("mp4", "video/mp4"),
];

pub fn mime_of(file: &str) -> Option<&'static str> {
    let ext = file.rsplit_once('.')?.1;
    TYPES.iter().find(|(e, _)| *e == ext).map(|(_, m)| *m)
}

/// Checks the file of a slot. `still`: it must not move (the anchor).
pub fn check(bytes: &[u8], still: bool) -> Result<Media, String> {
    let of = |mime: &str, duration_ms| {
        let (ext, mime) = *TYPES
            .iter()
            .find(|(_, m)| *m == mime)
            .ok_or("unknown file type")?;
        Ok(Media {
            ext,
            mime,
            duration_ms,
        })
    };
    let ms = |seconds: Option<f64>| {
        seconds
            .filter(|s| s.is_finite() && *s > 0.0)
            .map(|s| (s * 1000.0).round() as u64)
    };
    if let Some(mime) = sniff_image(bytes) {
        if still && moves(mime, bytes) {
            return Err("the anchor must be a still picture, not an animated one".into());
        }
        let (w, h) = ImageReader::new(Cursor::new(bytes))
            .with_guessed_format()
            .map_err(|e| e.to_string())?
            .into_dimensions()
            .map_err(|e| format!("the picture cannot be read: {e}"))?;
        if w == 0 || h == 0 || w > MAX_SIDE || h > MAX_SIDE {
            return Err(format!(
                "the picture is {w}×{h} (at most {MAX_SIDE}×{MAX_SIDE})"
            ));
        }
        return of(mime, None);
    }
    let video = if bytes.starts_with(&[0x1a, 0x45, 0xdf, 0xa3]) {
        Some(("video/webm", check_webm(bytes)?))
    } else if bytes.get(4..8) == Some(b"ftyp") {
        Some(("video/mp4", check_mp4(bytes)?))
    } else {
        None
    };
    match video {
        Some(_) if still => Err("the anchor must be a still picture, not a video".into()),
        Some((mime, seconds)) => of(mime, ms(seconds)),
        None => Err("not a PNG, JPEG, WebP, GIF, WebM or MP4 file (SVG is not supported)".into()),
    }
}

/// Whether a picture may be animated. A GIF counts as one whatever it holds.
fn moves(mime: &str, b: &[u8]) -> bool {
    match mime {
        "image/gif" => true,
        // Chunks: length, type, data, CRC.
        "image/png" => chunks(b, 8, |head| {
            let len = u32::from_be_bytes(head[..4].try_into().ok()?);
            Some((head[4..8].try_into().ok()?, len as usize, 12))
        })
        .any(|(kind, _)| kind == *b"acTL"),
        // RIFF chunks: type, length, data padded to an even size.
        "image/webp" => chunks(b, 12, |head| {
            let len = u32::from_le_bytes(head[4..8].try_into().ok()?) as usize;
            Some((head[..4].try_into().ok()?, len + len % 2, 8))
        })
        .any(|(kind, data)| {
            matches!(&kind, b"ANIM" | b"ANMF")
                // The animation flag of the extended header.
                || (kind == *b"VP8X" && b.get(data).is_some_and(|flags| flags & 0x02 != 0))
        }),
        _ => false,
    }
}

/// Walks chunks with an 8-byte head from `pos`: their type and where their data starts. `parse`
/// gives the type, the length of the data and what there is besides it.
fn chunks<'a>(
    b: &'a [u8],
    mut pos: usize,
    parse: impl Fn(&[u8]) -> Option<([u8; 4], usize, usize)> + 'a,
) -> impl Iterator<Item = ([u8; 4], usize)> + 'a {
    std::iter::from_fn(move || {
        let (kind, len, around) = parse(b.get(pos..pos.checked_add(8)?)?)?;
        let data = pos + 8;
        pos = pos.checked_add(len)?.checked_add(around)?;
        Some((kind, data))
    })
}

/// The boxes of an MP4 (ISO BMFF) in `b`: type and content.
fn boxes(b: &[u8]) -> impl Iterator<Item = ([u8; 4], &[u8])> {
    let mut pos = 0usize;
    std::iter::from_fn(move || {
        let head = b.get(pos..pos.checked_add(8)?)?;
        let kind = head[4..8].try_into().ok()?;
        let (start, len) = match u32::from_be_bytes(head[..4].try_into().ok()?) {
            // To the end of the file.
            0 => (8, b.len() - pos),
            1 => {
                let large = b.get(pos + 8..pos + 16)?;
                let large = u64::from_be_bytes(large.try_into().ok()?);
                (16, usize::try_from(large).ok()?)
            }
            n => (8, n as usize),
        };
        let content = b.get(pos.checked_add(start)?..pos.checked_add(len)?)?;
        pos += len;
        Some((kind, content))
    })
}

/// Checks that an MP4 holds a video that a browser may play, and returns its length in seconds.
fn check_mp4(b: &[u8]) -> Result<Option<f64>, String> {
    let find = |b, wanted: &[u8; 4]| boxes(b).find(|(k, _)| k == wanted).map(|(_, c)| c);
    // HEIC and AVIF pictures are in the same container.
    let brand = b.get(8..12).unwrap_or_default();
    if [&b"heic"[..], b"heix", b"mif1", b"msf1", b"avif", b"avis"].contains(&brand) {
        return Err("HEIC and AVIF pictures are not supported".into());
    }
    let moov = find(b, b"moov").ok_or("not a complete MP4 file (no `moov` box)")?;
    let video = boxes(moov)
        .filter(|(k, _)| k == b"trak")
        .filter_map(|(_, trak)| find(find(trak, b"mdia")?, b"hdlr"))
        .any(|hdlr| hdlr.get(8..12) == Some(b"vide"));
    if !video {
        return Err("the MP4 file has no video".into());
    }
    let seconds = find(moov, b"mvhd").and_then(|h| {
        let int = |at: usize| Some(u32::from_be_bytes(h.get(at..at + 4)?.try_into().ok()?));
        // Version 1 has 64-bit times.
        let (scale, duration) = if *h.first()? == 1 {
            let long = u64::from_be_bytes(h.get(24..32)?.try_into().ok()?);
            (int(20)?, long as f64)
        } else {
            (int(12)?, f64::from(int(16)?))
        };
        (scale > 0).then(|| duration / f64::from(scale))
    });
    match seconds {
        Some(s) if s > MAX_WEBM_SECONDS => Err(format!(
            "video is {s:.1} s long (at most {MAX_WEBM_SECONDS} s)"
        )),
        s => Ok(s),
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    pub fn picture(format: image::ImageFormat) -> Vec<u8> {
        let mut out = Cursor::new(Vec::new());
        image::RgbImage::new(2, 2)
            .write_to(&mut out, format)
            .unwrap();
        out.into_inner()
    }

    fn mp4_box(kind: &[u8; 4], content: &[u8]) -> Vec<u8> {
        let mut out = (content.len() as u32 + 8).to_be_bytes().to_vec();
        out.extend(kind);
        out.extend(content);
        out
    }

    pub fn mp4(handler: &[u8; 4], seconds: u32) -> Vec<u8> {
        let mut mvhd = vec![0u8; 100];
        mvhd[12..16].copy_from_slice(&1000u32.to_be_bytes());
        mvhd[16..20].copy_from_slice(&(seconds * 1000).to_be_bytes());
        let mut hdlr = vec![0u8; 24];
        hdlr[8..12].copy_from_slice(handler);
        let mdia = mp4_box(b"mdia", &mp4_box(b"hdlr", &hdlr));
        let moov = [mp4_box(b"mvhd", &mvhd), mp4_box(b"trak", &mdia)].concat();
        [
            mp4_box(b"ftyp", b"isom\0\0\0\0"),
            mp4_box(b"mdat", b"x"),
            mp4_box(b"moov", &moov),
        ]
        .concat()
    }

    /// `picture` with an animation control chunk after its header.
    fn apng() -> Vec<u8> {
        let png = picture(image::ImageFormat::Png);
        let mut out = png[..33].to_vec();
        out.extend(8u32.to_be_bytes());
        out.extend(b"acTL");
        out.extend([0; 12]);
        out.extend(&png[33..]);
        out
    }

    fn animated_webp() -> Vec<u8> {
        let mut out = b"RIFF\0\0\0\0WEBPVP8X".to_vec();
        out.extend(10u32.to_le_bytes());
        out.extend([0x02, 0, 0, 0, 1, 0, 0, 1, 0, 0]);
        out
    }

    #[test]
    fn takes_pictures_and_videos_by_their_bytes() {
        use image::ImageFormat::*;
        for (format, ext) in [(Png, "png"), (Jpeg, "jpg"), (WebP, "webp")] {
            assert_eq!(check(&picture(format), true).unwrap().ext, ext);
        }
        assert_eq!(check(&picture(Gif), false).unwrap().mime, "image/gif");
        let clip = check(&mp4(b"vide", 3), false).unwrap();
        assert_eq!((clip.mime, clip.duration_ms), ("video/mp4", Some(3000)));
        assert!(check(&mp4(b"soun", 3), false).is_err());
        assert!(check(&mp4(b"vide", 60), false).is_err());
        assert!(check(b"\0\0\0\x18ftypisom\0\0\0\0", false).is_err());
        assert!(check(b"\0\0\0\x18ftypavif\0\0\0\0", false).is_err());
        assert!(check(b"<svg xmlns=\"http://www.w3.org/2000/svg\"/>", false).is_err());
        assert!(check(b"\x89PNG\r\n\x1a\nrest", false).is_err());
    }

    #[test]
    fn the_anchor_is_still() {
        assert!(check(&picture(image::ImageFormat::Gif), true).is_err());
        assert!(check(&mp4(b"vide", 3), true).is_err());
        assert!(moves("image/png", &apng()));
        assert!(check(&apng(), true).unwrap_err().contains("still"));
        assert!(check(&apng(), false).is_ok());
        assert!(check(&animated_webp(), true).unwrap_err().contains("still"));
        // A chunk that claims more than there is ends the walk.
        assert!(!moves(
            "image/png",
            b"\x89PNG\r\n\x1a\n\xff\xff\xff\xffIDAT"
        ));
    }
}

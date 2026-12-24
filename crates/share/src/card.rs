//! PNG share cards: a bundle carried inside the picture of it.
//!
//! The JSON sits in an `iTXt` chunk under [`KEYWORD`]. Many sites re-encode pictures and drop
//! such chunks, so the card is a convenience next to the `.oort-share.json` file.

use crate::ShareError;
use crate::schema::MAX_BUNDLE_BYTES;

pub const KEYWORD: &str = "oort-share-v1";
/// Largest picture read or written.
pub const MAX_CARD_BYTES: usize = 16 * 1024 * 1024;

const SIGNATURE: [u8; 8] = [137, 80, 78, 71, 13, 10, 26, 10];

struct Chunk<'a> {
    kind: [u8; 4],
    data: &'a [u8],
    /// Length, type, data and checksum as they stand in the file.
    raw: &'a [u8],
}

fn bad(why: &str) -> ShareError {
    ShareError::Card(why.into())
}

/// The chunks up to and with `IEND`; whatever follows it is ignored.
fn chunks(png: &[u8]) -> Result<Vec<Chunk<'_>>, ShareError> {
    if png.len() > MAX_CARD_BYTES {
        return Err(ShareError::TooLarge {
            size: png.len(),
            max: MAX_CARD_BYTES,
        });
    }
    let mut rest = png
        .strip_prefix(&SIGNATURE)
        .ok_or_else(|| bad("the file is not a PNG picture"))?;
    let mut out = Vec::new();
    loop {
        let (head, body) = rest
            .split_first_chunk::<8>()
            .ok_or_else(|| bad("the picture is cut off"))?;
        let len = u32::from_be_bytes([head[0], head[1], head[2], head[3]]) as usize;
        let kind = [head[4], head[5], head[6], head[7]];
        if body.len() < 4 || len > body.len() - 4 {
            return Err(bad("the picture is cut off"));
        }
        let data = &body[..len];
        let sum = &body[len..len + 4];
        let mut hasher = crc32fast::Hasher::new();
        hasher.update(&kind);
        hasher.update(data);
        if hasher.finalize().to_be_bytes() != sum {
            return Err(bad("the picture is damaged"));
        }
        if out.is_empty() && &kind != b"IHDR" {
            return Err(bad("the file is not a PNG picture"));
        }
        out.push(Chunk {
            kind,
            data,
            raw: &rest[..12 + len],
        });
        if &kind == b"IEND" {
            return Ok(out);
        }
        rest = &rest[12 + len..];
    }
}

/// The text of `chunk`, if it is one of ours.
fn text_of<'a>(chunk: &Chunk<'a>) -> Option<Result<&'a [u8], ShareError>> {
    let rest = chunk
        .data
        .strip_prefix(KEYWORD.as_bytes())?
        .strip_prefix(b"\0")?;
    match &chunk.kind {
        // keyword \0 compressed method language \0 translated-keyword \0 text
        b"iTXt" => Some((|| {
            let [compressed, _method, rest @ ..] = rest else {
                return Err(bad("its data is damaged"));
            };
            if *compressed != 0 {
                return Err(bad("compressed data is not supported"));
            }
            let mut fields = rest.splitn(3, |b| *b == 0);
            fields.nth(2).ok_or_else(|| bad("its data is damaged"))
        })()),
        b"tEXt" => Some(Ok(rest)),
        _ => None,
    }
}

/// `png` with `json` in it, in place of what it may have carried before.
pub fn encode(png: &[u8], json: &str) -> Result<Vec<u8>, ShareError> {
    let chunks = chunks(png)?;
    let mut data = Vec::with_capacity(KEYWORD.len() + json.len() + 5);
    data.extend_from_slice(KEYWORD.as_bytes());
    // No compression, no language, no translated keyword.
    data.extend_from_slice(&[0, 0, 0, 0, 0]);
    data.extend_from_slice(json.as_bytes());
    let len = u32::try_from(data.len()).map_err(|_| bad("the data is too large"))?;

    let mut out = Vec::with_capacity(png.len() + data.len() + 12);
    out.extend_from_slice(&SIGNATURE);
    for chunk in &chunks {
        if text_of(chunk).is_some() {
            continue;
        }
        out.extend_from_slice(chunk.raw);
        if &chunk.kind == b"IHDR" {
            out.extend_from_slice(&len.to_be_bytes());
            let body = out.len();
            out.extend_from_slice(b"iTXt");
            out.extend_from_slice(&data);
            let sum = crc32fast::hash(&out[body..]);
            out.extend_from_slice(&sum.to_be_bytes());
        }
    }
    Ok(out)
}

/// The JSON a card carries.
pub fn decode(png: &[u8]) -> Result<String, ShareError> {
    let text = chunks(png)?
        .iter()
        .find_map(text_of)
        .ok_or_else(|| bad("the picture carries no Oort data (it may have been re-encoded)"))??;
    if text.len() > MAX_BUNDLE_BYTES {
        return Err(ShareError::TooLarge {
            size: text.len(),
            max: MAX_BUNDLE_BYTES,
        });
    }
    String::from_utf8(text.to_vec()).map_err(|_| bad("its data is not text"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chunk(kind: &[u8; 4], data: &[u8]) -> Vec<u8> {
        let mut out = (data.len() as u32).to_be_bytes().to_vec();
        out.extend_from_slice(kind);
        out.extend_from_slice(data);
        let sum = crc32fast::hash(&out[4..]);
        out.extend_from_slice(&sum.to_be_bytes());
        out
    }

    fn png(extra: &[Vec<u8>]) -> Vec<u8> {
        let mut out = SIGNATURE.to_vec();
        out.extend(chunk(b"IHDR", &[0; 13]));
        for c in extra {
            out.extend_from_slice(c);
        }
        out.extend(chunk(b"IDAT", b"pixels"));
        out.extend(chunk(b"IEND", b""));
        out
    }

    #[test]
    fn carries_text_and_replaces_it() {
        let card = encode(&png(&[]), "{\"名\":\"é\"}").unwrap();
        assert_eq!(decode(&card).unwrap(), "{\"名\":\"é\"}");
        let again = encode(&card, "{}").unwrap();
        assert_eq!(decode(&again).unwrap(), "{}");
        assert_eq!(chunks(&again).unwrap().len(), 4);
        assert_eq!(chunks(&again).unwrap()[2].data, b"pixels");
    }

    #[test]
    fn reads_plain_text_chunks_too() {
        let card = png(&[chunk(b"tEXt", b"oort-share-v1\0{}")]);
        assert_eq!(decode(&card).unwrap(), "{}");
    }

    #[test]
    fn refuses_what_is_not_a_card() {
        let plain = png(&[chunk(b"tEXt", b"Comment\0hi")]);
        assert!(
            decode(&plain)
                .unwrap_err()
                .to_string()
                .contains("re-encoded")
        );
        assert!(decode(b"GIF89a").is_err());
        assert!(decode(&SIGNATURE).is_err());
        let mut card = encode(&png(&[]), "{\"a\":1}").unwrap();
        for cut in 0..card.len() {
            assert!(decode(&card[..cut]).is_err(), "{cut}");
        }
        card[60] ^= 1;
        assert!(decode(&card).unwrap_err().to_string().contains("damaged"));
        // A length that points far past the end.
        let mut huge = png(&[]);
        huge[8..12].copy_from_slice(&u32::MAX.to_be_bytes());
        assert!(decode(&huge).is_err());
        for data in [
            &b"oort-share-v1\0"[..],
            b"oort-share-v1\0\x01\0\0\0x",
            b"oort-share-v1\0\0\0en",
        ] {
            assert!(decode(&png(&[chunk(b"iTXt", data)])).is_err());
        }
    }
}

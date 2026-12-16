//! Application-level Zstd compression for stored message payloads (#231).
//!
//! By default, only `role = 'tool'` payloads with UTF-8 JSON length >= [`ZSTD_MIN_BYTES`]
//! are compressed with Zstd level [`ZSTD_LEVEL`], and only when the compressed representation
//! is strictly smaller than the raw JSON. `user` and `assistant` rows stay plaintext `TEXT`
//! in `content_json` for direct SQL inspection. Decompression reproduces the exact original
//! UTF-8 JSON bytes without re-serialization, preserving prompt prefix cache determinism.

use oort_agent::StoreError;
use oort_llm::{ContentPart, Role};
use sqlx::Row;
use sqlx::sqlite::SqliteRow;

use crate::from_json;

/// Default Zstd compression level.
pub const ZSTD_LEVEL: i32 = 3;

/// Minimum raw UTF-8 JSON byte length before attempting Zstd compression.
pub const ZSTD_MIN_BYTES: usize = 512;

/// Stored payload encoding for a row in `messages` (`messages.content_encoding`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[repr(i64)]
pub enum ContentEncoding {
    /// Uncompressed UTF-8 JSON stored in `messages.content_json`.
    #[default]
    Plain = 0,
    /// Zstd-compressed UTF-8 JSON stored in `messages.content_blob` (`content_json` is `""`).
    Zstd = 1,
}

impl ContentEncoding {
    pub const fn as_i64(self) -> i64 {
        self as i64
    }

    pub fn from_i64(value: i64) -> Result<Self, StoreError> {
        match value {
            0 => Ok(Self::Plain),
            1 => Ok(Self::Zstd),
            other => Err(StoreError::Corrupt(format!(
                "unknown message content_encoding {other}"
            ))),
        }
    }
}

/// Encoded representation ready for `INSERT` / backfill into `messages`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EncodedContent {
    pub encoding: ContentEncoding,
    pub text: String,
    pub blob: Option<Vec<u8>>,
}

/// Encodes a serialized `Vec<ContentPart>` JSON string according to role and threshold.
pub fn encode_message_content(role: Role, raw_json: String) -> EncodedContent {
    if role == Role::Tool
        && raw_json.len() >= ZSTD_MIN_BYTES
        && let Ok(compressed) = zstd::bulk::compress(raw_json.as_bytes(), ZSTD_LEVEL)
        && compressed.len() < raw_json.len()
    {
        return EncodedContent {
            encoding: ContentEncoding::Zstd,
            text: String::new(),
            blob: Some(compressed),
        };
    }
    EncodedContent {
        encoding: ContentEncoding::Plain,
        text: raw_json,
        blob: None,
    }
}

/// Decodes a stored message payload back into its exact original UTF-8 JSON string.
pub fn decode_message_content(
    encoding: ContentEncoding,
    content_json: String,
    content_blob: Option<Vec<u8>>,
) -> Result<String, StoreError> {
    match encoding {
        ContentEncoding::Plain => Ok(content_json),
        ContentEncoding::Zstd => {
            let blob = content_blob.ok_or_else(|| {
                StoreError::Corrupt(
                    "content_encoding=1 (zstd) requires non-null content_blob".into(),
                )
            })?;
            let bytes = zstd::stream::decode_all(blob.as_slice())
                .map_err(|e| StoreError::Corrupt(format!("zstd decode content_blob: {e}")))?;
            String::from_utf8(bytes)
                .map_err(|e| StoreError::Corrupt(format!("content_blob utf-8: {e}")))
        }
    }
}

/// Reads and decodes `content_json` / `content_blob` from a `messages` row into `Vec<ContentPart>`.
pub fn decode_content_parts(row: &SqliteRow) -> Result<Vec<ContentPart>, StoreError> {
    let raw_encoding: i64 = row
        .try_get("content_encoding")
        .unwrap_or(ContentEncoding::Plain.as_i64());
    let encoding = ContentEncoding::from_i64(raw_encoding)?;
    let content_json: String = row.get("content_json");
    let content_blob: Option<Vec<u8>> = row.try_get("content_blob").ok().flatten();
    let raw = decode_message_content(encoding, content_json, content_blob)?;
    from_json(raw, "content_json")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compresses_only_large_tool_payloads_and_roundtrips_byte_identically() {
        let large = format!(
            r#"[{{"type":"tool_result","content":"{}"}}]"#,
            "hello world ".repeat(100)
        );
        assert!(large.len() >= ZSTD_MIN_BYTES);

        // User and assistant stay plain TEXT.
        let u = encode_message_content(Role::User, large.clone());
        assert_eq!(u.encoding, ContentEncoding::Plain);
        assert_eq!(u.text, large);
        assert!(u.blob.is_none());

        let a = encode_message_content(Role::Assistant, large.clone());
        assert_eq!(a.encoding, ContentEncoding::Plain);
        assert_eq!(a.text, large);
        assert!(a.blob.is_none());

        // Small tool payload stays plain TEXT.
        let small = r#"[{"type":"tool_result","content":"ok"}]"#.to_string();
        let t_small = encode_message_content(Role::Tool, small.clone());
        assert_eq!(t_small.encoding, ContentEncoding::Plain);
        assert_eq!(t_small.text, small);
        assert!(t_small.blob.is_none());

        // Large compressible tool payload is Zstd-compressed and round-trips byte-identically.
        let t_large = encode_message_content(Role::Tool, large.clone());
        assert_eq!(t_large.encoding, ContentEncoding::Zstd);
        assert!(t_large.text.is_empty());
        let blob = t_large.blob.as_ref().expect("compressed blob");
        assert!(blob.len() < large.len());
        let restored =
            decode_message_content(t_large.encoding, t_large.text, t_large.blob).unwrap();
        assert_eq!(restored, large);
    }

    #[test]
    fn skips_compression_when_output_is_not_smaller() {
        // High-entropy pseudo-random ASCII bytes (>= 512 bytes) that resist compression.
        let mut state: u64 = 0x9e37_79b9_7f4a_7c15;
        let mut noisy = String::with_capacity(600);
        for _ in 0..600 {
            state = state.wrapping_mul(6364136223846793005).wrapping_add(1);
            let ch = (33 + ((state >> 33) % 90) as u8) as char;
            noisy.push(ch);
        }
        let encoded = encode_message_content(Role::Tool, noisy.clone());
        if encoded.encoding == ContentEncoding::Zstd {
            assert!(encoded.blob.as_ref().unwrap().len() < noisy.len());
        } else {
            assert_eq!(encoded.text, noisy);
        }
    }
}

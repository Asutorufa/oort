//! Sticker pack files: `pack.toml`, media validation (magic bytes and contents), `.zip` import
//! and export. Packs without a `pack.toml` (a zip of media or loose files) get ids from their
//! file names and are left untagged for the tagging model.

use std::collections::BTreeSet;
use std::io::{Cursor, Read, Write};

use oort_storage::stickers::{NewSticker, NewStickerPack, Sticker, StickerPack, valid_id};
use serde::{Deserialize, Serialize};

/// Largest upload (a `.zip` or all files of one request).
pub const MAX_UPLOAD_BYTES: usize = 64 * 1024 * 1024;
/// Largest sum of uncompressed entries read from one `.zip`.
pub const MAX_UNPACKED_BYTES: u64 = 160 * 1024 * 1024;
/// Largest single sticker file.
pub const MAX_FILE_BYTES: usize = 2 * 1024 * 1024;
/// Largest Lottie JSON inside a `.tgs`.
pub const MAX_TGS_JSON_BYTES: usize = 4 * 1024 * 1024;
/// Most stickers in one pack.
pub const MAX_STICKERS: usize = 1000;
/// Longest video sticker.
pub const MAX_WEBM_SECONDS: f64 = 10.0;
/// Largest `pack.toml`.
const MAX_TOML_BYTES: usize = 1024 * 1024;

pub fn mime_type(format: &str) -> &'static str {
    match format {
        "png" => "image/png",
        "webp" => "image/webp",
        "gif" => "image/gif",
        "webm" => "video/webm",
        "tgs" => "application/x-tgsticker",
        _ => "application/octet-stream",
    }
}

fn extension_format(name: &str) -> Option<&'static str> {
    let ext = name.rsplit_once('.')?.1.to_ascii_lowercase();
    Some(match ext.as_str() {
        "png" => "png",
        "webp" => "webp",
        "gif" => "gif",
        "webm" => "webm",
        "tgs" => "tgs",
        _ => return None,
    })
}

/// Whether a file of a folder is part of a pack (and not a README or a license).
pub(super) fn belongs(path: &str) -> bool {
    base_name(path) == "pack.toml" || extension_format(path).is_some()
}

/// The format the bytes really are (by magic bytes), whatever the file is called.
pub fn sniff(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("png")
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        Some("gif")
    } else if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        Some("webp")
    } else if bytes.starts_with(&[0x1a, 0x45, 0xdf, 0xa3]) {
        Some("webm")
    } else if bytes.starts_with(&[0x1f, 0x8b]) {
        Some("tgs")
    } else {
        None
    }
}

/// Checks a sticker file and returns its format: the magic bytes must agree with the name, and
/// `.tgs` / `.webm` contents are inspected (size, JSON, external references, duration).
pub fn validate(name: &str, bytes: &[u8]) -> Result<&'static str, String> {
    if bytes.len() > MAX_FILE_BYTES {
        return Err(format!("{name}: larger than {} KiB", MAX_FILE_BYTES / 1024));
    }
    let format = sniff(bytes).ok_or_else(|| {
        format!("{name}: not a PNG, WebP, GIF, WebM or TGS file (SVG is not supported)")
    })?;
    if let Some(ext) = extension_format(name)
        && ext != format
    {
        return Err(format!("{name}: the file is {format}, not {ext}"));
    }
    match format {
        "tgs" => check_tgs(bytes).map_err(|e| format!("{name}: {e}"))?,
        "webm" => {
            check_webm(bytes).map_err(|e| format!("{name}: {e}"))?;
        }
        _ => {}
    }
    Ok(format)
}

/// The Lottie JSON of a `.tgs` (gzip), within the size limit.
pub fn tgs_json(bytes: &[u8]) -> Result<serde_json::Value, String> {
    let mut json = Vec::new();
    flate2::read::GzDecoder::new(bytes)
        .take(MAX_TGS_JSON_BYTES as u64 + 1)
        .read_to_end(&mut json)
        .map_err(|e| format!("not a valid gzip stream ({e})"))?;
    if json.len() > MAX_TGS_JSON_BYTES {
        return Err(format!(
            "animation is larger than {} MiB uncompressed",
            MAX_TGS_JSON_BYTES / 1024 / 1024
        ));
    }
    serde_json::from_slice(&json).map_err(|e| format!("not valid Lottie JSON ({e})"))
}

fn check_tgs(bytes: &[u8]) -> Result<(), String> {
    let v = tgs_json(bytes)?;
    let obj = v.as_object().ok_or("Lottie JSON must be an object")?;
    if !obj.get("layers").is_some_and(serde_json::Value::is_array)
        || !obj.get("w").is_some_and(serde_json::Value::is_number)
        || !obj.get("h").is_some_and(serde_json::Value::is_number)
    {
        return Err("Lottie JSON needs `w`, `h` and `layers`".into());
    }
    // Image assets and font files are references to other files (or URLs): not allowed.
    if let Some(assets) = obj.get("assets").and_then(serde_json::Value::as_array)
        && assets
            .iter()
            .any(|a| a.get("p").is_some() || a.get("u").is_some())
    {
        return Err("animations with image assets or external references are not allowed".into());
    }
    if let Some(fonts) = obj
        .get("fonts")
        .and_then(|f| f.get("list"))
        .and_then(serde_json::Value::as_array)
        && fonts.iter().any(|f| f.get("fPath").is_some())
    {
        return Err("animations that load fonts are not allowed".into());
    }
    Ok(())
}

// ----- WebM (EBML) ---------------------------------------------------------------------------

/// An element id (its length marker kept, as the specs write them).
fn ebml_id(b: &[u8], pos: usize) -> Option<(u32, usize)> {
    let first = *b.get(pos)?;
    let len = first.leading_zeros() as usize + 1;
    if len > 4 || pos + len > b.len() {
        return None;
    }
    let mut id = 0u32;
    for byte in &b[pos..pos + len] {
        id = (id << 8) | u32::from(*byte);
    }
    Some((id, len))
}

/// An element size (`None` inside for "unknown size").
fn ebml_size(b: &[u8], pos: usize) -> Option<(Option<u64>, usize)> {
    let first = *b.get(pos)?;
    let len = first.leading_zeros() as usize + 1;
    if len > 8 || pos + len > b.len() {
        return None;
    }
    let mut v = u64::from(first) & ((1u64 << (8 - len)) - 1);
    let mut all_ones = v == (1u64 << (8 - len)) - 1;
    for byte in &b[pos + 1..pos + len] {
        v = (v << 8) | u64::from(*byte);
        all_ones &= *byte == 0xff;
    }
    Some((if all_ones { None } else { Some(v) }, len))
}

/// The children of `b[start..end]`: (id, data start, data end).
fn ebml_children(b: &[u8], start: usize, end: usize) -> Vec<(u32, usize, usize)> {
    let mut out = Vec::new();
    let mut pos = start;
    while pos < end && out.len() < 4096 {
        let Some((id, il)) = ebml_id(b, pos) else {
            break;
        };
        let Some((size, sl)) = ebml_size(b, pos + il) else {
            break;
        };
        let data = pos + il + sl;
        let data_end = match size {
            Some(s) => data.saturating_add(s as usize).min(end),
            None => end,
        };
        out.push((id, data, data_end));
        if size.is_none() {
            break;
        }
        pos = data_end;
    }
    out
}

fn ebml_uint(b: &[u8]) -> u64 {
    b.iter().take(8).fold(0, |v, x| (v << 8) | u64::from(*x))
}

fn ebml_float(b: &[u8]) -> Option<f64> {
    match b.len() {
        4 => Some(f64::from(f32::from_be_bytes(b.try_into().ok()?))),
        8 => Some(f64::from_be_bytes(b.try_into().ok()?)),
        _ => None,
    }
}

/// Checks a WebM file and returns its length in seconds, when it says so.
pub fn check_webm(b: &[u8]) -> Result<Option<f64>, String> {
    const EBML: u32 = 0x1A45_DFA3;
    const DOC_TYPE: u32 = 0x4282;
    const SEGMENT: u32 = 0x1853_8067;
    const INFO: u32 = 0x1549_A966;
    const TIMECODE_SCALE: u32 = 0x2A_D7B1;
    const DURATION: u32 = 0x4489;
    let top = ebml_children(b, 0, b.len());
    let header = top
        .iter()
        .find(|(id, ..)| *id == EBML)
        .ok_or("missing EBML header")?;
    let doc_type = ebml_children(b, header.1, header.2)
        .into_iter()
        .find(|(id, ..)| *id == DOC_TYPE)
        .map(|(_, s, e)| {
            String::from_utf8_lossy(&b[s..e])
                .trim_end_matches('\0')
                .to_string()
        });
    if doc_type.as_deref() != Some("webm") {
        return Err("not a WebM file (EBML DocType)".into());
    }
    let segment = top
        .iter()
        .find(|(id, ..)| *id == SEGMENT)
        .ok_or("missing WebM segment")?;
    if let Some(info) = ebml_children(b, segment.1, segment.2)
        .into_iter()
        .find(|(id, ..)| *id == INFO)
    {
        let fields = ebml_children(b, info.1, info.2);
        let scale = fields
            .iter()
            .find(|(id, ..)| *id == TIMECODE_SCALE)
            .map(|(_, s, e)| ebml_uint(&b[*s..*e]))
            .unwrap_or(1_000_000);
        if let Some(duration) = fields
            .iter()
            .find(|(id, ..)| *id == DURATION)
            .and_then(|(_, s, e)| ebml_float(&b[*s..*e]))
        {
            let seconds = duration * scale as f64 / 1e9;
            if seconds > MAX_WEBM_SECONDS {
                return Err(format!(
                    "video is {seconds:.1} s long (at most {MAX_WEBM_SECONDS} s)"
                ));
            }
            return Ok(Some(seconds));
        }
    }
    Ok(None)
}

// ----- pack.toml -----------------------------------------------------------------------------

#[derive(Debug, Serialize, Deserialize)]
pub struct PackToml {
    pub pack: PackMeta,
    #[serde(default)]
    pub stickers: Vec<StickerToml>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct PackMeta {
    pub id: String,
    pub name: String,
    #[serde(default, deserialize_with = "version_string")]
    pub version: String,
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct StickerToml {
    pub id: String,
    pub file: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub label: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub emoji: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub text: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mood: Vec<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub when: String,
}

/// `version = "1"` and `version = 1` both work.
fn version_string<'de, D: serde::Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    Ok(match toml::Value::deserialize(d)? {
        toml::Value::String(s) => s,
        other => other.to_string(),
    })
}

/// One file of an upload: its path inside the zip (or its name) and its bytes.
#[derive(Debug)]
pub struct Entry {
    pub path: String,
    pub bytes: Vec<u8>,
}

/// Reads the files of a `.zip`, refusing traversing paths and enforcing the size limits.
pub fn unzip(bytes: &[u8]) -> Result<Vec<Entry>, String> {
    unzip_within(bytes, MAX_STICKERS * 2 + 16, MAX_UNPACKED_BYTES, |path| {
        if path.ends_with("pack.toml") {
            MAX_TOML_BYTES
        } else {
            MAX_FILE_BYTES
        }
    })
}

/// [`unzip`] with other limits: entries, bytes of them all, and bytes of the one at a path.
pub fn unzip_within(
    bytes: &[u8],
    max_entries: usize,
    max_total: u64,
    max_file: impl Fn(&str) -> usize,
) -> Result<Vec<Entry>, String> {
    let mut zip =
        zip::ZipArchive::new(Cursor::new(bytes)).map_err(|e| format!("not a valid zip: {e}"))?;
    if zip.len() > max_entries {
        return Err(format!("the zip has too many entries ({})", zip.len()));
    }
    let mut total = 0u64;
    let mut out = Vec::new();
    for i in 0..zip.len() {
        let mut file = zip.by_index(i).map_err(|e| format!("zip entry {i}: {e}"))?;
        let raw = file.name().to_string();
        if raw.contains("..") || raw.starts_with('/') || raw.contains('\\') || raw.contains(':') {
            return Err(format!("refusing the zip entry `{raw}` (path traversal)"));
        }
        let Some(path) = file.enclosed_name() else {
            return Err(format!("refusing the zip entry `{raw}` (path traversal)"));
        };
        if file.is_dir() {
            continue;
        }
        let path = path.to_string_lossy().replace('\\', "/");
        // Finder and editor litter.
        if path
            .split('/')
            .any(|s| s.starts_with('.') || s == "__MACOSX")
        {
            continue;
        }
        let limit = max_file(&path);
        let mut data = Vec::new();
        (&mut file)
            .take(limit as u64 + 1)
            .read_to_end(&mut data)
            .map_err(|e| format!("{path}: {e}"))?;
        if data.len() > limit {
            return Err(format!("{path}: larger than {} KiB", limit / 1024));
        }
        total += data.len() as u64;
        if total > max_total {
            return Err(format!(
                "the zip unpacks to more than {} MiB",
                max_total / 1024 / 1024
            ));
        }
        out.push(Entry { path, bytes: data });
    }
    Ok(out)
}

/// A pack or sticker id made from a name: `[A-Za-z0-9_-]`, starting with a letter or digit.
pub fn slug(name: &str, lowercase: bool) -> String {
    let mut s: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                if lowercase { c.to_ascii_lowercase() } else { c }
            } else {
                '_'
            }
        })
        .collect();
    s = s.trim_start_matches(['_', '-']).to_string();
    while s.contains("__") {
        s = s.replace("__", "_");
    }
    s.truncate(48);
    s.trim_end_matches(['_', '-']).to_string()
}

fn base_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

fn stem(name: &str) -> &str {
    name.rsplit_once('.').map_or(name, |(s, _)| s)
}

/// Builds a pack from uploaded files: from its `pack.toml`, or (without one) from every sticker
/// file, named after `fallback_name`.
pub fn build(entries: Vec<Entry>, fallback_name: &str) -> Result<NewStickerPack, String> {
    // A zip of a folder: look inside the folder.
    let toml_entry = entries
        .iter()
        .filter(|e| base_name(&e.path) == "pack.toml")
        .min_by_key(|e| e.path.matches('/').count());
    let root = toml_entry
        .map(|e| e.path.trim_end_matches("pack.toml").to_string())
        .unwrap_or_default();
    match toml_entry {
        Some(t) => {
            let text = std::str::from_utf8(&t.bytes).map_err(|_| "pack.toml is not UTF-8")?;
            let manifest: PackToml = toml::from_str(text).map_err(|e| format!("pack.toml: {e}"))?;
            from_manifest(manifest, &entries, &root)
        }
        None => from_files(entries, fallback_name),
    }
}

fn clean_list(v: Vec<String>) -> Vec<String> {
    v.into_iter()
        .map(|m| m.trim().to_string())
        .filter(|m| !m.is_empty())
        .take(8)
        .collect()
}

fn from_manifest(
    manifest: PackToml,
    entries: &[Entry],
    root: &str,
) -> Result<NewStickerPack, String> {
    let id = manifest.pack.id.trim().to_string();
    if !valid_id(&id) {
        return Err(format!(
            "pack.toml: pack id `{id}` must be 1-64 letters, digits, `_` or `-`"
        ));
    }
    if manifest.stickers.len() > MAX_STICKERS {
        return Err(format!("a pack holds at most {MAX_STICKERS} stickers"));
    }
    if manifest.stickers.is_empty() {
        return Err("pack.toml lists no stickers".into());
    }
    let mut stickers = Vec::new();
    let mut seen = BTreeSet::new();
    for s in manifest.stickers {
        if !valid_id(&s.id) {
            return Err(format!("pack.toml: sticker id `{}` is not valid", s.id));
        }
        if !seen.insert(s.id.clone()) {
            return Err(format!("pack.toml: sticker id `{}` is used twice", s.id));
        }
        if s.file.contains("..") || s.file.starts_with('/') || s.file.contains('\\') {
            return Err(format!("pack.toml: refusing the file path `{}`", s.file));
        }
        let path = format!("{root}{}", s.file);
        let entry = entries
            .iter()
            .find(|e| e.path == path)
            .ok_or_else(|| format!("pack.toml: `{}` is not in the pack", s.file))?;
        let format = validate(&s.file, &entry.bytes)?;
        let mood = clean_list(s.mood);
        let tagged = !s.label.trim().is_empty() || !mood.is_empty() || !s.when.trim().is_empty();
        stickers.push(NewSticker {
            file: format!("{}.{format}", s.id),
            id: s.id,
            format: format.into(),
            label: s.label.trim().into(),
            emoji: s.emoji.trim().into(),
            text: s.text.trim().into(),
            mood,
            when: s.when.trim().into(),
            tagged,
            bytes: Some(entry.bytes.clone()),
        });
    }
    let name = manifest.pack.name.trim();
    Ok(NewStickerPack {
        name: if name.is_empty() {
            id.clone()
        } else {
            name.into()
        },
        id,
        version: Some(manifest.pack.version.trim().to_string())
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| "1".into()),
        builtin: false,
        telegram_set: None,
        stickers,
    })
}

fn from_files(entries: Vec<Entry>, fallback_name: &str) -> Result<NewStickerPack, String> {
    let mut files: Vec<Entry> = entries
        .into_iter()
        .filter(|e| extension_format(&e.path).is_some() || sniff(&e.bytes).is_some())
        .collect();
    if files.is_empty() {
        return Err("no sticker files found (PNG, WebP, GIF, WebM or TGS)".into());
    }
    if files.len() > MAX_STICKERS {
        return Err(format!("a pack holds at most {MAX_STICKERS} stickers"));
    }
    files.sort_by_key(|a| natural_key(&a.path));
    let name = fallback_name.trim();
    let name = if name.is_empty() {
        "Imported stickers"
    } else {
        name
    };
    let mut id = slug(stem(name), true);
    if id.is_empty() {
        id = format!("pack-{}", crate::now_ms());
    }
    let mut seen = BTreeSet::new();
    let mut stickers = Vec::new();
    for (i, e) in files.into_iter().enumerate() {
        let file_name = base_name(&e.path).to_string();
        let format = validate(&file_name, &e.bytes)?;
        let mut sid = slug(stem(&file_name), false);
        if sid.is_empty() {
            sid = format!("s{:03}", i + 1);
        }
        let base = sid.clone();
        let mut n = 2;
        while !seen.insert(sid.clone()) {
            sid = format!("{base}_{n}");
            n += 1;
        }
        stickers.push(NewSticker {
            file: format!("{sid}.{format}"),
            id: sid,
            format: format.into(),
            bytes: Some(e.bytes),
            ..Default::default()
        });
    }
    Ok(NewStickerPack {
        id,
        name: stem(name).to_string(),
        version: "1".into(),
        builtin: false,
        telegram_set: None,
        stickers,
    })
}

/// Sorts `2.webp` before `10.webp`.
fn natural_key(s: &str) -> Vec<(String, u64)> {
    let mut out = Vec::new();
    let mut text = String::new();
    let mut num: Option<u64> = None;
    for c in s.chars() {
        if let Some(d) = c.to_digit(10) {
            num = Some(
                num.unwrap_or(0)
                    .saturating_mul(10)
                    .saturating_add(u64::from(d)),
            );
        } else {
            if let Some(n) = num.take() {
                out.push((std::mem::take(&mut text), n));
            }
            text.push(c);
        }
    }
    out.push((text, num.unwrap_or(0)));
    out
}

/// The `pack.toml` describing a stored pack.
pub fn manifest(pack: &StickerPack, stickers: &[Sticker]) -> Result<String, String> {
    let doc = PackToml {
        pack: PackMeta {
            id: pack.id.clone(),
            name: pack.name.clone(),
            version: pack.version.clone(),
        },
        stickers: stickers
            .iter()
            .map(|s| StickerToml {
                id: s.id.clone(),
                file: s.file.clone(),
                label: s.label.clone(),
                emoji: s.emoji.clone(),
                text: s.text.clone(),
                mood: s.mood.clone(),
                when: s.when.clone(),
            })
            .collect(),
    };
    toml::to_string(&doc).map_err(|e| e.to_string())
}

/// A `.zip` with `pack.toml` and the media files.
pub fn export_zip(manifest: &str, files: &[(String, Vec<u8>)]) -> Result<Vec<u8>, String> {
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let deflated = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);
    // Media is compressed already.
    let stored =
        zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    zip.start_file("pack.toml", deflated)
        .map_err(|e| e.to_string())?;
    zip.write_all(manifest.as_bytes())
        .map_err(|e| e.to_string())?;
    for (name, bytes) in files {
        zip.start_file(name.as_str(), stored)
            .map_err(|e| e.to_string())?;
        zip.write_all(bytes).map_err(|e| e.to_string())?;
    }
    zip.finish()
        .map(Cursor::into_inner)
        .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR";

    fn tgs(json: &str) -> Vec<u8> {
        let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        gz.write_all(json.as_bytes()).unwrap();
        gz.finish().unwrap()
    }

    /// A minimal WebM: EBML header (DocType webm) and a Segment with Info/Duration.
    fn webm(duration_ms: f32) -> Vec<u8> {
        let mut doc = vec![0x42, 0x82, 0x84];
        doc.extend_from_slice(b"webm");
        let mut b = vec![0x1a, 0x45, 0xdf, 0xa3, 0x80 | doc.len() as u8];
        b.extend(doc);
        let mut info = vec![0x44, 0x89, 0x84];
        info.extend_from_slice(&duration_ms.to_be_bytes());
        let mut seg_body = vec![0x15, 0x49, 0xa9, 0x66, 0x80 | info.len() as u8];
        seg_body.extend(info);
        b.extend([0x18, 0x53, 0x80, 0x67, 0x80 | seg_body.len() as u8]);
        b.extend(seg_body);
        b
    }

    #[test]
    fn validates_magic_bytes_and_contents() {
        assert_eq!(validate("a.png", PNG), Ok("png"));
        // The name and the bytes must agree; SVG and unknown files are refused.
        assert!(validate("a.webp", PNG).is_err());
        assert!(validate("a.svg", b"<svg xmlns='http://www.w3.org/2000/svg'/>").is_err());
        assert!(validate("a.png", &vec![0u8; MAX_FILE_BYTES + 1]).is_err());

        let ok = tgs(r#"{"v":"5.7","w":512,"h":512,"layers":[],"assets":[]}"#);
        assert_eq!(validate("a.tgs", &ok), Ok("tgs"));
        let image =
            tgs(r#"{"w":512,"h":512,"layers":[],"assets":[{"id":"i","p":"https://x/y.png"}]}"#);
        assert!(validate("a.tgs", &image).unwrap_err().contains("external"));
        assert!(validate("a.tgs", &tgs("not json")).is_err());
        assert!(validate("a.tgs", &tgs(r#"{"layers":[]}"#)).is_err());
        // A gzip bomb stops at the limit.
        let bomb = tgs(&" ".repeat(MAX_TGS_JSON_BYTES + 10));
        assert!(validate("a.tgs", &bomb).unwrap_err().contains("larger"));

        assert_eq!(validate("a.webm", &webm(3000.0)), Ok("webm"));
        assert!(
            validate("a.webm", &webm(12_000.0))
                .unwrap_err()
                .contains("long")
        );
        let mut matroska = webm(1000.0);
        matroska[8..12].copy_from_slice(b"mkvx");
        assert!(validate("a.webm", &matroska).is_err());
    }

    fn zip_of(files: &[(&str, &[u8])]) -> Vec<u8> {
        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for (name, bytes) in files {
            zip.start_file(*name, zip::write::SimpleFileOptions::default())
                .unwrap();
            zip.write_all(bytes).unwrap();
        }
        zip.finish().unwrap().into_inner()
    }

    #[test]
    fn builds_packs_from_a_manifest_or_from_files() {
        let manifest = r#"
[pack]
id = "cats"
name = "Cat Memes"
version = 2

[[stickers]]
id = "side_eye"
file = "042.png"
label = "呆れ"
emoji = "😒"
mood = ["呆れ", "ツッコミ"]

[[stickers]]
id = "raw"
file = "7.png"
"#;
        let zip = zip_of(&[
            ("cats/pack.toml", manifest.as_bytes()),
            ("cats/042.png", PNG),
            ("cats/7.png", PNG),
            ("__MACOSX/cats/._042.png", b"junk"),
        ]);
        let pack = build(unzip(&zip).unwrap(), "ignored.zip").unwrap();
        assert_eq!(
            (pack.id.as_str(), pack.name.as_str(), pack.version.as_str()),
            ("cats", "Cat Memes", "2")
        );
        assert_eq!(pack.stickers[0].file, "side_eye.png");
        assert!(pack.stickers[0].tagged && !pack.stickers[1].tagged);

        // No manifest: ids from file names in natural order, all untagged.
        let zip = zip_of(&[("10.png", PNG), ("2.png", PNG), ("notes.txt", b"hi")]);
        let pack = build(unzip(&zip).unwrap(), "My Stickers.zip").unwrap();
        assert_eq!(pack.id, "my_stickers");
        let ids: Vec<_> = pack.stickers.iter().map(|s| s.id.as_str()).collect();
        assert_eq!(ids, ["2", "10"]);
        assert!(pack.stickers.iter().all(|s| !s.tagged));

        // A manifest pointing outside the pack is refused, as are traversing zip entries.
        let bad = zip_of(&[(
            "pack.toml",
            b"[pack]\nid=\"x\"\nname=\"x\"\n[[stickers]]\nid=\"a\"\nfile=\"../a.png\"\n",
        )]);
        assert!(
            build(unzip(&bad).unwrap(), "x")
                .unwrap_err()
                .contains("refusing")
        );
        let traversal = zip_of(&[("../evil.png", PNG)]);
        assert!(unzip(&traversal).unwrap_err().contains("traversal"));
    }

    #[test]
    fn exports_what_it_imports() {
        let pack = StickerPack {
            id: "cats".into(),
            name: "Cat Memes".into(),
            version: "1".into(),
            builtin: false,
            plugin_id: None,
            telegram_set: None,
            available: true,
            enabled: true,
            ai_enabled: false,
            position: 1,
            sticker_count: 1,
            tagged_count: 1,
            created_at: 0,
            updated_at: 0,
        };
        let sticker = Sticker {
            pack_id: "cats".into(),
            id: "side_eye".into(),
            file: "side_eye.png".into(),
            format: "png".into(),
            label: "呆れ".into(),
            emoji: "😒".into(),
            text: "それだけ？".into(),
            mood: vec!["呆れ".into()],
            when: "ツッコミに".into(),
            tagged: true,
            starred: false,
            position: 0,
            use_count: 0,
            last_used_at: None,
            updated_at: 0,
        };
        let toml = manifest(&pack, std::slice::from_ref(&sticker)).unwrap();
        let zip = export_zip(&toml, &[("side_eye.png".into(), PNG.to_vec())]).unwrap();
        let back = build(unzip(&zip).unwrap(), "x").unwrap();
        assert_eq!(back.id, "cats");
        assert_eq!(back.stickers[0].text, "それだけ？");
        assert_eq!(back.stickers[0].when, "ツッコミに");
    }

    #[test]
    fn slugs() {
        assert_eq!(slug("Cat Memes!.zip", true), "cat_memes_zip");
        assert_eq!(slug("__ok-1", false), "ok-1");
        assert_eq!(slug("ねこ", true), "");
    }
}

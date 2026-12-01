//! MIME detection for delivered files: magic bytes first, the file name only where the bytes
//! cannot tell (text formats, containers that share a signature).

use super::{sniff_image, text_mime_for_filename};

const DOCX: &str = "application/vnd.openxmlformats-officedocument.wordprocessingml.document";
const XLSX: &str = "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet";
const PPTX: &str = "application/vnd.openxmlformats-officedocument.presentationml.presentation";

fn extension(filename: &str) -> Option<String> {
    let (_, ext) = filename.rsplit_once('.')?;
    let ext = ext.to_ascii_lowercase();
    (!ext.is_empty() && ext.len() <= 8 && ext.bytes().all(|b| b.is_ascii_alphanumeric()))
        .then_some(ext)
}

/// `(mime type, file extension)` of any file; unknown binaries are `application/octet-stream`.
pub fn detect_file(bytes: &[u8], filename: &str) -> (String, String) {
    let known = |mime: &str, ext: &str| (mime.to_string(), ext.to_string());
    let ext = extension(filename);
    if let Some((mime, ext)) = sniff_image(bytes) {
        return known(mime, ext);
    }
    let at = |offset: usize, magic: &[u8]| bytes.get(offset..offset + magic.len()) == Some(magic);
    if at(0, b"%PDF-") {
        return known("application/pdf", "pdf");
    }
    if at(0, b"PK\x03\x04") || at(0, b"PK\x05\x06") {
        return zip_kind(bytes, ext.as_deref());
    }
    if at(0, b"\x1f\x8b") {
        return known("application/gzip", "gz");
    }
    if at(0, b"ID3") || at(0, b"\xff\xfb") || at(0, b"\xff\xf3") {
        return known("audio/mpeg", "mp3");
    }
    if at(0, b"RIFF") && at(8, b"WAVE") {
        return known("audio/wav", "wav");
    }
    if at(0, b"OggS") {
        return known("audio/ogg", "ogg");
    }
    if at(0, b"fLaC") {
        return known("audio/flac", "flac");
    }
    if at(4, b"ftyp") {
        return match bytes.get(8..12) {
            Some(b"M4A " | b"M4B ") => known("audio/mp4", "m4a"),
            Some(b"qt  ") => known("video/quicktime", "mov"),
            Some(b"avif" | b"avis") => known("image/avif", "avif"),
            Some(b"heic" | b"heix" | b"mif1") => known("image/heic", "heic"),
            _ => known("video/mp4", "mp4"),
        };
    }
    if at(0, b"\x1a\x45\xdf\xa3") {
        return if ext.as_deref() == Some("mkv") {
            known("video/x-matroska", "mkv")
        } else {
            known("video/webm", "webm")
        };
    }
    let text = !bytes.iter().take(8192).any(|&b| b == 0) && std::str::from_utf8(bytes).is_ok();
    if text {
        if ext.as_deref() == Some("svg") {
            return known("image/svg+xml", "svg");
        }
        return match text_mime_for_filename(Some(filename)) {
            Some((mime, ext)) => known(mime, ext),
            None => known("text/plain", ext.as_deref().unwrap_or("txt")),
        };
    }
    known("application/octet-stream", ext.as_deref().unwrap_or("bin"))
}

/// Tells Office documents (OOXML) apart from other ZIP archives by the names in the central
/// directory: `[Content_Types].xml` next to the main part of each format.
fn zip_kind(bytes: &[u8], ext: Option<&str>) -> (String, String) {
    let names = zip_names(bytes);
    let has = |n: &str| names.contains(&n.as_bytes());
    let known = |mime: &str, ext: &str| (mime.to_string(), ext.to_string());
    if has("[Content_Types].xml") {
        if has("word/document.xml") {
            return known(DOCX, "docx");
        }
        if has("xl/workbook.xml") {
            return known(XLSX, "xlsx");
        }
        if has("ppt/presentation.xml") {
            return known(PPTX, "pptx");
        }
    }
    known("application/zip", ext.unwrap_or("zip"))
}

/// Entry names of a ZIP archive (empty if its directory cannot be read).
fn zip_names(bytes: &[u8]) -> Vec<&[u8]> {
    const END: &[u8] = b"PK\x05\x06";
    const ENTRY: &[u8] = b"PK\x01\x02";
    let u16_at = |i: usize| {
        bytes
            .get(i..i + 2)
            .map(|b| usize::from(u16::from_le_bytes([b[0], b[1]])))
    };
    let u32_at = |i: usize| {
        bytes
            .get(i..i + 4)
            .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize)
    };
    // The end record is last, after at most a 64 KiB comment.
    let from = bytes.len().saturating_sub(22 + usize::from(u16::MAX));
    let Some(end) = bytes[from..].windows(4).rposition(|w| w == END) else {
        return Vec::new();
    };
    let end = from + end;
    let (Some(count), Some(mut at)) = (u16_at(end + 10), u32_at(end + 16)) else {
        return Vec::new();
    };
    let mut names = Vec::new();
    for _ in 0..count {
        if bytes.get(at..at + 4) != Some(ENTRY) {
            break;
        }
        let (Some(name), Some(extra), Some(comment)) =
            (u16_at(at + 28), u16_at(at + 30), u16_at(at + 32))
        else {
            break;
        };
        let Some(found) = bytes.get(at + 46..at + 46 + name) else {
            break;
        };
        names.push(found);
        at += 46 + name + extra + comment;
    }
    names
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A ZIP with empty stored entries.
    fn zip(names: &[&str]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut directory = Vec::new();
        for name in names {
            let offset = out.len() as u32;
            out.extend_from_slice(b"PK\x03\x04");
            out.extend_from_slice(&[0; 22]);
            out.extend_from_slice(&(name.len() as u16).to_le_bytes());
            out.extend_from_slice(&[0; 2]);
            out.extend_from_slice(name.as_bytes());
            directory.extend_from_slice(b"PK\x01\x02");
            directory.extend_from_slice(&[0; 24]);
            directory.extend_from_slice(&(name.len() as u16).to_le_bytes());
            directory.extend_from_slice(&[0; 12]);
            directory.extend_from_slice(&offset.to_le_bytes());
            directory.extend_from_slice(name.as_bytes());
        }
        let start = out.len() as u32;
        out.extend_from_slice(&directory);
        out.extend_from_slice(b"PK\x05\x06\0\0\0\0");
        out.extend_from_slice(&(names.len() as u16).to_le_bytes());
        out.extend_from_slice(&(names.len() as u16).to_le_bytes());
        out.extend_from_slice(&(directory.len() as u32).to_le_bytes());
        out.extend_from_slice(&start.to_le_bytes());
        out.extend_from_slice(&[0; 2]);
        out
    }

    fn mime(bytes: &[u8], name: &str) -> String {
        detect_file(bytes, name).0
    }

    #[test]
    fn office_documents_are_told_apart_from_archives() {
        for (part, expected) in [
            ("word/document.xml", DOCX),
            ("xl/workbook.xml", XLSX),
            ("ppt/presentation.xml", PPTX),
        ] {
            let bytes = zip(&["[Content_Types].xml", part]);
            // The name does not decide.
            assert_eq!(mime(&bytes, "file.zip"), expected);
        }
        assert_eq!(mime(&zip(&["a.txt"]), "fake.docx"), "application/zip");
        assert_eq!(mime(b"PK\x03\x04garbage", "x.zip"), "application/zip");
    }

    #[test]
    fn magic_bytes_win_over_the_name() {
        assert_eq!(mime(b"%PDF-1.7", "a.txt"), "application/pdf");
        assert_eq!(mime(b"RIFF\0\0\0\0WAVEfmt ", "a"), "audio/wav");
        assert_eq!(mime(b"\0\0\0\x18ftypisom", "a"), "video/mp4");
        assert_eq!(mime(b"<svg/>", "a.svg"), "image/svg+xml");
        assert_eq!(mime(b"a,b\n", "a.csv"), "text/csv");
        assert_eq!(mime(b"hello", "NOTES"), "text/plain");
        assert_eq!(
            detect_file(b"\0\x01\x02", "model.gguf"),
            ("application/octet-stream".into(), "gguf".into())
        );
    }
}

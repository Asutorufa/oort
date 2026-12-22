//! MIME detection for delivered files: magic bytes first, the file name only where the bytes
//! cannot tell (text formats, containers that share a signature).

use std::io::{self, Cursor, Read, Seek, SeekFrom};

use super::{sniff_image, text_mime_for_filename};

/// How much of the start is checked for magic bytes and NULs.
const HEAD_BYTES: u64 = 8192;
/// Most of a ZIP's central directory that is read.
const MAX_ZIP_DIRECTORY: u64 = 8 * 1024 * 1024;

const DOCX: &str = "application/vnd.openxmlformats-officedocument.wordprocessingml.document";
const XLSX: &str = "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet";
const PPTX: &str = "application/vnd.openxmlformats-officedocument.presentationml.presentation";

fn extension(filename: &str) -> Option<String> {
    let (_, ext) = filename.rsplit_once('.')?;
    let ext = ext.to_ascii_lowercase();
    (!ext.is_empty() && ext.len() <= 8 && ext.bytes().all(|b| b.is_ascii_alphanumeric()))
        .then_some(ext)
}

fn read_at(src: &mut (impl Read + Seek), from: u64, max: u64) -> io::Result<Vec<u8>> {
    src.seek(SeekFrom::Start(from))?;
    let mut out = Vec::new();
    src.take(max).read_to_end(&mut out)?;
    Ok(out)
}

/// Whether the whole file is UTF-8 without NULs near the start, read in chunks.
fn is_text(src: &mut (impl Read + Seek), head: &[u8]) -> io::Result<bool> {
    if head.contains(&0) {
        return Ok(false);
    }
    src.seek(SeekFrom::Start(0))?;
    let mut buf = vec![0u8; 64 * 1024];
    // Bytes of a character cut by the end of the previous chunk.
    let mut kept = 0;
    loop {
        let n = src.read(&mut buf[kept..])?;
        if n == 0 {
            return Ok(kept == 0);
        }
        let len = kept + n;
        kept = match std::str::from_utf8(&buf[..len]) {
            Ok(_) => 0,
            Err(e) if e.error_len().is_none() => {
                buf.copy_within(e.valid_up_to()..len, 0);
                len - e.valid_up_to()
            }
            Err(_) => return Ok(false),
        };
    }
}

/// The type of a binary without known magic bytes, by its name. Never a text type: what the
/// model is sent as text is decided by the content.
fn binary_mime_for_extension(ext: &str) -> Option<&'static str> {
    Some(match ext {
        "tar" => "application/x-tar",
        "bz2" | "tbz2" => "application/x-bzip2",
        "xz" | "txz" => "application/x-xz",
        "zst" | "tzst" => "application/zstd",
        "7z" => "application/x-7z-compressed",
        "rar" => "application/vnd.rar",
        "jar" => "application/java-archive",
        "wasm" => "application/wasm",
        "sqlite" | "sqlite3" | "db" => "application/vnd.sqlite3",
        "parquet" => "application/vnd.apache.parquet",
        "doc" => "application/msword",
        "xls" => "application/vnd.ms-excel",
        "ppt" => "application/vnd.ms-powerpoint",
        _ => return None,
    })
}

/// `(mime type, file extension)` of a file the user attached. The content decides whether it
/// is an image, a PDF or text (sent to the model as such); a name never does.
pub(super) fn detect_upload(
    src: &mut (impl Read + Seek),
    filename: Option<&str>,
) -> io::Result<(String, String)> {
    let head = read_at(src, 0, HEAD_BYTES)?;
    if sniff_image(&head).is_none() && !head.starts_with(b"%PDF-") && is_text(src, &head)? {
        let (mime, ext) = text_mime_for_filename(filename).unwrap_or(("text/plain", "txt"));
        return Ok((mime.into(), ext.into()));
    }
    detect_reader(src, filename.unwrap_or_default())
}

/// `(mime type, file extension)` of any file; unknown binaries are `application/octet-stream`.
pub fn detect_file(bytes: &[u8], filename: &str) -> (String, String) {
    detect_reader(&mut Cursor::new(bytes), filename)
        .unwrap_or_else(|_| ("application/octet-stream".into(), "bin".into()))
}

fn detect_reader(src: &mut (impl Read + Seek), filename: &str) -> io::Result<(String, String)> {
    let head = read_at(src, 0, HEAD_BYTES)?;
    if head.starts_with(b"PK\x03\x04") || head.starts_with(b"PK\x05\x06") {
        return zip_kind(src, extension(filename).as_deref());
    }
    if let Some(found) = detect_magic(&head, filename) {
        return Ok(found);
    }
    let ext = extension(filename);
    let known = |mime: &str, ext: &str| (mime.to_string(), ext.to_string());
    if is_text(src, &head)? {
        if ext.as_deref() == Some("svg") {
            return Ok(known("image/svg+xml", "svg"));
        }
        return Ok(match text_mime_for_filename(Some(filename)) {
            Some((mime, ext)) => known(mime, ext),
            None => known("text/plain", ext.as_deref().unwrap_or("txt")),
        });
    }
    let mime = ext
        .as_deref()
        .and_then(binary_mime_for_extension)
        .unwrap_or("application/octet-stream");
    Ok(known(mime, ext.as_deref().unwrap_or("bin")))
}

/// The type the first bytes tell (ZIP containers aside).
fn detect_magic(bytes: &[u8], filename: &str) -> Option<(String, String)> {
    let known = |mime: &str, ext: &str| Some((mime.to_string(), ext.to_string()));
    let ext = extension(filename);
    if let Some((mime, ext)) = sniff_image(bytes) {
        return known(mime, ext);
    }
    let at = |offset: usize, magic: &[u8]| bytes.get(offset..offset + magic.len()) == Some(magic);
    if at(0, b"%PDF-") {
        return known("application/pdf", "pdf");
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
    None
}

/// Tells Office documents (OOXML) apart from other ZIP archives by the names in the central
/// directory: `[Content_Types].xml` next to the main part of each format.
fn zip_kind(src: &mut (impl Read + Seek), ext: Option<&str>) -> io::Result<(String, String)> {
    let names = zip_names(src)?;
    let has = |n: &str| names.iter().any(|name| name == n.as_bytes());
    let known = |mime: &str, ext: &str| Ok((mime.to_string(), ext.to_string()));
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
fn zip_names(src: &mut (impl Read + Seek)) -> io::Result<Vec<Vec<u8>>> {
    const END: &[u8] = b"PK\x05\x06";
    const ENTRY: &[u8] = b"PK\x01\x02";
    let u16_at = |b: &[u8], i: usize| {
        b.get(i..i + 2)
            .map(|b| usize::from(u16::from_le_bytes([b[0], b[1]])))
    };
    // The end record is last, after at most a 64 KiB comment.
    let size = src.seek(SeekFrom::End(0))?;
    let from = size.saturating_sub(22 + u64::from(u16::MAX));
    let tail = read_at(src, from, size - from)?;
    let Some(end) = tail.windows(4).rposition(|w| w == END) else {
        return Ok(Vec::new());
    };
    let (Some(count), Some(start)) = (
        u16_at(&tail, end + 10),
        tail.get(end + 16..end + 20)
            .map(|b| u64::from(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))),
    ) else {
        return Ok(Vec::new());
    };
    let Some(length) = (from + end as u64).checked_sub(start) else {
        return Ok(Vec::new());
    };
    let directory = read_at(src, start, length.min(MAX_ZIP_DIRECTORY))?;
    let mut names = Vec::new();
    let mut at = 0;
    for _ in 0..count {
        if directory.get(at..at + 4) != Some(ENTRY) {
            break;
        }
        let (Some(name), Some(extra), Some(comment)) = (
            u16_at(&directory, at + 28),
            u16_at(&directory, at + 30),
            u16_at(&directory, at + 32),
        ) else {
            break;
        };
        let Some(found) = directory.get(at + 46..at + 46 + name) else {
            break;
        };
        names.push(found.to_vec());
        at += 46 + name + extra + comment;
    }
    Ok(names)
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

    #[test]
    fn uploads_are_typed_by_content_first() {
        let of = |bytes: &[u8], name: Option<&str>| {
            detect_upload(&mut Cursor::new(bytes), name).unwrap().0
        };
        assert_eq!(
            of(b"\x1f\x8b\x08\0", Some("trace.tar.gz")),
            "application/gzip"
        );
        assert_eq!(of(b"\0\x01", Some("a.tar")), "application/x-tar");
        assert_eq!(of(b"\0\x01", None), "application/octet-stream");
        // A name does not turn a binary into text or an image, nor text into a picture.
        assert_eq!(of(b"\0\x01", Some("a.json")), "application/octet-stream");
        assert_eq!(of(b"\0\x01", Some("a.png")), "application/octet-stream");
        assert_eq!(of(b"<svg/>", Some("a.svg")), "application/xml");
        assert_eq!(of(b"ID3 tags explained", Some("notes")), "text/plain");
        assert_eq!(of(b"fn main() {}", Some("a.rs")), "text/x-rust");
        // A character split between two chunks is still text; a cut one at the end is not.
        let mut long = "a".repeat(64 * 1024 - 1).into_bytes();
        long.extend("あ".bytes());
        assert_eq!(of(&long, None), "text/plain");
        long.pop();
        assert_eq!(of(&long, None), "application/octet-stream");
    }
}

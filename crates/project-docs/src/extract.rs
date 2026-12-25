//! Text extraction for project documents (#109): Markdown, plain text, HTML and PDF.

/// A run of text with the provenance its chunks inherit (`Page 3`, `## Auth Flow`, …).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Section {
    /// Empty for plain text, whose chunks get line ranges instead.
    pub locator: String,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Extracted {
    /// `markdown`, `text`, `html` or `pdf`.
    pub kind: &'static str,
    pub mime_type: &'static str,
    pub title: String,
    pub sections: Vec<Section>,
}

const MARKDOWN: &[&str] = &["md", "markdown", "mdx"];
const TEXT: &[&str] = &[
    "txt", "text", "rst", "json", "jsonl", "yaml", "yml", "toml", "csv", "tsv", "log", "ini",
    "xml", "adoc",
];
const HTML: &[&str] = &["html", "htm", "xhtml"];

/// File extensions accepted for upload (anything else must be valid UTF-8 text).
pub fn supported_extensions() -> Vec<&'static str> {
    let mut all: Vec<&str> = [MARKDOWN, TEXT, HTML, &["pdf"]].concat();
    all.sort_unstable();
    all
}

fn extension(filename: &str) -> String {
    std::path::Path::new(filename)
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default()
}

fn stem(filename: &str) -> String {
    std::path::Path::new(filename)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or(filename)
        .to_string()
}

/// Whether a filename looks like it holds secrets (`.env`, keys, certificates, …).
pub fn looks_like_secret(filename: &str) -> bool {
    let name = filename
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(filename)
        .to_ascii_lowercase();
    let ext = extension(&name);
    name == ".env"
        || name.starts_with(".env.")
        || name.ends_with(".env")
        || matches!(
            ext.as_str(),
            "pem" | "key" | "p12" | "pfx" | "jks" | "keystore"
        )
        || matches!(
            name.as_str(),
            "id_rsa" | "id_ed25519" | "id_ecdsa" | "id_dsa" | ".npmrc" | ".pypirc" | ".netrc"
        )
        || name == "credentials.json"
}

fn utf8_text(bytes: &[u8]) -> Result<String, String> {
    if bytes.iter().take(8192).any(|&b| b == 0) {
        return Err(
            "binary file: only text, Markdown, HTML and PDF documents are supported".into(),
        );
    }
    let text = String::from_utf8_lossy(bytes);
    Ok(text
        .strip_prefix('\u{feff}')
        .unwrap_or(&text)
        .replace("\r\n", "\n"))
}

/// The first `#` heading of a Markdown text.
fn markdown_title(text: &str) -> Option<String> {
    text.lines()
        .map(str::trim)
        .find_map(|l| l.strip_prefix("# "))
        .map(|t| t.trim().to_string())
        .filter(|t| !t.is_empty())
}

/// Splits Markdown at `#`–`###` headings outside code fences; each section keeps its heading.
pub fn markdown_sections(text: &str) -> Vec<Section> {
    let mut out = Vec::new();
    let mut locator = String::new();
    let mut buf = String::new();
    let mut fence: Option<&str> = None;
    for line in text.split_inclusive('\n') {
        let trimmed = line.trim_start();
        let marker = if trimmed.starts_with("```") {
            Some("```")
        } else if trimmed.starts_with("~~~") {
            Some("~~~")
        } else {
            None
        };
        if let Some(m) = marker {
            match fence {
                Some(open) if open == m => fence = None,
                None => fence = Some(m),
                _ => {}
            }
        }
        let is_heading = fence.is_none()
            && marker.is_none()
            && ["# ", "## ", "### "].iter().any(|p| trimmed.starts_with(p));
        if is_heading {
            if !buf.trim().is_empty() {
                out.push(Section {
                    locator: std::mem::take(&mut locator),
                    text: std::mem::take(&mut buf),
                });
            }
            buf.clear();
            locator = trimmed.trim_end().to_string();
        }
        buf.push_str(line);
    }
    if !buf.trim().is_empty() {
        out.push(Section { locator, text: buf });
    }
    out
}

fn extract_pdf(bytes: &[u8]) -> Result<Vec<Section>, String> {
    // Guard against unexpected panics on malformed PDFs.
    let pages = std::panic::catch_unwind(|| -> Result<Vec<String>, String> {
        let doc = pdf_oxide::PdfDocument::from_bytes(bytes.to_vec())
            .map_err(|e| format!("could not read this PDF: {e}"))?;
        let count = doc
            .page_count()
            .map_err(|e| format!("could not read this PDF: {e}"))?;
        let mut out = Vec::with_capacity(count);
        for i in 0..count {
            let text = doc
                .extract_text(i)
                .map_err(|e| format!("could not read page {} of this PDF: {e}", i + 1))?;
            out.push(text);
        }
        Ok(out)
    })
    .map_err(|_| "could not parse this PDF".to_string())??;
    let sections: Vec<Section> = pages
        .into_iter()
        .enumerate()
        .filter(|(_, t)| !t.trim().is_empty())
        .map(|(i, text)| Section {
            locator: format!("Page {}", i + 1),
            text,
        })
        .collect();
    if sections.is_empty() {
        return Err("Scanned image-only PDF: no extractable text found.".into());
    }
    Ok(sections)
}

/// The `(kind, mime_type)` a file is indexed as, from its extension.
pub fn classify(filename: &str) -> (&'static str, &'static str) {
    let ext = extension(filename);
    if ext == "pdf" {
        ("pdf", "application/pdf")
    } else if HTML.contains(&ext.as_str()) {
        ("html", "text/html")
    } else if MARKDOWN.contains(&ext.as_str()) {
        ("markdown", "text/markdown")
    } else {
        ("text", "text/plain")
    }
}

/// Extracts the text of an uploaded file, choosing the format by extension.
pub fn extract(filename: &str, bytes: &[u8]) -> Result<Extracted, String> {
    let ext = extension(filename);
    let fallback_title = stem(filename);
    let out = if ext == "pdf" {
        Extracted {
            kind: "pdf",
            mime_type: "application/pdf",
            title: fallback_title,
            sections: extract_pdf(bytes)?,
        }
    } else if HTML.contains(&ext.as_str()) {
        let markdown = oort_tools::builtin::html::to_markdown(&utf8_text(bytes)?, None);
        Extracted {
            kind: "html",
            mime_type: "text/html",
            title: markdown_title(&markdown).unwrap_or(fallback_title),
            sections: markdown_sections(&markdown),
        }
    } else if MARKDOWN.contains(&ext.as_str()) {
        let text = utf8_text(bytes)?;
        Extracted {
            kind: "markdown",
            mime_type: "text/markdown",
            title: markdown_title(&text).unwrap_or(fallback_title),
            sections: markdown_sections(&text),
        }
    } else {
        let text = utf8_text(bytes)?;
        Extracted {
            kind: "text",
            mime_type: "text/plain",
            title: fallback_title,
            sections: vec![Section {
                locator: String::new(),
                text,
            }],
        }
    };
    if out.sections.iter().all(|s| s.text.trim().is_empty()) {
        return Err("the document has no text".into());
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markdown_splits_at_headings_but_not_in_fences() {
        let md =
            "intro\n# Title\nbody\n```\n# not a heading\n```\n## Auth Flow\nrotate\n#### deep\nx\n";
        let s = markdown_sections(md);
        let locs: Vec<&str> = s.iter().map(|s| s.locator.as_str()).collect();
        assert_eq!(locs, vec!["", "# Title", "## Auth Flow"]);
        assert!(s[1].text.contains("# not a heading"));
        assert!(s[2].text.contains("#### deep"));
        assert_eq!(markdown_title(md).as_deref(), Some("Title"));
    }

    #[test]
    fn formats_by_extension() {
        let md = extract("notes.md", b"# Spec\nhello").unwrap();
        assert_eq!((md.kind, md.title.as_str()), ("markdown", "Spec"));
        let txt = extract("data.csv", b"a,b\n1,2\n").unwrap();
        assert_eq!((txt.kind, txt.title.as_str()), ("text", "data"));
        let html = extract(
            "m.html",
            b"<html><body><h1>Manual</h1><p>Webhooks retry.</p></body></html>",
        )
        .unwrap();
        assert_eq!(html.kind, "html");
        assert!(
            html.sections
                .iter()
                .any(|s| s.text.contains("Webhooks retry"))
        );
        assert!(extract("x.bin", &[0, 1, 2]).is_err());
        assert!(extract("empty.txt", b"   \n").is_err());
        assert!(extract("broken.pdf", b"not a pdf").is_err());
    }

    #[test]
    fn secret_names_are_flagged() {
        for n in [
            ".env",
            ".env.local",
            "prod.env",
            "server.pem",
            "tls.key",
            "id_rsa",
        ] {
            assert!(looks_like_secret(n), "{n}");
        }
        for n in ["spec.md", "environment.md", "keys.md"] {
            assert!(!looks_like_secret(n), "{n}");
        }
    }
}

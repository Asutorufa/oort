//! What leaves Oort when something is shared, and what may come back in (#305).
//!
//! Pure transforms without HTTP or a database: a conversation becomes a [`ConversationSnapshot`]
//! ([`conversation`]), a canvas a [`CanvasSnapshot`] ([`canvas`]), and a bot, preset or prompt
//! template a [`ShareBundle`] ([`schema`]). All of them pass through one [`Sanitizer`] while they
//! are built, so everything made from them afterwards (standalone HTML, PNG cards, `/s/{token}`
//! pages) is already clean. The host supplies what only it can read: attachments, live workspace
//! files, and the literal secrets and folders to look for.

pub mod canvas;
pub mod card;
pub mod conversation;
pub mod highlight;
pub mod html;
pub mod markdown;
pub mod richtext;
pub mod sanitize;
pub mod schema;

pub use canvas::CanvasSnapshot;
pub use conversation::ConversationSnapshot;
pub use sanitize::Sanitizer;
pub use schema::{ShareBundle, ShareKind};

use serde::{Deserialize, Serialize};

/// Why something could not be shared or read back.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ShareError {
    #[error("not a share file: {0}")]
    Invalid(String),
    #[error("this share file has format version {0}; this version of Oort reads up to {max}", max = schema::SCHEMA_VERSION)]
    UnsupportedVersion(u64),
    #[error("unsupported kind of share file: `{0}`")]
    UnsupportedKind(String),
    /// A share file describes a persona or a prompt; it never carries something to run.
    #[error("the share file contains `{0}`, which a share file may not carry")]
    Forbidden(String),
    #[error("the share file is too large ({size} bytes; at most {max})")]
    TooLarge { size: usize, max: usize },
    #[error("not a share card: {0}")]
    Card(String),
}

/// Colors of a rendered page.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Theme {
    #[default]
    Light,
    Dark,
}

impl Theme {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Light => "light",
            Self::Dark => "dark",
        }
    }
}

/// Something shared as an immutable page: what a `/s/{token}` link keeps and shows.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", content = "data", rename_all = "snake_case")]
pub enum Snapshot {
    Conversation(ConversationSnapshot),
    Canvas(CanvasSnapshot),
    Bundle(ShareBundle),
}

impl Snapshot {
    pub fn title(&self) -> &str {
        match self {
            Self::Conversation(c) => &c.title,
            Self::Canvas(c) => &c.title,
            Self::Bundle(b) => &b.meta.name,
        }
    }

    pub fn kind(&self) -> &'static str {
        match self {
            Self::Conversation(_) => "conversation",
            Self::Canvas(_) => "canvas",
            Self::Bundle(b) => b.kind.as_str(),
        }
    }

    /// The page as one self-contained HTML document.
    pub fn to_html(&self) -> String {
        match self {
            Self::Conversation(c) => html::conversation(c),
            Self::Canvas(c) => canvas::standalone(c),
            Self::Bundle(b) => html::bundle(b),
        }
    }
}

pub(crate) fn escape_html(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + s.len() / 8);
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
    out
}

/// A picture as a data URL. Only these types are ever embedded: a page shows them as `<img>`,
/// where even an SVG runs no script and loads nothing.
pub fn image_data_url(media_type: &str, bytes: &[u8]) -> Option<String> {
    use base64::Engine as _;
    is_embeddable_image(media_type).then(|| {
        format!(
            "data:{media_type};base64,{}",
            base64::engine::general_purpose::STANDARD.encode(bytes)
        )
    })
}

fn is_embeddable_image(media_type: &str) -> bool {
    matches!(
        media_type,
        "image/png" | "image/jpeg" | "image/webp" | "image/gif" | "image/svg+xml"
    )
}

/// Whether `url` is a base64 data URL of a picture a page may embed.
pub fn is_image_data_url(url: &str) -> bool {
    let Some((media_type, data)) = url
        .strip_prefix("data:")
        .and_then(|rest| rest.split_once(";base64,"))
    else {
        return false;
    };
    is_embeddable_image(media_type)
        && !data.is_empty()
        && data
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"+/=".contains(&b))
}

/// `{title}` as a file name: lower-case words joined by `-` (or `conversation`).
pub fn file_stem(title: &str) -> String {
    let mut out = String::new();
    let mut dash = false;
    for ch in title.chars() {
        if ch.is_alphanumeric() {
            if dash && !out.is_empty() {
                out.push('-');
            }
            dash = false;
            out.extend(ch.to_lowercase());
        } else {
            dash = true;
        }
        if out.chars().count() >= 80 {
            break;
        }
    }
    if out.is_empty() {
        "conversation".into()
    } else {
        out
    }
}

pub(crate) fn iso(ms: i64) -> String {
    chrono::DateTime::from_timestamp_millis(ms)
        .map(|d| d.to_rfc3339_opts(chrono::SecondsFormat::Secs, true))
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_names() {
        assert_eq!(file_stem("SQLite: schema & FTS5"), "sqlite-schema-fts5");
        assert_eq!(file_stem("  ** "), "conversation");
        assert_eq!(file_stem("日本語 タイトル"), "日本語-タイトル");
    }

    #[test]
    fn only_pictures_are_embedded() {
        let png = image_data_url("image/png", b"x").unwrap();
        assert!(is_image_data_url(&png));
        assert_eq!(image_data_url("text/html", b"x"), None);
        for bad in [
            "data:text/html;base64,eA==",
            "data:image/png;base64,",
            "data:image/png;base64,x\" onerror=\"y",
            "https://example.com/a.png",
        ] {
            assert!(!is_image_data_url(bad), "{bad}");
        }
    }
}

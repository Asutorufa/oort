//! Standalone pages of a conversation and of a share file. One file without scripts of its own
//! that opens offline; canvases run in sandboxed frames inside it.

use std::fmt::Write as _;

use crate::canvas::{self, CanvasSnapshot, Fit};
use crate::conversation::{Block, Bot, ConversationSnapshot, Source, Speaker, Table, Turn};
use crate::richtext::{self, Diagrams, Images};
use crate::schema::{AgentPayload, Payload, ShareBundle, ShareKind};
use crate::{Look, date, escape_html as esc, highlight, is_image_data_url, style};

/// What the chat has no rule for: the page around it. The widths and gaps are those of
/// `.thread-inner`.
const PAGE_CSS: &str = "main{max-width:760px;margin:0 auto;padding:32px 24px 40px;display:flex;flex-direction:column;gap:24px}\
header h1{font-size:19px;line-height:1.35;font-weight:650;letter-spacing:-.015em;overflow-wrap:anywhere}\
.meta{color:var(--text-muted);font-size:12.5px;margin:4px 0 0}\
header{padding-bottom:16px;border-bottom:1px solid var(--border-subtle)}\
.assistant-body>*{min-width:0;max-width:100%}\
.tl-row{cursor:default}summary.tl-row{cursor:pointer}\
.sources{font-size:12px;color:var(--text-muted);margin:0;padding-left:22px}.sources a{color:var(--text-secondary)}\
math{font-size:1.2em}\
figure{margin:0;border:1px solid var(--border-default);border-radius:var(--radius-lg);overflow:hidden;background:var(--bg-surface)}\
figcaption{display:flex;align-items:center;gap:8px;padding:9px 14px;font-size:13px;font-weight:600;color:var(--text-primary);border-bottom:1px solid var(--border-subtle);overflow-wrap:anywhere}\
.kind{padding:1px 6px;border-radius:999px;font:600 10.5px/1.6 var(--mono);text-transform:uppercase;background:var(--bg-muted);color:var(--text-secondary)}\
figure iframe{display:block;width:100%;border:0;background:var(--bg-canvas)}\
figure>img{display:block;max-width:100%;max-height:640px;height:auto;margin:0 auto}figure>.markdown{padding:14px 18px;background:var(--bg-canvas)}figure>pre{margin:0;padding:12px 16px}\
.widget-picture{display:block;max-width:100%;height:auto}\
.widget-scroll{overflow-x:auto}\
.table-scroll{overflow:auto;max-height:440px;background:var(--bg-canvas)}.table-scroll table{border-collapse:separate;border-spacing:0;width:100%;font-size:13px;font-variant-numeric:tabular-nums}\
.table-scroll th{position:sticky;top:0;text-align:left;font-size:11.5px;font-weight:500;letter-spacing:.02em;color:var(--text-muted);background:var(--bg-surface);padding:8px 12px;white-space:nowrap;border-bottom:1px solid var(--border-subtle)}\
.table-scroll td{padding:10px 12px;line-height:1.5;min-width:4.5em;color:var(--text-secondary);overflow-wrap:break-word}.table-scroll tr+tr td{border-top:1px solid var(--border-subtle)}\
.table-scroll td.short{white-space:nowrap}.table-scroll td.long{min-width:12em}.table-scroll td:first-child{font-weight:500;color:var(--text-primary)}\
.table-scroll th:first-child,.table-scroll td:first-child{padding-left:16px}.table-scroll th:last-child,.table-scroll td:last-child{padding-right:16px}\
.table-scroll .detail td{font-weight:400;font-size:12.5px;color:var(--text-secondary);background:var(--bg-surface)}.detail div{position:sticky;left:16px;width:fit-content;max-width:min(640px,80vw);white-space:pre-wrap;overflow-wrap:anywhere}\
.photo{max-width:min(320px,100%);max-height:280px;border-radius:12px;display:block}.assistant-body>.photo{max-width:100%;max-height:520px}\
.note{border:1px dashed var(--border-default);border-radius:var(--radius);padding:8px 12px;color:var(--text-muted);font-size:12.5px}\
footer{padding-top:14px;border-top:1px solid var(--border-subtle);color:var(--text-muted);font-size:12px}\
.persona{display:flex;gap:16px;align-items:center}main>p{margin:0}h2{font-size:15px}\
dl{display:grid;grid-template-columns:max-content 1fr;gap:6px 18px;margin:0;font-size:13px}dt{color:var(--text-muted)}dd{margin:0;overflow-wrap:anywhere}\
section.part{display:flex;flex-direction:column;gap:8px}\
.prompt{background:var(--bg-surface);border:1px solid var(--border-subtle);border-radius:var(--radius-lg);padding:12px 14px;margin:0;font:inherit;overflow-wrap:anywhere}\
@media (max-width:767px){main{padding:20px 14px 32px;gap:18px}.row-assistant{gap:10px}.widget-picture{min-width:520px}.bubble.user{max-width:88%}}\
@media print{main{max-width:none;padding:0}.table-scroll{max-height:none}details{break-inside:avoid}}";

pub(crate) fn page(title: &str, look: Look, css: &str, body: &str) -> String {
    let timeline = if body.contains("class=\"tl") {
        style::timeline_css()
    } else {
        ""
    };
    let script = if body.contains(" data-max=\"") {
        canvas::FRAME_SCRIPT
    } else {
        ""
    };
    format!(
        "<!doctype html>\n<html lang=\"{lang}\" {attributes}>\n<head>\n<meta charset=\"utf-8\">\n\
         <meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">\n\
         <meta name=\"generator\" content=\"Oort\">\n<meta name=\"referrer\" content=\"no-referrer\">\n\
         <title>{title}</title>\n<style>:root{{{vars}}}{message}{timeline}{shared}{PAGE_CSS}{css}</style>\n{script}</head>\n<body>\n\
         <main>\n{body}</main>\n</body>\n</html>\n",
        lang = look.lang.as_str(),
        attributes = look.attributes(),
        title = esc(title),
        vars = look.variables(),
        message = style::message_css(),
        shared = style::PAGE_CSS,
    )
}

/// The brand mark, as next to an answer in the chat (`OortMark`).
const MARK: &str = "<svg width=\"18\" height=\"18\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"currentColor\" stroke-linecap=\"round\" aria-hidden=\"true\">\
<path d=\"M18.364 5.636A9 9 0 0 0 5.636 18.364\" stroke-width=\"2.4\"/><path d=\"M5.636 18.364A9 9 0 0 0 18.364 5.636\" stroke-width=\"2.4\" stroke-opacity=\".32\"/>\
<path d=\"M15.182 8.818A4.5 4.5 0 0 1 8.818 15.182\" stroke-width=\"2.2\"/></svg>";

const CHEVRON: &str = "<span class=\"tl-chev\"><svg width=\"14\" height=\"14\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"currentColor\" stroke-width=\"1.8\" stroke-linecap=\"round\" stroke-linejoin=\"round\" aria-hidden=\"true\"><path d=\"m9 6 6 6-6 6\"/></svg></span>";

/// The icons a bot can pick (`AVATAR_ICONS`), as they are in `web/src/brand/`.
const AVATAR_ICONS: [(&str, &str); 9] = [
    (
        "spark",
        r#"<path d="M12 3.5 13.8 9a1.5 1.5 0 0 0 1 1l5.7 1.9-5.7 1.9a1.5 1.5 0 0 0-1 1L12 20.5l-1.8-5.7a1.5 1.5 0 0 0-1-1L3.5 12l5.7-1.9a1.5 1.5 0 0 0 1-1Z"/>"#,
    ),
    (
        "bot",
        r#"<rect x="4.5" y="8" width="15" height="11" rx="3"/><path d="M12 4.5V8M9.25 13h.01M14.75 13h.01M9.5 16h5M2.5 12.5v3M21.5 12.5v3"/>"#,
    ),
    (
        "sun",
        r#"<circle cx="12" cy="12" r="4"/><path d="M12 2.5v2M12 19.5v2M4.6 4.6l1.4 1.4M18 18l1.4 1.4M2.5 12h2M19.5 12h2M4.6 19.4 6 18M18 6l1.4-1.4"/>"#,
    ),
    (
        "globe",
        r#"<circle cx="12" cy="12" r="8.5"/><path d="M3.5 12h17M12 3.5c2.4 2.3 3.6 5.1 3.6 8.5s-1.2 6.2-3.6 8.5c-2.4-2.3-3.6-5.1-3.6-8.5S9.6 5.8 12 3.5Z"/>"#,
    ),
    (
        "brain",
        r#"<path d="M9 4.5a3 3 0 0 0-3 3v.2A3.2 3.2 0 0 0 4.5 13a3.3 3.3 0 0 0 2 5.5A3 3 0 0 0 12 19.5v-12a3 3 0 0 0-3-3ZM15 4.5a3 3 0 0 1 3 3v.2a3.2 3.2 0 0 1 1.5 5.3 3.3 3.3 0 0 1-2 5.5A3 3 0 0 1 12 19.5"/>"#,
    ),
    (
        "star",
        r#"<path d="m12 3.8 2.5 5.1 5.6.8-4.1 4 1 5.6-5-2.7-5 2.7 1-5.6-4.1-4 5.6-.8Z"/>"#,
    ),
    (
        "mail",
        r#"<rect x="3.5" y="5.5" width="17" height="13" rx="2.5"/><path d="m4.5 7.5 7.5 5.5 7.5-5.5"/>"#,
    ),
    (
        "calendar",
        r#"<rect x="3.5" y="5" width="17" height="15" rx="2.5"/><path d="M3.5 10h17M8 3v4M16 3v4"/>"#,
    ),
    (
        "notebook",
        r#"<path d="M5 4.5h11.5a2 2 0 0 1 2 2v13H7a2 2 0 0 1-2-2Z"/><path d="M5 17.5a2 2 0 0 1 2-2h11.5M9 8.5h6"/>"#,
    ),
];

/// A bot's round avatar (`BotAvatar`): its emoji, icon or picture, else its initial. A picture is
/// in the page once, however many answers there are: see [`face_css`].
fn avatar(name: &str, kind: Option<&str>, reference: Option<&str>, size: u32) -> String {
    let font = size / 2;
    let reference = reference.map(str::trim).filter(|r| !r.is_empty());
    let icon = |r: &str| AVATAR_ICONS.iter().find(|(id, _)| *id == r);
    let (class, shown) = match (kind, reference) {
        (Some("image"), Some(url)) if is_image_data_url(url) => (" face", String::new()),
        (Some("emoji"), Some(e)) => ("", esc(e)),
        (kind, r) => match r.filter(|_| kind == Some("icon")).and_then(icon) {
            Some((_, paths)) => {
                let px = (size * 52 + 50) / 100;
                let svg = format!(
                    "<svg width=\"{px}\" height=\"{px}\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"currentColor\" \
                     stroke-width=\"1.6\" stroke-linecap=\"round\" stroke-linejoin=\"round\">{paths}</svg>"
                );
                ("", svg)
            }
            None => {
                let first = name.trim().chars().take(1).flat_map(char::to_uppercase);
                ("", esc(&first.collect::<String>()))
            }
        },
    };
    format!(
        "<span class=\"bot-avatar{class}\" style=\"width:{size}px;height:{size}px;font-size:{font}px\" aria-hidden=\"true\">{shown}</span>"
    )
}

/// The rule that shows the picture of the page's one bot.
fn face_css(kind: Option<&str>, reference: Option<&str>) -> String {
    match (kind, reference.map(str::trim)) {
        (Some("image"), Some(url)) if is_image_data_url(url) => {
            format!(".face{{background:url(\"{url}\") center/cover no-repeat}}")
        }
        _ => String::new(),
    }
}

/// A conversation as one HTML file.
pub fn conversation(c: &ConversationSnapshot) -> String {
    let mut body = String::new();
    if c.show_header {
        let mut meta = Vec::new();
        if let Some(model) = &c.model {
            meta.push(esc(model));
        }
        meta.push(date(c.created_at));
        let _ = writeln!(
            body,
            "<header><h1>{}</h1><p class=\"meta\">{}</p></header>",
            esc(&c.title),
            meta.join(" · ")
        );
    }
    for t in &c.turns {
        turn(&mut body, t, c.bot.as_ref(), &c.diagrams, &c.images);
    }
    if c.show_footer {
        let _ = writeln!(
            body,
            "<footer>Shared from Oort · {}</footer>",
            date(c.exported_at)
        );
    }
    let face = c
        .bot
        .as_ref()
        .map(|b| face_css(b.avatar_kind.as_deref(), b.avatar_ref.as_deref()));
    page(&c.title, c.look, &face.unwrap_or_default(), &body)
}

fn turn(out: &mut String, t: &Turn, bot: Option<&Bot>, diagrams: &Diagrams, images: &Images) {
    if t.role == Speaker::User {
        out.push_str("<section class=\"row-user\">\n");
        for b in &t.blocks {
            block(out, b, t.role, diagrams, images);
        }
        out.push_str("</section>\n");
        return;
    }
    out.push_str("<section class=\"row-assistant\">");
    let _ = match bot {
        Some(b) => write!(
            out,
            "<div class=\"avatar bot-face\">{}</div><div class=\"assistant-body\"><span class=\"msg-bot-name\">{}</span>",
            avatar(
                &b.name,
                b.avatar_kind.as_deref(),
                b.avatar_ref.as_deref(),
                24
            ),
            esc(&b.name)
        ),
        None => write!(
            out,
            "<div class=\"avatar\">{MARK}</div><div class=\"assistant-body\">"
        ),
    };
    // Consecutive calls hang on one rail, like in the chat.
    let step = |b: &Block| matches!(b, Block::Tool { .. });
    for run in t.blocks.chunk_by(|a, b| step(a) == step(b)) {
        let rail = step(&run[0]);
        if rail {
            out.push_str("<div class=\"tl-rail\">");
        }
        for b in run {
            block(out, b, t.role, diagrams, images);
        }
        if rail {
            out.push_str("</div>\n");
        }
    }
    out.push_str("</div></section>\n");
}

fn block(out: &mut String, b: &Block, role: Speaker, diagrams: &Diagrams, images: &Images) {
    match b {
        // What a person typed is shown as typed, not as Markdown.
        Block::Text { text, .. } if role == Speaker::User => {
            let _ = write!(
                out,
                "<div class=\"bubble user\"><div class=\"plain\">{}</div></div>",
                esc(text)
            );
        }
        Block::Text { text, sources } => {
            let _ = write!(
                out,
                "<div class=\"markdown\">{}</div>",
                richtext::to_html_with_images(text, diagrams, images)
            );
            push_sources(out, sources);
        }
        Block::Thinking { text } => {
            let _ = write!(
                out,
                "<details class=\"think\"><summary class=\"tl-row tl-think-row\"><span class=\"tl-hint\">Thinking</span>\
                 <span class=\"tl-end\">{CHEVRON}</span></summary><div class=\"think-viewport\">{}</div></details>",
                esc(text.trim())
            );
        }
        Block::Tool {
            name,
            hint,
            arguments,
            result,
            is_error,
        } => {
            let state = if *is_error { "error" } else { "ok" };
            let label = if *is_error { "Failed" } else { "Done" };
            let hint = hint
                .as_ref()
                .map(|h| format!("<span class=\"tl-hint\">{}</span>", esc(h)))
                .unwrap_or_default();
            let line = format!(
                "<span class=\"tl-name\">{}</span>{hint}<span class=\"tl-end\"><span class=\"tl-dot {state}\" role=\"img\" aria-label=\"{label}\"></span>",
                esc(name)
            );
            if arguments.is_none() && result.is_none() {
                let _ = write!(
                    out,
                    "<div class=\"tl {state}\"><div class=\"tl-row\">{line}</span></div></div>"
                );
                return;
            }
            let _ = write!(
                out,
                "<details class=\"tl {state}\"><summary class=\"tl-row\">{line}{CHEVRON}</span></summary><div class=\"tl-panel\">"
            );
            if let Some(a) = arguments {
                let _ = write!(
                    out,
                    "<pre class=\"tl-out\">{}</pre>",
                    highlight::to_html(a, "json")
                );
            }
            if let Some(r) = result {
                let (label, class) = if *is_error {
                    ("Error", " error-text")
                } else {
                    ("Result", "")
                };
                let _ = write!(
                    out,
                    "<div class=\"label\">{label}</div><pre class=\"tl-out{class}\">{}</pre>",
                    esc(r)
                );
            }
            out.push_str("</div></details>");
        }
        Block::Image { name, data_url } => match data_url.as_ref().filter(|u| is_image_data_url(u))
        {
            Some(url) => {
                let _ = write!(
                    out,
                    "<img class=\"photo\" src=\"{url}\" alt=\"{}\">",
                    esc(name)
                );
            }
            None => {
                let _ = write!(out, "<div class=\"note\">Image: {}</div>", esc(name));
            }
        },
        Block::File { name, size } => {
            let size = size.map(|s| format!(" · {}", bytes(s))).unwrap_or_default();
            let _ = write!(
                out,
                "<div class=\"note\">Attachment: {}{size}</div>",
                esc(name)
            );
        }
        Block::Canvas { canvas, height, .. } => figure(out, canvas, *height, diagrams, images),
        Block::Widget {
            title,
            widget_type,
            image,
            table,
            ..
        } => {
            if let Some(t) = table {
                return data_table(out, title, t);
            }
            let title = if title.is_empty() { widget_type } else { title };
            match image.as_ref().filter(|u| is_image_data_url(u)) {
                Some(url) => {
                    let _ = write!(
                        out,
                        "<div class=\"widget-scroll\"><img class=\"widget-picture\" src=\"{url}\" alt=\"{}\"{}></div>",
                        esc(title),
                        own_width(url)
                    );
                }
                None => {
                    let _ = write!(
                        out,
                        "<div class=\"note\">Interactive card: {}</div>",
                        esc(title)
                    );
                }
            }
        }
        Block::Answer { lines } => {
            let _ = write!(
                out,
                "<div class=\"bubble user response\">{}</div>",
                lines
                    .iter()
                    .map(|l| esc(l))
                    .collect::<Vec<_>>()
                    .join("<br>")
            );
        }
    }
    out.push('\n');
}

fn bytes(n: u64) -> String {
    match n {
        0..1024 => format!("{n} B"),
        1024..1_048_576 => format!("{:.0} KB", n as f64 / 1024.0),
        _ => format!("{:.1} MB", n as f64 / 1_048_576.0),
    }
}

fn push_sources(out: &mut String, sources: &[Source]) {
    if sources.is_empty() {
        return;
    }
    out.push_str("<ol class=\"sources\">");
    for s in sources {
        let web = s.url.starts_with("https://") || s.url.starts_with("http://");
        let _ = if web {
            write!(
                out,
                "<li><a href=\"{}\" rel=\"noreferrer noopener nofollow\">{}</a></li>",
                esc(&s.url),
                esc(&s.title)
            )
        } else {
            write!(out, "<li>{}</li>", esc(&s.title))
        };
    }
    out.push_str("</ol>");
}

/// Column of answers in a page, in pixels.
const COLUMN: u32 = 674;

/// A card that is wider than the column (it holds something that scrolls in the chat) keeps its
/// size and scrolls. Cards are drawn at 2x.
fn own_width(png: &str) -> String {
    use base64::Engine as _;
    let head = png
        .strip_prefix("data:image/png;base64,")
        .and_then(|data| data.get(..32))
        .and_then(|h| base64::engine::general_purpose::STANDARD.decode(h).ok());
    let width = head.map_or(0, |h| u32::from_be_bytes([h[16], h[17], h[18], h[19]]) / 2);
    if width <= COLUMN + 4 {
        return String::new();
    }
    format!(" style=\"width:{width}px;max-width:none\"")
}

/// A table widget as a table: like in the chat, it scrolls in its frame.
fn data_table(out: &mut String, title: &str, t: &Table) {
    // The classes of `cellClass` in the web client: short values stay on one line.
    let class = |text: &str| {
        let width: usize = text
            .chars()
            .map(|c| if c as u32 > 0x2e7f { 2 } else { 1 })
            .sum();
        match width {
            0..=16 => " class=\"short\"",
            17..=36 => "",
            _ => " class=\"long\"",
        }
    };
    out.push_str("<figure class=\"table\">");
    if !title.is_empty() {
        let _ = write!(out, "<figcaption>{}</figcaption>", esc(title));
    }
    // Focusable, so that the arrow keys scroll it.
    let _ = write!(
        out,
        "<div class=\"table-scroll\" tabindex=\"0\" role=\"region\" aria-label=\"{}\"><table><thead><tr>",
        esc(title)
    );
    for c in &t.columns {
        let _ = write!(out, "<th scope=\"col\">{}</th>", esc(c));
    }
    out.push_str("</tr></thead><tbody>");
    for r in &t.rows {
        out.push_str("<tr>");
        for c in &r.cells {
            let _ = write!(out, "<td{}>{}</td>", class(c), esc(c));
        }
        out.push_str("</tr>");
        if let Some(d) = &r.detail {
            let _ = write!(
                out,
                "<tr class=\"detail\"><td colspan=\"{}\"><div>{}</div></td></tr>",
                t.columns.len(),
                esc(d)
            );
        }
    }
    out.push_str("</tbody></table></div></figure>");
}

/// A canvas inside of a conversation: pictures as pictures, HTML in a sandboxed frame.
fn figure(
    out: &mut String,
    c: &CanvasSnapshot,
    height: Option<u32>,
    diagrams: &Diagrams,
    images: &Images,
) {
    out.push_str("<figure>");
    if !c.title.is_empty() {
        let _ = write!(
            out,
            "<figcaption>{}{}</figcaption>",
            esc(&c.title),
            if c.version > 0 {
                format!("<span class=\"kind\">{}</span>", esc(&c.kind))
            } else {
                String::new()
            }
        );
    }
    let title = esc(&c.title);
    match c.kind.as_str() {
        "mermaid" => match c.image.as_ref().filter(|u| is_image_data_url(u)) {
            Some(url) => {
                let _ = write!(out, "<img src=\"{url}\" alt=\"{title}\">");
            }
            None => {
                let _ = write!(out, "<pre>{}</pre>", esc(&c.content));
            }
        },
        "markdown" => {
            let diagrams = if diagrams.is_empty() {
                &c.diagrams
            } else {
                diagrams
            };
            let images = if images.is_empty() { &c.images } else { images };
            let _ = write!(
                out,
                "<div class=\"markdown\">{}</div>",
                richtext::to_html_with_images(&c.content, diagrams, images)
            );
        }
        kind => {
            // Markup the chat shows as a card (it has no versions) is as tall as its content.
            let card = c.version == 0;
            let fit = if card || kind == "svg" {
                Fit::Content
            } else {
                Fit::Grow
            };
            // Only a page of its own may be heavy enough to wait until it is looked at.
            let (attributes, start) = match fit {
                Fit::Content => ("data-fit", 240),
                Fit::Grow => ("loading=\"lazy\"", 520),
            };
            let _ = write!(
                out,
                "<iframe title=\"{title}\" sandbox=\"allow-scripts\" {attributes} data-max=\"{}\" \
                 style=\"height:{}px\" srcdoc=\"{}\"></iframe>",
                if card { 900 } else { 2400 },
                height.unwrap_or(start),
                esc(&canvas::embedded(c, fit))
            );
        }
    }
    out.push_str("</figure>");
}

/// A share file as a page: who it is, what it would like, and the file itself.
pub fn bundle(b: &ShareBundle, look: Look) -> String {
    let mut out = String::new();
    let (label, persona) = match (&b.kind, &b.payload) {
        (ShareKind::Bot, Payload::Agent(a)) => ("Bot", a.persona.as_ref()),
        (ShareKind::Preset, _) => ("Preset", None),
        (ShareKind::PromptTemplate, _) => ("Prompt template", None),
        _ => ("Bot", None),
    };
    let name = persona
        .map(|p| p.display_name.trim())
        .filter(|n| !n.is_empty())
        .unwrap_or(&b.meta.name);
    out.push_str("<header class=\"persona\">");
    if let Some(p) = persona {
        out.push_str(&avatar(
            name,
            p.avatar_kind.as_deref(),
            p.avatar_ref.as_deref(),
            56,
        ));
    }
    let mut meta = vec![label.to_string()];
    if let Some(author) = b.meta.author.as_ref().filter(|a| !a.is_empty()) {
        meta.push(format!("by {}", esc(author)));
    }
    meta.extend(b.meta.tags.iter().map(|t| format!("#{}", esc(t))));
    let _ = writeln!(
        out,
        "<div><h1>{}</h1><p class=\"meta\">{}</p></div></header>",
        esc(name),
        meta.join(" · ")
    );
    let bio = persona.map(|p| p.bio.trim()).filter(|b| !b.is_empty());
    for text in [bio, Some(b.meta.description.trim())].into_iter().flatten() {
        if !text.is_empty() {
            let _ = writeln!(out, "<p>{}</p>", esc(text));
        }
    }
    match &b.payload {
        Payload::Agent(a) => {
            prompt(&mut out, "Instructions", &a.system_prompt);
            agent(&mut out, a);
        }
        Payload::Prompt(p) => {
            prompt(&mut out, "Prompt", &p.prompt);
            let mut rows = Vec::new();
            if let Some(hint) = &p.argument_hint {
                rows.push(("Arguments", hint.clone()));
            }
            rows.push(("Suggested tools", p.suggested_tools.join(", ")));
            table(&mut out, &rows);
        }
    }
    let _ = writeln!(
        out,
        "<section class=\"part\"><h2>Share file</h2>\n<details class=\"tl\"><summary class=\"tl-row\"><span class=\"tl-name\">{}</span><span class=\"tl-end\">{CHEVRON}</span></summary>\
         <div class=\"tl-panel\"><pre class=\"tl-out\">{}</pre></div></details></section>",
        esc(&b.file_name()),
        highlight::to_html(&b.to_json(), "json")
    );
    out.push_str("<footer>Shared from Oort. Import the file in Oort to use it; nothing in it runs by itself.</footer>\n");
    let face = persona.map(|p| face_css(p.avatar_kind.as_deref(), p.avatar_ref.as_deref()));
    page(name, look, &face.unwrap_or_default(), &out)
}

fn prompt(out: &mut String, title: &str, text: &str) {
    if !text.trim().is_empty() {
        let _ = writeln!(
            out,
            "<section class=\"part\"><h2>{title}</h2>\n<pre class=\"prompt\">{}</pre></section>",
            esc(text.trim())
        );
    }
}

fn agent(out: &mut String, a: &AgentPayload) {
    let rows = [
        ("Made for", a.model.model.clone()),
        ("Tools", a.builtin_groups.join(", ")),
        ("MCP servers", a.mcp_servers.join(", ")),
        ("Skills", a.skills.join(", ")),
        ("Approval", a.approval_policy.clone()),
    ];
    table(out, &rows);
}

fn table(out: &mut String, rows: &[(&str, String)]) {
    if rows.iter().all(|(_, v)| v.is_empty()) {
        return;
    }
    out.push_str("<section class=\"part\"><h2>What it works with</h2>\n<dl>");
    for (k, v) in rows.iter().filter(|(_, v)| !v.is_empty()) {
        let _ = write!(out, "<dt>{k}</dt><dd>{}</dd>", esc(v));
    }
    out.push_str("</dl></section>\n");
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::conversation::{About, Assets, Options, snapshot};
    use crate::schema::{Meta, Persona};
    use crate::{Sanitizer, Snapshot};
    use oort_llm::{ContentPart, Message, ToolCall};
    use serde_json::json;

    #[test]
    fn a_conversation_is_one_inert_page() {
        let messages = vec![
            Message::user("Hi <script>alert(1)</script>"),
            Message::assistant_parts(vec![
                ContentPart::text("```rust\nfn main() {}\n```"),
                ContentPart::ToolCall(ToolCall::new(
                    "c",
                    "render_canvas",
                    json!({"id": "x", "title": "Demo \"1\"", "kind": "html", "content": "<script>go()</script>"}),
                )),
                ContentPart::ToolCall(ToolCall::new(
                    "w",
                    "render_widget",
                    json!({"widget_type": "tabs", "title": "Plans", "data": {}}),
                )),
            ]),
        ];
        let about = About {
            title: "T & <b>",
            model: "m-1",
            created_at: 0,
            now: 0,
            bot: None,
        };
        let mut s = snapshot(
            &about,
            &messages,
            &Options::default(),
            &Sanitizer::new(),
            &Assets::default(),
        );
        let html = Snapshot::Conversation(s.clone()).to_html();
        // The one script is ours and only sets the height of frames.
        let rest = html.replacen(canvas::FRAME_SCRIPT, "", 1);
        assert!(rest.len() < html.len() && !rest.contains("<script"));
        assert!(html.contains("&lt;script&gt;go()"));
        assert!(html.contains("sandbox=\"allow-scripts\"") && !html.contains("allow-same-origin"));
        assert!(html.contains("<title>T &amp; &lt;b&gt;</title>"));
        assert!(html.contains("m-1 · 1970-01-01"));
        assert!(html.contains("Interactive card: Plans"));
        assert!(html.contains("hljs-keyword"));
        s.add_pictures(
            Default::default(),
            &[("w".to_string(), "data:image/png;base64,eA==".to_string())].into(),
            Default::default(),
        );
        s.show_header = false;
        s.show_footer = false;
        let html = conversation(&s);
        assert!(html.contains(
            "<img class=\"widget-picture\" src=\"data:image/png;base64,eA==\" alt=\"Plans\">"
        ));
        assert!(!html.contains("<header>") && !html.contains("<footer>"));
    }

    #[test]
    fn a_table_is_a_table_and_wide_pictures_scroll() {
        let widget = |id: &str, kind: &str| {
            let args = json!({"widget_type": kind, "title": "Plans", "data": {}});
            ContentPart::ToolCall(ToolCall::new(id, "render_widget", args))
        };
        let messages = [Message::assistant_parts(vec![
            widget("t", "data_table"),
            widget("p", "tabs"),
        ])];
        let about = About {
            title: "T",
            model: "",
            created_at: 0,
            now: 0,
            bot: None,
        };
        let mut s = snapshot(
            &about,
            &messages,
            &Options::default(),
            &Sanitizer::new(),
            &Assets::default(),
        );
        // The start of a PNG that is 2108 pixels wide.
        let wide = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAACDwAAAGKCAYAAAA=";
        let table: Table = serde_json::from_value(json!({
            "columns": ["Name", "<b>"],
            "rows": [{"cells": ["Tree", "1,200"], "detail": "<i>more</i>"}]
        }))
        .unwrap();
        let tables = [("t".to_string(), table.clone()), ("p".to_string(), table)];
        let pictures = ["t", "p"].map(|id| (id.to_string(), wide.to_string()));
        s.add_pictures(Default::default(), &pictures.into(), tables.into());
        let html = conversation(&s);
        assert_eq!(html.matches("<table>").count(), 1);
        assert!(html.contains("<th scope=\"col\">&lt;b&gt;</th>"));
        assert!(html.contains("<td class=\"short\">1,200</td>"));
        assert!(html.contains("&lt;i&gt;more&lt;/i&gt;"));
        assert_eq!(
            html.matches("style=\"width:1054px;max-width:none\"")
                .count(),
            1
        );
    }

    #[test]
    fn markup_runs_in_frames_that_fit_it() {
        let call = |id: &str, name: &str, args| {
            ContentPart::ToolCall(ToolCall::new(id.to_string(), name.to_string(), args))
        };
        // Without a namespace, and with the variables of the theme: no picture of its own.
        let svg = "<svg viewBox='0 0 9 9'><rect fill='var(--accent)'/></svg>";
        let page = |part| {
            conversation(&snapshot(
                &About {
                    title: "T",
                    model: "",
                    created_at: 0,
                    now: 0,
                    bot: None,
                },
                &[Message::assistant_parts(vec![part])],
                &Options::default(),
                &Sanitizer::new(),
                &Assets::default(),
            ))
        };
        let html = page(call(
            "a",
            "render_canvas",
            json!({"id": "s", "kind": "svg", "content": svg}),
        ));
        assert!(html.contains("data-fit data-max=\"2400\" style=\"height:240px\""));
        assert!(
            html.contains("&lt;rect fill=&#39;var(--accent)&#39;/&gt;"),
            "{html}"
        );
        assert!(html.contains("--accent:#2F6B52;") && html.contains("class=\"kind\">svg<"));

        let html = page(call(
            "b",
            "render_widget",
            json!({"widget_type": "inline_html", "title": "W", "data": {"html": "<b>x</b>", "height": 300}}),
        ));
        assert!(html.contains("data-fit data-max=\"900\" style=\"height:300px\""));
        assert!(html.contains("<figcaption>W</figcaption>"));

        let html = page(call(
            "c",
            "render_canvas",
            json!({"id": "h", "content": "<html><body>x</body></html>"}),
        ));
        assert!(html.contains("loading=\"lazy\" data-max=\"2400\" style=\"height:520px\""));
        assert!(!page(ContentPart::text("no canvas")).contains("<script"));
    }

    #[test]
    fn a_page_looks_like_the_chat_it_comes_from() {
        let messages = [
            Message::user("**as typed**"),
            Message::assistant_parts(vec![
                ContentPart::thinking("hmm", None),
                ContentPart::ToolCall(ToolCall::new("c", "read_file", json!({"path": "a.rs"}))),
                ContentPart::text("**bold**\n\n|a|\n|-|\n|1|"),
            ]),
        ];
        let bot = Bot {
            name: "mia".into(),
            avatar_kind: Some("icon".into()),
            avatar_ref: Some("sun".into()),
        };
        let about = |bot| About {
            title: "T",
            model: "",
            created_at: 0,
            now: 0,
            bot,
        };
        let look: Look =
            serde_json::from_value(json!({"theme": "terracotta", "mode": "dark", "lang": "ja"}))
                .unwrap();
        let opts = Options {
            look,
            include_thinking: true,
            tools: crate::conversation::Tools::Summary,
            ..Options::default()
        };
        let page = |bot| {
            conversation(&snapshot(
                &about(bot),
                &messages,
                &opts,
                &Sanitizer::new(),
                &Assets::default(),
            ))
        };
        let html = page(None);
        assert!(html.contains(
            "<html lang=\"ja\" data-theme=\"terracotta\" data-mode=\"dark\" data-surface=\"tinted\">"
        ));
        assert!(html.contains("--accent:#E0805F;"));
        assert!(
            html.contains("<div class=\"bubble user\"><div class=\"plain\">**as typed**</div>")
        );
        assert!(html.contains("<strong>bold</strong>") && html.contains("md-table-wrap"));
        assert_eq!(html.matches("<div class=\"tl-rail\">").count(), 1);
        assert!(html.contains("<div class=\"avatar\"><svg") && !html.contains("mia"));
        let html = page(Some(&bot));
        assert!(html.contains("<circle cx=\"12\" cy=\"12\" r=\"4\"/>"));
        assert!(html.contains("msg-bot-name\">mia</span>"));
        let picture = |r: &str| Bot {
            name: "mia".into(),
            avatar_kind: Some("image".into()),
            avatar_ref: Some(r.into()),
        };
        let bot = picture("data:image/png;base64,eA==");
        let html = page(Some(&bot));
        assert!(html.contains("class=\"bot-avatar face\""));
        assert_eq!(html.matches("data:image/png").count(), 1);
        // A page loads nothing, so what is elsewhere is not shown.
        let bot = picture("https://example.com/a.png");
        let html = page(Some(&bot));
        assert!(html.contains(">M</span></div>") && !html.contains("example.com"));
    }

    #[test]
    fn avatar_icons_are_those_of_the_app() {
        let app = concat!(
            include_str!("../../../web/src/brand/Icons.tsx"),
            include_str!("../../../web/src/brand/AppIcons.tsx")
        );
        let list = include_str!("../../../web/src/components/everyday/BotAvatar.tsx");
        for (id, paths) in AVATAR_ICONS {
            assert!(list.contains(&format!("  {id}: ")), "{id}");
            for d in paths.split(" d=\"").skip(1) {
                assert!(app.contains(d.split('"').next().unwrap()), "{id}");
            }
        }
        assert_eq!(list.matches("Icon,\n").count(), AVATAR_ICONS.len());
    }

    #[test]
    fn a_bundle_shows_what_it_asks_for() {
        let b = ShareBundle::new(
            ShareKind::Bot,
            Meta {
                name: "mia".into(),
                tags: vec!["food".into()],
                ..Meta::default()
            },
            Payload::Agent(Box::new(AgentPayload {
                system_prompt: "Be <kind>".into(),
                builtin_groups: vec!["memory".into()],
                persona: Some(Persona {
                    display_name: "Mia".into(),
                    avatar_kind: Some("emoji".into()),
                    avatar_ref: Some("🍜".into()),
                    ..Persona::default()
                }),
                ..AgentPayload::default()
            })),
            0,
            &Sanitizer::new(),
        );
        let html = bundle(&b, Look::default());
        assert!(html.contains("<h1>Mia</h1>") && html.contains("🍜"));
        assert!(html.contains("Be &lt;kind&gt;") && html.contains("<dd>memory</dd>"));
        assert!(html.contains("Bot · #food") && !html.contains("<script"));
    }
}

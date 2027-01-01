//! Markdown to HTML for shared pages. Raw HTML in the source is shown, never interpreted, and
//! nothing is loaded from the network: a remote picture becomes a link to it.

use std::collections::BTreeMap;

use pulldown_cmark::{CodeBlockKind, CowStr, Event, Options, Parser, Tag, TagEnd, html};

use crate::{escape_html, highlight, is_image_data_url};

/// Drawn Mermaid diagrams: trimmed source → data URL of a picture.
pub type Diagrams = BTreeMap<String, String>;

/// Embedded Markdown images: original `dest_url` → data URL of a picture.
pub type Images = BTreeMap<String, String>;

/// What a diagram is known by in [`Diagrams`]: its source with `\n` line ends, trimmed.
pub fn diagram_key(source: &str) -> String {
    source
        .replace("\r\n", "\n")
        .replace('\r', "\n")
        .trim()
        .to_string()
}

fn is_mermaid(lang: &str) -> bool {
    lang.eq_ignore_ascii_case("mermaid")
}

/// The language a code block names, as [`code_block`] takes it.
fn code_lang<'a>(kind: &'a CodeBlockKind<'_>) -> &'a str {
    match kind {
        CodeBlockKind::Fenced(info) => info.split_whitespace().next().unwrap_or(""),
        CodeBlockKind::Indented => "",
    }
}

/// Keeps only valid image data URLs and normalizes diagram source keys (CRLF → LF, trimmed).
pub(crate) fn normalize_diagrams(diagrams: Diagrams) -> Diagrams {
    diagrams
        .into_iter()
        .filter(|(_, url)| is_image_data_url(url))
        .map(|(source, url)| (diagram_key(&source), url))
        .filter(|(source, _)| !source.is_empty())
        .collect()
}

/// Keeps only valid image data URLs keyed by their original Markdown URL.
pub(crate) fn normalize_images(images: Images) -> Images {
    images
        .into_iter()
        .filter(|(src, url)| !src.is_empty() && is_image_data_url(url))
        .collect()
}

fn parser_options() -> Options {
    Options::ENABLE_TABLES
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_FOOTNOTES
        | Options::ENABLE_MATH
}

/// Extracts all unique non-`data:` Markdown image URLs (`![alt](url)`) in document order.
pub fn image_urls(markdown: &str) -> Vec<String> {
    if !markdown.contains("![") {
        return Vec::new();
    }
    let mut urls = Vec::new();
    for event in Parser::new_ext(markdown, parser_options()) {
        if let Event::Start(Tag::Image { dest_url, .. }) = event {
            let url = dest_url.to_string();
            if !url.is_empty() && !is_image_data_url(&url) && !urls.contains(&url) {
                urls.push(url);
            }
        }
    }
    urls
}

/// The unique sources of the fenced `mermaid` blocks in document order, as [`Diagrams`] has them.
pub fn mermaid_sources(markdown: &str) -> Vec<String> {
    let mut sources = Vec::new();
    let mut open: Option<String> = None;
    for event in Parser::new_ext(markdown, parser_options()) {
        match event {
            Event::Start(Tag::CodeBlock(kind)) if is_mermaid(code_lang(&kind)) => {
                open = Some(String::new());
            }
            Event::Text(t) => {
                if let Some(text) = &mut open {
                    text.push_str(&t);
                }
            }
            Event::End(TagEnd::CodeBlock) => {
                if let Some(key) = open.take().map(|text| diagram_key(&text))
                    && !key.is_empty()
                    && !sources.contains(&key)
                {
                    sources.push(key);
                }
            }
            _ => {}
        }
    }
    sources
}

fn link_allowed(url: &str) -> bool {
    let lower = url.trim().to_ascii_lowercase();
    ["https://", "http://", "mailto:", "#"]
        .iter()
        .any(|p| lower.starts_with(p))
}

/// What the code fence or the picture being read becomes when it ends.
enum Open {
    Code { lang: String, text: String },
    Image { url: String, alt: String },
}

pub fn to_html(markdown: &str, diagrams: &Diagrams) -> String {
    to_html_with_images(markdown, diagrams, &Images::new())
}

pub fn to_html_with_images(markdown: &str, diagrams: &Diagrams, images: &Images) -> String {
    let mut open: Option<Open> = None;
    let events = Parser::new_ext(markdown, parser_options()).filter_map(|event| {
        if let Some(current) = &mut open {
            return match (current, event) {
                (Open::Code { text, .. }, Event::Text(t)) => {
                    text.push_str(&t);
                    None
                }
                (Open::Code { .. }, Event::End(TagEnd::CodeBlock)) => {
                    let Some(Open::Code { lang, text }) = open.take() else {
                        return None;
                    };
                    Some(raw(code_block(&lang, &text, diagrams)))
                }
                (Open::Image { .. }, Event::End(TagEnd::Image)) => {
                    let Some(Open::Image { url, alt }) = open.take() else {
                        return None;
                    };
                    Some(raw(picture(&url, &alt, images)))
                }
                (Open::Image { alt, .. }, Event::Text(t) | Event::Code(t)) => {
                    alt.push_str(&t);
                    None
                }
                _ => None,
            };
        }
        match event {
            Event::Start(Tag::CodeBlock(kind)) => {
                open = Some(Open::Code {
                    lang: code_lang(&kind).to_string(),
                    text: String::new(),
                });
                None
            }
            Event::Start(Tag::Image { dest_url, .. }) => {
                open = Some(Open::Image {
                    url: dest_url.to_string(),
                    alt: String::new(),
                });
                None
            }
            Event::Start(Tag::Link { dest_url, .. }) => Some(raw(if link_allowed(&dest_url) {
                format!(
                    "<a href=\"{}\" rel=\"noreferrer noopener nofollow\">",
                    escape_html(&dest_url)
                )
            } else {
                "<a>".to_string()
            })),
            Event::Html(h) | Event::InlineHtml(h) => Some(Event::Text(h)),
            // One dollar sign is mostly money: like in the app, only `$$` is math.
            Event::InlineMath(m) => Some(Event::Text(format!("${m}$").into())),
            Event::DisplayMath(m) => Some(raw(math(&m))),
            // The app keeps the line breaks people type.
            Event::SoftBreak => Some(Event::Text(CowStr::Borrowed("\n"))),
            other => Some(other),
        }
    });
    let mut out = String::with_capacity(markdown.len() * 2);
    html::push_html(&mut out, events);
    // The text is escaped by now, so these are the tables themselves.
    out.replace("<table>", "<div class=\"md-table-wrap\"><table>")
        .replace("</table>", "</table></div>")
}

fn raw(html: String) -> Event<'static> {
    Event::InlineHtml(html.into())
}

/// LaTeX as MathML, which browsers draw without a script or fonts of ours; the source when it
/// cannot be read.
fn math(tex: &str) -> String {
    use pulldown_latex::{Parser, RenderConfig, Storage, config::DisplayMode, push_mathml};
    let display = tex.contains('\n') || tex.contains("\\begin");
    let config = RenderConfig {
        display_mode: if display {
            DisplayMode::Block
        } else {
            DisplayMode::Inline
        },
        ..RenderConfig::default()
    };
    let storage = Storage::new();
    // Read as a whole first: an error in the middle would otherwise end up in the page.
    let events: Result<Vec<_>, _> = Parser::new(tex.trim(), &storage).collect();
    let drawn = events.ok().and_then(|events| {
        let mut out = String::new();
        let events = events.into_iter().map(Ok::<_, std::convert::Infallible>);
        push_mathml(&mut out, events, config).ok().map(|()| out)
    });
    let drawn = drawn.filter(|out| only_mathml(out));
    drawn.unwrap_or_else(|| format!("<code>{}</code>", escape_html(tex.trim())))
}

/// Whether every tag of `out` is one of MathML's (`math`, `mi`, `mrow`, …): the renderer writes a
/// lone `<` as it is, so this makes sure that none of them became the start of something else.
fn only_mathml(out: &str) -> bool {
    out.split('<').skip(1).all(|tag| {
        let name = tag.trim_start_matches('/');
        !name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '!' || c == '?')
            || (name.starts_with('m') && !name.starts_with("meta") && !name.starts_with("ma"))
            || name.starts_with("math")
    })
}

/// A code block as the chat has it (`CodeBlock` in `Markdown.tsx`).
fn code_block(lang: &str, text: &str, diagrams: &Diagrams) -> String {
    if is_mermaid(lang)
        && let Some(url) = diagrams
            .get(&diagram_key(text))
            .filter(|u| is_image_data_url(u))
    {
        return format!(
            "<div class=\"mermaid-card\"><div class=\"mermaid-stage\"><img src=\"{url}\" alt=\"Diagram\"></div></div>\n"
        );
    }
    let text = text.strip_suffix('\n').unwrap_or(text);
    if lang.is_empty() && text.lines().count() <= 3 && text.chars().count() <= 240 {
        return format!("<div class=\"result-line\">{}</div>\n", escape_html(text));
    }
    let prose = ["markdown", "md", "text", "txt", "plaintext", "plain"];
    let wrap = if prose.contains(&lang.to_ascii_lowercase().as_str()) {
        " wrap"
    } else {
        ""
    };
    let lang_name = escape_html(lang);
    format!(
        "<div class=\"code-block{wrap}\"><div class=\"code-head\"><span>{lang_name}</span></div>\
         <pre><code class=\"hljs language-{lang_name}\">{}</code></pre></div>\n",
        highlight::to_html(text, lang)
    )
}

fn picture(url: &str, alt: &str, images: &Images) -> String {
    let alt = escape_html(alt);
    if is_image_data_url(url) {
        return format!("<img src=\"{url}\" alt=\"{alt}\">");
    }
    if let Some(data_url) = images.get(url).filter(|u| is_image_data_url(u)) {
        return format!("<img src=\"{data_url}\" alt=\"{alt}\">");
    }
    let label = if alt.is_empty() { "image" } else { &alt };
    if link_allowed(url) {
        format!(
            "<a href=\"{}\" rel=\"noreferrer noopener nofollow\">[{label}]</a>",
            escape_html(url)
        )
    } else {
        format!("[{label}]")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn md(s: &str) -> String {
        to_html(s, &Diagrams::new())
    }

    #[test]
    fn nothing_in_the_text_becomes_active() {
        let out = md(
            "<img src=x onerror=alert(1)>\n\n[a](javascript:alert(1)) <script>x</script>\n\n[b](https://e.com/?a=1&b=\"2\")",
        );
        assert!(!out.contains("<img") && !out.contains("<script") && !out.contains("javascript:"));
        assert!(out.contains("&lt;script&gt;"));
        assert!(out.contains("<a href=\"https://e.com/?a=1&amp;b="));
    }

    #[test]
    fn nothing_is_loaded() {
        let md_src = "![a *cat*](https://e.com/cat.png) ![x](data:image/png;base64,eA==) ![att](/api/attachments/1?inline=1)\n\n```\n![ignored](https://e.com/code.png)\n```";
        assert_eq!(
            image_urls(md_src),
            vec![
                "https://e.com/cat.png".to_string(),
                "/api/attachments/1?inline=1".to_string(),
            ]
        );
        let out = md(md_src);
        assert!(out.contains("<a href=\"https://e.com/cat.png\""));
        assert!(out.contains("[a cat]"));
        assert!(out.contains("<img src=\"data:image/png;base64,eA==\" alt=\"x\">"));
        assert!(out.contains("[att]"));

        let images = normalize_images(Images::from([
            (
                "https://e.com/cat.png".into(),
                "data:image/png;base64,Y2F0".into(),
            ),
            (
                "/api/attachments/1?inline=1".into(),
                "data:image/png;base64,YXR0".into(),
            ),
            ("evil".into(), "javascript:alert(1)".into()),
        ]));
        let embedded = to_html_with_images(md_src, &Diagrams::new(), &images);
        assert!(embedded.contains("<img src=\"data:image/png;base64,Y2F0\" alt=\"a cat\">"));
        assert!(embedded.contains("<img src=\"data:image/png;base64,YXR0\" alt=\"att\">"));
        assert!(!embedded.contains("https://e.com/cat.png"));
    }

    #[test]
    fn code_tables_and_diagrams() {
        let src = "```rust\nfn a() {}\n```\n\n|a|b|\n|-|-|\n|1|2|\n\n```mermaid\ngraph TD\n```";
        let out = md(src);
        assert!(
            out.contains(
                "<code class=\"hljs language-rust\"><span class=\"hljs-keyword\">fn</span>"
            )
        );
        assert!(out.contains("<table>"));
        assert!(out.contains("<code class=\"hljs language-mermaid\">graph TD"));
        let drawn = Diagrams::from([("graph TD".into(), "data:image/svg+xml;base64,eA==".into())]);
        assert!(to_html(src, &drawn).contains("<img src=\"data:image/svg+xml;base64,eA==\""));

        let crlf_nested = "- Item\r\n  ```mermaid\r\n  graph TD\r\n    A-->B\r\n  ```\r\n\r\n> ~~~ mermaid\r\n> pie\r\n> ~~~\r\n";
        let nested_drawn = normalize_diagrams(Diagrams::from([
            (
                "graph TD\r\n  A-->B".into(),
                "data:image/svg+xml;base64,eA==".into(),
            ),
            ("pie".into(), "data:image/svg+xml;base64,eQ==".into()),
        ]));
        let rendered = to_html(crlf_nested, &nested_drawn);
        assert!(
            rendered.contains("data:image/svg+xml;base64,eA=="),
            "{rendered}"
        );
        assert!(
            rendered.contains("data:image/svg+xml;base64,eQ=="),
            "{rendered}"
        );
    }

    #[test]
    fn mermaid_sources_are_the_keys_the_page_looks_up() {
        let src = "```mermaid\ngraph TD\n  A-->B\n```\n\n\
            - Item\r\n  ```Mermaid title\r\n  pie\r\n    \"a\": 1\r\n  ```\r\n\r\n\
            > ~~~ mermaid\n> sequenceDiagram\n> ~~~\n\n\
            ```mermaid\ngraph TD\n  A-->B\n\n```\n\n\
            ```mermaid\n```\n\n```mermaid-js\nno\n```\n\n\
            ````markdown\n```mermaid\nnested\n```\n````\n\n    ```mermaid\n    indented\n";
        let sources = mermaid_sources(src);
        assert_eq!(
            sources,
            ["graph TD\n  A-->B", "pie\n  \"a\": 1", "sequenceDiagram"]
        );
        let drawn = sources
            .into_iter()
            .map(|s| (s, "data:image/svg+xml;base64,eA==".to_string()))
            .collect();
        // One of them is there twice.
        assert_eq!(to_html(src, &drawn).matches("mermaid-card").count(), 4);
        assert!(mermaid_sources("no diagrams").is_empty());
    }

    #[test]
    fn math_is_drawn_and_stays_inert() {
        let html = |s: &str| to_html(s, &Diagrams::new());
        assert!(html("So $$x^2$$.").contains("<math"));
        assert!(html("It costs $5 or $6.").contains("$5 or $6"));
        let broken = html("$$\\nosuchcommand x$$");
        assert!(
            broken.contains("<code>\\nosuchcommand x</code>"),
            "{broken}"
        );
        for evil in [
            "$$\\text{<script>alert(1)</script>}$$",
            "$$a<img src=x onerror=alert(1)>$$",
            "$$\\operatorname{<img src=x>} \\mathrm{<script>}$$",
            "$$\\href{javascript:alert(1)}{x}$$",
            "$$\\color{red\" onclick=\"x}{y}$$",
        ] {
            let out = html(evil);
            assert!(!out.contains("<script") && !out.contains("<img"), "{out}");
            assert!(
                !out.contains("href=") && !out.contains(" onclick=\""),
                "{out}"
            );
        }
    }
}

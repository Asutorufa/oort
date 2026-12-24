//! Markdown to HTML for shared pages. Raw HTML in the source is shown, never interpreted, and
//! nothing is loaded from the network: a remote picture becomes a link to it.

use std::collections::BTreeMap;

use pulldown_cmark::{CodeBlockKind, CowStr, Event, Options, Parser, Tag, TagEnd, html};

use crate::{escape_html, highlight, is_image_data_url};

/// Drawn Mermaid diagrams: trimmed source → data URL of a picture.
pub type Diagrams = BTreeMap<String, String>;

/// Styles for the output, inside an element of class `md`.
pub const CSS: &str = "\
.md>:first-child{margin-top:0}.md>:last-child{margin-bottom:0}.md{overflow-wrap:anywhere}\
.md h1,.md h2,.md h3,.md h4{line-height:1.3;margin:1.3em 0 .5em;font-weight:650}\
.md h1{font-size:1.5em}.md h2{font-size:1.28em}.md h3{font-size:1.1em}.md h4{font-size:1em}\
.md p{margin:.75em 0}.md a{color:var(--accent)}.md ul,.md ol{padding-left:1.5em;margin:.6em 0}\
.md li{margin:.25em 0}.md blockquote{margin:1em 0;padding:2px 14px;border-left:3px solid var(--border);color:var(--text-secondary)}\
.md hr{border:0;border-top:1px solid var(--border);margin:1.5em 0}\
.md code{font-family:ui-monospace,SFMono-Regular,Menlo,Consolas,monospace;font-size:.88em;background:var(--surface);border:1px solid var(--border);border-radius:5px;padding:1px 5px}\
.md pre{background:var(--surface);border:1px solid var(--border);border-radius:10px;padding:12px 14px;overflow-x:auto;line-height:1.55}\
.md pre code{background:none;border:0;padding:0;font-size:12.5px;overflow-wrap:normal}\
.md table{border-collapse:collapse;display:block;overflow-x:auto;margin:1em 0;font-size:.94em}\
.md th,.md td{border:1px solid var(--border);padding:6px 10px;text-align:left}.md th{background:var(--surface)}\
.md img{max-width:100%;height:auto}.md .diagram{margin:1em 0;text-align:center}";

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
    let options = Options::ENABLE_TABLES
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_FOOTNOTES
        | Options::ENABLE_MATH;
    let mut open: Option<Open> = None;
    let events = Parser::new_ext(markdown, options).filter_map(|event| {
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
                    Some(raw(picture(&url, &alt)))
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
                let lang = match kind {
                    CodeBlockKind::Fenced(info) => {
                        info.split_whitespace().next().unwrap_or("").to_string()
                    }
                    CodeBlockKind::Indented => String::new(),
                };
                open = Some(Open::Code {
                    lang,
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
    out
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

fn code_block(lang: &str, text: &str, diagrams: &Diagrams) -> String {
    if lang.eq_ignore_ascii_case("mermaid")
        && let Some(url) = diagrams.get(text.trim()).filter(|u| is_image_data_url(u))
    {
        return format!("<div class=\"diagram\"><img src=\"{url}\" alt=\"Diagram\"></div>\n");
    }
    let class = if lang.is_empty() {
        String::new()
    } else {
        format!(" class=\"language-{}\"", escape_html(lang))
    };
    format!(
        "<pre><code{class}>{}</code></pre>\n",
        highlight::to_html(text, lang)
    )
}

fn picture(url: &str, alt: &str) -> String {
    let alt = escape_html(alt);
    if is_image_data_url(url) {
        return format!("<img src=\"{url}\" alt=\"{alt}\">");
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
        let out = md("![a *cat*](https://e.com/cat.png) ![x](data:image/png;base64,eA==)");
        assert!(out.contains("<a href=\"https://e.com/cat.png\""));
        assert!(out.contains("[a cat]"));
        assert!(out.contains("<img src=\"data:image/png;base64,eA==\" alt=\"x\">"));
    }

    #[test]
    fn code_tables_and_diagrams() {
        let src = "```rust\nfn a() {}\n```\n\n|a|b|\n|-|-|\n|1|2|\n\n```mermaid\ngraph TD\n```";
        let out = md(src);
        assert!(
            out.contains("<code class=\"language-rust\"><span class=\"hljs-keyword\">fn</span>")
        );
        assert!(out.contains("<table>"));
        assert!(out.contains("<code class=\"language-mermaid\">graph TD"));
        let drawn = Diagrams::from([("graph TD".into(), "data:image/svg+xml;base64,eA==".into())]);
        assert!(to_html(src, &drawn).contains("<img src=\"data:image/svg+xml;base64,eA==\""));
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

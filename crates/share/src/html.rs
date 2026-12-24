//! Standalone pages of a conversation and of a share file. One file without scripts of its own
//! that opens offline; canvases run in sandboxed frames inside it.

use std::fmt::Write as _;

use crate::canvas::{self, CanvasSnapshot, theme_variables};
use crate::conversation::{Block, ConversationSnapshot, Source, Speaker, Turn};
use crate::richtext::{self, Diagrams};
use crate::schema::{AgentPayload, Payload, ShareBundle, ShareKind};
use crate::{Theme, escape_html as esc, highlight, image_data_url, is_image_data_url};

const PAGE_CSS: &str = "*{box-sizing:border-box}html{background:var(--bg)}\
body{margin:0;background:var(--bg);color:var(--text);font:15.5px/1.65 system-ui,-apple-system,\"Segoe UI\",\"Hiragino Sans\",\"Noto Sans CJK JP\",sans-serif;-webkit-text-size-adjust:100%}\
main{max-width:780px;margin:0 auto;padding:40px 24px 56px}\
header h1{font-size:1.5rem;line-height:1.35;margin:0;overflow-wrap:anywhere}\
.meta{color:var(--text-muted);font-size:.84rem;margin:.4rem 0 0}\
header{padding-bottom:20px;margin-bottom:28px;border-bottom:1px solid var(--border)}\
.turn{margin:0 0 28px}.turn>*+*{margin-top:12px}\
.user{display:flex;flex-direction:column;align-items:flex-end}\
.bubble{max-width:85%;background:var(--surface);border:1px solid var(--border);border-radius:16px;padding:10px 16px}\
.user .md{white-space:normal}.md p{white-space:pre-line}\
details{border:1px solid var(--border);border-radius:10px;background:var(--surface);font-size:.88rem}\
summary{cursor:pointer;padding:8px 12px;color:var(--text-secondary);overflow-wrap:anywhere}\
summary code,.tool code{font-family:ui-monospace,SFMono-Regular,Menlo,Consolas,monospace;font-size:.92em}\
.detail{padding:0 14px 12px}.detail pre{margin:6px 0 0;white-space:pre-wrap;overflow-wrap:anywhere;font:12px/1.55 ui-monospace,SFMono-Regular,Menlo,Consolas,monospace}\
.label{color:var(--text-muted);font-size:.8rem;margin-top:8px}\
.tool{color:var(--text-secondary);font-size:.86rem;border-left:2px solid var(--border);padding:2px 0 2px 12px;overflow-wrap:anywhere}\
.bad{color:var(--danger)}\
.sources{font-size:.84rem;color:var(--text-muted);margin:.5rem 0 0;padding-left:1.3em}.sources a,.md a{color:var(--accent)}\
figure{margin:0;border:1px solid var(--border);border-radius:12px;overflow:hidden;background:var(--surface)}\
figcaption{padding:8px 14px;font-size:.84rem;color:var(--text-secondary);border-bottom:1px solid var(--border);overflow-wrap:anywhere}\
figure iframe{display:block;width:100%;border:0;background:var(--bg)}\
figure>img{display:block;max-width:100%;max-height:640px;height:auto;margin:0 auto}figure>.md{padding:16px 20px}figure>pre{margin:0;padding:12px 16px;overflow-x:auto;font-size:12.5px}\
.photo{max-width:100%;max-height:520px;border-radius:12px;display:block}\
.note{border:1px dashed var(--border);border-radius:10px;padding:10px 14px;color:var(--text-muted);font-size:.88rem}\
footer{margin-top:40px;padding-top:16px;border-top:1px solid var(--border);color:var(--text-muted);font-size:.82rem}\
.persona{display:flex;gap:18px;align-items:center}.avatar{flex:none;width:72px;height:72px;border-radius:20px;background:var(--surface);border:1px solid var(--border);display:flex;align-items:center;justify-content:center;font-size:36px;overflow:hidden}.avatar img{width:100%;height:100%;object-fit:cover}\
h2{font-size:1.05rem;margin:28px 0 8px}dl{display:grid;grid-template-columns:max-content 1fr;gap:6px 18px;margin:0;font-size:.92rem}dt{color:var(--text-muted)}dd{margin:0;overflow-wrap:anywhere}\
.prompt{white-space:pre-wrap;overflow-wrap:anywhere;background:var(--surface);border:1px solid var(--border);border-radius:12px;padding:14px 18px;margin:0;font:inherit;font-size:.94rem}\
@media (max-width:520px){main{padding:24px 16px 40px}.bubble{max-width:94%}}\
@media print{main{max-width:none;padding:0}details{break-inside:avoid}}";

fn page(title: &str, theme: Theme, body: &str) -> String {
    format!(
        "<!doctype html>\n<html data-mode=\"{mode}\">\n<head>\n<meta charset=\"utf-8\">\n\
         <meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">\n\
         <meta name=\"generator\" content=\"Oort\">\n<meta name=\"referrer\" content=\"no-referrer\">\n\
         <title>{title}</title>\n<style>:root{{{vars}}}{PAGE_CSS}{md}{hl}</style>\n</head>\n<body>\n\
         <main>\n{body}</main>\n</body>\n</html>\n",
        mode = theme.as_str(),
        title = esc(title),
        vars = theme_variables(theme),
        md = richtext::CSS,
        hl = highlight::CSS_RULES,
    )
}

fn date(ms: i64) -> String {
    chrono::DateTime::from_timestamp_millis(ms)
        .map(|d| d.format("%Y-%m-%d").to_string())
        .unwrap_or_default()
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
        turn(&mut body, t, &c.diagrams);
    }
    if c.show_footer {
        let _ = writeln!(
            body,
            "<footer>Shared from Oort · {}</footer>",
            date(c.exported_at)
        );
    }
    page(&c.title, c.theme, &body)
}

fn turn(out: &mut String, t: &Turn, diagrams: &Diagrams) {
    let class = match t.role {
        Speaker::User => "turn user",
        Speaker::Assistant => "turn",
    };
    let _ = writeln!(out, "<section class=\"{class}\">");
    for b in &t.blocks {
        block(out, b, t.role, diagrams);
    }
    out.push_str("</section>\n");
}

fn block(out: &mut String, b: &Block, role: Speaker, diagrams: &Diagrams) {
    match b {
        Block::Text { text, sources } => {
            let html = richtext::to_html(text, diagrams);
            let _ = if role == Speaker::User {
                write!(out, "<div class=\"bubble md\">{html}</div>")
            } else {
                write!(out, "<div class=\"md\">{html}</div>")
            };
            push_sources(out, sources);
        }
        Block::Thinking { text } => {
            let _ = write!(
                out,
                "<details><summary>Thinking</summary><div class=\"detail md\">{}</div></details>",
                richtext::to_html(text, diagrams)
            );
        }
        Block::Tool {
            name,
            hint,
            arguments,
            result,
            is_error,
        } => {
            let bad = if *is_error {
                " <span class=\"bad\">failed</span>"
            } else {
                ""
            };
            let hint = hint
                .as_ref()
                .map(|h| format!(" {}", esc(h)))
                .unwrap_or_default();
            let line = format!("<code>{}</code>{hint}{bad}", esc(name));
            if arguments.is_none() && result.is_none() {
                let _ = write!(out, "<div class=\"tool\">{line}</div>");
                return;
            }
            let _ = write!(
                out,
                "<details><summary>{line}</summary><div class=\"detail\">"
            );
            if let Some(a) = arguments {
                let _ = write!(out, "<pre>{}</pre>", highlight::to_html(a, "json"));
            }
            if let Some(r) = result {
                let label = if *is_error { "Error" } else { "Result" };
                let _ = write!(
                    out,
                    "<div class=\"label\">{label}</div><pre>{}</pre>",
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
        Block::Canvas { canvas, height, .. } => figure(out, canvas, *height, diagrams),
        Block::Widget {
            title,
            widget_type,
            image,
            ..
        } => {
            let title = if title.is_empty() { widget_type } else { title };
            match image.as_ref().filter(|u| is_image_data_url(u)) {
                Some(url) => {
                    let _ = write!(
                        out,
                        "<figure><img src=\"{url}\" alt=\"{}\"></figure>",
                        esc(title)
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
                "<div class=\"bubble\">{}</div>",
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

/// A canvas inside of a conversation: pictures as pictures, HTML in a sandboxed frame.
fn figure(out: &mut String, c: &CanvasSnapshot, height: Option<u32>, diagrams: &Diagrams) {
    out.push_str("<figure>");
    if !c.title.is_empty() {
        let _ = write!(out, "<figcaption>{}</figcaption>", esc(&c.title));
    }
    let title = esc(&c.title);
    match c.kind.as_str() {
        "svg" => {
            let url = image_data_url("image/svg+xml", c.content.trim().as_bytes());
            let _ = write!(
                out,
                "<img src=\"{}\" alt=\"{title}\">",
                url.unwrap_or_default()
            );
        }
        "mermaid" => match c.image.as_ref().filter(|u| is_image_data_url(u)) {
            Some(url) => {
                let _ = write!(out, "<img src=\"{url}\" alt=\"{title}\">");
            }
            None => {
                let _ = write!(out, "<pre>{}</pre>", esc(&c.content));
            }
        },
        "markdown" => {
            let _ = write!(
                out,
                "<div class=\"md\">{}</div>",
                richtext::to_html(&c.content, diagrams)
            );
        }
        _ => {
            let _ = write!(
                out,
                "<iframe title=\"{title}\" sandbox=\"allow-scripts\" loading=\"lazy\" \
                 style=\"height:{}px\" srcdoc=\"{}\"></iframe>",
                height.unwrap_or(520),
                esc(&canvas::document(c))
            );
        }
    }
    out.push_str("</figure>");
}

/// A share file as a page: who it is, what it would like, and the file itself.
pub fn bundle(b: &ShareBundle) -> String {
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
        let avatar = match (p.avatar_kind.as_deref(), p.avatar_ref.as_deref()) {
            (Some("image"), Some(url)) if is_image_data_url(url) => {
                format!("<img src=\"{url}\" alt=\"\">")
            }
            (Some("emoji"), Some(e)) => esc(e),
            _ => esc(&name.chars().take(1).collect::<String>()),
        };
        let _ = write!(out, "<div class=\"avatar\">{avatar}</div>");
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
        "<h2>Share file</h2>\n<details><summary>{}</summary><div class=\"detail\"><pre>{}</pre></div></details>",
        esc(&b.file_name()),
        highlight::to_html(&b.to_json(), "json")
    );
    out.push_str("<footer>Shared from Oort. Import the file in Oort to use it; nothing in it runs by itself.</footer>\n");
    page(name, Theme::Light, &out)
}

fn prompt(out: &mut String, title: &str, text: &str) {
    if !text.trim().is_empty() {
        let _ = writeln!(
            out,
            "<h2>{title}</h2>\n<pre class=\"prompt\">{}</pre>",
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
    out.push_str("<h2>What it works with</h2>\n<dl>");
    for (k, v) in rows.iter().filter(|(_, v)| !v.is_empty()) {
        let _ = write!(out, "<dt>{k}</dt><dd>{}</dd>", esc(v));
    }
    out.push_str("</dl>\n");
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
        };
        let mut s = snapshot(
            &about,
            &messages,
            &Options::default(),
            &Sanitizer::new(),
            &Assets::default(),
        );
        let html = Snapshot::Conversation(s.clone()).to_html();
        assert!(!html.contains("<script"), "{html}");
        assert!(html.contains("&lt;script&gt;go()"));
        assert!(html.contains("sandbox=\"allow-scripts\"") && !html.contains("allow-same-origin"));
        assert!(html.contains("<title>T &amp; &lt;b&gt;</title>"));
        assert!(html.contains("m-1 · 1970-01-01"));
        assert!(html.contains("Interactive card: Plans"));
        assert!(html.contains("hljs-keyword"));
        s.add_pictures(
            Default::default(),
            &[("w".to_string(), "data:image/png;base64,eA==".to_string())].into(),
        );
        s.show_header = false;
        s.show_footer = false;
        let html = conversation(&s);
        assert!(html.contains("<figure><img src=\"data:image/png;base64,eA==\" alt=\"Plans\">"));
        assert!(!html.contains("<header>") && !html.contains("<footer>"));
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
        let html = bundle(&b);
        assert!(html.contains("<h1>Mia</h1>") && html.contains("🍜"));
        assert!(html.contains("Be &lt;kind&gt;") && html.contains("<dd>memory</dd>"));
        assert!(html.contains("Bot · #food") && !html.contains("<script"));
    }
}

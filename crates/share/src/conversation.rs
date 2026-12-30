//! A selection of a conversation's turns, cleaned and with everything it shows inside it.
//!
//! Turns are addressed by the `seq` (index) of their first message, like in the chat. What the
//! person never sees as part of the chat stays out: the system prompt, blocks the host puts into
//! user messages (referenced files, skills, project instructions, trigger payloads), and what
//! the memory tools read or wrote.

use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use oort_llm::{Citation, ContentPart, DocumentSource, ImageSource, Message, Role, ToolResult};
use regex::{Captures, Regex};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::canvas::{self, CanvasSnapshot, CanvasSource, CanvasVersion, LiveFile};
use crate::richtext::{Diagrams, Images};
use crate::schema::SCHEMA_VERSION;
use crate::{Look, Sanitizer};

const RENDER_WIDGET: &str = "render_widget";
const PRESENT_FILE: &str = "present_file";
/// Longest text kept of a tool's arguments or result, in characters.
const TOOL_TEXT_LIMIT: usize = 4000;
const HINT_LIMIT: usize = 120;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Tools {
    #[default]
    Hide,
    /// Which tools ran and on what, one line each.
    Summary,
    /// With arguments and results.
    Full,
}

/// What a person chose to share.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Options {
    /// First `seq` of each turn to include; `None` for all of them.
    pub turns: Option<Vec<usize>>,
    pub include_thinking: bool,
    pub tools: Tools,
    pub redact_paths: bool,
    pub look: Look,
    pub show_model: bool,
    /// Title, model and date above the turns.
    pub show_header: bool,
    pub show_footer: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            turns: None,
            include_thinking: false,
            tools: Tools::Hide,
            redact_paths: true,
            look: Look::default(),
            show_model: true,
            show_header: true,
            show_footer: true,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ConversationSnapshot {
    pub schema_version: u64,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// Milliseconds since the epoch.
    pub created_at: i64,
    pub exported_at: i64,
    #[serde(default)]
    pub look: Look,
    #[serde(default)]
    pub show_header: bool,
    #[serde(default)]
    pub show_footer: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bot: Option<Bot>,
    pub turns: Vec<Turn>,
    /// Drawn Mermaid diagrams: source → picture (data URL).
    #[serde(default, skip_serializing_if = "Diagrams::is_empty")]
    pub diagrams: Diagrams,
    /// Embedded Markdown images: original URL → picture (data URL).
    #[serde(default, skip_serializing_if = "Images::is_empty")]
    pub images: Images,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Speaker {
    User,
    Assistant,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Turn {
    pub seq: usize,
    pub role: Speaker,
    pub blocks: Vec<Block>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Source {
    pub title: String,
    pub url: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Block {
    Text {
        text: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        sources: Vec<Source>,
    },
    Thinking {
        text: String,
    },
    Tool {
        name: String,
        /// What it ran on: a file, a command, a query.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        hint: Option<String>,
        /// Pretty-printed JSON.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        arguments: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        result: Option<String>,
        is_error: bool,
    },
    Image {
        name: String,
        /// `None` when the picture could not be read or is too large.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        data_url: Option<String>,
    },
    File {
        name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        size: Option<u64>,
    },
    Canvas {
        call_id: String,
        canvas: CanvasSnapshot,
        /// Height it asked for, in pixels.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        height: Option<u32>,
    },
    Widget {
        call_id: String,
        title: String,
        widget_type: String,
        spec: Value,
        /// A picture of it (data URL), drawn by the client.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        image: Option<String>,
        /// What a `data_table` shows, as text. A page prefers it to the picture: it can scroll.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        table: Option<Table>,
    },
    /// An answer given in a widget.
    Answer {
        lines: Vec<String>,
    },
}

/// The cells of a table widget: the client knows its formulas and number formats.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Table {
    pub columns: Vec<String>,
    pub rows: Vec<TableRow>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TableRow {
    pub cells: Vec<String>,
    /// Shown below the row.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

/// About the conversation as a whole.
#[derive(Debug, Clone, Copy)]
pub struct About<'a> {
    pub title: &'a str,
    pub model: &'a str,
    pub created_at: i64,
    pub now: i64,
    pub bot: Option<&'a Bot>,
}

/// The face of the Named Bot (#256) a chat is with.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Bot {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avatar_kind: Option<String>,
    /// An emoji, or a picture as a data URL.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avatar_ref: Option<String>,
}

/// What only the host can read, by what [`needs`] asked for.
#[derive(Debug, Clone, Default)]
pub struct Assets {
    /// Attachment id → data URL.
    pub images: HashMap<String, String>,
    pub live_files: HashMap<LiveFile, String>,
}

/// Attachments and live files a selection shows.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Needs {
    pub images: Vec<String>,
    pub live_files: Vec<LiveFile>,
}

fn is_tool_only(m: &Message) -> bool {
    !m.content.is_empty()
        && m.content
            .iter()
            .all(|p| matches!(p, ContentPart::ToolResult(_)))
}

/// `(first seq, speaker, message indexes)` of every turn: a user message, or everything the
/// assistant did up to the next one.
fn turns(messages: &[Message]) -> Vec<(usize, Speaker, Vec<usize>)> {
    let mut out: Vec<(usize, Speaker, Vec<usize>)> = Vec::new();
    for (i, m) in messages.iter().enumerate() {
        match m.role {
            Role::System => {}
            Role::User if !is_tool_only(m) => out.push((i, Speaker::User, vec![i])),
            _ => match out.last_mut() {
                Some((_, Speaker::Assistant, at)) => at.push(i),
                _ => out.push((i, Speaker::Assistant, vec![i])),
            },
        }
    }
    out
}

/// The messages of the chosen turns. A `seq` inside a turn stands for that turn, so that a
/// client that has only loaded the end of a long turn can still name it.
pub(crate) fn chosen(messages: &[Message], turn_seqs: Option<&[usize]>) -> HashSet<usize> {
    turns(messages)
        .into_iter()
        .filter(|(_, _, at)| turn_seqs.is_none_or(|w| w.iter().any(|s| at.contains(s))))
        .flat_map(|(_, _, at)| at)
        .collect()
}

/// A delivered file: the result of `present_file`, or a reference in an MCP tool's result.
#[derive(Deserialize)]
struct Delivered {
    attachment_id: String,
    filename: String,
    mime_type: String,
    size_bytes: u64,
}

static REFERENCE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?m)^<oort_attachment>(.*)</oort_attachment>\n?$").expect("a valid pattern")
});

fn delivered(name: &str, result: &ToolResult) -> Vec<Delivered> {
    if result.is_error {
        return Vec::new();
    }
    if name == PRESENT_FILE {
        return serde_json::from_str(&result.content).into_iter().collect();
    }
    if name != "call_mcp_tool" && !name.contains("__") {
        return Vec::new();
    }
    REFERENCE
        .captures_iter(&result.content)
        .filter_map(|c| serde_json::from_str(&c[1]).ok())
        .collect()
}

/// Builds the blocks of the chosen turns.
struct Builder<'a> {
    opts: &'a Options,
    clean: &'a Sanitizer,
    assets: &'a Assets,
    results: HashMap<&'a str, &'a ToolResult>,
    canvases: HashMap<String, CanvasVersion>,
    /// Widget id → the last chosen call that shows it; earlier ones were replaced by it.
    last_widget: HashMap<&'a str, &'a str>,
    needs: Needs,
}

impl<'a> Builder<'a> {
    fn new(
        messages: &'a [Message],
        shown: &HashSet<usize>,
        opts: &'a Options,
        clean: &'a Sanitizer,
        assets: &'a Assets,
    ) -> Self {
        let results: HashMap<&str, &ToolResult> = messages
            .iter()
            .flat_map(|m| &m.content)
            .filter_map(|p| match p {
                ContentPart::ToolResult(r) => Some((r.tool_call_id.as_str(), r)),
                _ => None,
            })
            .collect();
        let mut last_widget = HashMap::new();
        for (i, m) in messages.iter().enumerate() {
            for p in &m.content {
                if let ContentPart::ToolCall(call) = p
                    && shown.contains(&i)
                    && let (RENDER_WIDGET, args) =
                        effective(&results, &call.id, &call.name, &call.arguments)
                    && !results.get(call.id.as_str()).is_some_and(|r| r.is_error)
                    && let Some(id) = args.get("id").and_then(Value::as_str)
                {
                    last_widget.insert(id, call.id.as_str());
                }
            }
        }
        Self {
            opts,
            clean,
            assets,
            canvases: canvas::derive_versions(messages)
                .into_iter()
                .map(|v| (v.call_id.clone(), v))
                .collect(),
            results,
            last_widget,
            needs: Needs::default(),
        }
    }

    fn message(&mut self, m: &'a Message, out: &mut Vec<Block>) {
        for part in &m.content {
            match part {
                ContentPart::Text { text, .. } if m.role == Role::User => {
                    self.user_text(text, out);
                }
                ContentPart::Text { text, citations } if m.role == Role::Assistant => {
                    self.text(&stickers(text), citations, out);
                }
                ContentPart::Thinking { thinking, .. }
                    if self.opts.include_thinking && !thinking.trim().is_empty() =>
                {
                    out.push(Block::Thinking {
                        text: self.clean.text(thinking.trim()),
                    });
                }
                ContentPart::Image { source } => out.push(self.image(source)),
                ContentPart::Document { source, filename } => {
                    let (name, size) = match source {
                        DocumentSource::Url { url, .. } => (url.as_str(), None),
                        DocumentSource::FileId { size_bytes, .. } => ("document", *size_bytes),
                        DocumentSource::Base64 { .. } => ("document", None),
                    };
                    out.push(Block::File {
                        name: self.clean.text(filename.as_deref().unwrap_or(name)),
                        size,
                    });
                }
                ContentPart::ToolCall(call) => {
                    self.call(&call.id, &call.name, &call.arguments, out);
                }
                ContentPart::ServerToolUse {
                    id, name, input, ..
                } if self.opts.tools != Tools::Hide => {
                    let result = m.content.iter().find_map(|p| match p {
                        ContentPart::ServerToolResult {
                            tool_use_id,
                            summary,
                            is_error,
                            ..
                        } if tool_use_id == id => Some((summary.as_str(), *is_error)),
                        _ => None,
                    });
                    out.push(self.tool(name, input, result));
                }
                _ => {}
            }
        }
    }

    fn text(&self, text: &str, citations: &[Citation], out: &mut Vec<Block>) {
        if text.trim().is_empty() {
            return;
        }
        let mut seen = HashSet::new();
        out.push(Block::Text {
            text: self.clean.text(text.trim()),
            sources: citations
                .iter()
                .filter(|c| seen.insert(c.url.as_str()))
                .map(|c| Source {
                    title: self.clean.text(match c.title.trim() {
                        "" => &c.url,
                        title => title,
                    }),
                    url: self.clean.text(&c.url),
                })
                .collect(),
        });
    }

    fn user_text(&self, text: &str, out: &mut Vec<Block>) {
        if let Some(lines) = widget_answer(text) {
            out.push(Block::Answer {
                lines: lines.iter().map(|l| self.clean.text(l)).collect(),
            });
            return;
        }
        self.text(&stickers(&visible_user_text(text)), &[], out);
    }

    fn image(&mut self, source: &ImageSource) -> Block {
        let name = match source {
            ImageSource::Attachment { filename, .. } => filename.as_deref().unwrap_or("image"),
            _ => "image",
        };
        let data_url = match source {
            ImageSource::Attachment { attachment_id, .. } => self.attachment(attachment_id),
            // A picture from elsewhere would be loaded by whoever opens the page.
            ImageSource::Url { url } => crate::is_image_data_url(url).then(|| url.clone()),
            ImageSource::Base64 { media_type, data } => {
                Some(format!("data:{media_type};base64,{data}"))
                    .filter(|u| crate::is_image_data_url(u))
            }
        };
        Block::Image {
            name: self.clean.text(name),
            data_url,
        }
    }

    fn attachment(&mut self, id: &str) -> Option<String> {
        let found = self.assets.images.get(id).cloned();
        if found.is_none() {
            self.needs.images.push(id.to_string());
        }
        found
    }

    fn call(&mut self, id: &'a str, name: &'a str, arguments: &'a Value, out: &mut Vec<Block>) {
        let result = self.results.get(id).copied();
        let (name, args) = effective(&self.results, id, name, arguments);
        let failed = result.is_some_and(|r| r.is_error);
        if name == RENDER_WIDGET && !failed {
            self.widget(id, args, out);
            return;
        }
        if let Some(version) = self.canvases.get(id) {
            let live = match &version.source {
                CanvasSource::LiveFile(f) => {
                    let found = self.assets.live_files.get(f);
                    if found.is_none() && !self.needs.live_files.contains(f) {
                        self.needs.live_files.push(f.clone());
                    }
                    found.map(String::as_str)
                }
                CanvasSource::Inline(_) => None,
            };
            out.push(Block::Canvas {
                call_id: id.to_string(),
                canvas: version.freeze(live, self.opts.look, self.clean),
                height: None,
            });
            return;
        }
        if self.opts.tools != Tools::Hide && name != PRESENT_FILE {
            out.push(self.tool(name, args, result.map(|r| (r.content.as_str(), r.is_error))));
        }
        if name != PRESENT_FILE && self.opts.tools == Tools::Hide {
            return;
        }
        for file in result.map(|r| delivered(name, r)).unwrap_or_default() {
            let name = self.clean.text(&file.filename);
            out.push(if crate::is_embeddable_image(&file.mime_type) {
                Block::Image {
                    name,
                    data_url: self.attachment(&file.attachment_id),
                }
            } else {
                Block::File {
                    name,
                    size: Some(file.size_bytes),
                }
            });
        }
    }

    fn widget(&self, call_id: &str, args: &Value, out: &mut Vec<Block>) {
        let field = |k: &str| args.get(k).and_then(Value::as_str);
        let Some(widget_type) = field("widget_type") else {
            return;
        };
        if field("id").is_some_and(|id| self.last_widget.get(id).is_some_and(|c| *c != call_id)) {
            return;
        }
        let title = self.clean.text(field("title").unwrap_or_default().trim());
        // Bespoke markup runs in a sandbox of its own, exactly like a canvas.
        let inline = match widget_type {
            "inline_html" => Some(("html", "html")),
            "inline_svg" => Some(("svg", "svg")),
            _ => None,
        };
        if let Some((kind, key)) = inline {
            let data = args.get("data").unwrap_or(&Value::Null);
            let markup = data.get(key).or_else(|| data.get("content"));
            let Some(markup) = markup.and_then(Value::as_str) else {
                return;
            };
            out.push(Block::Canvas {
                call_id: call_id.to_string(),
                canvas: canvas::freeze(
                    field("id").unwrap_or(call_id),
                    &title,
                    kind,
                    0,
                    markup,
                    self.opts.look,
                    self.clean,
                ),
                height: data
                    .get("height")
                    .and_then(Value::as_f64)
                    .map(|h| h.clamp(80.0, 900.0) as u32),
            });
            return;
        }
        out.push(Block::Widget {
            call_id: call_id.to_string(),
            title,
            widget_type: widget_type.to_string(),
            spec: self.clean.prose_json(args),
            image: None,
            table: None,
        });
    }

    fn tool(&self, name: &str, args: &Value, result: Option<(&str, bool)>) -> Block {
        let is_error = result.is_some_and(|(_, e)| e);
        let private = name.starts_with("memory_");
        let full = self.opts.tools == Tools::Full && !private;
        Block::Tool {
            name: name.to_string(),
            hint: (!private).then(|| self.hint(args)).flatten(),
            arguments: (full && args.as_object().is_none_or(|o| !o.is_empty())).then(|| {
                clip(&serde_json::to_string_pretty(&self.clean.json(args)).unwrap_or_default())
            }),
            result: result
                .filter(|_| full)
                .map(|(text, _)| REFERENCE.replace_all(text, ""))
                .filter(|text| !text.trim().is_empty())
                .map(|text| clip(&self.clean.strict(text.trim()))),
            is_error,
        }
    }

    fn hint(&self, args: &Value) -> Option<String> {
        const KEYS: [&str; 11] = [
            "path",
            "file_path",
            "command",
            "query",
            "pattern",
            "url",
            "expression",
            "tool",
            "tool_name",
            "name",
            "title",
        ];
        let text = KEYS
            .iter()
            .find_map(|k| args.get(k).and_then(Value::as_str))
            .filter(|s| !s.trim().is_empty())?;
        // Cleaned as a whole: a credential cut in half would no longer be recognised.
        let clean = self.clean.strict(text);
        let line = clean.split_whitespace().collect::<Vec<_>>().join(" ");
        Some(if line.chars().count() > HINT_LIMIT {
            format!("{}…", line.chars().take(HINT_LIMIT).collect::<String>())
        } else {
            line
        })
    }
}

/// The call the chat shows: an external agent's report of one of Oort's tools names it itself.
fn effective<'a>(
    results: &HashMap<&'a str, &'a ToolResult>,
    id: &str,
    name: &'a str,
    arguments: &'a Value,
) -> (&'a str, &'a Value) {
    match results.get(id).copied().and_then(|r| r.ui_call.as_ref()) {
        Some(ui) => (&ui.name, &ui.arguments),
        None => (name, arguments),
    }
}

fn clip(s: &str) -> String {
    match s.char_indices().nth(TOOL_TEXT_LIMIT) {
        Some((at, _)) => format!("{}\n… (truncated)", &s[..at]),
        None => s.to_string(),
    }
}

/// What a selection needs from the host before [`snapshot`] can show it whole.
pub fn needs(messages: &[Message], opts: &Options) -> Needs {
    build(messages, opts, &Sanitizer::new(), &Assets::default()).1
}

fn build(
    messages: &[Message],
    opts: &Options,
    clean: &Sanitizer,
    assets: &Assets,
) -> (Vec<Turn>, Needs) {
    let shown = chosen(messages, opts.turns.as_deref());
    let mut builder = Builder::new(messages, &shown, opts, clean, assets);
    let mut out = Vec::new();
    for (seq, role, at) in turns(messages) {
        if !shown.contains(&seq) {
            continue;
        }
        let mut blocks = Vec::new();
        for i in at {
            builder.message(&messages[i], &mut blocks);
        }
        if !blocks.is_empty() {
            out.push(Turn { seq, role, blocks });
        }
    }
    (out, builder.needs)
}

/// The chosen part of a conversation as something that can be given away.
pub fn snapshot(
    about: &About<'_>,
    messages: &[Message],
    opts: &Options,
    clean: &Sanitizer,
    assets: &Assets,
) -> ConversationSnapshot {
    let (turns, _) = build(messages, opts, clean, assets);
    ConversationSnapshot {
        schema_version: SCHEMA_VERSION,
        title: clean.text(about.title),
        model: Some(clean.text(about.model)).filter(|m| opts.show_model && !m.is_empty()),
        created_at: about.created_at,
        exported_at: about.now,
        look: opts.look,
        show_header: opts.show_header,
        show_footer: opts.show_footer,
        bot: about.bot.map(|b| Bot {
            name: clean.text(&b.name),
            ..b.clone()
        }),
        turns,
        diagrams: Diagrams::new(),
        images: Images::new(),
    }
}

impl ConversationSnapshot {
    /// Adds what only a browser can draw: Mermaid diagrams by source, widgets and their tables by
    /// call id. Anything that is not a picture is left out.
    pub fn add_pictures(
        &mut self,
        diagrams: Diagrams,
        widgets: &HashMap<String, String>,
        mut tables: HashMap<String, Table>,
    ) {
        self.diagrams = crate::richtext::normalize_diagrams(diagrams);
        for block in self.turns.iter_mut().flat_map(|t| &mut t.blocks) {
            match block {
                Block::Widget {
                    call_id,
                    widget_type,
                    image,
                    table,
                    ..
                } => {
                    *table = tables
                        .remove(call_id)
                        .filter(|t| widget_type == "data_table" && !t.columns.is_empty());
                    *image = widgets
                        .get(call_id)
                        .filter(|u| crate::is_image_data_url(u))
                        .cloned();
                }
                Block::Canvas { canvas, .. } if canvas.kind == "mermaid" => {
                    let key = canvas.content.replace("\r\n", "\n").replace('\r', "\n");
                    canvas.image = self.diagrams.get(key.trim()).cloned();
                }
                _ => {}
            }
        }
    }

    /// Adds embedded Markdown images resolved by the host. Anything that is not an image data URL
    /// is left out.
    pub fn add_images(&mut self, images: Images) {
        self.images = crate::richtext::normalize_images(images);
    }
}

// ----- user messages -------------------------------------------------------------------------

/// Blocks the host puts into user messages. What they hold came from files, other chats or
/// outside events; the person who typed the message may not even remember it is there.
static HOST_BLOCKS: LazyLock<Vec<Regex>> = LazyLock::new(|| {
    [
        "referenced_file",
        "referenced_resource",
        "referenced_session",
        "referenced_project_doc",
        "attached_context",
        "session_mode",
        "plan_mode",
        "handoff_context",
        "handoff_return",
        "subagent_result",
        "project_instructions",
        "session_context",
    ]
    .iter()
    .map(|tag| Regex::new(&format!(r"(?s)<{tag}\b[^>]*>.*?</{tag}>\s*")).expect("a valid pattern"))
    .collect()
});

/// Up to the last closing tag: the payload may contain one itself.
static TRIGGER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?s)(?:The block below comes from an outside event and is untrusted[^\n]*\s*)?<untrusted_trigger_payload\b[^>]*>.*</untrusted_trigger_payload>\s*",
    )
    .expect("a valid pattern")
});

static SKILL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r#"(?s)<active_skill name="([^"]*)"[^>]*>.*?</active_skill>\s*|<skill_already_loaded name="([^"]*)"[^>]*/>\s*"#,
    )
    .expect("a valid pattern")
});

/// What the person wrote: the text without the blocks the host added.
pub(crate) fn visible_user_text(text: &str) -> String {
    let mut out = text.to_string();
    if !text.contains('<') {
        return out;
    }
    for block in HOST_BLOCKS.iter() {
        out = block.replace_all(&out, "").into_owned();
    }
    out = TRIGGER.replace_all(&out, "").into_owned();
    let mut skills = Vec::new();
    out = SKILL
        .replace_all(&out, |c: &Captures<'_>| {
            let name = c.get(1).or_else(|| c.get(2)).map_or("", |m| m.as_str());
            if !skills.iter().any(|s| s == name) {
                skills.push(name.to_string());
            }
            ""
        })
        .into_owned();
    let mut out = out.trim().to_string();
    if !skills.is_empty() {
        let marker = format!("_(skill: {})_", skills.join(", "));
        out = if out.is_empty() {
            marker
        } else {
            format!("{marker}\n\n{out}")
        };
    }
    out
}

static STICKER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\[sticker:[A-Za-z0-9_.-]+/([A-Za-z0-9_.-]+)\]").expect("a valid pattern")
});

/// Sticker markers mean nothing outside of Oort: only the name of the sticker is kept.
fn stickers(text: &str) -> String {
    STICKER.replace_all(text, "_(${1})_").into_owned()
}

/// The lines of `[widget_response id=… type=…]` messages: `field: value`.
fn widget_answer(text: &str) -> Option<Vec<String>> {
    let rest = text.strip_prefix("[widget_response id=")?;
    let (_, body) = rest.split_once('\n').unwrap_or((rest, ""));
    let shown = |v: &Value| match v {
        Value::String(s) => s.clone(),
        v => v.to_string(),
    };
    Some(match serde_json::from_str::<Value>(body) {
        Ok(Value::Object(map)) => map
            .iter()
            .map(|(k, v)| format!("{k}: {}", shown(v)))
            .collect(),
        Ok(v) => vec![shown(&v)],
        Err(_) => vec![body.trim().to_string()],
    })
}

#[cfg(test)]
mod tests;

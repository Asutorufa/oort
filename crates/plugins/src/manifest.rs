//! `oort-plugin.toml`: types and the checks that need nothing but the text.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::PluginError;

/// Longest a hook or trigger command may take.
const MAX_TIMEOUT_MS: u64 = 120_000;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub plugin: PluginInfo,
    /// Markdown files (frontmatter as in `SKILL.md`), registered as `<plugin>:<skill>`.
    #[serde(default)]
    pub skills: Vec<String>,
    /// TOML files ([`PresetFile`]), registered as `<plugin>:<preset>`.
    #[serde(default)]
    pub presets: Vec<String>,
    /// Directories or `.zip` files with sticker media, usually with a `pack.toml`; registered as
    /// `<plugin>-<pack>`.
    #[serde(default)]
    pub sticker_packs: Vec<String>,
    #[serde(default)]
    pub mcp_servers: Vec<McpServerDecl>,
    #[serde(default)]
    pub hooks: Vec<HookDecl>,
    #[serde(default)]
    pub ui_renderers: Vec<UiRendererDecl>,
    #[serde(default)]
    pub channels: Vec<ChannelDecl>,
    #[serde(default)]
    pub triggers: Vec<TriggerDecl>,
    #[serde(default)]
    pub language_servers: Vec<LanguageServerDecl>,
    /// `@prefix:` mention sources for the Composer (#252).
    #[serde(default)]
    pub context_providers: Vec<crate::context::ContextProviderDecl>,
    /// Animated scenes over the chat (#309).
    #[serde(default)]
    pub chat_scenes: Vec<crate::scenes::ChatSceneDecl>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PluginInfo {
    /// `[a-z0-9-]`, also the directory name and the namespace.
    pub id: String,
    pub name: String,
    pub version: String,
    #[serde(default)]
    pub description: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct McpServerDecl {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    #[serde(default)]
    pub args: Vec<String>,
    /// Values may be `env:NAME`.
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    /// Streamable HTTP instead of a command.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default)]
    pub headers: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HookEvent {
    SessionStart,
    BeforeToolCall,
    AfterToolCall,
    OnTurnComplete,
    OnError,
}

impl HookEvent {
    pub const ALL: [HookEvent; 5] = [
        HookEvent::SessionStart,
        HookEvent::BeforeToolCall,
        HookEvent::AfterToolCall,
        HookEvent::OnTurnComplete,
        HookEvent::OnError,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            HookEvent::SessionStart => "session_start",
            HookEvent::BeforeToolCall => "before_tool_call",
            HookEvent::AfterToolCall => "after_tool_call",
            HookEvent::OnTurnComplete => "on_turn_complete",
            HookEvent::OnError => "on_error",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|e| e.as_str() == s)
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HookMode {
    #[default]
    Oneshot,
    Persistent,
}

impl HookMode {
    pub fn as_str(self) -> &'static str {
        match self {
            HookMode::Oneshot => "oneshot",
            HookMode::Persistent => "persistent",
        }
    }
}

/// What happens to a tool call whose `before_tool_call` hook crashes or times out.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FailurePolicy {
    /// A guardrail that is down guards nothing, so the call does not run.
    #[default]
    Block,
    Allow,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HookDecl {
    /// Event names, or `["*"]`.
    pub events: Vec<String>,
    /// Globs over tool names (`write_file`, `cargo-tools:*`, `mcp:*`).
    #[serde(default = "any")]
    pub match_tools: Vec<String>,
    #[serde(default)]
    pub exclude_tools: Vec<String>,
    #[serde(default)]
    pub skip_read_only: bool,
    #[serde(default)]
    pub mode: HookMode,
    pub command: String,
    #[serde(default = "default_timeout")]
    pub timeout_ms: u64,
    #[serde(default)]
    pub on_failure: FailurePolicy,
}

fn any() -> Vec<String> {
    vec!["*".into()]
}

fn default_timeout() -> u64 {
    5000
}

impl HookDecl {
    /// Whether the hook wants `event` (for tool events: of this tool).
    pub fn wants(&self, event: HookEvent, tool: Option<(&str, bool)>) -> bool {
        if !self.events.iter().any(|e| e == "*" || e == event.as_str()) {
            return false;
        }
        let Some((tool, read_only)) = tool else {
            return true;
        };
        if self.skip_read_only && read_only {
            return false;
        }
        let names = crate::tool_aliases(tool);
        let hit = |globs: &[String]| globs.iter().any(|g| names.iter().any(|n| glob(g, n)));
        hit(&self.match_tools) && !hit(&self.exclude_tools)
    }
}

/// `*` matches any run of characters, `?` one.
pub(crate) fn glob(pattern: &str, text: &str) -> bool {
    let (p, t): (Vec<char>, Vec<char>) = (pattern.chars().collect(), text.chars().collect());
    let (mut i, mut j, mut star) = (0, 0, None);
    while j < t.len() {
        if i < p.len() && p[i] == '*' {
            star = Some((i, j));
            i += 1;
        } else if i < p.len() && (p[i] == '?' || p[i] == t[j]) {
            i += 1;
            j += 1;
        } else if let Some((si, sj)) = star {
            i = si + 1;
            j = sj + 1;
            star = Some((si, j));
        } else {
            return false;
        }
    }
    p[i..].iter().all(|c| *c == '*')
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UiRendererDecl {
    /// `<server>:<tool>`, or a builtin tool's name.
    pub tool: String,
    /// A static HTML file of the plugin.
    pub entry: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChannelDecl {
    pub kind: String,
    /// Shown in Settings; the kind when empty.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// A long-lived process speaking duplex NDJSON (see `process::duplex`).
    pub command: String,
    /// Some of [`CHANNEL_CAPABILITIES`]; sending is always there.
    #[serde(default)]
    pub capabilities: Vec<String>,
    /// How long one message with files may take (`attachments`, `voice`);
    /// [`DEFAULT_MEDIA_TIMEOUT_SECS`] when left out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub media_timeout_secs: Option<u64>,
    /// A JSON Schema file inside the plugin describing the channel's `config_json`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub config_schema: Option<String>,
}

/// What a channel can declare it does (#98, #219, #282).
pub const CHANNEL_CAPABILITIES: [&str; 12] = [
    "send",
    "edit",
    "inbound",
    "stickers",
    "stream",
    "attachments",
    "typing",
    "delete",
    "voice",
    "reactions",
    "webhook",
    "commands",
];

pub const DEFAULT_MEDIA_TIMEOUT_SECS: u64 = 60;
/// What `media_timeout_secs` may be.
const MEDIA_TIMEOUT_RANGE: std::ops::RangeInclusive<u64> = 5..=600;

/// Kinds Oort has itself.
pub const RESERVED_CHANNEL_KINDS: [&str; 2] = ["web", "loopback"];

impl ChannelDecl {
    pub fn display_name(&self) -> &str {
        self.name.as_deref().unwrap_or(&self.kind)
    }

    pub fn has(&self, capability: &str) -> bool {
        self.capabilities.iter().any(|c| c == capability)
    }

    pub fn media_timeout(&self) -> std::time::Duration {
        std::time::Duration::from_secs(
            self.media_timeout_secs
                .unwrap_or(DEFAULT_MEDIA_TIMEOUT_SECS),
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TriggerKind {
    Webhook,
    Poll,
}

impl TriggerKind {
    pub fn as_str(self) -> &'static str {
        match self {
            TriggerKind::Webhook => "webhook",
            TriggerKind::Poll => "poll",
        }
    }
}

/// How oort checks a webhook before the plugin sees it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Verify {
    Bearer,
    HmacSha256,
    /// The command checks the request itself.
    Plugin,
}

impl Verify {
    pub fn as_str(self) -> &'static str {
        match self {
            Verify::Bearer => "bearer",
            Verify::HmacSha256 => "hmac-sha256",
            Verify::Plugin => "plugin",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TriggerDecl {
    pub id: String,
    #[serde(default)]
    pub name: Option<String>,
    pub kind: TriggerKind,
    pub command: String,
    /// Required for webhooks.
    #[serde(default)]
    pub verify: Option<Verify>,
    /// Header and prefix of the signature or token (default `X-Hub-Signature-256`, `sha256=`).
    #[serde(default)]
    pub signature_header: Option<String>,
    #[serde(default)]
    pub signature_prefix: Option<String>,
    /// An environment variable, with or without `env:`.
    #[serde(default)]
    pub secret_ref: Option<String>,
    #[serde(default = "default_timeout")]
    pub timeout_ms: u64,
    #[serde(default)]
    pub interval_secs: Option<u64>,
    /// Default query of a polling trigger (e.g. JQL); editable in Settings.
    #[serde(default)]
    pub query: Option<String>,
    /// What the trigger reacts to, for people.
    #[serde(default)]
    pub events: Vec<String>,
    #[serde(default)]
    pub prompt: Option<String>,
    /// The command is also called with `on_result` when the session finishes.
    #[serde(default)]
    pub write_back: bool,
}

/// A preset file. `provider`, `mcp_servers`, `skills` and `sticker_packs` are names.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PresetFile {
    pub name: String,
    #[serde(default)]
    pub description: String,
    /// A provider's name or id (default: the first one that is on).
    #[serde(default)]
    pub provider: Option<String>,
    #[serde(default)]
    pub model: String,
    #[serde(default)]
    pub system_prompt: String,
    #[serde(default)]
    pub mcp_servers: Vec<String>,
    #[serde(default)]
    pub skills: Vec<String>,
    /// The packs the model may use (default: follow each pack's own switch).
    #[serde(default)]
    pub sticker_packs: Option<Vec<String>>,
    #[serde(default)]
    pub builtin_groups: Vec<String>,
    #[serde(default)]
    pub approval_policy: Option<String>,
    #[serde(default)]
    pub reasoning_effort: Option<String>,
    #[serde(default)]
    pub session_mode: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LanguageServerDecl {
    /// Identifier within this plugin (`[a-z0-9-]`, e.g. `rust-analyzer`).
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// File extensions handled by this server (e.g. `["rs"]` or `[".rs"]`).
    pub extensions: Vec<String>,
    /// Optional LSP `languageId` override (inferred from extension if omitted).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language_id: Option<String>,
    /// Optional workspace root markers (e.g. `["Cargo.toml"]`).
    #[serde(default)]
    pub root_markers: Vec<String>,
    /// Executable command to run the LSP server over stdio.
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
    /// Extra environment variables; values may use `env:NAME`.
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    /// Optional LSP `initializationOptions` JSON payload.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub initialization_options: Option<serde_json::Value>,
}

impl LanguageServerDecl {
    /// Whether this server handles the given file extension (case-insensitive, with or without leading dot).
    pub fn handles_extension(&self, ext: &str) -> bool {
        let needle = ext.trim().trim_start_matches('.');
        if needle.is_empty() {
            return false;
        }
        self.extensions.iter().any(|e| {
            e.trim()
                .trim_start_matches('.')
                .eq_ignore_ascii_case(needle)
        })
    }
}

/// One command a plugin makes oort run (or server it connects to), for review.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub struct CommandDecl {
    /// `hooks`, `triggers`, `channels`, `mcp_servers`, `language_servers` or
    /// `context_providers`.
    pub section: String,
    pub command: String,
    /// The events, kind or name it is declared with.
    pub note: String,
}

/// Valid plugin, trigger and skill ids: `[a-z0-9-]{1,64}`, not starting or ending with `-`.
pub fn valid_id(id: &str) -> bool {
    (1..=64).contains(&id.len())
        && id
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
        && !id.starts_with('-')
        && !id.ends_with('-')
}

impl Manifest {
    pub fn parse(text: &str) -> Result<Self, PluginError> {
        let m: Manifest = toml::from_str(text).map_err(|e| {
            let mut error = e.to_string();
            // A key below a `[table]` header belongs to that table.
            if let Some(key) = ["skills", "presets", "sticker_packs"]
                .iter()
                .find(|k| error.contains(&format!("unknown field `{k}`")))
            {
                error = format!(
                    "{}\n`{key}` is a top-level key: move it above the first `[table]` header",
                    error.trim_end()
                );
            }
            PluginError::Invalid(error)
        })?;
        m.validate().map_err(PluginError::Invalid)?;
        Ok(m)
    }

    fn validate(&self) -> Result<(), String> {
        if !valid_id(&self.plugin.id) {
            return Err(format!(
                "invalid plugin id `{}` (1-64 lowercase letters, digits and -)",
                self.plugin.id
            ));
        }
        for (what, value) in [
            ("plugin.name", &self.plugin.name),
            ("plugin.version", &self.plugin.version),
        ] {
            if value.trim().is_empty() {
                return Err(format!("`{what}` must not be empty"));
            }
        }
        let mut packs = BTreeSet::new();
        if let Some(p) = self.sticker_packs.iter().find(|p| !packs.insert(*p)) {
            return Err(format!("sticker pack `{p}` is declared twice"));
        }
        let mut names = BTreeSet::new();
        for s in &self.mcp_servers {
            let ok = (1..=32).contains(&s.name.len())
                && s.name
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
                && !s.name.contains("__");
            if !ok {
                return Err(format!(
                    "MCP server name `{}` must be 1-32 characters of [A-Za-z0-9_-] without `__`",
                    s.name
                ));
            }
            if !names.insert(&s.name) {
                return Err(format!("MCP server `{}` is declared twice", s.name));
            }
            if s.command.is_some() == s.url.is_some() {
                return Err(format!(
                    "MCP server `{}` needs either a `command` or a `url`",
                    s.name
                ));
            }
        }
        for h in &self.hooks {
            if h.events.is_empty() {
                return Err("a hook needs at least one event".into());
            }
            if let Some(e) = h
                .events
                .iter()
                .find(|e| *e != "*" && HookEvent::parse(e).is_none())
            {
                return Err(format!("unknown hook event `{e}`"));
            }
            check_command("hook", &h.command)?;
            check_timeout(h.timeout_ms)?;
        }
        for r in &self.ui_renderers {
            if r.tool.trim().is_empty() {
                return Err("a UI renderer needs a `tool`".into());
            }
            if !r.entry.ends_with(".html") {
                return Err(format!("UI renderer `{}` is not an .html file", r.entry));
            }
        }
        let mut kinds = BTreeSet::new();
        for c in &self.channels {
            if !valid_id(&c.kind) {
                return Err(format!("invalid channel kind `{}`", c.kind));
            }
            if RESERVED_CHANNEL_KINDS.contains(&c.kind.as_str()) {
                return Err(format!("channel kind `{}` is built into Oort", c.kind));
            }
            if !kinds.insert(&c.kind) {
                return Err(format!("channel kind `{}` is declared twice", c.kind));
            }
            if c.name.as_deref().is_some_and(|n| n.trim().is_empty()) {
                return Err(format!("channel `{}` has an empty name", c.kind));
            }
            if let Some(cap) = c
                .capabilities
                .iter()
                .find(|c| !CHANNEL_CAPABILITIES.contains(&c.as_str()))
            {
                return Err(format!(
                    "channel `{}`: unknown capability `{cap}` ({})",
                    c.kind,
                    CHANNEL_CAPABILITIES.join(", ")
                ));
            }
            if let Some(secs) = c.media_timeout_secs
                && !MEDIA_TIMEOUT_RANGE.contains(&secs)
            {
                return Err(format!(
                    "channel `{}`: media_timeout_secs must be {}-{}",
                    c.kind,
                    MEDIA_TIMEOUT_RANGE.start(),
                    MEDIA_TIMEOUT_RANGE.end()
                ));
            }
            check_command("channel", &c.command)?;
        }
        let mut ids = BTreeSet::new();
        for t in &self.triggers {
            if !valid_id(&t.id) {
                return Err(format!("invalid trigger id `{}`", t.id));
            }
            if !ids.insert(&t.id) {
                return Err(format!("trigger `{}` is declared twice", t.id));
            }
            check_command("trigger", &t.command)?;
            check_timeout(t.timeout_ms)?;
            match t.kind {
                TriggerKind::Webhook if t.verify.is_none() => {
                    return Err(format!(
                        "webhook trigger `{}` needs `verify` (`hmac-sha256`, `bearer` or `plugin`)",
                        t.id
                    ));
                }
                TriggerKind::Poll if t.interval_secs.is_none_or(|s| s < 10) => {
                    return Err(format!(
                        "polling trigger `{}` needs `interval_secs` of at least 10",
                        t.id
                    ));
                }
                _ => {}
            }
        }
        let mut lsp_ids = BTreeSet::new();
        for ls in &self.language_servers {
            if !valid_id(&ls.id) {
                return Err(format!(
                    "invalid language server id `{}` (1-64 lowercase letters, digits and -)",
                    ls.id
                ));
            }
            if !lsp_ids.insert(&ls.id) {
                return Err(format!("language server `{}` is declared twice", ls.id));
            }
            if ls.command.trim().is_empty() {
                return Err(format!("language server `{}` needs a `command`", ls.id));
            }
            if ls.extensions.is_empty()
                || ls
                    .extensions
                    .iter()
                    .any(|e| e.trim().trim_start_matches('.').is_empty())
            {
                return Err(format!(
                    "language server `{}` needs at least one non-empty file extension",
                    ls.id
                ));
            }
        }
        crate::context::validate(&self.context_providers)?;
        crate::scenes::validate(&self.chat_scenes)?;
        Ok(())
    }

    /// Every command the plugin would have oort run, in declaration order.
    pub fn commands(&self) -> Vec<CommandDecl> {
        let mut out = Vec::new();
        let mut add = |section: &str, command: String, note: String| {
            out.push(CommandDecl {
                section: section.into(),
                command,
                note,
            });
        };
        for s in &self.mcp_servers {
            let command = match (&s.command, &s.url) {
                (Some(c), _) => std::iter::once(c)
                    .chain(&s.args)
                    .map(|a| shell_words::quote(a).into_owned())
                    .collect::<Vec<_>>()
                    .join(" "),
                (None, url) => url.clone().unwrap_or_default(),
            };
            let mut note = s.name.clone();
            // An environment variable can change what a command does.
            for (k, v) in s.env.iter().chain(&s.headers) {
                note.push_str(&format!(", {k}={v}"));
            }
            add("mcp_servers", command, note);
        }
        for h in &self.hooks {
            add("hooks", h.command.clone(), h.events.join(", "));
        }
        for t in &self.triggers {
            add("triggers", t.command.clone(), t.kind.as_str().into());
        }
        for c in &self.channels {
            add("channels", c.command.clone(), c.kind.clone());
        }
        for ls in &self.language_servers {
            let command = std::iter::once(&ls.command)
                .chain(&ls.args)
                .map(|a| shell_words::quote(a).into_owned())
                .collect::<Vec<_>>()
                .join(" ");
            let mut note = format!("{} ({})", ls.id, ls.extensions.join(", "));
            for (k, v) in &ls.env {
                note.push_str(&format!(", {k}={v}"));
            }
            add("language_servers", command, note);
        }
        for p in &self.context_providers {
            add(
                "context_providers",
                p.command.clone(),
                format!("{} (@{}:)", p.id, p.prefix),
            );
        }
        out
    }

    /// Identifies the set of commands a user agreed to.
    pub fn command_digest(&self) -> String {
        use sha2::Digest;
        let mut commands = self.commands();
        commands.sort();
        let mut h = sha2::Sha256::new();
        for c in &commands {
            for part in [&c.section, &c.command, &c.note] {
                h.update((part.len() as u64).to_le_bytes());
                h.update(part.as_bytes());
            }
        }
        h.finalize().iter().map(|b| format!("{b:02x}")).collect()
    }
}

fn check_command(what: &str, command: &str) -> Result<(), String> {
    match shell_words::split(command) {
        Ok(argv) if !argv.is_empty() => Ok(()),
        Ok(_) => Err(format!("a {what} needs a `command`")),
        Err(e) => Err(format!("{what} command `{command}`: {e}")),
    }
}

fn check_timeout(ms: u64) -> Result<(), String> {
    if (1..=MAX_TIMEOUT_MS).contains(&ms) {
        Ok(())
    } else {
        Err(format!("`timeout_ms` must be 1-{MAX_TIMEOUT_MS}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FULL: &str = r#"
skills = ["skills/rust-review.md"]
[plugin]
id = "rust-dev-kit"
name = "Rust Developer Kit"
version = "0.1.0"
[[mcp_servers]]
name = "cargo-tools"
command = "uvx"
args = ["oort-cargo-mcp"]
[[hooks]]
events = ["after_tool_call"]
match_tools = ["write_file", "cargo-tools:*"]
exclude_tools = ["cargo-tools:version"]
command = "python3 hooks/auto_fmt.py"
[[triggers]]
id = "jira"
kind = "poll"
interval_secs = 120
command = "python3 triggers/jira.py"
"#;

    fn with(extra: &str) -> Result<Manifest, PluginError> {
        Manifest::parse(&format!(
            "[plugin]\nid = \"p\"\nname = \"P\"\nversion = \"1\"\n{extra}"
        ))
    }

    #[test]
    fn explains_top_level_keys_inside_a_table() {
        let e = with("sticker_packs = [\"stickers/kitten\"]\n").unwrap_err();
        assert!(e.to_string().contains("move it above"), "{e}");
    }

    #[test]
    fn parses_and_matches_tools() {
        let text = FULL.replacen("skills = [\"skills/rust-review.md\"]\n", "", 1);
        let m = Manifest::parse(&format!("skills = [\"skills/rust-review.md\"]\n{text}")).unwrap();
        let h = &m.hooks[0];
        assert_eq!((h.timeout_ms, h.mode), (5000, HookMode::Oneshot));
        let after = HookEvent::AfterToolCall;
        assert!(h.wants(after, Some(("write_file", false))));
        assert!(h.wants(after, Some(("cargo-tools__test", false))));
        assert!(!h.wants(after, Some(("cargo-tools__version", false))));
        assert!(!h.wants(after, Some(("read_file", true))));
        assert!(!h.wants(HookEvent::BeforeToolCall, Some(("write_file", false))));
        assert_eq!(m.commands().len(), 3);
        assert_eq!(m.commands()[0].command, "uvx oort-cargo-mcp");
    }

    #[test]
    fn the_digest_follows_commands_only() {
        let a = Manifest::parse(FULL).unwrap();
        let mut b = a.clone();
        b.plugin.version = "0.2.0".into();
        b.hooks[0].timeout_ms = 10;
        assert_eq!(a.command_digest(), b.command_digest());
        b.mcp_servers[0]
            .env
            .insert("LD_PRELOAD".into(), "x.so".into());
        assert_ne!(a.command_digest(), b.command_digest());
        b = a.clone();
        b.hooks[0].command = "python3 hooks/other.py".into();
        assert_ne!(a.command_digest(), b.command_digest());
    }

    #[test]
    fn rejects_what_could_not_work() {
        for (extra, why) in [
            (
                "[[hooks]]\nevents=[\"nope\"]\ncommand=\"x\"",
                "unknown hook event",
            ),
            (
                "[[hooks]]\nevents=[\"*\"]\ncommand=\" \"",
                "needs a `command`",
            ),
            (
                "[[hooks]]\nevents=[\"*\"]\ncommand=\"x\"\ntimeout_ms=0",
                "timeout_ms",
            ),
            (
                "[[triggers]]\nid=\"a\"\nkind=\"webhook\"\ncommand=\"x\"",
                "needs `verify`",
            ),
            (
                "[[triggers]]\nid=\"a\"\nkind=\"poll\"\ncommand=\"x\"",
                "interval_secs",
            ),
            ("[[ui_renderers]]\ntool=\"a\"\nentry=\"a.js\"", ".html"),
            (
                "[[mcp_servers]]\nname=\"a\"",
                "either a `command` or a `url`",
            ),
            ("[[hoks]]\nx=1", "unknown field"),
        ] {
            let e = with(extra).unwrap_err().to_string();
            assert!(e.contains(why), "{extra}: {e}");
        }
        assert!(with("").is_ok());
        assert!(Manifest::parse("[plugin]\nid=\"../x\"\nname=\"P\"\nversion=\"1\"").is_err());
    }

    #[test]
    fn context_providers_are_reviewed_commands() {
        let a = with(
            "[[context_providers]]\nid=\"gh\"\nprefix=\"gh\"\ncommand=\"./gh-ctx\"\nmode=\"persistent\"\ncache_ttl_secs=60\nmax_tokens_hint=4000\n",
        )
        .unwrap();
        let p = &a.context_providers[0];
        assert_eq!(
            (p.mode, p.suggest_timeout_ms, p.resolve_timeout_ms),
            (HookMode::Persistent, 1500, 10_000)
        );
        assert_eq!(a.commands()[0].section, "context_providers");
        let mut b = a.clone();
        b.context_providers[0].command = "./other".into();
        assert_ne!(a.command_digest(), b.command_digest());
        let e = with("[[context_providers]]\nid=\"x\"\nprefix=\"doc\"\ncommand=\"x\"")
            .unwrap_err()
            .to_string();
        assert!(e.contains("built into Oort"), "{e}");
    }

    #[test]
    fn globs() {
        for (p, t, want) in [
            ("*", "", true),
            ("mcp:*", "mcp:a:b", true),
            ("a*c?", "abcd", true),
            ("a*c?", "abc", false),
            ("read_file", "read_files", false),
        ] {
            assert_eq!(glob(p, t), want, "{p} {t}");
        }
    }
}

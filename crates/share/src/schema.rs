//! Share files: one bot, preset or prompt template in a versioned envelope.
//!
//! A share file only describes: a persona, a prompt, which model it was made for and which
//! tools it would like. Models, skills and MCP servers are hints by name; the person importing
//! it maps them to their own. Reading is lenient about fields it does not know (they are
//! reported, not kept) and strict about anything that could run or connect somewhere.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::sanitize::is_secret_name;
use crate::{Sanitizer, ShareError, iso};

/// The format this version writes, and the newest it reads.
pub const SCHEMA_VERSION: u64 = 1;
/// Largest share file, avatar included.
pub const MAX_BUNDLE_BYTES: usize = 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ShareKind {
    Bot,
    Preset,
    PromptTemplate,
}

impl ShareKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Bot => "bot",
            Self::Preset => "preset",
            Self::PromptTemplate => "prompt_template",
        }
    }

    pub fn parse(s: &str) -> Result<Self, ShareError> {
        Ok(match s {
            "bot" => Self::Bot,
            "preset" => Self::Preset,
            "prompt_template" => Self::PromptTemplate,
            other => return Err(ShareError::UnsupportedKind(other.to_string())),
        })
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Meta {
    pub name: String,
    pub description: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub author: Option<String>,
    pub tags: Vec<String>,
    /// RFC 3339.
    pub exported_at: String,
}

/// The model something was made for: advice, never a provider of the author's.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ModelHint {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub vendor: Option<String>,
    pub model: String,
    /// `default`, `off`, `low`, …
    pub reasoning_effort: String,
}

/// The persona of a bot.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Persona {
    pub display_name: String,
    pub bio: String,
    /// `emoji`, `icon` or `image` (then `avatar_ref` is a data URL).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub avatar_kind: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub avatar_ref: Option<String>,
    /// `global`, `bot_only` or `custom`. The memories themselves are never shared.
    pub memory_scope: String,
    /// Tool groups its chats may ever have (`None`: no cap).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub allowed_tools: Option<Vec<String>>,
    /// MCP servers, by name, its chats may ever use (`None`: no cap).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub allowed_mcp_servers: Option<Vec<String>>,
    /// The accent theme of its chats (`None`: that of the app).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub accent: Option<String>,
    /// The scene over its chats. One of a plugin shows only where that plugin is.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub chat_scene: Option<String>,
}

/// A bot or a preset.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AgentPayload {
    pub system_prompt: String,
    pub model: ModelHint,
    /// Builtin tool groups new chats start with.
    pub builtin_groups: Vec<String>,
    /// MCP servers, by name, new chats start with.
    pub mcp_servers: Vec<String>,
    /// Skills, by name.
    pub skills: Vec<String>,
    /// Which tool calls ask first.
    pub approval_policy: String,
    pub session_mode: String,
    pub visuals: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub persona: Option<Persona>,
}

/// A reusable prompt, called as `/name`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PromptPayload {
    pub prompt: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub argument_hint: Option<String>,
    /// Tools the prompt suggests to the model; it grants none.
    pub suggested_tools: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(untagged)]
pub enum Payload {
    Agent(Box<AgentPayload>),
    Prompt(PromptPayload),
}

/// What has to be there for the rest to work, by name.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Dependencies {
    pub skills: Vec<String>,
    pub mcp_servers: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ShareBundle {
    pub schema_version: u64,
    pub kind: ShareKind,
    pub meta: Meta,
    pub payload: Payload,
    pub dependencies: Dependencies,
}

impl<'de> Deserialize<'de> for ShareBundle {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let value = Value::deserialize(d)?;
        Self::from_value(value)
            .map(|parsed| parsed.bundle)
            .map_err(serde::de::Error::custom)
    }
}

/// A share file as it was read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Parsed {
    pub bundle: ShareBundle,
    /// Fields this version does not know (`payload.voice`); they are not imported.
    pub ignored: Vec<String>,
}

/// Fields that would run something, connect somewhere or name a place on a computer. None of
/// them has a use in a share file, so one that has them was not made by Oort.
const FORBIDDEN: [&str; 21] = [
    "args",
    "base_url",
    "binary",
    "command",
    "commands",
    "cwd",
    "endpoint",
    "env",
    "exec",
    "executable",
    "extra_body",
    "extra_headers",
    "headers",
    "hook",
    "hooks",
    "install",
    "script",
    "scripts",
    "url",
    "workspace_root",
    "workspace_roots",
];

fn check_forbidden(v: &Value, at: &str) -> Result<(), ShareError> {
    match v {
        Value::Object(map) => {
            for (k, v) in map {
                let path = if at.is_empty() {
                    k.clone()
                } else {
                    format!("{at}.{k}")
                };
                if FORBIDDEN.contains(&k.to_ascii_lowercase().as_str()) || is_secret_name(k) {
                    return Err(ShareError::Forbidden(path));
                }
                check_forbidden(v, &path)?;
            }
            Ok(())
        }
        Value::Array(items) => items.iter().try_for_each(|v| check_forbidden(v, at)),
        _ => Ok(()),
    }
}

/// Keys of `given` that are missing from what was understood of it. Fields left out because they
/// are empty are known all the same.
fn unknown(given: &Value, known: &Value, optional: &[&str], at: &str, out: &mut Vec<String>) {
    let (Value::Object(given), Value::Object(known)) = (given, known) else {
        return;
    };
    for (k, v) in given {
        let path = if at.is_empty() {
            k.clone()
        } else {
            format!("{at}.{k}")
        };
        match known.get(k) {
            Some(inner) => unknown(v, inner, optional, &path, out),
            None if v.is_null() || optional.contains(&k.as_str()) => {}
            None => out.push(path),
        }
    }
}

/// Fields that are not written when they are absent.
const OPTIONAL: [&str; 10] = [
    "author",
    "vendor",
    "avatar_kind",
    "avatar_ref",
    "allowed_tools",
    "allowed_mcp_servers",
    "accent",
    "chat_scene",
    "persona",
    "argument_hint",
];

impl ShareBundle {
    /// A bundle to give away: every text in it is cleaned.
    pub fn new(
        kind: ShareKind,
        meta: Meta,
        payload: Payload,
        exported_at_ms: i64,
        clean: &Sanitizer,
    ) -> Self {
        let dependencies = match &payload {
            Payload::Agent(a) => {
                let mut servers = a.mcp_servers.clone();
                if let Some(cap) = a
                    .persona
                    .as_ref()
                    .and_then(|p| p.allowed_mcp_servers.as_ref())
                {
                    servers.extend(cap.iter().cloned());
                }
                servers.sort();
                servers.dedup();
                Dependencies {
                    skills: a.skills.clone(),
                    mcp_servers: servers,
                }
            }
            Payload::Prompt(_) => Dependencies::default(),
        };
        Self {
            schema_version: SCHEMA_VERSION,
            kind,
            meta: Meta {
                exported_at: iso(exported_at_ms),
                ..meta
            },
            payload,
            dependencies,
        }
        .cleaned(clean)
    }

    /// The bundle with every text of it cleaned.
    pub fn cleaned(mut self, clean: &Sanitizer) -> Self {
        let text = |s: &mut String| *s = clean.strict(s);
        let list = |l: &mut Vec<String>| l.iter_mut().for_each(|s| *s = clean.strict(s));
        text(&mut self.meta.name);
        text(&mut self.meta.description);
        self.meta.author.iter_mut().for_each(text);
        list(&mut self.meta.tags);
        list(&mut self.dependencies.skills);
        list(&mut self.dependencies.mcp_servers);
        match &mut self.payload {
            Payload::Agent(a) => {
                text(&mut a.system_prompt);
                text(&mut a.model.model);
                list(&mut a.mcp_servers);
                list(&mut a.skills);
                if let Some(p) = &mut a.persona {
                    text(&mut p.display_name);
                    text(&mut p.bio);
                    p.allowed_mcp_servers.iter_mut().for_each(list);
                    p.accent.iter_mut().for_each(text);
                    // Only a name like `plugin:rain/rain`, whose slash is not that of a path.
                    p.chat_scene.take_if(|s| {
                        !s.bytes().all(|b| {
                            b.is_ascii_lowercase() || b.is_ascii_digit() || b"-:/".contains(&b)
                        })
                    });
                    // Only what works without the author's server or the network.
                    let portable = match (p.avatar_kind.as_deref(), &p.avatar_ref) {
                        (Some("emoji" | "icon"), Some(_)) => true,
                        (Some("image"), Some(r)) => crate::is_image_data_url(r),
                        _ => false,
                    };
                    if !portable {
                        p.avatar_kind = None;
                        p.avatar_ref = None;
                    }
                }
            }
            Payload::Prompt(p) => {
                text(&mut p.prompt);
                p.argument_hint.iter_mut().for_each(text);
                list(&mut p.suggested_tools);
            }
        }
        self
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).unwrap_or_default()
    }

    /// `{name}.oort-share.json`
    pub fn file_name(&self) -> String {
        format!("{}.oort-share.json", crate::file_stem(&self.meta.name))
    }

    /// Reads a share file from anywhere.
    pub fn parse(json: &[u8]) -> Result<Parsed, ShareError> {
        if json.len() > MAX_BUNDLE_BYTES {
            return Err(ShareError::TooLarge {
                size: json.len(),
                max: MAX_BUNDLE_BYTES,
            });
        }
        let value = serde_json::from_slice(json).map_err(|e| ShareError::Invalid(e.to_string()))?;
        Self::from_value(value)
    }

    pub fn from_value(value: Value) -> Result<Parsed, ShareError> {
        let invalid = |e: serde_json::Error| ShareError::Invalid(e.to_string());
        let missing = |what: &str| ShareError::Invalid(format!("`{what}` is missing"));
        let obj = value
            .as_object()
            .ok_or_else(|| ShareError::Invalid("expected a JSON object".into()))?;
        let schema_version = obj
            .get("schema_version")
            .and_then(Value::as_u64)
            .ok_or_else(|| missing("schema_version"))?;
        if schema_version == 0 || schema_version > SCHEMA_VERSION {
            return Err(ShareError::UnsupportedVersion(schema_version));
        }
        let kind = ShareKind::parse(
            obj.get("kind")
                .and_then(Value::as_str)
                .ok_or_else(|| missing("kind"))?,
        )?;
        check_forbidden(&value, "")?;

        let payload = obj
            .get("payload")
            .filter(|p| p.is_object())
            .cloned()
            .ok_or_else(|| missing("payload"))?;
        let payload = match kind {
            ShareKind::Bot | ShareKind::Preset => {
                let mut agent: AgentPayload = serde_json::from_value(payload).map_err(invalid)?;
                if kind == ShareKind::Preset {
                    agent.persona = None;
                } else {
                    agent.persona.get_or_insert_default();
                }
                Payload::Agent(Box::new(agent))
            }
            ShareKind::PromptTemplate => {
                Payload::Prompt(serde_json::from_value(payload).map_err(invalid)?)
            }
        };
        let part = |key: &str| {
            obj.get(key)
                .filter(|v| !v.is_null())
                .cloned()
                .unwrap_or_else(|| Value::Object(Default::default()))
        };
        let bundle = Self {
            schema_version,
            kind,
            meta: serde_json::from_value(part("meta")).map_err(invalid)?,
            payload,
            dependencies: serde_json::from_value(part("dependencies")).map_err(invalid)?,
        };
        if bundle.meta.name.trim().is_empty() {
            return Err(missing("meta.name"));
        }
        let mut ignored = Vec::new();
        let known = serde_json::to_value(&bundle).map_err(invalid)?;
        unknown(&value, &known, &OPTIONAL, "", &mut ignored);
        Ok(Parsed { bundle, ignored })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn bot() -> ShareBundle {
        ShareBundle::new(
            ShareKind::Bot,
            Meta {
                name: "Mia".into(),
                description: "Plans meals".into(),
                author: Some("bob".into()),
                ..Meta::default()
            },
            Payload::Agent(Box::new(AgentPayload {
                system_prompt: "Notes are in /home/bob/notes/a.md, key sk-abcdefghij0123456789xyz"
                    .into(),
                model: ModelHint {
                    vendor: Some("anthropic".into()),
                    model: "m-1".into(),
                    reasoning_effort: "high".into(),
                },
                builtin_groups: vec!["memory".into()],
                mcp_servers: vec!["calendar".into()],
                persona: Some(Persona {
                    display_name: "Mia".into(),
                    avatar_kind: Some("image".into()),
                    avatar_ref: Some("/api/attachments/1".into()),
                    allowed_mcp_servers: Some(vec!["calendar".into(), "mail".into()]),
                    accent: Some("lunar".into()),
                    chat_scene: Some("plugin:oort-rainy-day/rain".into()),
                    ..Persona::default()
                }),
                ..AgentPayload::default()
            })),
            0,
            &Sanitizer::new(),
        )
    }

    #[test]
    fn writes_and_reads_itself() {
        let b = bot();
        let json = b.to_json();
        assert!(!json.contains("/home/bob") && !json.contains("sk-abc") && !json.contains("/api/"));
        assert!(json.contains("<path>/a.md"));
        assert!(json.contains("\"plugin:oort-rainy-day/rain\""));
        assert_eq!(b.dependencies.mcp_servers, ["calendar", "mail"]);
        assert_eq!(b.meta.exported_at, "1970-01-01T00:00:00Z");
        assert_eq!(b.file_name(), "mia.oort-share.json");
        let read = ShareBundle::parse(json.as_bytes()).unwrap();
        assert_eq!(read.bundle, b);
        assert_eq!(read.ignored, Vec::<String>::new());
    }

    #[test]
    fn unknown_fields_are_reported_and_dropped() {
        let mut v = serde_json::to_value(bot()).unwrap();
        v["payload"]["voice"] = json!("alto");
        v["payload"]["persona"]["mood"] = json!({"a": 1});
        v["extra"] = json!(1);
        let read = ShareBundle::from_value(v).unwrap();
        let mut ignored = read.ignored;
        ignored.sort();
        assert_eq!(ignored, ["extra", "payload.persona.mood", "payload.voice"]);
        assert_eq!(read.bundle, bot());
    }

    #[test]
    fn refuses_what_could_run_or_connect() {
        for (path, value) in [
            ("command", json!("rm -rf /")),
            ("hooks", json!([])),
            ("mcp", json!([{"name": "x", "env": {}}])),
            ("api_key", json!("x")),
            ("workspace_root", json!("/")),
        ] {
            let mut v = serde_json::to_value(bot()).unwrap();
            v["payload"][path] = value;
            assert!(
                matches!(ShareBundle::from_value(v), Err(ShareError::Forbidden(_))),
                "{path}"
            );
        }
        // Dependencies are names, not definitions.
        let mut v = serde_json::to_value(bot()).unwrap();
        v["dependencies"]["mcp_servers"] = json!([{"name": "x"}]);
        assert!(ShareBundle::from_value(v).is_err());
    }

    #[test]
    fn versions_and_kinds() {
        let with = |k: &str, value: Value| {
            let mut v = serde_json::to_value(bot()).unwrap();
            v[k] = value;
            ShareBundle::from_value(v).unwrap_err()
        };
        assert_eq!(
            with("schema_version", json!(2)),
            ShareError::UnsupportedVersion(2)
        );
        assert_eq!(
            with("kind", json!("workflow")),
            ShareError::UnsupportedKind("workflow".into())
        );
        assert!(matches!(with("payload", json!(1)), ShareError::Invalid(_)));
        assert!(ShareBundle::parse(b"{}").is_err());
        assert!(matches!(
            ShareBundle::parse(&vec![b' '; MAX_BUNDLE_BYTES + 1]),
            Err(ShareError::TooLarge { .. })
        ));
    }

    #[test]
    fn a_prompt_template_needs_little() {
        let read = ShareBundle::parse(
            br#"{"schema_version":1,"kind":"prompt_template","meta":{"name":"review"},"payload":{"prompt":"Review $ARGUMENTS"}}"#,
        )
        .unwrap();
        assert!(
            matches!(read.bundle.payload, Payload::Prompt(p) if p.prompt == "Review $ARGUMENTS")
        );
    }
}

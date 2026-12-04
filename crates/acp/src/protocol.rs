//! ACP v1 message types: the official [`agent_client_protocol`] schema, re-exported, plus the
//! small helpers Oort builds on it (content text, permission choices, the config option view).
//!
//! The official crate turns on `serde_json/preserve_order` for the whole workspace. Oort's
//! prompt prefixes do not depend on serde_json's key order (`oort_llm::canonical`, #120), so
//! that is harmless.

use serde::{Deserialize, Serialize};
use serde_json::Value;

pub use agent_client_protocol::schema::{MaybeUndefined, ProtocolVersion};
pub use agent_client_protocol::v1::schema::*;

/// The text of a content block received from the agent (`text`, embedded text resources and
/// resource links), if it has one.
pub fn content_text(block: &ContentBlock) -> Option<String> {
    match block {
        ContentBlock::Text(t) => Some(t.text.clone()),
        ContentBlock::Resource(r) => match &r.resource {
            EmbeddedResourceResource::TextResourceContents(t) => Some(t.text.clone()),
            _ => None,
        },
        ContentBlock::ResourceLink(l) => Some(format!("[{}]", l.uri)),
        _ => None,
    }
}

/// An image content block received from the agent: its MIME type and Base64 data.
pub fn content_image(block: &ContentBlock) -> Option<(String, String)> {
    match block {
        ContentBlock::Image(i) if !i.data.is_empty() => Some((i.mime_type.clone(), i.data.clone())),
        ContentBlock::Resource(r) => match &r.resource {
            EmbeddedResourceResource::BlobResourceContents(b)
                if b.mime_type
                    .as_deref()
                    .is_some_and(|m| m.starts_with("image/")) =>
            {
                Some((b.mime_type.clone().unwrap_or_default(), b.blob.clone()))
            }
            _ => None,
        },
        _ => None,
    }
}

/// A text content block.
pub fn text_block(text: impl Into<String>) -> ContentBlock {
    ContentBlock::Text(TextContent::new(text))
}

/// The wire name of a serde enum value (`ToolKind::Execute` → `execute`).
pub fn wire_name(v: &impl Serialize) -> String {
    match serde_json::to_value(v) {
        Ok(Value::String(s)) => s,
        Ok(other) => other.to_string(),
        Err(_) => String::new(),
    }
}

// ----- session/request_permission --------------------------------------------------------------

/// What the user (or a policy) decided about a permission request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PermissionChoice {
    AllowOnce,
    AllowAlways,
    RejectOnce,
}

fn selected(o: &PermissionOption) -> RequestPermissionOutcome {
    RequestPermissionOutcome::Selected(SelectedPermissionOutcome::new(o.option_id.clone()))
}

/// The agent's option that best matches `choice` (falling back to the nearest kind).
pub fn pick_option(
    options: &[PermissionOption],
    choice: PermissionChoice,
) -> RequestPermissionOutcome {
    use PermissionOptionKind::*;
    let order: &[PermissionOptionKind] = match choice {
        PermissionChoice::AllowAlways => &[AllowAlways, AllowOnce],
        PermissionChoice::AllowOnce => &[AllowOnce, AllowAlways],
        PermissionChoice::RejectOnce => &[RejectOnce, RejectAlways],
    };
    order
        .iter()
        .find_map(|kind| options.iter().find(|o| o.kind == *kind))
        .map(selected)
        .unwrap_or(RequestPermissionOutcome::Cancelled)
}

/// The option named by `answer`: its id or its kind (`allow_always`, …).
pub fn option_named(
    options: &[PermissionOption],
    answer: &str,
) -> Option<RequestPermissionOutcome> {
    options
        .iter()
        .find(|o| &*o.option_id.0 == answer || wire_name(&o.kind) == answer)
        .map(selected)
}

// ----- session config options (model, thought level, …) -----------------------------------------

/// A value for `session/set_config_option`: a select option's value id, or a boolean.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConfigValue {
    Id(String),
    Bool(bool),
}

impl ConfigValue {
    pub fn id(v: impl Into<String>) -> Self {
        Self::Id(v.into())
    }

    pub fn bool(value: bool) -> Self {
        Self::Bool(value)
    }

    /// From a plain JSON scalar: a string is a value id, a boolean a toggle.
    pub fn from_json(v: &Value) -> Option<Self> {
        match v {
            Value::String(s) => Some(Self::Id(s.clone())),
            Value::Bool(b) => Some(Self::Bool(*b)),
            _ => None,
        }
    }

    /// The plain JSON scalar ([`Self::from_json`]'s inverse).
    pub fn to_json(&self) -> Value {
        match self {
            Self::Id(v) => Value::String(v.clone()),
            Self::Bool(b) => Value::Bool(*b),
        }
    }

    pub fn to_wire(&self) -> SessionConfigOptionValue {
        match self {
            Self::Id(v) => SessionConfigOptionValue::from(v.as_str()),
            Self::Bool(b) => SessionConfigOptionValue::from(*b),
        }
    }
}

/// One selectable value of a `select` option, with the group it is listed under (if any).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConfigChoice {
    pub value: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
}

/// What Oort shows of an agent's config option (`configOptions`): grouped select options are
/// flattened with their group name. This is the shape the web UI and stored probes use.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConfigOption {
    pub id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// `mode`, `model`, `model_config`, `thought_level`, or an agent's own (`_…`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub category: Option<String>,
    #[serde(flatten)]
    pub kind: ConfigKind,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ConfigKind {
    Select {
        current_value: String,
        options: Vec<ConfigChoice>,
    },
    Boolean {
        current_value: bool,
    },
}

impl ConfigOption {
    /// Whether `value` is one this option accepts.
    pub fn accepts(&self, value: &ConfigValue) -> bool {
        match (&self.kind, value) {
            (ConfigKind::Select { options, .. }, ConfigValue::Id(v)) => {
                options.iter().any(|o| &o.value == v)
            }
            (ConfigKind::Boolean { .. }, ConfigValue::Bool(_)) => true,
            _ => false,
        }
    }

    pub fn current(&self) -> ConfigValue {
        match &self.kind {
            ConfigKind::Select { current_value, .. } => ConfigValue::Id(current_value.clone()),
            ConfigKind::Boolean { current_value } => ConfigValue::Bool(*current_value),
        }
    }

    /// Makes `value` the current one, if the option accepts it.
    pub fn set_current(&mut self, value: &ConfigValue) {
        match (&mut self.kind, value) {
            (
                ConfigKind::Select {
                    current_value,
                    options,
                },
                ConfigValue::Id(v),
            ) if options.iter().any(|o| &o.value == v) => *current_value = v.clone(),
            (ConfigKind::Boolean { current_value }, ConfigValue::Bool(b)) => *current_value = *b,
            _ => {}
        }
    }
}

fn choice(o: &SessionConfigSelectOption, group: Option<&str>) -> ConfigChoice {
    ConfigChoice {
        value: o.value.0.to_string(),
        name: o.name.clone(),
        description: o.description.clone(),
        group: group.map(str::to_string),
    }
}

/// Oort's view of the agent's config options. Kinds Oort does not know are left out, as the
/// spec asks of clients.
pub fn config_view(options: &[SessionConfigOption]) -> Vec<ConfigOption> {
    options
        .iter()
        .filter_map(|o| {
            let kind = match &o.kind {
                SessionConfigKind::Select(s) => ConfigKind::Select {
                    current_value: s.current_value.0.to_string(),
                    options: match &s.options {
                        SessionConfigSelectOptions::Ungrouped(list) => {
                            list.iter().map(|c| choice(c, None)).collect()
                        }
                        SessionConfigSelectOptions::Grouped(groups) => groups
                            .iter()
                            .flat_map(|g| g.options.iter().map(|c| choice(c, Some(&g.name))))
                            .collect(),
                        _ => vec![],
                    },
                },
                SessionConfigKind::Boolean(b) => ConfigKind::Boolean {
                    current_value: b.current_value,
                },
                _ => return None,
            };
            Some(ConfigOption {
                id: o.id.0.to_string(),
                name: o.name.clone(),
                description: o.description.clone(),
                category: o.category.as_ref().map(wire_name),
                kind,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn config_options_become_the_view() {
        let v = json!([
            {"id": "model", "name": "Model", "category": "model", "type": "select", "currentValue": "a",
             "options": [{"value": "a", "name": "A"}, {"value": "b", "name": "B", "description": "big"}]},
            {"id": "effort", "name": "Effort", "category": "thought_level", "type": "select", "currentValue": "low",
             "options": [{"group": "g", "name": "Levels", "options": [{"value": "low", "name": "Low"}]}]},
            {"id": "fast", "name": "Fast", "type": "boolean", "currentValue": true},
            {"id": "x", "name": "Custom", "category": "_speed", "type": "boolean", "currentValue": false}
        ]);
        let wire: Vec<SessionConfigOption> = serde_json::from_value(v).unwrap();
        let o = config_view(&wire);
        assert_eq!(o.len(), 4);
        assert_eq!(o[0].category.as_deref(), Some("model"));
        assert_eq!(o[1].category.as_deref(), Some("thought_level"));
        assert_eq!(o[3].category.as_deref(), Some("_speed"));
        let ConfigKind::Select { options, .. } = &o[1].kind else {
            panic!()
        };
        assert_eq!(options[0].group.as_deref(), Some("Levels"));
        assert!(o[0].accepts(&ConfigValue::id("b")));
        assert!(!o[0].accepts(&ConfigValue::id("z")));
        assert!(o[2].accepts(&ConfigValue::bool(false)));
        // The view round-trips through JSON (stored probes).
        let back: Vec<ConfigOption> =
            serde_json::from_value(serde_json::to_value(&o).unwrap()).unwrap();
        assert_eq!(back, o);

        assert_eq!(
            serde_json::to_value(SetSessionConfigOptionRequest::new(
                "s",
                "fast",
                ConfigValue::bool(false).to_wire()
            ))
            .unwrap(),
            json!({"sessionId": "s", "configId": "fast", "type": "boolean", "value": false})
        );
        assert_eq!(
            serde_json::to_value(SetSessionConfigOptionRequest::new(
                "s",
                "model",
                ConfigValue::id("b").to_wire()
            ))
            .unwrap(),
            json!({"sessionId": "s", "configId": "model", "value": "b"})
        );
    }

    #[test]
    fn content_text_reads_text_resources_and_links() {
        let n: SessionNotification = serde_json::from_value(json!({
            "sessionId": "s1",
            "update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "hi"}}
        }))
        .unwrap();
        let SessionUpdate::AgentMessageChunk(c) = n.update else {
            panic!()
        };
        assert_eq!(content_text(&c.content).as_deref(), Some("hi"));
        let link: ContentBlock = serde_json::from_value(
            json!({"type": "resource_link", "name": "a", "uri": "file:///a"}),
        )
        .unwrap();
        assert_eq!(content_text(&link).as_deref(), Some("[file:///a]"));
    }

    #[test]
    fn picks_nearest_permission_option() {
        let options: Vec<PermissionOption> = serde_json::from_value(json!([
            {"optionId": "y", "name": "Yes", "kind": "allow_once"},
            {"optionId": "n", "name": "No", "kind": "reject_once"}
        ]))
        .unwrap();
        let id = |o: RequestPermissionOutcome| match o {
            RequestPermissionOutcome::Selected(s) => s.option_id.0.to_string(),
            _ => "cancelled".into(),
        };
        assert_eq!(
            id(pick_option(&options, PermissionChoice::AllowAlways)),
            "y"
        );
        assert_eq!(id(pick_option(&options, PermissionChoice::RejectOnce)), "n");
        assert_eq!(
            id(pick_option(&[], PermissionChoice::AllowOnce)),
            "cancelled"
        );
        assert_eq!(id(option_named(&options, "reject_once").unwrap()), "n");
        assert_eq!(id(option_named(&options, "y").unwrap()), "y");
        assert!(option_named(&options, "allow_always").is_none());
    }
}

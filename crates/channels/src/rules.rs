//! What a channel is told (`rules_json`), who may talk to it (`chat_policy_json`) and how its
//! `config_json` is shown (`GET` masks every secret).

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// The lifecycle events notifications are made for.
pub const EVENTS: [&str; 6] = [
    "turn_completed",
    "needs_approval",
    // A running tool asks something (MCP elicitation, #282).
    "elicitation_required",
    "session_halted",
    "scheduled_run_completed",
    // A bot wrote to a chat of the web UI by itself (#293).
    "proactive_message",
];

/// Shown instead of a secret, and recognized when it comes back unchanged.
pub const SECRET_MASK: &str = "••••••••";

fn all_events() -> Vec<String> {
    EVENTS.iter().map(|e| e.to_string()).collect()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Rules {
    pub events: Vec<String>,
    /// `turn_completed` only for turns that took at least this long.
    pub min_turn_duration_secs: u64,
    /// `HH:MM-HH:MM` in the server's local time (it may wrap midnight); anything after the
    /// second time (`JST`) is a note for people.
    pub quiet_hours: Option<String>,
    /// Nothing about a session someone is looking at in a foreground tab.
    pub only_when_unattended: bool,
    /// Whose sessions it hears about. Absent in older `rules_json`: `auto`.
    pub scope: NotifyScope,
}

impl Default for Rules {
    fn default() -> Self {
        Self {
            events: all_events(),
            min_turn_duration_secs: 0,
            quiet_hours: None,
            only_when_unattended: true,
            scope: NotifyScope::Auto,
        }
    }
}

/// Which sessions' notices a channel gets (see `channels::scope`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NotifyScope {
    /// `bound` for a two-way chat, `all` for a one-way sink.
    #[default]
    Auto,
    /// Every session's.
    All,
    /// Only sessions bound to this channel, or talking to the bot it fronts.
    Bound,
}

/// Minutes after midnight.
fn hm(s: &str) -> Option<u32> {
    let (h, m) = s.trim().split_once(':')?;
    let (h, m): (u32, u32) = (h.trim().parse().ok()?, m.trim().get(..2)?.parse().ok()?);
    (h < 24 && m < 60).then_some(h * 60 + m)
}

/// `(start, end)` of `23:00 – 07:30 JST`.
pub fn parse_quiet_hours(s: &str) -> Option<(u32, u32)> {
    let s = s.trim();
    let (a, b) = s.split_once(['-', '–', '~'])?;
    Some((hm(a)?, hm(b.split_whitespace().next()?)?))
}

impl Rules {
    pub fn parse(json: &str) -> Self {
        serde_json::from_str(json).unwrap_or_default()
    }

    pub fn validate(&self) -> Result<(), String> {
        if let Some(e) = self.events.iter().find(|e| !EVENTS.contains(&e.as_str())) {
            return Err(format!("unknown event `{e}`"));
        }
        if let Some(q) = self.quiet_hours.as_deref().filter(|q| !q.trim().is_empty())
            && parse_quiet_hours(q).is_none()
        {
            return Err(format!("quiet hours `{q}` are not HH:MM-HH:MM"));
        }
        if self.min_turn_duration_secs > 24 * 3600 {
            return Err("the minimum turn duration is at most a day".into());
        }
        Ok(())
    }

    /// `minute`: minutes after local midnight now.
    pub fn allows(&self, event: &str, turn_secs: Option<u64>, minute: u32) -> bool {
        if !self.events.iter().any(|e| e == event) {
            return false;
        }
        if event == "turn_completed" && turn_secs.unwrap_or(0) < self.min_turn_duration_secs {
            return false;
        }
        match self.quiet_hours.as_deref().and_then(parse_quiet_hours) {
            Some((start, end)) if start <= end => !(start..end).contains(&minute),
            Some((start, end)) => !(minute >= start || minute < end),
            None => true,
        }
    }
}

/// Minutes after local midnight.
pub fn local_minute() -> u32 {
    use chrono::Timelike;
    let now = chrono::Local::now();
    now.hour() * 60 + now.minute()
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GroupPolicy {
    /// In group chats only messages that mention the bot.
    #[default]
    MentionOnly,
    /// Every message of an allowed sender.
    Open,
    /// Direct messages only.
    DirectOnly,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DefaultApproval {
    /// Sessions started from the chat ask before writing; the chat can answer.
    #[default]
    AskRemote,
    /// Every call asks; the chat can answer.
    AlwaysAsk,
    /// Approvals are answered in Oort only: the chat gets no buttons.
    WebOnly,
}

impl DefaultApproval {
    pub fn policy(self) -> oort_agent::ApprovalPolicyKind {
        match self {
            Self::AlwaysAsk => oort_agent::ApprovalPolicyKind::AlwaysAsk,
            Self::AskRemote | Self::WebOnly => oort_agent::ApprovalPolicyKind::AutoReadonly,
        }
    }

    pub fn remote(self) -> bool {
        self != Self::WebOnly
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ChatPolicy {
    /// Sender ids allowed to talk to Oort. Empty: nobody (a new channel is closed).
    pub allowed_senders: Vec<String>,
    pub group_policy: GroupPolicy,
    pub default_approval: DefaultApproval,
    /// What `/new` starts sessions with; without one, the project's default, then the first
    /// enabled non-mock provider.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default_preset_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default_project_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default_provider_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default_model: Option<String>,
    /// An external agent (ACP or Codex app-server) for `/new`, instead of a provider and model;
    /// the project still gives the folder.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default_agent_id: Option<String>,
    /// How replies reach bound chats while a turn runs (#219).
    pub stream_mode: StreamMode,
    /// Least time between two updates of a streamed reply; `None`: [`STREAM_INTERVAL_MS`].
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stream_interval_ms: Option<u64>,
    /// Emoji on received messages: seen, done or failed (#282).
    #[serde(skip_serializing_if = "is_default")]
    pub ack_reactions: Switch,
    /// Transcribing received voice messages.
    #[serde(skip_serializing_if = "is_default")]
    pub voice_input: Switch,
    /// Answering with voice messages as well.
    #[serde(skip_serializing_if = "is_default")]
    pub voice_replies: VoiceReplies,
}

fn is_default<T: Default + PartialEq>(v: &T) -> bool {
    *v == T::default()
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Switch {
    /// Wherever the channel can.
    #[default]
    Auto,
    Off,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VoiceReplies {
    #[default]
    Off,
    /// To voice messages.
    Voice,
    Always,
}

/// The default time between two updates of a streamed reply.
pub const STREAM_INTERVAL_MS: u64 = 1000;
/// What `stream_interval_ms` may be.
pub const STREAM_INTERVAL_RANGE: std::ops::RangeInclusive<u64> = 300..=60_000;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StreamMode {
    /// The channel's native streaming, else sending once and editing, else the whole reply
    /// when the turn ends.
    #[default]
    Auto,
    /// Sending once and editing, even where the channel streams natively.
    Edit,
    /// The whole reply when the turn ends.
    Off,
}

impl ChatPolicy {
    pub fn parse(json: &str) -> Self {
        serde_json::from_str(json).unwrap_or_default()
    }

    pub fn validate(&self) -> Result<(), String> {
        match self.stream_interval_ms {
            Some(ms) if !STREAM_INTERVAL_RANGE.contains(&ms) => Err(format!(
                "stream_interval_ms must be {}-{}",
                STREAM_INTERVAL_RANGE.start(),
                STREAM_INTERVAL_RANGE.end()
            )),
            _ => Ok(()),
        }
    }

    pub fn stream_interval(&self) -> std::time::Duration {
        let ms = self
            .stream_interval_ms
            .unwrap_or(STREAM_INTERVAL_MS)
            .clamp(*STREAM_INTERVAL_RANGE.start(), *STREAM_INTERVAL_RANGE.end());
        std::time::Duration::from_millis(ms)
    }

    pub fn allows_sender(&self, sender: &str) -> bool {
        self.allowed_senders.iter().any(|s| s == sender)
    }

    /// Whether a message may reach a session, or why not.
    pub fn admit(&self, sender: &str, is_direct: bool, mentioned: bool) -> Result<(), String> {
        if !self.allows_sender(sender) {
            return Err(format!("sender `{sender}` is not in allowed_senders"));
        }
        match (self.group_policy, is_direct) {
            (_, true) | (GroupPolicy::Open, false) => Ok(()),
            (GroupPolicy::MentionOnly, false) if mentioned => Ok(()),
            (GroupPolicy::MentionOnly, false) => {
                Err("group messages must mention the bot (mention_only)".into())
            }
            (GroupPolicy::DirectOnly, false) => {
                Err("this channel takes direct messages only".into())
            }
        }
    }
}

/// Keys whose values are secrets: marked `x-secret` in the schema, or named like one.
fn secret_keys(schema: &Value, config: &Map<String, Value>) -> Vec<String> {
    let marked = |k: &str| {
        schema
            .pointer(&format!("/properties/{k}/x-secret"))
            .and_then(Value::as_bool)
            .unwrap_or(false)
    };
    config
        .keys()
        .filter(|k| marked(k) || oort_agent::secret::is_sensitive_name(k) || k.ends_with("_ref"))
        .cloned()
        .collect()
}

/// `config_json` as the API shows it: every secret replaced by [`SECRET_MASK`].
pub fn mask_config(schema: &Value, config: &Value) -> Value {
    let Some(map) = config.as_object() else {
        return Value::Object(Map::new());
    };
    let mut out = map.clone();
    for k in secret_keys(schema, map) {
        if out.get(&k).is_some_and(|v| !v.is_null() && v != "") {
            out.insert(k, Value::String(SECRET_MASK.into()));
        }
    }
    Value::Object(out)
}

/// A new `config_json`: a secret sent back masked keeps the stored value.
pub fn merge_config(schema: &Value, stored: &Value, incoming: &Value) -> Result<Value, String> {
    let Some(map) = incoming.as_object() else {
        return Err("`config` must be a JSON object".into());
    };
    let mut out = map.clone();
    for k in secret_keys(schema, map) {
        if out.get(&k).is_some_and(|v| v == SECRET_MASK) {
            match stored.get(&k) {
                Some(v) => out.insert(k, v.clone()),
                None => out.remove(&k),
            };
        }
    }
    if let Some(props) = schema.get("properties").and_then(Value::as_object)
        && schema.get("additionalProperties") == Some(&Value::Bool(false))
        && let Some(k) = out.keys().find(|k| !props.contains_key(*k))
    {
        return Err(format!("unknown config key `{k}`"));
    }
    Ok(Value::Object(out))
}

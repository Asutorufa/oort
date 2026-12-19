//! Cross-session memory: the Personal Memory Notebook (#257).
//!
//! Memories are searched on demand through the `memory_*` tools and never injected into prompts
//! automatically, so the frozen session prefix (and its cache) does not move when one changes.
//! Each entry carries a category, an on/off switch, which bots may read it, where it came from
//! and who wrote it last.

use async_trait::async_trait;
use serde::{Deserialize, Serialize};

use crate::store::StoreError;

/// What a memory is about; the Memory Notebook filters by it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemoryCategory {
    Preferences,
    Routines,
    People,
    Places,
    Work,
    #[default]
    General,
}

impl MemoryCategory {
    pub const ALL: [Self; 6] = [
        Self::Preferences,
        Self::Routines,
        Self::People,
        Self::Places,
        Self::Work,
        Self::General,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Preferences => "preferences",
            Self::Routines => "routines",
            Self::People => "people",
            Self::Places => "places",
            Self::Work => "work",
            Self::General => "general",
        }
    }

    pub fn parse(s: &str) -> Result<Self, StoreError> {
        Self::ALL
            .into_iter()
            .find(|c| c.as_str() == s)
            .ok_or_else(|| StoreError::Corrupt(format!("unknown memory category {s:?}")))
    }
}

/// Which sessions may read a memory.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemoryVisibility {
    /// The shared notebook: every session except `bot_only` bots.
    #[default]
    Global,
    /// One bot's private notebook (`allowed_bot_ids` holds exactly that bot).
    BotOnly,
    /// Only the bots listed in `allowed_bot_ids`.
    SelectedBots,
}

impl MemoryVisibility {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Global => "global",
            Self::BotOnly => "bot_only",
            Self::SelectedBots => "selected_bots",
        }
    }

    pub fn parse(s: &str) -> Result<Self, StoreError> {
        [Self::Global, Self::BotOnly, Self::SelectedBots]
            .into_iter()
            .find(|v| v.as_str() == s)
            .ok_or_else(|| StoreError::Corrupt(format!("unknown memory scope type {s:?}")))
    }
}

/// Who wrote a memory last. A memory the person edited is locked against silent agent
/// overwrites.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemoryAuthor {
    User,
    #[default]
    Agent,
}

impl MemoryAuthor {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::User => "user",
            Self::Agent => "agent",
        }
    }

    pub fn parse(s: &str) -> Result<Self, StoreError> {
        match s {
            "user" => Ok(Self::User),
            "agent" => Ok(Self::Agent),
            _ => Err(StoreError::Corrupt(format!("unknown memory author {s:?}"))),
        }
    }
}

const fn yes() -> bool {
    true
}

/// Cross-session memory (preferences, routines, people, project facts). Searched on demand;
/// never injected into prompts automatically.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoryRecord {
    pub id: String,
    pub title: String,
    pub content: String,
    pub tags: Vec<String>,
    /// `global`, or a workspace / project identifier.
    pub scope: String,
    #[serde(default)]
    pub category: MemoryCategory,
    /// Which bots may read it (see [`MemoryVisibility`]).
    #[serde(default)]
    pub scope_type: MemoryVisibility,
    /// The bots of a `bot_only` / `selected_bots` memory (empty for `global`).
    #[serde(default)]
    pub allowed_bot_ids: Vec<String>,
    /// A disabled memory stays in the notebook but no agent can see it.
    #[serde(default = "yes")]
    pub enabled: bool,
    /// The conversation that created or last updated it.
    #[serde(default)]
    pub source_session_id: Option<String>,
    /// The tool call (in that conversation) that saved it.
    #[serde(default)]
    pub source_message_id: Option<String>,
    #[serde(default)]
    pub updated_by: MemoryAuthor,
    pub created_at: i64,
    pub updated_at: i64,
}

impl MemoryRecord {
    /// A new, enabled, shared `general` memory written by the agent.
    pub fn new(
        id: impl Into<String>,
        title: impl Into<String>,
        content: impl Into<String>,
        now: i64,
    ) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            content: content.into(),
            tags: vec![],
            scope: "global".into(),
            category: MemoryCategory::General,
            scope_type: MemoryVisibility::Global,
            allowed_bot_ids: vec![],
            enabled: true,
            source_session_id: None,
            source_message_id: None,
            updated_by: MemoryAuthor::Agent,
            created_at: now,
            updated_at: now,
        }
    }

    /// Whether a session reading as `reader` may see this memory (ignores `enabled`).
    pub fn readable_by(&self, reader: &MemoryReader) -> bool {
        match self.scope_type {
            MemoryVisibility::Global => reader.shared,
            MemoryVisibility::BotOnly | MemoryVisibility::SelectedBots => reader
                .bot_id
                .as_ref()
                .is_some_and(|b| self.allowed_bot_ids.contains(b)),
        }
    }
}

/// Who is reading the notebook: a bot (or none) and whether it sees the shared notebook.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoryReader {
    pub bot_id: Option<String>,
    pub shared: bool,
}

impl MemoryReader {
    /// A session that is not a bot's: the shared notebook only.
    pub fn shared() -> Self {
        Self {
            bot_id: None,
            shared: true,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoryQuery {
    /// Full-text query (empty: most recent first).
    pub text: String,
    /// Every tag must be present.
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub scope: Option<String>,
    #[serde(default)]
    pub category: Option<MemoryCategory>,
    /// Only enabled (`Some(true)`) or disabled (`Some(false)`) memories.
    #[serde(default)]
    pub enabled: Option<bool>,
    /// Only the memories this reader may see.
    #[serde(default)]
    pub reader: Option<MemoryReader>,
    #[serde(default)]
    pub limit: Option<u32>,
}

impl MemoryQuery {
    /// Whether `m` passes every filter except the full-text one.
    pub fn admits(&self, m: &MemoryRecord) -> bool {
        self.scope.as_ref().is_none_or(|s| s == &m.scope)
            && self.category.is_none_or(|c| c == m.category)
            && self.enabled.is_none_or(|e| e == m.enabled)
            && self.reader.as_ref().is_none_or(|r| m.readable_by(r))
            && self
                .tags
                .iter()
                .all(|t| m.tags.iter().any(|x| x.eq_ignore_ascii_case(t)))
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct MemoryHit {
    #[serde(flatten)]
    pub memory: MemoryRecord,
    /// Relevance (higher is better; 0 without a text query).
    pub score: f64,
}

#[async_trait]
pub trait MemoryStore: Send + Sync {
    async fn search_memories(&self, q: &MemoryQuery) -> Result<Vec<MemoryHit>, StoreError>;
    async fn get_memory(&self, id: &str) -> Result<MemoryRecord, StoreError>;
    async fn create_memory(&self, rec: &MemoryRecord) -> Result<(), StoreError>;
    async fn update_memory(&self, rec: &MemoryRecord) -> Result<(), StoreError>;
    async fn delete_memory(&self, id: &str) -> Result<(), StoreError>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn visibility_follows_bot_and_shared_notebook() {
        let mut m = MemoryRecord::new("m", "t", "c", 0);
        let plain = MemoryReader::shared();
        let mia = MemoryReader {
            bot_id: Some("mia".into()),
            shared: true,
        };
        let private = MemoryReader {
            bot_id: Some("mia".into()),
            shared: false,
        };
        assert!(m.readable_by(&plain) && m.readable_by(&mia) && !m.readable_by(&private));
        m.scope_type = MemoryVisibility::SelectedBots;
        m.allowed_bot_ids = vec!["mia".into(), "leo".into()];
        assert!(!m.readable_by(&plain) && m.readable_by(&mia) && m.readable_by(&private));
        m.allowed_bot_ids = vec!["leo".into()];
        assert!(!m.readable_by(&mia));
    }

    #[test]
    fn query_filters_category_and_enabled() {
        let mut m = MemoryRecord::new("m", "t", "c", 0);
        m.category = MemoryCategory::Places;
        let q = MemoryQuery {
            category: Some(MemoryCategory::Places),
            enabled: Some(true),
            ..Default::default()
        };
        assert!(q.admits(&m));
        m.enabled = false;
        assert!(!q.admits(&m));
    }

    #[test]
    fn old_backups_without_the_new_fields_still_parse() {
        let m: MemoryRecord = serde_json::from_value(serde_json::json!({
            "id": "a", "title": "t", "content": "c", "tags": [], "scope": "global",
            "created_at": 1, "updated_at": 2
        }))
        .unwrap();
        assert!(m.enabled);
        assert_eq!(m.category, MemoryCategory::General);
        assert_eq!(m.updated_by, MemoryAuthor::Agent);
    }
}

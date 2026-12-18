//! Named Bots / Personas (#256): what a session made from a bot preset may use.
//!
//! A bot is a preset with [`BotProfile::is_bot`]. Its allowlists are a hard cap applied when a
//! session is created (whatever the request asks for), its persona is frozen into the system
//! prompt, and its memory scope decides which saved memories the session's `memory_*` tools can
//! see. All of it is fixed at creation, like the rest of the session's prefix.

use std::sync::Arc;

use async_trait::async_trait;
use oort_agent::{
    MemoryHit, MemoryQuery, MemoryRecord, MemoryScope, MemoryStore, PresetRecord, StoreError,
};
use oort_tools::Group;
use serde::{Deserialize, Serialize};

use crate::api::ApiError;

/// Scope of a memory saved in a bot's private notebook.
pub fn private_scope(bot_id: &str) -> String {
    format!("bot:{bot_id}")
}

fn is_private(scope: &str) -> bool {
    scope.starts_with("bot:")
}

/// The capability cap of a bot preset. A preset that is not a bot, or a bot without
/// allowlists, caps nothing.
pub struct Cap<'a> {
    servers: Option<&'a [String]>,
    groups: Option<Vec<Group>>,
    name: &'a str,
}

impl<'a> Cap<'a> {
    pub fn of(preset: Option<&'a PresetRecord>) -> Result<Self, ApiError> {
        let bot = preset.filter(|p| p.bot.is_bot);
        Ok(Self {
            servers: bot.and_then(|p| p.bot.allowed_mcp_servers.as_deref()),
            groups: match bot.and_then(|p| p.bot.allowed_tools.as_ref()) {
                Some(g) => Some(crate::registry::parse_groups(g)?),
                None => None,
            },
            name: bot.map(display_name).unwrap_or_default(),
        })
    }

    /// Drops every MCP server outside the allowlist.
    pub fn clamp_servers(&self, ids: &mut Vec<String>) {
        if let Some(allowed) = self.servers {
            ids.retain(|id| allowed.contains(id));
        }
    }

    /// Drops every builtin group outside the allowlist.
    pub fn clamp_groups(&self, groups: &mut Vec<Group>) {
        if let Some(allowed) = &self.groups {
            groups.retain(|g| allowed.contains(g));
        }
    }

    pub fn allows(&self, group: Group) -> bool {
        self.groups.as_ref().is_none_or(|g| g.contains(&group))
    }

    /// A Project binds files: a bot that may not touch the workspace cannot open one.
    pub fn check_workspace(&self, wants_workspace: bool) -> Result<(), ApiError> {
        if wants_workspace && !self.allows(Group::Workspace) {
            return Err(ApiError::BadRequest(format!(
                "the bot `{}` is not allowed to use workspace files",
                self.name
            )));
        }
        Ok(())
    }
}

pub fn display_name(p: &PresetRecord) -> &str {
    p.bot
        .display_name
        .as_deref()
        .filter(|n| !n.trim().is_empty())
        .unwrap_or(&p.name)
}

/// The persona line frozen in front of a bot's own instructions.
pub fn persona_prompt(p: &PresetRecord, instructions: &str) -> String {
    if !p.bot.is_bot {
        return instructions.to_string();
    }
    let mut head = format!("You are {}", display_name(p));
    let bio = p.bot.bio.trim();
    if !bio.is_empty() {
        head.push_str(&format!(", {bio}"));
    }
    head.push('.');
    if instructions.trim().is_empty() {
        head
    } else {
        format!("{head}\n\n{instructions}")
    }
}

/// Which memories a session may read and write (frozen into its config at creation).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoryPolicy {
    pub bot_id: String,
    pub scope: MemoryScope,
}

impl MemoryPolicy {
    pub fn of(bot: Option<&PresetRecord>) -> Option<Self> {
        let p = bot.filter(|p| p.bot.is_bot)?;
        Some(Self {
            bot_id: p.id.clone(),
            scope: p.bot.memory_scope,
        })
    }

    /// The notebook a session reads and writes through.
    pub fn wrap(policy: Option<&Self>, inner: Arc<dyn MemoryStore>) -> Arc<dyn MemoryStore> {
        Arc::new(ScopedMemories {
            inner,
            own: policy
                .filter(|p| p.scope != MemoryScope::Global)
                .map(|p| (private_scope(&p.bot_id), p.scope)),
        })
    }
}

/// A [`MemoryStore`] view that keeps bots' private notebooks apart.
///
/// - Without a private scope (non-bot sessions, `global` bots): every private notebook is
///   hidden, and nothing can be written into one.
/// - `bot_only`: only the bot's own notebook is visible, and every write lands there.
/// - `custom`: the shared notebook and the bot's own are visible; writes land in its own.
struct ScopedMemories {
    inner: Arc<dyn MemoryStore>,
    own: Option<(String, MemoryScope)>,
}

impl ScopedMemories {
    fn visible(&self, scope: &str) -> bool {
        match &self.own {
            None => !is_private(scope),
            Some((own, MemoryScope::BotOnly)) => scope == own,
            Some((own, _)) => scope == own || !is_private(scope),
        }
    }

    fn write_scope(&self, asked: &str) -> Result<String, StoreError> {
        match &self.own {
            Some((own, _)) => Ok(own.clone()),
            None if is_private(asked) => Err(StoreError::Conflict(
                "private bot notebooks are not writable from this session".into(),
            )),
            None => Ok(asked.to_string()),
        }
    }

    async fn check(&self, id: &str) -> Result<MemoryRecord, StoreError> {
        let rec = self.inner.get_memory(id).await?;
        if self.visible(&rec.scope) {
            Ok(rec)
        } else {
            Err(StoreError::NotFound(id.to_string()))
        }
    }
}

#[async_trait]
impl MemoryStore for ScopedMemories {
    async fn search_memories(&self, q: &MemoryQuery) -> Result<Vec<MemoryHit>, StoreError> {
        let limit = q.limit.unwrap_or(10).clamp(1, 100);
        // Over-fetch so hidden notebooks do not starve the page.
        let mut wide = MemoryQuery {
            limit: Some(100),
            ..q.clone()
        };
        if let Some((own, MemoryScope::BotOnly)) = &self.own {
            wide.scope = Some(own.clone());
        }
        let mut hits = self.inner.search_memories(&wide).await?;
        hits.retain(|h| self.visible(&h.memory.scope));
        hits.truncate(limit as usize);
        Ok(hits)
    }

    async fn get_memory(&self, id: &str) -> Result<MemoryRecord, StoreError> {
        self.check(id).await
    }

    async fn create_memory(&self, rec: &MemoryRecord) -> Result<(), StoreError> {
        let rec = MemoryRecord {
            scope: self.write_scope(&rec.scope)?,
            ..rec.clone()
        };
        self.inner.create_memory(&rec).await
    }

    async fn update_memory(&self, rec: &MemoryRecord) -> Result<(), StoreError> {
        self.check(&rec.id).await?;
        let rec = MemoryRecord {
            scope: self.write_scope(&rec.scope)?,
            ..rec.clone()
        };
        self.inner.update_memory(&rec).await
    }

    async fn delete_memory(&self, id: &str) -> Result<(), StoreError> {
        self.check(id).await?;
        self.inner.delete_memory(id).await
    }
}

pub mod tools;

#[cfg(test)]
mod tests;

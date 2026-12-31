//! Named Bots / Personas (#256): what a session made from a bot preset may use.
//!
//! A bot is a preset with [`BotProfile::is_bot`]. Its allowlists are a hard cap applied when a
//! session is created (whatever the request asks for), its persona is frozen into the system
//! prompt, and its memory scope decides which saved memories the session's `memory_*` tools can
//! see. All of it is fixed at creation, like the rest of the session's prefix.

use std::sync::Arc;

use async_trait::async_trait;
use oort_agent::{
    MemoryHit, MemoryQuery, MemoryReader, MemoryRecord, MemoryScope, MemoryStore, MemoryVisibility,
    PresetRecord, StoreError,
};
use oort_tools::Group;
use serde::{Deserialize, Serialize};

use crate::api::ApiError;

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

    /// Who the session reads the notebook as.
    pub fn reader(policy: Option<&Self>) -> MemoryReader {
        match policy {
            None => MemoryReader::shared(),
            Some(p) => MemoryReader {
                bot_id: Some(p.bot_id.clone()),
                shared: p.scope != MemoryScope::BotOnly,
            },
        }
    }

    /// The notebook a session reads and writes through.
    pub fn wrap(policy: Option<&Self>, inner: Arc<dyn MemoryStore>) -> Arc<dyn MemoryStore> {
        Arc::new(ScopedMemories {
            inner,
            reader: Self::reader(policy),
            own: policy
                .filter(|p| p.scope != MemoryScope::Global)
                .map(|p| p.bot_id.clone()),
        })
    }
}

/// The [`MemoryStore`] view an agent gets (#256, #257).
///
/// - Only enabled memories it may read are visible ([`MemoryRecord::readable_by`]): the shared
///   notebook (unless the bot is `bot_only`) and the memories naming its bot.
/// - New memories of a `bot_only` / `custom` bot land in its private notebook; everything else
///   writes to the shared one.
/// - An update keeps the memory's visibility and on/off switch: only the person changes those.
struct ScopedMemories {
    inner: Arc<dyn MemoryStore>,
    reader: MemoryReader,
    /// The bot whose private notebook new memories go to.
    own: Option<String>,
}

impl ScopedMemories {
    async fn check(&self, id: &str) -> Result<MemoryRecord, StoreError> {
        let rec = self.inner.get_memory(id).await?;
        if rec.enabled && rec.readable_by(&self.reader) {
            Ok(rec)
        } else {
            Err(StoreError::NotFound(id.to_string()))
        }
    }
}

#[async_trait]
impl MemoryStore for ScopedMemories {
    async fn search_memories(&self, q: &MemoryQuery) -> Result<Vec<MemoryHit>, StoreError> {
        let q = MemoryQuery {
            enabled: Some(true),
            reader: Some(self.reader.clone()),
            ..q.clone()
        };
        self.inner.search_memories(&q).await
    }

    async fn get_memory(&self, id: &str) -> Result<MemoryRecord, StoreError> {
        self.check(id).await
    }

    async fn create_memory(&self, rec: &MemoryRecord) -> Result<(), StoreError> {
        let (scope_type, allowed_bot_ids) = match &self.own {
            Some(bot) => (MemoryVisibility::BotOnly, vec![bot.clone()]),
            None => (MemoryVisibility::Global, vec![]),
        };
        let rec = MemoryRecord {
            scope_type,
            allowed_bot_ids,
            enabled: true,
            ..rec.clone()
        };
        self.inner.create_memory(&rec).await
    }

    async fn update_memory(&self, rec: &MemoryRecord) -> Result<(), StoreError> {
        let cur = self.check(&rec.id).await?;
        let rec = MemoryRecord {
            scope_type: cur.scope_type,
            allowed_bot_ids: cur.allowed_bot_ids,
            enabled: cur.enabled,
            ..rec.clone()
        };
        self.inner.update_memory(&rec).await
    }

    async fn delete_memory(&self, id: &str) -> Result<(), StoreError> {
        self.check(id).await?;
        self.inner.delete_memory(id).await
    }
}

/// Largest `avatar_ref` accepted (#256): a 256 px WebP or JPEG data URL fits with room to spare.
pub const MAX_AVATAR_REF: usize = 192 * 1024;

/// Image data URLs an avatar may be. SVG (and anything else a browser could run script from) is
/// not among them.
const AVATAR_DATA: [&str; 4] = [
    "data:image/png;base64,",
    "data:image/jpeg;base64,",
    "data:image/webp;base64,",
    "data:image/gif;base64,",
];

/// Checks a bot's avatar as it will be saved: never larger than [`MAX_AVATAR_REF`], and an
/// `image` avatar only an http(s) URL, an `/api/` path or a PNG, JPEG, WebP or GIF data URL.
pub fn check_avatar(kind: Option<&str>, avatar_ref: Option<&str>) -> Result<(), String> {
    let Some(r) = avatar_ref else { return Ok(()) };
    if r.len() > MAX_AVATAR_REF {
        return Err(format!(
            "avatar_ref is too large ({} bytes; at most {MAX_AVATAR_REF})",
            r.len()
        ));
    }
    if kind != Some("image") {
        return Ok(());
    }
    let starts =
        |p: &str| r.len() >= p.len() && r.as_bytes()[..p.len()].eq_ignore_ascii_case(p.as_bytes());
    let plain = |s: &str| {
        !s.is_empty()
            && !s
                .chars()
                .any(|c| c.is_whitespace() || c.is_control() || "\"'<>`\\".contains(c))
    };
    if let Some(p) = AVATAR_DATA.iter().find(|p| starts(p)) {
        let data = &r[p.len()..];
        let base64 = |c: char| c.is_ascii_alphanumeric() || "+/=".contains(c);
        return if !data.is_empty() && data.chars().all(base64) {
            Ok(())
        } else {
            Err("avatar_ref: the image data is not base64".into())
        };
    }
    if (starts("https://") || starts("http://") || r.starts_with("/api/")) && plain(r) {
        return Ok(());
    }
    Err("an image avatar must be an http(s) URL, an /api/ path or a PNG, JPEG, WebP or GIF data URL".into())
}

pub mod avatar;
pub mod look;
pub mod tools;

#[cfg(test)]
mod tests;

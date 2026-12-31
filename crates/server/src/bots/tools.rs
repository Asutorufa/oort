//! Authoring Named Bots in a chat (#256), part of the `self_config` group: `list_bots` and
//! `get_bot` look, `save_bot` creates or partially updates a bot and always asks first
//! ([`oort_tools::ALWAYS_ASK`]).
//!
//! Behind Oort's approval card the change is applied at once. Through the internal MCP bridge
//! (external agents), where that card cannot be guaranteed, it is only staged as the bot's
//! `pending_review`: the person reviews it in the Bot editor before any permission changes.
//! Saving never touches running sessions: their persona and tools were frozen at creation.

use std::sync::{Arc, Weak};

use async_trait::async_trait;
use oort_agent::{
    ApprovalPolicyKind, BotProfile, LocalTool, LocalToolExecutor, McpServerRecord, MemoryScope,
    PresetRecord, Tool, ToolContext, ToolError, ToolOutput,
};
use oort_llm::ToolDefinition;
use serde_json::{Value, json};

use crate::registry::Registry;

pub const LIST_BOTS: &str = "list_bots";
pub const GET_BOT: &str = "get_bot";
pub const SAVE_BOT: &str = "save_bot";

/// Built-in avatar icons (the web's `AVATAR_ICONS`, `components/everyday/BotAvatar.tsx`).
pub const AVATAR_ICONS: [&str; 9] = [
    "spark", "bot", "sun", "globe", "brain", "star", "mail", "calendar", "notebook",
];

/// Tools for native sessions (the approval card shows every change).
pub fn executor(registry: &Arc<Registry>) -> LocalToolExecutor {
    add_tools(LocalToolExecutor::new(), registry, true)
}

/// The same tools for the internal MCP bridge: `save_bot` only stages a proposal.
pub fn add_unreviewed(ex: LocalToolExecutor, registry: &Arc<Registry>) -> LocalToolExecutor {
    add_tools(ex, registry, false)
}

fn add_tools(
    ex: LocalToolExecutor,
    registry: &Arc<Registry>,
    approved_by_card: bool,
) -> LocalToolExecutor {
    let reg = Arc::downgrade(registry);
    ex.with_tool(Arc::new(ListBots(reg.clone())))
        .with_tool(Arc::new(GetBot(reg.clone())))
        .with_tool(Arc::new(SaveBot {
            reg,
            approved_by_card,
        }))
}

fn upgrade(reg: &Weak<Registry>) -> Result<Arc<Registry>, ToolError> {
    reg.upgrade()
        .ok_or_else(|| ToolError::Failed("the server is shutting down".into()))
}

fn failed(e: impl std::fmt::Display) -> ToolError {
    ToolError::Failed(e.to_string())
}

fn status(p: &PresetRecord) -> &'static str {
    if p.bot.pending_review.is_some() {
        "pending_review"
    } else {
        "ready"
    }
}

/// The editable view of a bot (what `get_bot` returns and what a proposal holds).
fn bot_json(p: &PresetRecord, servers: &[McpServerRecord]) -> Value {
    let name_of = |id: &String| {
        servers
            .iter()
            .find(|s| &s.id == id)
            .map(|s| s.name.clone())
            .unwrap_or_else(|| id.clone())
    };
    json!({
        "bot_id": p.id,
        "display_name": crate::bots::display_name(p),
        "bio": p.bot.bio,
        "avatar_kind": p.bot.avatar_kind,
        "avatar_ref": p.bot.avatar_ref,
        "system_prompt": p.system_prompt,
        "sticker_pack_ids": p.sticker_packs,
        "memory_scope": p.bot.memory_scope,
        "allowed_tools": p.bot.allowed_tools,
        "allowed_mcp_servers": p.bot.allowed_mcp_servers.as_ref().map(|ids| ids.iter().map(name_of).collect::<Vec<_>>()),
        "accent": p.bot.accent,
        "chat_scene": p.bot.chat_scene,
        "scene_html": p.bot.scene_html,
        "status": status(p),
    })
}

struct ListBots(Weak<Registry>);

impl Tool for ListBots {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition::new(
            LIST_BOTS,
            "List the user's Named Bots (personal assistants): id, display name, one-line bio and \
             whether a proposed change is waiting for review.",
            json!({ "type": "object", "properties": {} }),
        )
    }

    fn is_read_only(&self) -> bool {
        true
    }
}

#[async_trait]
impl LocalTool for ListBots {
    async fn run(&self, _args: Value, _ctx: ToolContext) -> Result<ToolOutput, ToolError> {
        let reg = upgrade(&self.0)?;
        let mut bots: Vec<PresetRecord> = reg
            .config
            .list_presets()
            .await
            .map_err(failed)?
            .into_iter()
            .filter(|p| p.bot.is_bot)
            .collect();
        bots.sort_by_key(|p| p.bot.sort_order);
        let out: Vec<Value> = bots
            .iter()
            .map(|p| {
                json!({
                    "bot_id": p.id,
                    "display_name": crate::bots::display_name(p),
                    "bio": p.bot.bio,
                    "status": status(p),
                })
            })
            .collect();
        Ok(ToolOutput::ok(json!({ "bots": out }).to_string()))
    }
}

struct GetBot(Weak<Registry>);

impl Tool for GetBot {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition::new(
            GET_BOT,
            "Read one Named Bot's full configuration (system_prompt, sticker packs, memory scope, \
             allowed tools and apps, accent colors and chat scene; null follows the user's own \
             setting) before proposing a targeted change with save_bot.",
            json!({
                "type": "object",
                "properties": {
                    "bot_id": { "type": "string" },
                    "include_scene": { "type": "boolean", "description": "Give the whole scene_html, not only its size" },
                },
                "required": ["bot_id"],
            }),
        )
    }

    fn is_read_only(&self) -> bool {
        true
    }
}

/// Replaces raw `data:image/...;base64,...` blobs in `get_bot` output with a short summary
/// pointing to `view_image` so the model does not waste context tokens on base64 text.
fn summarize_image_avatar(v: &mut Value, bot_id: &str) {
    let Some(obj) = v.as_object_mut() else { return };
    if obj.get("avatar_kind").and_then(Value::as_str) != Some("image") {
        return;
    }
    let Some(raw) = obj.get("avatar_ref").and_then(Value::as_str) else {
        return;
    };
    let Some((head, b64)) = raw.split_once(";base64,") else {
        return;
    };
    let mime = head.strip_prefix("data:").unwrap_or("image");
    let approx_bytes = b64.trim().len().saturating_mul(3) / 4;
    obj.insert(
        "avatar_ref".into(),
        Value::String(format!(
            "[{mime}, {} KB; call `view_image` with `bot_id: \"{bot_id}\"` (or `\"self\"` for your own avatar) to view]",
            approx_bytes.div_ceil(1024)
        )),
    );
}

#[async_trait]
impl LocalTool for GetBot {
    async fn run(&self, args: Value, _ctx: ToolContext) -> Result<ToolOutput, ToolError> {
        let reg = upgrade(&self.0)?;
        let id = args
            .get("bot_id")
            .and_then(Value::as_str)
            .ok_or_else(|| ToolError::InvalidArguments("`bot_id` is required".into()))?;
        let p = existing_bot(&reg, id).await.map_err(ToolError::Failed)?;
        let servers = reg.config.list_mcp_servers().await.map_err(failed)?;
        let mut out = bot_json(&p, &servers);
        summarize_image_avatar(&mut out, &p.id);
        let whole = args.get("include_scene").and_then(Value::as_bool) == Some(true);
        if !whole {
            super::look::summarize_page(&mut out);
        }
        if let Some(r) = &p.bot.pending_review {
            let mut pr = r.clone();
            summarize_image_avatar(&mut pr, &p.id);
            if !whole {
                super::look::summarize_page(&mut pr);
            }
            out["pending_review"] = pr;
        }
        Ok(ToolOutput::ok(out.to_string()))
    }
}

async fn existing_bot(reg: &Registry, id: &str) -> Result<PresetRecord, String> {
    match reg.config.get_preset(id).await {
        Ok(p) if p.bot.is_bot => Ok(p),
        Ok(_) => Err(format!(
            "`{id}` is a technical preset, not a bot; only bots can be edited"
        )),
        Err(_) => Err(format!("unknown bot `{id}`; call list_bots for the ids")),
    }
}

/// A checked `save_bot` call: the bot as it would be after it, and as it is now.
pub(crate) struct Proposal {
    pub new: PresetRecord,
    pub old: Option<PresetRecord>,
    pub servers: Vec<McpServerRecord>,
}

fn str_list(v: &Value, key: &str) -> Result<Option<Vec<String>>, String> {
    match v.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Array(a)) => a
            .iter()
            .map(|x| {
                x.as_str()
                    .map(|s| s.trim().to_string())
                    .ok_or_else(|| format!("`{key}` must be a list of strings"))
            })
            .collect::<Result<Vec<_>, _>>()
            .map(Some),
        Some(_) => Err(format!("`{key}` must be a list of strings")),
    }
}

fn text(v: &Value, key: &str) -> Option<String> {
    v.get(key).and_then(Value::as_str).map(|s| s.to_string())
}

/// Resolves a chat image attachment for a bot's avatar. Small images (up to `MAX_AVATAR_REF` as a
/// data URL) are embedded directly so the avatar survives session deletion and backup/restore;
/// larger images fall back to `/api/attachments/<id>`.
async fn resolve_avatar_attachment(reg: &Registry, att_id: &str) -> Result<String, String> {
    use base64::Engine;
    use base64::engine::general_purpose::STANDARD;

    let att_id = att_id.trim();
    if att_id.is_empty() {
        return Err("`avatar_attachment_id` cannot be empty".into());
    }
    let att = reg
        .attachments
        .get_attachment(att_id)
        .await
        .map_err(|e| e.to_string())?
        .ok_or_else(|| format!("unknown attachment `{att_id}`"))?;
    if !matches!(
        att.mime_type.as_str(),
        "image/png" | "image/jpeg" | "image/webp" | "image/gif"
    ) {
        return Err(format!(
            "attachment `{att_id}` is `{}`, not a PNG, JPEG, WebP or GIF image",
            att.mime_type
        ));
    }
    let bytes = reg
        .attachments
        .read_attachment(&att)
        .await
        .map_err(|e| e.to_string())?;
    let prefix = format!("data:{};base64,", att.mime_type);
    let b64_len = bytes.len().div_ceil(3) * 4;
    if prefix.len() + b64_len <= crate::bots::MAX_AVATAR_REF {
        Ok(format!("{prefix}{}", STANDARD.encode(&bytes)))
    } else {
        Ok(format!("/api/attachments/{}", att.id))
    }
}

/// Reads a `save_bot` call against the stored bots; `Err` says what is wrong with it.
pub(crate) async fn propose(reg: &Registry, args: &Value) -> Result<Proposal, String> {
    let cfg = &reg.config;
    let servers = cfg.list_mcp_servers().await.map_err(|e| e.to_string())?;
    let all = cfg.list_presets().await.map_err(|e| e.to_string())?;
    let old = match text(args, "bot_id").filter(|s| !s.trim().is_empty()) {
        Some(id) => Some(existing_bot(reg, id.trim()).await?),
        None => None,
    };
    let mut new = match &old {
        Some(p) => p.clone(),
        None => {
            let provider = cfg
                .list_providers()
                .await
                .map_err(|e| e.to_string())?
                .into_iter()
                .find(|p| p.is_enabled)
                .ok_or("no model provider is configured; the user must add one first")?;
            let now = crate::now_ms();
            PresetRecord {
                workspace_roots: Vec::new(),
                id: crate::new_id(),
                name: String::new(),
                description: String::new(),
                provider_id: provider.id,
                model: String::new(),
                system_prompt: String::new(),
                mcp_server_ids: vec![],
                builtin_tools: true,
                approval_policy: ApprovalPolicyKind::AutoReadonly,
                skill_ids: vec![],
                builtin_groups: vec!["core_ux".into(), "memory".into()],
                workspace_root: None,
                reasoning_effort: Default::default(),
                visuals: Default::default(),
                enabled_server_tools: None,
                sticker_packs: None,
                session_mode: Default::default(),
                bot: BotProfile {
                    is_bot: true,
                    allowed_tools: Some(vec!["core_ux".into(), "memory".into()]),
                    allowed_mcp_servers: Some(vec![]),
                    sort_order: all
                        .iter()
                        .filter(|p| p.bot.is_bot)
                        .map(|p| p.bot.sort_order + 1)
                        .max()
                        .unwrap_or(0),
                    ..Default::default()
                },
                created_at: now,
                updated_at: now,
            }
        }
    };
    if let Some(n) = text(args, "display_name") {
        new.bot.display_name = Some(n.trim().to_string()).filter(|n| !n.is_empty());
    }
    if new.bot.display_name.is_none() && old.is_none() {
        return Err("`display_name` is required for a new bot".into());
    }
    if let Some(b) = text(args, "bio") {
        new.bot.bio = b.trim().to_string();
    }
    let avatar = [
        ("avatar_emoji", "emoji"),
        ("avatar_icon", "icon"),
        ("avatar_url", "image"),
        ("avatar_attachment_id", "attachment"),
    ]
    .into_iter()
    .filter_map(|(arg, kind)| {
        let v = text(args, arg)?.trim().to_string();
        (!v.is_empty()).then_some((arg, kind, v))
    })
    .collect::<Vec<_>>();
    match avatar.as_slice() {
        [] => {}
        [(_, kind, v)] => {
            if *kind == "icon" && !AVATAR_ICONS.contains(&v.as_str()) {
                return Err(format!(
                    "`avatar_icon` must be one of {}, not `{v}`",
                    AVATAR_ICONS.join(", ")
                ));
            }
            let (final_kind, final_ref) = if *kind == "attachment"
                || (*kind == "image" && v.starts_with("/api/attachments/"))
            {
                let att_id = v.strip_prefix("/api/attachments/").unwrap_or(v.as_str());
                let resolved = resolve_avatar_attachment(reg, att_id).await?;
                ("image", resolved)
            } else {
                if *kind == "image" && !(v.starts_with("https://") || v.starts_with("http://")) {
                    return Err(
                        "`avatar_url` must be an http(s) address or `/api/attachments/<id>` (or use `avatar_attachment_id`)"
                            .into(),
                    );
                }
                (*kind, v.clone())
            };
            crate::bots::check_avatar(Some(final_kind), Some(&final_ref))?;
            new.bot.avatar_kind = Some(final_kind.into());
            new.bot.avatar_ref = Some(final_ref);
            super::avatar::settle(&new.id, &mut new.bot);
        }
        more => {
            let names: Vec<_> = more.iter().map(|(a, _, _)| *a).collect();
            return Err(format!("give one avatar, not {}", names.join(" and ")));
        }
    }
    if let Some(p) = text(args, "system_prompt") {
        new.system_prompt = p;
    }
    if args.get("sticker_pack_ids").is_some() {
        new.sticker_packs = str_list(args, "sticker_pack_ids")?;
    }
    if let Some(s) = text(args, "memory_scope") {
        new.bot.memory_scope = MemoryScope::parse(&s)
            .map_err(|_| format!("`memory_scope` must be global, bot_only or custom, not `{s}`"))?;
    }
    if let Some(tools) = str_list(args, "allowed_tools")? {
        crate::registry::parse_groups(&tools).map_err(|e| e.to_string())?;
        new.builtin_groups = tools.clone();
        new.bot.allowed_tools = Some(tools);
    }
    if let Some(apps) = str_list(args, "allowed_mcp_servers")? {
        let ids = apps
            .iter()
            .map(|a| {
                servers
                    .iter()
                    .find(|s| &s.id == a || &s.name == a)
                    .map(|s| s.id.clone())
                    .ok_or_else(|| format!("unknown MCP server `{a}`"))
            })
            .collect::<Result<Vec<_>, _>>()?;
        new.mcp_server_ids = ids.clone();
        new.bot.allowed_mcp_servers = Some(ids);
    }
    super::look::apply(reg, args, &mut new.bot)?;
    if old.is_none() {
        let taken: Vec<&str> = all.iter().map(|p| p.name.as_str()).collect();
        new.name = unique_name(new.bot.display_name.as_deref().unwrap_or("bot"), &taken);
    }
    new.updated_at = crate::now_ms().max(new.updated_at + 1);
    Ok(Proposal { new, old, servers })
}

fn unique_name(base: &str, taken: &[&str]) -> String {
    let slug: String = base
        .to_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect::<String>()
        .split('-')
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("-");
    let slug = if slug.is_empty() { "bot".into() } else { slug };
    if !taken.contains(&slug.as_str()) {
        return slug;
    }
    (2..)
        .map(|i| format!("{slug}-{i}"))
        .find(|s| !taken.contains(&s.as_str()))
        .unwrap_or(slug)
}

const fn memory_rank(s: MemoryScope) -> u8 {
    match s {
        MemoryScope::BotOnly => 0,
        MemoryScope::Custom => 1,
        MemoryScope::Global => 2,
    }
}

/// What the change grants beyond what the bot had: `tool:<group>`, `app:<server>`, `memory:<scope>`.
pub(crate) fn widened(p: &Proposal) -> Vec<String> {
    let mut out = Vec::new();
    let (old_tools, old_apps, old_mem) = match &p.old {
        // An uncapped bot already had everything.
        Some(o) => (
            o.bot.allowed_tools.clone(),
            o.bot.allowed_mcp_servers.clone(),
            o.bot.memory_scope,
        ),
        None => (Some(vec![]), Some(vec![]), MemoryScope::BotOnly),
    };
    if let (Some(old), new) = (old_tools, &p.new.bot.allowed_tools) {
        match new {
            Some(new) => out.extend(
                new.iter()
                    .filter(|g| !old.contains(g))
                    .map(|g| format!("tool:{g}")),
            ),
            None => out.push("tool:*".into()),
        }
    }
    if let (Some(old), new) = (old_apps, &p.new.bot.allowed_mcp_servers) {
        let name = |id: &String| {
            p.servers
                .iter()
                .find(|s| &s.id == id)
                .map(|s| s.name.clone())
                .unwrap_or_else(|| id.clone())
        };
        match new {
            Some(new) => out.extend(
                new.iter()
                    .filter(|a| !old.contains(a))
                    .map(|a| format!("app:{}", name(a))),
            ),
            None => out.push("app:*".into()),
        }
    }
    if memory_rank(p.new.bot.memory_scope) > memory_rank(old_mem) {
        out.push(format!("memory:{}", p.new.bot.memory_scope.as_str()));
    }
    out
}

struct SaveBot {
    reg: Weak<Registry>,
    /// True behind Oort's native `ALWAYS_ASK` card; false for the internal MCP bridge.
    approved_by_card: bool,
}

impl Tool for SaveBot {
    fn definition(&self) -> ToolDefinition {
        let mut parameters = json!({
            "type": "object",
            "properties": {
                "bot_id": { "type": "string" },
                "display_name": { "type": "string" },
                "bio": { "type": "string", "description": "One short line" },
                "avatar_emoji": { "type": "string", "description": "One emoji as the avatar" },
                "avatar_icon": { "type": "string", "enum": AVATAR_ICONS, "description": "A built-in icon as the avatar" },
                "avatar_url": { "type": "string", "description": "An http(s) address of a PNG, JPEG, WebP or GIF picture as the avatar" },
                "avatar_attachment_id": { "type": "string", "description": "An attachment_id of an image sent in chat (PNG, JPEG, WebP or GIF) to use as the avatar" },
                "system_prompt": { "type": "string" },
                "sticker_pack_ids": { "type": ["array", "null"], "items": { "type": "string" } },
                "memory_scope": { "type": "string", "enum": ["global", "bot_only", "custom"] },
                "allowed_tools": { "type": "array", "items": { "type": "string" } },
                "allowed_mcp_servers": { "type": "array", "items": { "type": "string" } },
            },
        });
        for (name, schema) in super::look::properties() {
            parameters["properties"][name] = schema;
        }
        ToolDefinition::new(
            SAVE_BOT,
            "Create a Named Bot (omit bot_id) or update one (give bot_id; only the fields you \
             pass change). Always asks the user, showing the system_prompt diff and any widened \
             permission. Running chats keep their old persona; new chats with the bot use the \
             change. Call get_bot first to edit a prompt incrementally. allowed_tools are builtin \
             tool groups (core_ux, memory, utilities, subagent, self_config, workspace, \
             session_control); allowed_mcp_servers are MCP server names or ids; both are hard \
             caps. memory_scope: global (shared notebook), bot_only (private), custom (reads \
             shared, writes private). The avatar is one of avatar_emoji, avatar_icon, avatar_url \
             or avatar_attachment_id (pass only one). accent and chat_scene are how its chats look \
             to the user, running ones too.",
            parameters,
        )
    }
}

#[async_trait]
impl LocalTool for SaveBot {
    async fn run(&self, args: Value, _ctx: ToolContext) -> Result<ToolOutput, ToolError> {
        let reg = upgrade(&self.reg)?;
        let p = propose(&reg, &args).await.map_err(ToolError::Failed)?;
        let cfg = &reg.config;
        let created = p.old.is_none();
        if self.approved_by_card {
            let mut rec = p.new.clone();
            rec.bot.pending_review = None;
            if created {
                cfg.create_preset(&rec).await.map_err(failed)?;
            } else {
                cfg.update_preset(&rec).await.map_err(failed)?;
            }
            let out = json!({
                "saved": rec.id,
                "display_name": crate::bots::display_name(&rec),
                "created": created,
                "note": "saved; chats already running keep the old persona, new chats use this one",
            });
            return Ok(ToolOutput::ok(out.to_string()));
        }
        // Unreviewed (internal MCP bridge): stage the whole proposal; grant nothing yet.
        let proposal = bot_json(&p.new, &p.servers);
        let mut live = match &p.old {
            Some(o) => o.clone(),
            None => {
                let mut r = p.new.clone();
                r.system_prompt = String::new();
                r.builtin_groups = vec![];
                r.mcp_server_ids = vec![];
                r.bot.allowed_tools = Some(vec![]);
                r.bot.allowed_mcp_servers = Some(vec![]);
                r.bot.memory_scope = MemoryScope::BotOnly;
                r
            }
        };
        live.bot.pending_review = Some(proposal);
        live.updated_at = p.new.updated_at;
        if created {
            cfg.create_preset(&live).await.map_err(failed)?;
        } else {
            cfg.update_preset(&live).await.map_err(failed)?;
        }
        let out = json!({
            "staged": live.id,
            "status": "pending_review",
            "note": "the change waits for the user's review in My Bots; nothing was granted yet",
        });
        Ok(ToolOutput::ok(out.to_string()))
    }
}

/// What is wrong with a `save_bot` call that could not succeed (the model hears it at once,
/// without asking the user to approve something that would fail).
pub(crate) async fn problem(reg: &Registry, tool: &str, args: &Value) -> Option<String> {
    if tool != SAVE_BOT {
        return None;
    }
    propose(reg, args).await.err().map(|e| {
        format!("Nothing was saved and the user was not asked. Correct it and call `{SAVE_BOT}` again.\n{e}")
    })
}

/// What the approval card shows: identity, the system_prompt diff and widened permissions.
pub async fn preview(reg: &Registry, tool: &str, args: &Value) -> Option<Value> {
    if tool != SAVE_BOT {
        return None;
    }
    let p = propose(reg, args).await.ok()?;
    let old_prompt = p
        .old
        .as_ref()
        .map(|o| o.system_prompt.as_str())
        .unwrap_or("");
    let diff = oort_tools::builtin::workspace::unified_diff(
        "system_prompt",
        old_prompt,
        &p.new.system_prompt,
    );
    let names = |ids: &Option<Vec<String>>| {
        ids.as_ref().map(|ids| {
            ids.iter()
                .map(|id| {
                    p.servers
                        .iter()
                        .find(|s| &s.id == id)
                        .map(|s| s.name.clone())
                        .unwrap_or_else(|| id.clone())
                })
                .collect::<Vec<_>>()
        })
    };
    Some(json!({
        "kind": "bot",
        "bot_id": p.new.id,
        "exists": p.old.is_some(),
        "display_name": crate::bots::display_name(&p.new),
        "old_display_name": p.old.as_ref().map(crate::bots::display_name),
        "bio": p.new.bot.bio,
        "avatar_kind": p.new.bot.avatar_kind,
        "avatar_ref": p.new.bot.avatar_ref,
        "system_prompt": p.new.system_prompt,
        "prompt_diff": if p.old.is_some() { Some(diff) } else { None },
        "memory_scope": p.new.bot.memory_scope,
        "allowed_tools": p.new.bot.allowed_tools,
        "allowed_mcp_servers": names(&p.new.bot.allowed_mcp_servers),
        "accent": p.new.bot.accent,
        "old_accent": p.old.as_ref().and_then(|o| o.bot.accent.as_ref()),
        "chat_scene": p.new.bot.chat_scene,
        // Only a page that changes: the user can read what would run.
        "scene_html": p.new.bot.scene_html.as_ref().filter(|html| {
            p.old.as_ref().and_then(|o| o.bot.scene_html.as_ref()) != Some(*html)
        }),
        "scene_removed": p.new.bot.scene_html.is_none()
            && p.old.as_ref().is_some_and(|o| o.bot.scene_html.is_some()),
        "old_chat_scene": p.old.as_ref().and_then(|o| o.bot.chat_scene.as_ref()),
        "widened": widened(&p),
    }))
}

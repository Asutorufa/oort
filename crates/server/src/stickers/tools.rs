//! Making and editing stickers in chat (#45), part of the `self_config` group:
//! `list_sticker_packs` and `read_sticker_pack` look; `save_sticker_pack` and `save_sticker`
//! change, and always ask the user first ([`oort_tools::ALWAYS_ASK`]).
//!
//! Files come from the session's workspace (images a script or an image tool just made, or a
//! `.zip`) or from a Telegram set link, and pass the same checks as uploads. Like `save_skill`,
//! nothing here rewrites the running session's frozen prompt: the catalog and the FTS index
//! change at once, so `search_stickers` and `[sticker:<pack>/<id>]` work in this session.

use std::path::PathBuf;
use std::sync::Arc;

use async_trait::async_trait;
use oort_agent::{LocalTool, LocalToolExecutor, Tool, ToolContext, ToolError, ToolOutput};
use oort_llm::ToolDefinition;
use oort_storage::stickers::{NewSticker, NewStickerPack, Sticker, StickerEdit, valid_id};
use serde_json::{Value, json};

use super::pack::{self, MAX_FILE_BYTES, MAX_STICKERS, MAX_UPLOAD_BYTES};
use super::{StickerService, line};
use crate::api::ApiError;
use crate::deliverables::{DeliveryOptions, read_workspace_file};

pub const LIST_STICKER_PACKS: &str = "list_sticker_packs";
pub const READ_STICKER_PACK: &str = "read_sticker_pack";
pub const SAVE_STICKER_PACK: &str = "save_sticker_pack";
pub const SAVE_STICKER: &str = "save_sticker";

const MAX_LISTED: usize = 300;

/// The sticker tools of a `self_config` session; `root` is its primary local workspace.
pub fn executor(service: Arc<StickerService>, root: Option<PathBuf>) -> LocalToolExecutor {
    let shared = Arc::new(Shared { service, root });
    LocalToolExecutor::new()
        .with_tool(Arc::new(ListStickerPacks(shared.clone())))
        .with_tool(Arc::new(ReadStickerPack(shared.clone())))
        .with_tool(Arc::new(SaveStickerPack(shared.clone())))
        .with_tool(Arc::new(SaveSticker(shared)))
}

struct Shared {
    service: Arc<StickerService>,
    root: Option<PathBuf>,
}

fn failed(e: impl std::fmt::Display) -> ToolError {
    ToolError::Failed(e.to_string())
}

fn invalid(m: impl Into<String>) -> ToolError {
    ToolError::InvalidArguments(m.into())
}

fn str_arg<'a>(args: &'a Value, key: &str) -> Option<&'a str> {
    args.get(key).and_then(Value::as_str).map(str::trim)
}

fn str_list(v: Option<&Value>) -> Option<Vec<String>> {
    v.and_then(Value::as_array).map(|a| {
        a.iter()
            .filter_map(Value::as_str)
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .take(8)
            .collect()
    })
}

fn pack_arg(args: &Value) -> Result<String, ToolError> {
    let id = str_arg(args, "pack").unwrap_or_default();
    if !valid_id(id) {
        return Err(invalid(
            "`pack` must be an id of [A-Za-z0-9_-] starting with a letter or digit",
        ));
    }
    Ok(id.to_string())
}

/// Metadata fields given in `v` (`None` keeps the stored value).
fn edit_of(v: &Value) -> StickerEdit {
    let text = |k: &str| {
        v.get(k)
            .and_then(Value::as_str)
            .map(|s| s.trim().to_string())
    };
    StickerEdit {
        label: text("label"),
        emoji: text("emoji").map(|e| e.chars().take(8).collect()),
        text: text("text"),
        mood: str_list(v.get("mood")),
        when: text("when"),
        starred: v.get("starred").and_then(Value::as_bool),
        tagged: None,
    }
}

fn has_metadata(e: &StickerEdit) -> bool {
    e.label.is_some()
        || e.emoji.is_some()
        || e.text.is_some()
        || e.mood.is_some()
        || e.when.is_some()
}

fn apply(s: &mut NewSticker, e: &StickerEdit) {
    if let Some(v) = &e.label {
        s.label = v.clone();
    }
    if let Some(v) = &e.emoji {
        s.emoji = v.clone();
    }
    if let Some(v) = &e.text {
        s.text = v.clone();
    }
    if let Some(v) = &e.mood {
        s.mood = v.clone();
    }
    if let Some(v) = &e.when {
        s.when = v.clone();
    }
    if has_metadata(e) {
        s.tagged = true;
    }
}

fn as_new(s: &Sticker) -> NewSticker {
    NewSticker {
        id: s.id.clone(),
        file: s.file.clone(),
        format: s.format.clone(),
        label: s.label.clone(),
        emoji: s.emoji.clone(),
        text: s.text.clone(),
        mood: s.mood.clone(),
        when: s.when.clone(),
        tagged: s.tagged,
        bytes: None,
    }
}

fn metadata_json(s: &NewSticker) -> Value {
    json!({
        "label": s.label, "emoji": s.emoji, "text": s.text, "mood": s.mood, "when": s.when,
    })
}

/// One sticker file to add: a workspace path and optional id and metadata.
struct FileSpec {
    path: String,
    id: Option<String>,
    edit: StickerEdit,
}

fn file_specs(args: &Value) -> Result<Vec<FileSpec>, ToolError> {
    let Some(files) = args.get("files") else {
        return Ok(vec![]);
    };
    let files = files
        .as_array()
        .ok_or_else(|| invalid("`files` must be an array"))?;
    files
        .iter()
        .map(|f| match f {
            Value::String(path) => Ok(FileSpec {
                path: path.trim().to_string(),
                id: None,
                edit: StickerEdit::default(),
            }),
            Value::Object(_) => Ok(FileSpec {
                path: str_arg(f, "path")
                    .filter(|p| !p.is_empty())
                    .ok_or_else(|| invalid("each file needs a `path`"))?
                    .to_string(),
                id: str_arg(f, "id")
                    .filter(|i| !i.is_empty())
                    .map(str::to_string),
                edit: edit_of(f),
            }),
            _ => Err(invalid("each file is a path or {path, id?, label?, …}")),
        })
        .collect()
}

fn stem_id(path: &str) -> String {
    let base = path.rsplit(['/', '\\']).next().unwrap_or(path);
    let stem = base.rsplit_once('.').map_or(base, |(s, _)| s);
    pack::slug(stem, true)
}

impl Shared {
    fn root(&self) -> Result<&PathBuf, ToolError> {
        self.root
            .as_ref()
            .ok_or_else(|| failed("this session has no local workspace to read sticker files from"))
    }

    async fn read(&self, path: &str, max: usize) -> Result<Vec<u8>, ToolError> {
        let options = DeliveryOptions {
            max_bytes: max as u64,
            allow_sensitive: false,
        };
        Ok(read_workspace_file(self.root()?, path, options)
            .await?
            .bytes)
    }

    /// The stickers `files` add (a `.zip` adds all of its stickers, with its `pack.toml`
    /// metadata when it has one).
    async fn load(&self, specs: Vec<FileSpec>) -> Result<Vec<NewSticker>, ToolError> {
        let mut out = Vec::new();
        for spec in specs {
            if spec.path.to_ascii_lowercase().ends_with(".zip") {
                let bytes = self.read(&spec.path, MAX_UPLOAD_BYTES).await?;
                let entries =
                    pack::unzip(&bytes).map_err(|e| invalid(format!("{}: {e}", spec.path)))?;
                let built = pack::build(entries, &spec.path)
                    .map_err(|e| invalid(format!("{}: {e}", spec.path)))?;
                out.extend(built.stickers);
                continue;
            }
            let bytes = self.read(&spec.path, MAX_FILE_BYTES).await?;
            let format = pack::validate(&spec.path, &bytes).map_err(invalid)?;
            let id = match spec.id {
                Some(id) if valid_id(&id) => id,
                Some(id) => return Err(invalid(format!("invalid sticker id `{id}`"))),
                None => stem_id(&spec.path),
            };
            if !valid_id(&id) {
                return Err(invalid(format!(
                    "give `{}` an id of [A-Za-z0-9_-]",
                    spec.path
                )));
            }
            let mut s = NewSticker {
                file: format!("{id}.{format}"),
                id,
                format: format.into(),
                bytes: Some(bytes),
                ..Default::default()
            };
            apply(&mut s, &spec.edit);
            out.push(s);
        }
        Ok(out)
    }
}

// ----- list_sticker_packs / read_sticker_pack ------------------------------------------------

struct ListStickerPacks(Arc<Shared>);

impl Tool for ListStickerPacks {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition::new(
            LIST_STICKER_PACKS,
            "List the sticker packs: id, name, sticker count, how many are tagged, and whether \
             each is enabled (sticker picker) and allowed for the AI.",
            json!({ "type": "object", "properties": {} }),
        )
    }
    fn is_read_only(&self) -> bool {
        true
    }
}

#[async_trait]
impl LocalTool for ListStickerPacks {
    async fn run(&self, _args: Value, _ctx: ToolContext) -> Result<ToolOutput, ToolError> {
        let catalog = self.0.service.catalog().await.map_err(failed)?;
        if catalog.packs.is_empty() {
            return Ok(ToolOutput::ok("No sticker packs."));
        }
        let lines: Vec<String> = catalog
            .packs
            .iter()
            .map(|p| {
                format!(
                    "{} — {}{}: {} stickers, {} tagged, {}, AI {}",
                    p.id,
                    p.name,
                    match &p.plugin_id {
                        Some(plugin) => format!(" (plugin {plugin})"),
                        None if p.builtin => " (built-in)".into(),
                        None => String::new(),
                    },
                    p.sticker_count,
                    p.tagged_count,
                    if p.enabled { "enabled" } else { "disabled" },
                    if p.ai_enabled { "on" } else { "off" },
                )
            })
            .collect();
        Ok(ToolOutput::ok(lines.join("\n")))
    }
}

struct ReadStickerPack(Arc<Shared>);

impl Tool for ReadStickerPack {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition::new(
            READ_STICKER_PACK,
            "Read the stickers of a pack: one line each with its marker, emoji, label, mood, the \
             words in it and when to use it (format, starred and untagged noted).",
            json!({
                "type": "object",
                "properties": {
                    "pack": { "type": "string", "description": "pack id (see list_sticker_packs)" }
                },
                "required": ["pack"]
            }),
        )
    }
    fn is_read_only(&self) -> bool {
        true
    }
}

#[async_trait]
impl LocalTool for ReadStickerPack {
    async fn run(&self, args: Value, _ctx: ToolContext) -> Result<ToolOutput, ToolError> {
        let id = pack_arg(&args)?;
        let catalog = self.0.service.catalog().await.map_err(failed)?;
        let p = catalog
            .pack(&id)
            .ok_or_else(|| invalid(format!("no sticker pack `{id}`")))?;
        let stickers: Vec<&Sticker> = catalog
            .stickers
            .iter()
            .filter(|s| s.pack_id == id)
            .collect();
        let mut out = vec![format!(
            "{} ({}): {} stickers, {}, AI {}",
            p.name,
            p.id,
            stickers.len(),
            if p.enabled { "enabled" } else { "disabled" },
            if p.ai_enabled { "on" } else { "off" },
        )];
        for s in stickers.iter().take(MAX_LISTED) {
            let mut l = line(s);
            l.push_str(&format!(" ({}", s.format));
            if s.starred {
                l.push_str(", starred");
            }
            if !s.tagged {
                l.push_str(", untagged");
            }
            l.push(')');
            out.push(l);
        }
        if stickers.len() > MAX_LISTED {
            out.push(format!("… and {} more", stickers.len() - MAX_LISTED));
        }
        Ok(ToolOutput::ok(out.join("\n")))
    }
}

// ----- save_sticker_pack ---------------------------------------------------------------------

struct SaveStickerPack(Arc<Shared>);

impl Tool for SaveStickerPack {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition::new(
            SAVE_STICKER_PACK,
            "Create or change a sticker pack: add stickers from workspace files (PNG, WebP, GIF, \
             WebM, TGS, or a .zip of them; no SVG) or from a Telegram set link \
             (t.me/addstickers/<name>), remove stickers, rename it, switch it on or off for the \
             picker and the AI, or delete it. Always asks the user first. Changes are usable in \
             this session at once (search_stickers, [sticker:<pack>/<id>] markers).",
            json!({
                "type": "object",
                "properties": {
                    "pack": { "type": "string", "description": "pack id ([A-Za-z0-9_-]); a new id creates the pack" },
                    "name": { "type": "string", "description": "display name" },
                    "files": {
                        "type": "array",
                        "description": "stickers to add or replace: workspace paths, or objects with metadata",
                        "items": {
                            "anyOf": [
                                { "type": "string" },
                                {
                                    "type": "object",
                                    "properties": {
                                        "path": { "type": "string" },
                                        "id": { "type": "string", "description": "default: the file name" },
                                        "emoji": { "type": "string" },
                                        "label": { "type": "string", "description": "1-3 words" },
                                        "text": { "type": "string", "description": "words written in the sticker" },
                                        "mood": { "type": "array", "items": { "type": "string" } },
                                        "when": { "type": "string", "description": "when to send it" }
                                    },
                                    "required": ["path"]
                                }
                            ]
                        }
                    },
                    "telegram_url": { "type": "string", "description": "a Telegram sticker set link to import into this pack (uses the saved Bot token)" },
                    "remove": { "type": "array", "items": { "type": "string" }, "description": "sticker ids to delete" },
                    "enabled": { "type": "boolean", "description": "show in the sticker picker" },
                    "ai_enabled": { "type": "boolean", "description": "let the AI send its stickers" },
                    "delete": { "type": "boolean", "description": "delete the whole pack" }
                },
                "required": ["pack"]
            }),
        )
    }
}

/// What a `save_sticker_pack` call would do, for its approval card and its run.
struct PackPlan {
    id: String,
    exists: bool,
    builtin: bool,
    plugin: Option<String>,
    name: Option<String>,
    specs: Vec<FileSpec>,
    telegram: Option<String>,
    remove: Vec<String>,
    enabled: Option<bool>,
    ai_enabled: Option<bool>,
    delete: bool,
}

async fn pack_plan(shared: &Shared, args: &Value) -> Result<PackPlan, ToolError> {
    let id = pack_arg(args)?;
    let catalog = shared.service.catalog().await.map_err(failed)?;
    let current = catalog.pack(&id);
    let plan = PackPlan {
        exists: current.is_some(),
        builtin: current.is_some_and(|p| p.builtin),
        plugin: current.and_then(|p| p.plugin_id.clone()),
        name: str_arg(args, "name")
            .filter(|n| !n.is_empty())
            .map(str::to_string),
        specs: file_specs(args)?,
        telegram: str_arg(args, "telegram_url")
            .filter(|u| !u.is_empty())
            .map(str::to_string),
        remove: str_list(args.get("remove")).unwrap_or_default(),
        enabled: args.get("enabled").and_then(Value::as_bool),
        ai_enabled: args.get("ai_enabled").and_then(Value::as_bool),
        delete: args.get("delete").and_then(Value::as_bool).unwrap_or(false),
        id,
    };
    let changes_stickers = !plan.specs.is_empty()
        || plan.telegram.is_some()
        || !plan.remove.is_empty()
        || plan.name.is_some();
    if plan.builtin && (changes_stickers || plan.delete) {
        return Err(invalid(
            "the built-in pack can only be switched on or off; edit its stickers with save_sticker",
        ));
    }
    if let Some(plugin) = plan
        .plugin
        .as_ref()
        .filter(|_| changes_stickers || plan.delete)
    {
        return Err(invalid(format!(
            "this pack belongs to plugin `{plugin}`: it can only be switched on or off here"
        )));
    }
    if plan.delete && !plan.exists {
        return Err(invalid(format!("no sticker pack `{}`", plan.id)));
    }
    if !plan.exists && plan.specs.is_empty() && plan.telegram.is_none() {
        return Err(invalid(
            "a new pack needs stickers: give `files` or `telegram_url`",
        ));
    }
    if let Some(url) = &plan.telegram
        && super::telegram::set_name(url).is_none()
    {
        return Err(invalid(
            "expected a link like https://t.me/addstickers/<name>",
        ));
    }
    Ok(plan)
}

/// Stores `adds` into `pack_id` (keeping its other stickers), dropping `remove`.
async fn merge(
    service: &StickerService,
    pack_id: &str,
    name: Option<String>,
    adds: Vec<NewSticker>,
    remove: &[String],
) -> Result<(usize, usize), ToolError> {
    let catalog = service.catalog().await.map_err(failed)?;
    let current = catalog.pack(pack_id).cloned();
    let mut stickers: Vec<NewSticker> = catalog
        .stickers
        .iter()
        .filter(|s| s.pack_id == pack_id)
        .map(as_new)
        .collect();
    let before = stickers.len();
    stickers.retain(|s| !remove.contains(&s.id));
    let removed = before - stickers.len();
    let added = adds.len();
    for add in adds {
        match stickers.iter_mut().find(|s| s.id == add.id) {
            // A new image for a known sticker keeps its metadata unless new metadata came along.
            Some(cur) => {
                let tagged = add.tagged;
                cur.file = add.file;
                cur.format = add.format;
                cur.bytes = add.bytes;
                if tagged {
                    cur.label = add.label;
                    cur.emoji = add.emoji;
                    cur.text = add.text;
                    cur.mood = add.mood;
                    cur.when = add.when;
                    cur.tagged = true;
                } else if cur.emoji.is_empty() {
                    cur.emoji = add.emoji;
                }
            }
            None => stickers.push(add),
        }
    }
    if stickers.len() > MAX_STICKERS {
        return Err(invalid(format!(
            "a pack holds at most {MAX_STICKERS} stickers"
        )));
    }
    let pack = NewStickerPack {
        id: pack_id.to_string(),
        name: name
            .or_else(|| current.as_ref().map(|p| p.name.clone()))
            .unwrap_or_else(|| pack_id.to_string()),
        version: current.map_or_else(|| "1".to_string(), |p| p.version),
        builtin: false,
        stickers,
    };
    service
        .store
        .put_sticker_pack(pack, true)
        .await
        .map_err(failed)?;
    service.invalidate();
    Ok((added, removed))
}

#[async_trait]
impl LocalTool for SaveStickerPack {
    async fn run(&self, args: Value, _ctx: ToolContext) -> Result<ToolOutput, ToolError> {
        let shared = &self.0;
        let service = &shared.service;
        let plan = pack_plan(shared, &args).await?;
        if plan.delete {
            service
                .store
                .delete_sticker_pack(&plan.id)
                .await
                .map_err(failed)?;
            service.invalidate();
            return Ok(ToolOutput::ok(format!(
                "Deleted the sticker pack `{}`.",
                plan.id
            )));
        }
        let mut adds = shared.load(plan.specs).await?;
        let mut name = plan.name;
        if let Some(url) = &plan.telegram {
            let set = service
                .fetch_telegram(url, None, false)
                .await
                .map_err(|e: ApiError| failed(e))?;
            if !plan.exists && name.is_none() {
                name = Some(set.name);
            }
            adds.extend(set.stickers);
        }
        let mut notes = Vec::new();
        if !adds.is_empty() || !plan.remove.is_empty() || name.is_some() {
            let untagged = adds.iter().filter(|s| !s.tagged).count();
            let (added, removed) = merge(service, &plan.id, name, adds, &plan.remove).await?;
            if added > 0 {
                notes.push(format!("{added} sticker(s) added or replaced"));
            }
            if removed > 0 {
                notes.push(format!("{removed} removed"));
            }
            if untagged > 0 {
                notes.push(format!(
                    "{untagged} untagged: describe them with save_sticker (label, emoji, mood, \
                     when) or let the user run auto-tagging in Settings → Sticker packs"
                ));
            }
        }
        if plan.enabled.is_some() || plan.ai_enabled.is_some() {
            service
                .store
                .set_sticker_pack_switches(&plan.id, plan.enabled, plan.ai_enabled)
                .await
                .map_err(failed)?;
            service.invalidate();
        }
        let catalog = service.catalog().await.map_err(failed)?;
        let p = catalog
            .pack(&plan.id)
            .ok_or_else(|| failed(format!("sticker pack `{}` was not saved", plan.id)))?;
        let mut out = format!(
            "{} sticker pack `{}` ({}): {} stickers, {}, AI {}.",
            if plan.exists { "Updated" } else { "Created" },
            p.id,
            p.name,
            p.sticker_count,
            if p.enabled { "enabled" } else { "disabled" },
            if p.ai_enabled { "on" } else { "off" },
        );
        if !notes.is_empty() {
            out.push_str(&format!(" {}.", notes.join("; ")));
        }
        out.push_str(&format!(
            " Send one by writing `[sticker:{}/<id>]` alone on a line; read_sticker_pack lists them.",
            p.id
        ));
        Ok(ToolOutput::ok(out))
    }
}

// ----- save_sticker --------------------------------------------------------------------------

struct SaveSticker(Arc<Shared>);

impl Tool for SaveSticker {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition::new(
            SAVE_STICKER,
            "Add, change or delete one sticker: its metadata (label, emoji, text, mood, when, \
             starred), its image (a workspace file: PNG, WebP, GIF, WebM or TGS), or `delete`. \
             A new id with `path` adds it (creating the pack when needed). Always asks the user \
             first; usable in this session at once.",
            json!({
                "type": "object",
                "properties": {
                    "pack": { "type": "string" },
                    "id": { "type": "string", "description": "sticker id ([A-Za-z0-9_-])" },
                    "path": { "type": "string", "description": "workspace image for a new sticker or a new image" },
                    "emoji": { "type": "string" },
                    "label": { "type": "string", "description": "1-3 words naming the emotion or action" },
                    "text": { "type": "string", "description": "words written in the sticker, or empty" },
                    "mood": { "type": "array", "items": { "type": "string" }, "description": "2-4 search tags" },
                    "when": { "type": "string", "description": "when to send it" },
                    "starred": { "type": "boolean" },
                    "delete": { "type": "boolean" }
                },
                "required": ["pack", "id"]
            }),
        )
    }
}

fn sticker_id_arg(args: &Value) -> Result<String, ToolError> {
    let id = str_arg(args, "id").unwrap_or_default();
    if !valid_id(id) {
        return Err(invalid(
            "`id` must be [A-Za-z0-9_-] starting with a letter or digit",
        ));
    }
    Ok(id.to_string())
}

#[async_trait]
impl LocalTool for SaveSticker {
    async fn run(&self, args: Value, _ctx: ToolContext) -> Result<ToolOutput, ToolError> {
        let shared = &self.0;
        let service = &shared.service;
        let pack_id = pack_arg(&args)?;
        let id = sticker_id_arg(&args)?;
        let catalog = service.catalog().await.map_err(failed)?;
        let pack = catalog.pack(&pack_id).cloned();
        let builtin = pack.as_ref().is_some_and(|p| p.builtin);
        let existing = catalog.get(&pack_id, &id).cloned();
        let edit = edit_of(&args);
        let delete = args.get("delete").and_then(Value::as_bool).unwrap_or(false);
        let path = str_arg(&args, "path").filter(|p| !p.is_empty());
        let marker = format!("[sticker:{pack_id}/{id}]");

        if delete {
            if builtin {
                return Err(invalid("stickers of the built-in pack cannot be deleted"));
            }
            if existing.is_none() {
                return Err(invalid(format!("no sticker {pack_id}/{id}")));
            }
            merge(service, &pack_id, None, vec![], std::slice::from_ref(&id)).await?;
            return Ok(ToolOutput::ok(format!(
                "Deleted the sticker {pack_id}/{id}."
            )));
        }
        if let Some(path) = path {
            if builtin {
                return Err(invalid("the built-in pack's images cannot be replaced"));
            }
            let mut add = shared
                .load(vec![FileSpec {
                    path: path.to_string(),
                    id: Some(id.clone()),
                    edit: StickerEdit {
                        starred: None,
                        ..edit.clone()
                    },
                }])
                .await?
                .pop()
                .ok_or_else(|| invalid(format!("{path} holds no sticker")))?;
            add.id = id.clone();
            add.file = format!("{id}.{}", add.format);
            merge(service, &pack_id, None, vec![add], &[]).await?;
            if let Some(starred) = edit.starred {
                service
                    .store
                    .update_sticker(
                        &pack_id,
                        &id,
                        StickerEdit {
                            starred: Some(starred),
                            ..Default::default()
                        },
                    )
                    .await
                    .map_err(failed)?;
                service.invalidate();
            }
            return Ok(ToolOutput::ok(format!(
                "{} the sticker {marker}{}. Usable now.",
                if existing.is_some() {
                    "Replaced the image of"
                } else {
                    "Added"
                },
                if pack.is_none() {
                    format!(" in the new pack `{pack_id}`")
                } else {
                    String::new()
                },
            )));
        }
        if existing.is_none() {
            return Err(invalid(format!(
                "no sticker {pack_id}/{id}: give `path` to add it"
            )));
        }
        if !has_metadata(&edit) && edit.starred.is_none() {
            return Err(invalid("nothing to change"));
        }
        let saved = service
            .store
            .update_sticker(&pack_id, &id, edit)
            .await
            .map_err(failed)?;
        service.invalidate();
        Ok(ToolOutput::ok(format!("Saved: {}", line(&saved))))
    }
}

// ----- approval previews ---------------------------------------------------------------------

/// What an approval card shows for a pending sticker change, or `None` for other tools.
pub async fn preview(service: &Arc<StickerService>, tool: &str, args: &Value) -> Option<Value> {
    match tool {
        SAVE_STICKER_PACK => {
            let shared = Shared {
                service: service.clone(),
                root: None,
            };
            let plan = pack_plan(&shared, args).await.ok()?;
            let catalog = service.catalog().await.ok()?;
            let current = catalog.pack(&plan.id);
            let files: Vec<Value> = plan
                .specs
                .iter()
                .map(|f| {
                    let id = f.id.clone().unwrap_or_else(|| stem_id(&f.path));
                    json!({
                        "path": f.path,
                        "id": id,
                        "replaces": catalog.get(&plan.id, &id).is_some(),
                        "label": f.edit.label,
                        "emoji": f.edit.emoji,
                    })
                })
                .collect();
            Some(json!({
                "kind": "sticker_pack",
                "pack": plan.id,
                "exists": plan.exists,
                "builtin": plan.builtin,
                "name": plan.name.clone().or_else(|| current.map(|p| p.name.clone())),
                "files": files,
                "telegram": plan.telegram.as_deref().and_then(super::telegram::set_name),
                "remove": plan.remove,
                "enabled": plan.enabled,
                "ai_enabled": plan.ai_enabled,
                "delete": plan.delete,
                "sticker_count": current.map(|p| p.sticker_count),
            }))
        }
        SAVE_STICKER => {
            let pack = str_arg(args, "pack")?.to_string();
            let id = str_arg(args, "id")?.to_string();
            let catalog = service.catalog().await.ok()?;
            let existing = catalog.get(&pack, &id);
            let before = existing.map(as_new);
            let edit = edit_of(args);
            let mut after = before.clone().unwrap_or_else(|| NewSticker {
                id: id.clone(),
                ..Default::default()
            });
            apply(&mut after, &edit);
            Some(json!({
                "kind": "sticker",
                "pack": pack,
                "id": id,
                "exists": existing.is_some(),
                "path": str_arg(args, "path"),
                "delete": args.get("delete").and_then(Value::as_bool).unwrap_or(false),
                "before": before.as_ref().map(metadata_json),
                "after": metadata_json(&after),
                "starred": edit.starred,
                "updated_at": existing.map(|s| s.updated_at),
            }))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_file_specs_and_edits() {
        let specs = file_specs(&json!({ "files": [
            "out/cat_ok.png",
            { "path": "a.webp", "id": "yes", "label": "Yes", "mood": ["ok", " ", "agree"] }
        ]}))
        .unwrap();
        assert_eq!(specs.len(), 2);
        assert_eq!(stem_id(&specs[0].path), "cat_ok");
        assert_eq!(specs[1].id.as_deref(), Some("yes"));
        assert_eq!(
            specs[1].edit.mood.as_deref(),
            Some(&["ok".to_string(), "agree".to_string()][..])
        );
        assert!(has_metadata(&specs[1].edit));
        assert!(file_specs(&json!({ "files": [{ "id": "x" }] })).is_err());
        assert!(pack_arg(&json!({ "pack": "../x" })).is_err());
    }

    /// A 1×1 PNG.
    const PNG: &[u8] = &[
        0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 0x0D, 0x49, 0x48, 0x44, 0x52, 0,
        0, 0, 1, 0, 0, 0, 1, 8, 6, 0, 0, 0, 0x1F, 0x15, 0xC4, 0x89, 0, 0, 0, 0x0D, 0x49, 0x44,
        0x41, 0x54, 0x78, 0x9C, 0x63, 0x60, 0, 0x02, 0, 0, 0x05, 0, 0x01, 0xE9, 0xFA, 0xDC, 0xD8,
        0, 0, 0, 0, 0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
    ];

    #[tokio::test]
    async fn makes_edits_finds_and_deletes_stickers_in_chat() {
        use oort_agent::ToolExecutor;
        use oort_llm::ToolCall;
        use tokio_util::sync::CancellationToken;

        let store = Arc::new(oort_storage::SqliteSessionStore::in_memory().await.unwrap());
        let service = Arc::new(StickerService::new(store));
        let root =
            std::env::temp_dir().join(format!("oort-sticker-tools-{}", uuid::Uuid::now_v7()));
        std::fs::create_dir_all(root.join("out")).unwrap();
        std::fs::write(root.join("out/cat_ok.png"), PNG).unwrap();
        std::fs::write(root.join("out/fake.png"), b"<svg/>").unwrap();
        let ex = executor(service.clone(), Some(root.clone()));
        let call = |name: &str, arguments: Value| {
            let ex = &ex;
            let call = ToolCall {
                id: "c".into(),
                name: name.into(),
                arguments,
                signature: None,
            };
            async move {
                ex.execute(&call, ToolContext::new("c", CancellationToken::new()))
                    .await
                    .map(|o| o.content)
            }
        };

        let out = call(SAVE_STICKER_PACK, json!({ "pack": "cats", "name": "Cats", "ai_enabled": true,
            "files": [{ "path": "out/cat_ok.png", "label": "OK", "emoji": "👌", "mood": ["agree"] }] }))
        .await
        .unwrap();
        assert!(out.contains("Created sticker pack `cats`"), "{out}");
        // Uploads' checks apply: an SVG named .png is refused, and so is a path outside.
        assert!(
            call(
                SAVE_STICKER,
                json!({ "pack": "cats", "id": "bad", "path": "out/fake.png" })
            )
            .await
            .is_err()
        );
        assert!(
            call(
                SAVE_STICKER,
                json!({ "pack": "cats", "id": "x", "path": "../../etc/passwd" })
            )
            .await
            .is_err()
        );

        let out = call(
            SAVE_STICKER,
            json!({ "pack": "cats", "id": "cat_ok", "when": "to agree", "mood": ["yes", "agree"] }),
        )
        .await
        .unwrap();
        assert!(out.contains("[sticker:cats/cat_ok]"), "{out}");
        let read = call(READ_STICKER_PACK, json!({ "pack": "cats" }))
            .await
            .unwrap();
        assert!(read.contains("to agree") && read.contains("👌"), "{read}");
        // The search index changed at once.
        let found = service.search("agree", None, 5).await.unwrap();
        assert_eq!(found.len(), 1);

        let p = preview(
            &service,
            SAVE_STICKER,
            &json!({ "pack": "cats", "id": "cat_ok", "label": "Okay" }),
        )
        .await
        .unwrap();
        assert_eq!(p["before"]["label"], "OK");
        assert_eq!(p["after"]["label"], "Okay");

        // The built-in pack only switches.
        assert!(
            call(
                SAVE_STICKER_PACK,
                json!({ "pack": "oort-basic", "remove": ["wave"] })
            )
            .await
            .is_err()
        );
        call(
            SAVE_STICKER,
            json!({ "pack": "cats", "id": "cat_ok", "delete": true }),
        )
        .await
        .unwrap();
        assert!(
            service
                .catalog()
                .await
                .unwrap()
                .get("cats", "cat_ok")
                .is_none()
        );
        call(SAVE_STICKER_PACK, json!({ "pack": "cats", "delete": true }))
            .await
            .unwrap();
        assert!(service.catalog().await.unwrap().pack("cats").is_none());
        let _ = std::fs::remove_dir_all(root);
    }
}

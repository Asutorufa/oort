//! Reading and writing plugins in a chat (#43), part of the `self_config` group:
//! `list_plugins` and `read_plugin` look, `save_plugin` writes files below
//! `<plugin dir>/<id>/` only and always asks first ([`oort_tools::ALWAYS_ASK`]).
//!
//! Saving reloads the plugins, so their skills, MCP servers and hooks work at once. The running
//! session's prompt and frozen tools stay as they are: it finds new skills with `load_skill` and
//! new MCP tools with `search_mcp_tools`.

use std::collections::BTreeMap;
use std::sync::{Arc, Weak};

use async_trait::async_trait;
use oort_agent::{LocalTool, LocalToolExecutor, Tool, ToolContext, ToolError, ToolOutput};
use oort_llm::ToolDefinition;
use oort_plugins::{FileStatus, MANIFEST};
use serde_json::{Value, json};

use super::{PluginService, clip};
use crate::registry::Registry;

pub const LIST_PLUGINS: &str = "list_plugins";
pub const READ_PLUGIN: &str = "read_plugin";
pub const SAVE_PLUGIN: &str = "save_plugin";

/// Most text of a file that `read_plugin` and approval cards show.
const MAX_SHOWN: usize = 64 * 1024;

pub fn executor(registry: &Arc<Registry>) -> LocalToolExecutor {
    add_tools(LocalToolExecutor::new(), registry, true)
}

/// Adds `list_plugins`, `read_plugin`, and `save_plugin` to `ex` without assuming Oort's
/// `ALWAYS_ASK` approval card was shown (used by the internal MCP bridge for external agents).
/// New plugins and manifest command changes saved this way stay unapproved until reviewed in
/// Settings → Plugins.
pub fn add_unreviewed(ex: LocalToolExecutor, registry: &Arc<Registry>) -> LocalToolExecutor {
    add_tools(ex, registry, false)
}

fn add_tools(
    ex: LocalToolExecutor,
    registry: &Arc<Registry>,
    approved_by_card: bool,
) -> LocalToolExecutor {
    let reg = Arc::downgrade(registry);
    ex.with_tool(Arc::new(ListPlugins(reg.clone())))
        .with_tool(Arc::new(ReadPlugin(reg.clone())))
        .with_tool(Arc::new(SavePlugin {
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

fn id_arg(args: &Value) -> Result<&str, ToolError> {
    args.get("plugin_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|id| oort_plugins::valid_id(id))
        .ok_or_else(|| ToolError::InvalidArguments("`plugin_id` must be 1-64 of [a-z0-9-]".into()))
}

struct ListPlugins(Weak<Registry>);

impl Tool for ListPlugins {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition::new(
            LIST_PLUGINS,
            "List the installed Oort plugins: id, version, whether they are active, and what they \
             bundle.",
            json!({ "type": "object", "properties": {} }),
        )
    }

    fn is_read_only(&self) -> bool {
        true
    }
}

#[async_trait]
impl LocalTool for ListPlugins {
    async fn run(&self, _args: Value, _ctx: ToolContext) -> Result<ToolOutput, ToolError> {
        let reg = upgrade(&self.0)?;
        let plugins: Vec<Value> = reg
            .plugins
            .installed()
            .iter()
            .map(|p| {
                let m = &p.plugin.manifest;
                json!({
                    "id": m.plugin.id,
                    "name": m.plugin.name,
                    "version": m.plugin.version,
                    "description": m.plugin.description,
                    "active": p.active(),
                    "needs_review": p.needs_review(),
                    "skills": m.skills.len(),
                    "presets": m.presets.len(),
                    "sticker_packs": m.sticker_packs,
                    "mcp_servers": m.mcp_servers.iter().map(|s| &s.name).collect::<Vec<_>>(),
                    "hooks": m.hooks.len(),
                    "triggers": m.triggers.iter().map(|t| &t.id).collect::<Vec<_>>(),
                    "ui_renderers": m.ui_renderers.iter().map(|r| &r.tool).collect::<Vec<_>>(),
                    "chat_scenes": m.chat_scenes.iter().map(|s| &s.id).collect::<Vec<_>>(),
                })
            })
            .collect();
        let broken: Vec<Value> = reg
            .plugins
            .broken()
            .iter()
            .map(|b| json!({ "id": b.id, "error": b.error }))
            .collect();
        let out = json!({ "plugins": plugins, "broken": broken });
        Ok(ToolOutput::ok(out.to_string()))
    }
}

struct ReadPlugin(Weak<Registry>);

impl Tool for ReadPlugin {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition::new(
            READ_PLUGIN,
            "Read a plugin: without `path` its manifest (oort-plugin.toml) and file list, with \
             `path` that file.",
            json!({
                "type": "object",
                "properties": {
                    "plugin_id": { "type": "string" },
                    "path": { "type": "string", "description": "a file, relative to the plugin" }
                },
                "required": ["plugin_id"]
            }),
        )
    }

    fn is_read_only(&self) -> bool {
        true
    }
}

#[async_trait]
impl LocalTool for ReadPlugin {
    async fn run(&self, args: Value, _ctx: ToolContext) -> Result<ToolOutput, ToolError> {
        let reg = upgrade(&self.0)?;
        let id = id_arg(&args)?;
        let dir = reg
            .plugins
            .get(id)
            .map(|p| p.plugin.dir.clone())
            .or_else(|| {
                let broken = reg.plugins.broken();
                broken.into_iter().find(|b| b.id == id).map(|b| b.dir)
            })
            .ok_or_else(|| ToolError::Failed(format!("there is no plugin `{id}`")))?;
        let path = args.get("path").and_then(Value::as_str);
        let file = oort_plugins::confined(&dir, path.unwrap_or(MANIFEST)).map_err(failed)?;
        let text = tokio::fs::read_to_string(&file).await.map_err(failed)?;
        let text = clip(&text, MAX_SHOWN);
        if path.is_some() {
            return Ok(ToolOutput::ok(text));
        }
        let files = tokio::task::spawn_blocking(move || list_files(&dir))
            .await
            .map_err(failed)?;
        Ok(ToolOutput::ok(format!(
            "{MANIFEST}:\n{text}\n\nFiles:\n{}",
            files.join("\n")
        )))
    }
}

/// Files of a plugin, relative and sorted, at most 200.
fn list_files(dir: &std::path::Path) -> Vec<String> {
    let mut out = Vec::new();
    let mut todo = vec![dir.to_path_buf()];
    while let Some(d) = todo.pop() {
        for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            let kind = e.file_type();
            let path = e.path();
            if kind.as_ref().is_ok_and(|k| k.is_dir()) {
                if e.file_name() != ".git" {
                    todo.push(path);
                }
            } else if let Ok(rel) = path.strip_prefix(dir) {
                out.push(rel.display().to_string());
            }
        }
    }
    out.sort();
    out.truncate(200);
    out
}

struct SavePlugin {
    reg: Weak<Registry>,
    /// True when called behind Oort's native `ALWAYS_ASK` approval card, which showed the whole
    /// manifest and every command before `run` executed. False for the internal MCP bridge
    /// (ACP / Codex app-server), where Oort cannot guarantee that card was shown.
    approved_by_card: bool,
}

impl Tool for SavePlugin {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition::new(
            SAVE_PLUGIN,
            "Create or update an Oort plugin (a directory with an oort-plugin.toml that bundles \
             skills, presets, MCP servers, hooks, event triggers, UI renderers and chat scenes). Writes only \
             the given files, inside the plugin's own directory, and always asks the user first. \
             The plugin is checked and reloaded at once: use `load_skill` for its skills and \
             `search_mcp_tools` for its tools. Commands run in the plugin directory and speak \
             JSON on stdin/stdout.\n\
             Manifest (put skills, presets and sticker_packs above the first [table], as TOML \
             requires): [plugin] id, name, version, description; skills = [\"skills/x.md\"]; \
             presets = [\"presets/x.toml\"]; sticker_packs = [\"stickers/x\"] (a folder of \
             PNG, WebP, GIF, WebM or TGS files with a pack.toml; `files` holds text only, so the \
             media must be there already); [[mcp_servers]] name, command, args | url; [[hooks]] \
             events = [\"session_start\"|\"before_tool_call\"|\"after_tool_call\"|\
             \"on_turn_complete\"|\"on_error\"|\"*\"], match_tools, exclude_tools, skip_read_only, \
             mode = \"oneshot\"|\"persistent\", command, timeout_ms; [[triggers]] id, kind = \
             \"webhook\"|\"poll\", command, verify = \"hmac-sha256\"|\"bearer\"|\"plugin\", \
             secret_ref, interval_secs; [[ui_renderers]] tool = \"server:tool\", entry = \
             \"ui/x.html\"; [[chat_scenes]] id, name, entry = \"scenes/x.html\", schedule = \
             \"MM-DD..MM-DD\" (optional: when the Auto setting shows it).\n\
             Each command gets one JSON object on stdin and prints one JSON object (print \
             nothing to do nothing; other output belongs on stderr).\n\
             Hooks get event, session_id, workspace and for tools call_id, tool, args, output. \
             They answer {\"action\": \"allow\"}, {\"action\": \"block\", \"reason\": \"…\"}, \
             {\"action\": \"modify\", \"args\": {…}} (before_tool_call) or {\"action\": \
             \"append\", \"text\": \"…\"} (after_tool_call, session_start).\n\
             Webhook triggers get {\"event\": \"webhook\", \"headers\", \"query\", \"body\"}: the \
             sender's JSON is in `body`, header names are lowercase. They answer {\"action\": \
             \"dispatch\", \"title\": \"…\", \"prompt\": \"what happened\", \"entity_key\"?, \
             \"dedup_key\"?, \"metadata\"?} to start a session, {\"action\": \"ignore\"}, or \
             {\"action\": \"reject\", \"reason\": \"…\"} when verify = \"plugin\" and the \
             request is not genuine.\n\
             Poll triggers get {\"event\": \"poll\", \"cursor\"} (what they last returned) and \
             answer {\"cursor\": …, \"events\": [dispatch answers as above]}; each event starts \
             a session, so return only new ones.\n\
             A UI renderer is one HTML file with inline script and no network. It receives \
             window `message` events with data {\"type\": \"oort:render\", \"tool\", \
             \"arguments\", \"result\", \"theme\": {\"--bg\", \"--surface\", \"--text\", \
             \"--muted\", \"--border\", \"--accent\", \"--ok\", \"--warn\", \"--danger\"}}.\n\
             A chat scene is one HTML file with inline script and no network, drawn see-through \
             over the chat (transparent background, no `color-scheme`). It never gets the \
             pointer itself. It sends its `parent` {\"type\": \"ready\"} and then gets `message` \
             events, in CSS pixels: {\"type\": \"layout\", \"stage\": {w, h}, \"dock\": {x, y, w, \
             h, radius} (the composer, for things to land on), \"theme\": {\"mode\": \
             \"light\"|\"dark\", accent, bgCanvas, bgElevated}, \"lang\"} at the start and after \
             each change, {\"type\": \"pointer\", x, y, vx, vy, down}, {\"type\": \"event\", \
             \"kind\": \"message_sent\"|\"turn_done\"}, {\"type\": \"pause\", \"paused\"} (stop \
             animating) and {\"type\": \"hotspot_click\", id, x, y}. For something to click it \
             sends {\"type\": \"hotspots\", \"items\": [{id, x, y, w, h, label}]}, at most 4 of \
             at most 96x96, replacing the last ones.",
            json!({
                "type": "object",
                "properties": {
                    "plugin_id": { "type": "string", "description": "[a-z0-9-], the id in the manifest" },
                    "files": {
                        "type": "object",
                        "description": "relative path → whole new content; other files stay as they are",
                        "additionalProperties": { "type": "string" }
                    }
                },
                "required": ["plugin_id", "files"]
            }),
        )
    }
}

fn files_arg(args: &Value) -> Result<BTreeMap<String, String>, ToolError> {
    let files: BTreeMap<String, String> =
        serde_json::from_value(args.get("files").cloned().unwrap_or_default())
            .map_err(|e| ToolError::InvalidArguments(format!("`files`: {e}")))?;
    if files.is_empty() {
        return Err(ToolError::InvalidArguments(
            "`files` must name at least one file".into(),
        ));
    }
    Ok(files)
}

#[async_trait]
impl LocalTool for SavePlugin {
    async fn run(&self, args: Value, _ctx: ToolContext) -> Result<ToolOutput, ToolError> {
        let reg = upgrade(&self.reg)?;
        let id = id_arg(&args)?.to_string();
        let files = files_arg(&args)?;
        let _one = reg.plugins.changing.lock().await;
        let existed = reg.plugins.get(&id);
        if let Some(e) = linked(&reg.plugins, &id) {
            return Err(ToolError::Failed(e));
        }
        let whole_manifest = files.contains_key(MANIFEST);
        let root = reg.plugins.root().to_path_buf();
        let write = {
            let id = id.clone();
            move || oort_plugins::write_files(&root, &id, &files, false)
        };
        let plugin = tokio::task::spawn_blocking(write)
            .await
            .map_err(failed)?
            .map_err(failed)?;
        let store = &reg.plugins.store;
        // A new plugin starts on only when Oort's approval card showed its manifest; one the user
        // switched off stays off.
        let on = if self.approved_by_card && whole_manifest {
            let known = store.list_plugin_records().await.map_err(failed)?;
            match known.iter().find(|r| r.id == id) {
                Some(r) => r.enabled,
                None => !reg.plugins.broken().iter().any(|b| b.id == id),
            }
        } else {
            false
        };
        store
            .register_plugin(&id, existed.is_none().then_some(("local", None)))
            .await
            .map_err(failed)?;
        // The card showed the whole manifest, and with it every command. Without it (or when
        // called by an external agent through the internal MCP bridge) the commands are unreviewed:
        // keep the stored approval state as it is so the user reviews them in Settings → Plugins.
        if self.approved_by_card && whole_manifest {
            store
                .set_plugin_enabled(&id, on, Some(&plugin.manifest.command_digest()))
                .await
                .map_err(failed)?;
        }
        reg.reload_plugins_locked().await.map_err(failed)?;
        let now = reg
            .plugins
            .get(&id)
            .ok_or_else(|| ToolError::Failed(format!("plugin `{id}` was saved but not loaded")))?;
        let mut out = json!({
            "saved": id,
            "version": plugin.manifest.plugin.version,
            "active": now.active(),
            "skills": plugin.skill_files.len(),
            "hooks": plugin.manifest.hooks.len(),
            "mcp_servers": plugin.manifest.mcp_servers.len(),
            "triggers": plugin.manifest.triggers.iter().map(|t| &t.id).collect::<Vec<_>>(),
        });
        let prefix = format!("{id}:");
        let warnings: Vec<String> = reg
            .plugins
            .warnings()
            .into_iter()
            .filter(|w| w.contains(&prefix) || w.contains(&format!("/{id}/")))
            .collect();
        if !warnings.is_empty() {
            out["warnings"] = json!(warnings);
        }
        if now.needs_review() {
            out["needs_review"] = json!(true);
            out["note"] = json!(
                "the plugin needs review before it can run; the user can review and enable it in Settings → Plugins"
            );
        } else if !now.active() {
            out["note"] = json!("the plugin is off; the user can enable it in Settings → Plugins");
        }
        Ok(ToolOutput::ok(out.to_string()))
    }
}

/// Why a linked plugin cannot be written to.
fn linked(service: &PluginService, id: &str) -> Option<String> {
    let p = service.get(id).filter(|p| p.record.source == "link")?;
    Some(format!(
        "plugin `{id}` is linked from {}; edit it there",
        p.plugin.dir.display()
    ))
}

/// What is wrong with a `save_plugin` call that could not succeed. The model hears about it at
/// once: asking the user to approve such a call would only keep it from being corrected.
pub(super) async fn problem(service: &PluginService, tool: &str, args: &Value) -> Option<String> {
    if tool != SAVE_PLUGIN {
        return None;
    }
    let (id, files) = match id_arg(args).and_then(|id| Ok((id.to_string(), files_arg(args)?))) {
        Ok(v) => v,
        Err(e) => return Some(e.to_string()),
    };
    if let Some(e) = linked(service, &id) {
        return Some(e);
    }
    let root = service.root().to_path_buf();
    let check = move || oort_plugins::write_files(&root, &id, &files, true);
    let error = match tokio::task::spawn_blocking(check).await {
        Ok(checked) => checked.err()?.to_string(),
        Err(e) => e.to_string(),
    };
    Some(format!(
        "Nothing was saved and the user was not asked, because the plugin would not be valid. \
         Correct it and call `{SAVE_PLUGIN}` again.\n{error}"
    ))
}

/// What the approval card shows: which commands would be new, and every file's change.
pub async fn preview(service: &PluginService, tool: &str, args: &Value) -> Option<Value> {
    if tool != SAVE_PLUGIN {
        return None;
    }
    let id = id_arg(args).ok()?.to_string();
    let files = files_arg(args).ok()?;
    let root = service.root().to_path_buf();
    let current = service.get(&id);
    let dir = super::api::short(&root.join(&id));
    tokio::task::spawn_blocking(move || {
        let old = current
            .as_ref()
            .map(|p| p.plugin.manifest.commands())
            .unwrap_or_default();
        let checked = oort_plugins::write_files(&root, &id, &files, true);
        let (commands, name, error) = match &checked {
            Ok(p) => (
                p.manifest.commands(),
                Some(p.manifest.plugin.name.clone()),
                None,
            ),
            Err(e) => (vec![], None, Some(e.to_string())),
        };
        let added: Vec<Value> = commands
            .iter()
            .map(|c| {
                let same_place =
                    |o: &&oort_plugins::CommandDecl| o.section == c.section && o.note == c.note;
                let status = if old.contains(c) {
                    "unchanged"
                } else if old.iter().any(|o| same_place(&o)) {
                    "changed"
                } else {
                    "added"
                };
                json!({
                    "section": c.section, "command": c.command, "note": c.note, "status": status,
                })
            })
            .collect();
        let changes: Vec<Value> = oort_plugins::diff_files(&root, &id, &files)
            .unwrap_or_default()
            .into_iter()
            .filter(|f| f.status != FileStatus::Unchanged)
            .map(|f| {
                json!({
                    "path": f.path,
                    "status": f.status,
                    "lines": f.new.lines().count(),
                    "old": f.old.map(|o| clip(&o, MAX_SHOWN)),
                    "new": clip(&f.new, MAX_SHOWN),
                })
            })
            .collect();
        json!({
            "kind": "plugin",
            "plugin_id": id,
            "name": name,
            "exists": current.is_some(),
            "dir": dir,
            "valid": error.is_none(),
            "error": error,
            "commands": added,
            "files": changes,
        })
    })
    .await
    .ok()
}

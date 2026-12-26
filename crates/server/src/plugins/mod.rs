//! Plugins (#43) inside the server: which are installed, enabled and trusted, what their hooks
//! do to tool calls ([`gate`]), and how their skills, presets, MCP servers and triggers become
//! ordinary Oort records ([`sync`]), and their `@prefix:` context providers ([`context`]).
//!
//! Trust: a plugin's commands run with the server's rights, so none runs before the user has
//! seen them. Enabling stores a digest of the command list; when the list changes afterwards
//! (`git pull`, an edit on disk) the plugin stops until it is enabled again.

pub mod api;
pub mod context;
mod events;
pub(crate) use events::last_answer;
pub mod gate;
mod sync;
pub mod tools;

use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};
use std::time::Instant;

use oort_agent::StoreError;
use oort_plugins::{
    BrokenPlugin, ChatSceneDecl, FailurePolicy, HookAction, HookDecl, HookEvent, HookRunner,
    Plugin, RunError, UiRendererDecl,
};
use oort_storage::plugins::{NewHookRun, PluginRecord, PluginStore};
use serde_json::{Value, json};

use crate::api::ApiError;
use crate::registry::Registry;

/// Where plugins live unless `--plugin-dir` says otherwise: `~/.oort/plugins`.
pub fn default_plugin_dir() -> PathBuf {
    crate::worktree_api::default_worktree_dir().with_file_name("plugins")
}

/// An installed plugin with the user's decisions about it.
#[derive(Debug, Clone)]
pub struct Installed {
    pub plugin: Plugin,
    pub record: PluginRecord,
    pub digest: String,
}

impl Installed {
    /// Switched on, and running only commands the user agreed to.
    pub fn active(&self) -> bool {
        self.record.enabled && !self.needs_review()
    }

    pub fn needs_review(&self) -> bool {
        self.record.approved_digest.as_deref() != Some(&self.digest)
    }
}

#[derive(Debug, Clone, Default)]
struct Loaded {
    plugins: Vec<Arc<Installed>>,
    broken: Vec<BrokenPlugin>,
    warnings: Vec<String>,
    /// Read from disk at least once.
    ready: bool,
}

pub struct PluginService {
    pub(crate) store: Arc<dyn PluginStore>,
    root: PathBuf,
    loaded: RwLock<Loaded>,
    runner: HookRunner,
    /// Resolved `@prefix:` snapshots (#252).
    context_cache: context::Cache,
    /// Installing, saving and reloading happen one at a time.
    pub(crate) changing: tokio::sync::Mutex<()>,
}

/// What a hook is told about its session.
#[derive(Debug, Clone, Default)]
pub struct HookContext {
    pub session_id: Option<String>,
    pub workspace: Option<String>,
}

/// What the `before_tool_call` hooks made of a call.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Before {
    /// Why the call must not run.
    pub blocked: Option<String>,
    /// The new arguments, and the plugins that set them.
    pub args: Option<Value>,
    pub changed_by: Vec<String>,
}

impl PluginService {
    /// Nothing is loaded until the first [`Registry::reload_plugins`].
    pub fn new(store: Arc<dyn PluginStore>, root: PathBuf) -> Self {
        Self {
            store,
            root,
            loaded: RwLock::default(),
            runner: HookRunner::default(),
            context_cache: Default::default(),
            changing: Default::default(),
        }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    fn read<T>(&self, f: impl FnOnce(&Loaded) -> T) -> T {
        f(&self.loaded.read().unwrap_or_else(|e| e.into_inner()))
    }

    pub fn installed(&self) -> Vec<Arc<Installed>> {
        self.read(|l| l.plugins.clone())
    }

    pub fn broken(&self) -> Vec<BrokenPlugin> {
        self.read(|l| l.broken.clone())
    }

    pub fn warnings(&self) -> Vec<String> {
        self.read(|l| l.warnings.clone())
    }

    pub fn get(&self, id: &str) -> Option<Arc<Installed>> {
        self.read(|l| l.plugins.iter().find(|p| p.plugin.id() == id).cloned())
    }

    pub fn active(&self, id: &str) -> Option<Arc<Installed>> {
        self.get(id).filter(|p| p.active())
    }

    /// The MCP server records of active plugins (`plugin:<id>:<name>`), in plugin order.
    pub fn active_mcp_ids(&self) -> Vec<String> {
        self.installed()
            .iter()
            .filter(|p| p.active())
            .flat_map(|p| {
                p.plugin
                    .manifest
                    .mcp_servers
                    .iter()
                    .map(|d| sync::record_id(p.plugin.id(), &d.name))
                    .collect::<Vec<_>>()
            })
            .collect()
    }

    /// The renderer of a tool's results, if an active plugin has one.
    pub fn renderers(&self) -> Vec<(String, UiRendererDecl)> {
        self.installed()
            .iter()
            .filter(|p| p.active())
            .flat_map(|p| {
                let id = p.plugin.id().to_string();
                p.plugin
                    .manifest
                    .ui_renderers
                    .iter()
                    .map(move |r| (id.clone(), r.clone()))
            })
            .collect()
    }

    /// The chat scenes (#309) of the active plugins.
    pub fn chat_scenes(&self) -> Vec<(String, ChatSceneDecl)> {
        self.installed()
            .iter()
            .filter(|p| p.active())
            .flat_map(|p| {
                let id = p.plugin.id().to_string();
                p.plugin
                    .manifest
                    .chat_scenes
                    .iter()
                    .map(move |s| (id.clone(), s.clone()))
            })
            .collect()
    }

    /// The active hooks that want `event`, in plugin and declaration order.
    fn hooks(
        &self,
        event: HookEvent,
        tool: Option<(&str, bool)>,
    ) -> Vec<(Arc<Installed>, HookDecl)> {
        self.installed()
            .into_iter()
            .filter(|p| p.active())
            .flat_map(|p| {
                let hooks: Vec<HookDecl> = p
                    .plugin
                    .manifest
                    .hooks
                    .iter()
                    .filter(|h| h.wants(event, tool))
                    .cloned()
                    .collect();
                hooks.into_iter().map(move |h| (p.clone(), h))
            })
            .collect()
    }

    pub fn wants(&self, event: HookEvent, tool: Option<(&str, bool)>) -> bool {
        !self.hooks(event, tool).is_empty()
    }

    /// Runs one hook and records what it did.
    async fn run(
        &self,
        plugin: &Installed,
        hook: &HookDecl,
        event: HookEvent,
        input: Value,
    ) -> Result<HookAction, RunError> {
        let started = Instant::now();
        let text = |k: &str| input.get(k).and_then(Value::as_str).map(str::to_string);
        let mut run = NewHookRun {
            plugin_id: plugin.plugin.id().to_string(),
            event: event.as_str().into(),
            mode: hook.mode.as_str().into(),
            tool: text("tool"),
            session_id: text("session_id"),
            call_id: text("call_id"),
            ..Default::default()
        };
        let result = self.runner.call(&plugin.plugin, hook, input).await;
        run.duration_ms = started.elapsed().as_millis() as i64;
        (run.action, run.detail) = match &result {
            Ok(a) => (
                a.as_str().to_string(),
                match a {
                    HookAction::Allow => None,
                    HookAction::Block { reason } => Some(reason.clone()),
                    HookAction::Modify { args } => Some(args.to_string()),
                    HookAction::Append { text } => Some(text.clone()),
                },
            ),
            Err(e) => ("error".into(), Some(e.to_string())),
        };
        run.detail = run.detail.map(|d| clip(&d, 2000));
        if let Err(e) = self.store.record_hook_run(&run).await {
            tracing::warn!(error = %e, "hook run not recorded");
        }
        result
    }

    fn input(&self, event: HookEvent, ctx: &HookContext) -> Value {
        json!({
            "id": crate::new_id(),
            "event": event.as_str(),
            "session_id": ctx.session_id,
            "workspace": ctx.workspace,
            "channel": null,
        })
    }

    /// Asks every `before_tool_call` hook; each sees the arguments the one before it left.
    pub async fn before_tool(
        &self,
        ctx: &HookContext,
        call_id: &str,
        tool: &str,
        args: &Value,
        read_only: bool,
    ) -> Before {
        let event = HookEvent::BeforeToolCall;
        let mut out = Before::default();
        for (plugin, hook) in self.hooks(event, Some((tool, read_only))) {
            let id = plugin.plugin.id();
            let mut input = self.input(event, ctx);
            input["call_id"] = call_id.into();
            input["tool"] = tool.into();
            input["args"] = out.args.as_ref().unwrap_or(args).clone();
            input["read_only"] = read_only.into();
            match self.run(&plugin, &hook, event, input).await {
                Ok(HookAction::Block { reason }) => {
                    out.blocked = Some(format!("blocked by plugin `{id}`: {reason}"));
                    return out;
                }
                Ok(HookAction::Modify { args }) => {
                    out.args = Some(args);
                    if !out.changed_by.iter().any(|c| c == id) {
                        out.changed_by.push(id.to_string());
                    }
                }
                // `append` has nothing to append to before the call.
                Ok(HookAction::Allow | HookAction::Append { .. }) => {}
                Err(e) if hook.on_failure == FailurePolicy::Block => {
                    out.blocked = Some(format!(
                        "the before_tool_call hook of plugin `{id}` failed, so the call was not \
                         made: {e}"
                    ));
                    return out;
                }
                Err(e) => tracing::warn!(plugin = %id, error = %e, "hook failed"),
            }
        }
        out
    }

    /// Text the `after_tool_call` hooks add to a result.
    pub async fn after_tool(
        &self,
        ctx: &HookContext,
        call_id: &str,
        (tool, read_only): (&str, bool),
        args: &Value,
        (output, is_error): (&str, bool),
    ) -> Vec<String> {
        let event = HookEvent::AfterToolCall;
        let mut out = Vec::new();
        for (plugin, hook) in self.hooks(event, Some((tool, read_only))) {
            let mut input = self.input(event, ctx);
            input["call_id"] = call_id.into();
            input["tool"] = tool.into();
            input["args"] = args.clone();
            input["output"] = clip(output, 64 * 1024).into();
            input["is_error"] = is_error.into();
            match self.run(&plugin, &hook, event, input).await {
                Ok(HookAction::Append { text }) if !text.trim().is_empty() => out.push(text),
                Ok(_) => {}
                Err(e) => tracing::warn!(plugin = %plugin.plugin.id(), error = %e, "hook failed"),
            }
        }
        out
    }

    /// Context the `session_start` hooks give a new conversation.
    pub async fn session_start(&self, ctx: &HookContext) -> Vec<String> {
        let event = HookEvent::SessionStart;
        let mut out = Vec::new();
        for (plugin, hook) in self.hooks(event, None) {
            let input = self.input(event, ctx);
            match self.run(&plugin, &hook, event, input).await {
                Ok(HookAction::Append { text }) if !text.trim().is_empty() => out.push(text),
                Ok(_) => {}
                Err(e) => tracing::warn!(plugin = %plugin.plugin.id(), error = %e, "hook failed"),
            }
        }
        out
    }

    /// Tells the `on_turn_complete` / `on_error` hooks; their answers do not matter.
    async fn notify(&self, event: HookEvent, ctx: &HookContext, extra: Value) {
        let calls = self.hooks(event, None).into_iter().map(|(plugin, hook)| {
            let mut input = self.input(event, ctx);
            if let (Value::Object(input), Value::Object(extra)) = (&mut input, &extra) {
                input.extend(extra.clone());
            }
            async move {
                if let Err(e) = self.run(&plugin, &hook, event, input).await {
                    tracing::warn!(plugin = %plugin.plugin.id(), error = %e, "hook failed");
                }
            }
        });
        futures_util::future::join_all(calls).await;
    }

    /// Ends every persistent hook process and forgets resolved context.
    pub fn stop(&self) {
        self.runner.reset();
        self.context_cache.clear();
    }
}

/// The first `max` bytes of `s`, cut at a character.
pub(crate) fn clip(s: &str, max: usize) -> String {
    if s.len() <= max {
        return s.to_string();
    }
    let mut end = max;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}…", &s[..end])
}

impl From<oort_plugins::PluginError> for ApiError {
    fn from(e: oort_plugins::PluginError) -> Self {
        match e {
            oort_plugins::PluginError::Io { .. } => ApiError::Internal(e.to_string()),
            _ => ApiError::BadRequest(e.to_string()),
        }
    }
}

impl Registry {
    /// Reads the plugin directory again and brings everything that plugins provide up to date.
    pub async fn reload_plugins(&self) -> Result<(), ApiError> {
        let _one = self.plugins.changing.lock().await;
        self.reload_plugins_locked().await
    }

    /// [`Self::reload_plugins`] for a caller that holds [`PluginService::changing`].
    pub(crate) async fn reload_plugins_locked(&self) -> Result<(), ApiError> {
        let service = &self.plugins;
        let records = service.store.list_plugin_records().await?;
        let links: Vec<(String, PathBuf)> = records
            .iter()
            .filter(|r| r.source == "link")
            .filter_map(|r| Some((r.id.clone(), PathBuf::from(r.source_url.as_ref()?))))
            .collect();
        let root = service.root.clone();
        let (plugins, broken) =
            tokio::task::spawn_blocking(move || oort_plugins::scan(&root, &links))
                .await
                .map_err(|e| ApiError::Internal(e.to_string()))?;
        let mut installed = Vec::new();
        for plugin in plugins {
            let record = match records.iter().find(|r| r.id == plugin.id()) {
                Some(r) => r.clone(),
                // Dropped into the directory: known from now on, but off.
                None => service.store.register_plugin(plugin.id(), None).await?,
            };
            installed.push(Arc::new(Installed {
                digest: plugin.manifest.command_digest(),
                plugin,
                record,
            }));
        }
        service.runner.reset();
        // MCP servers come on with their plugin, but one the user switched off stays off.
        let before = service.read(Clone::clone);
        let switched_on: Vec<String> = installed
            .iter()
            .map(|p| p.plugin.id().to_string())
            .filter(|id| before.ready && service.active(id).is_none())
            .collect();
        let warnings = self
            .sync_plugins(&installed, &records, &switched_on)
            .await?;
        for w in &warnings {
            tracing::warn!(warning = %w, "plugin");
        }
        *service.loaded.write().unwrap_or_else(|e| e.into_inner()) = Loaded {
            plugins: installed,
            broken,
            warnings,
            ready: true,
        };
        // Plugin channels start, restart or stop with their plugin.
        self.channels.runtime.changed();
        Ok(())
    }

    /// Switches a plugin on (agreeing to the commands `digest` stands for) or off.
    pub async fn set_plugin_enabled(
        &self,
        id: &str,
        enabled: bool,
        digest: Option<&str>,
    ) -> Result<(), ApiError> {
        let _one = self.plugins.changing.lock().await;
        // What is on disk now, not what was read some time ago.
        self.reload_plugins_locked().await?;
        let plugin = self
            .plugins
            .get(id)
            .ok_or_else(|| ApiError::NotFound(format!("plugin `{id}`")))?;
        if enabled && plugin.needs_review() && digest != Some(plugin.digest.as_str()) {
            return Err(ApiError::Conflict(
                "the plugin's commands changed; review them again".into(),
            ));
        }
        self.plugins
            .store
            .set_plugin_enabled(id, enabled, enabled.then_some(plugin.digest.as_str()))
            .await?;
        self.reload_plugins_locked().await
    }

    /// Removes a plugin with everything it provided (a linked directory stays).
    pub async fn uninstall_plugin(&self, id: &str) -> Result<(), ApiError> {
        let _one = self.plugins.changing.lock().await;
        let record = self
            .plugins
            .store
            .list_plugin_records()
            .await?
            .into_iter()
            .find(|r| r.id == id)
            .ok_or_else(|| StoreError::NotFound(format!("plugin `{id}`")))?;
        if record.source != "link" {
            oort_plugins::remove(self.plugins.root(), id)?;
        }
        self.drop_plugin_records(id).await?;
        self.plugins.store.delete_plugin_record(id).await?;
        self.reload_plugins_locked().await
    }
}

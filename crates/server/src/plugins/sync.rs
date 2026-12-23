//! Turns what active plugins declare into ordinary records: skills, MCP servers, presets, sticker
//! packs and triggers with ids `plugin:<plugin>:<name>` (triggers and sticker packs have readable
//! ones, they are in URLs and messages).

use std::sync::Arc;

use oort_agent::{
    ApprovalPolicyKind, McpAuth, McpServerRecord, McpTransportKind, PresetRecord, ReasoningEffort,
    SessionMode, StoreError,
};
use oort_plugins::{McpServerDecl, Plugin, PresetFile, TriggerDecl, TriggerKind, Verify};
use oort_storage::automation::TriggerInput;
use oort_storage::plugins::PluginRecord;

use super::Installed;
use crate::api::ApiError;
use crate::registry::{Registry, parse_groups};

pub(crate) fn record_id(plugin: &str, name: &str) -> String {
    format!("plugin:{plugin}:{name}")
}

/// An enum value as its serde name.
fn parse<T: serde::de::DeserializeOwned>(v: &str) -> Option<T> {
    serde_json::from_value(v.into()).ok()
}

/// A path of the plugin as an absolute one, anything else unchanged: MCP servers do not run in
/// the plugin's directory.
fn resolve_path(plugin: &Plugin, arg: &str) -> String {
    match oort_plugins::confined(&plugin.dir, arg) {
        Ok(p) if p.is_file() => p.display().to_string(),
        _ => arg.to_string(),
    }
}

fn mcp_record(plugin: &Plugin, d: &McpServerDecl, name: String) -> McpServerRecord {
    let now = crate::now_ms();
    McpServerRecord {
        id: record_id(plugin.id(), &d.name),
        name,
        transport: match d.url {
            Some(_) => McpTransportKind::StreamableHttp,
            None => McpTransportKind::Stdio,
        },
        url: d.url.clone(),
        // `python3` stays a program from `PATH`.
        command: d.command.as_ref().map(|c| {
            if c.contains('/') {
                resolve_path(plugin, c)
            } else {
                c.clone()
            }
        }),
        args: d.args.iter().map(|a| resolve_path(plugin, a)).collect(),
        env: d.env.clone(),
        headers: d.headers.clone(),
        auth: McpAuth::None,
        is_enabled: true,
        created_at: now,
        updated_at: now,
    }
}

/// What a plugin's `[[triggers]]` entry starts out as; the user then routes it in Settings.
pub(crate) fn trigger_input(plugin: &Plugin, t: &TriggerDecl) -> TriggerInput {
    TriggerInput {
        name: t.name.clone().unwrap_or_else(|| t.id.clone()),
        enabled: false,
        source: "plugin".into(),
        plugin_id: Some(plugin.id().into()),
        plugin_trigger_id: Some(t.id.clone()),
        kind: t.kind.as_str().into(),
        auth_kind: t.verify.unwrap_or(Verify::Plugin).as_str().into(),
        auth_header: t.signature_header.clone(),
        auth_prefix: t.signature_prefix.clone(),
        secret_ref: t.secret_ref.as_ref().map(|s| {
            if s.starts_with("env:") {
                s.clone()
            } else {
                format!("env:{s}")
            }
        }),
        filter_expr: None,
        entity_key_expr: None,
        dedup_key_expr: None,
        prompt_template: t.prompt.clone().unwrap_or_default(),
        query: t.query.clone(),
        interval_secs: t
            .interval_secs
            .filter(|_| t.kind == TriggerKind::Poll)
            .map(|s| s as i64),
        project_id: None,
        project_routing: "fixed".into(),
        routing_project_ids: None,
        routing_instructions: None,
        session_mode: "worktree".into(),
        reuse_session_for_entity: true,
        preset_id: None,
        driver: None,
        provider_id: None,
        model: None,
        tool_policy: "approval_rules".into(),
        max_turns: 50,
        max_budget_usd: None,
        max_concurrent: 2,
        cooldown_secs: 0,
        auto_run: true,
    }
}

impl Registry {
    /// Returns what could not be provided as declared.
    pub(super) async fn sync_plugins(
        &self,
        installed: &[Arc<Installed>],
        records: &[PluginRecord],
        switched_on: &[String],
    ) -> Result<Vec<String>, ApiError> {
        let mut warnings = Vec::new();
        let mut skills = Vec::new();
        for p in installed.iter().filter(|p| p.active()) {
            for path in &p.plugin.skill_files {
                match oort_skills::load_plugin_skill(p.plugin.id(), path) {
                    Ok(s) => skills.push(s),
                    Err(e) => warnings.push(e),
                }
            }
        }
        self.skills.set_plugin_skills(skills).await;
        // Gone from disk, or off: their records must not stay usable.
        for r in records {
            if !installed
                .iter()
                .any(|p| p.plugin.id() == r.id && p.active())
            {
                self.switch_off(&r.id).await?;
            }
        }
        for p in installed.iter().filter(|p| p.active()) {
            let id = p.plugin.id();
            self.sync_mcp(
                &p.plugin,
                switched_on.iter().any(|s| s == id),
                &mut warnings,
            )
            .await?;
            // Before the presets, which can name them.
            self.stickers.sync_plugin(&p.plugin, &mut warnings).await?;
            self.sync_presets(&p.plugin, &mut warnings).await?;
            self.sync_triggers(&p.plugin, &mut warnings).await?;
        }
        Ok(warnings)
    }

    async fn plugin_mcp_servers(&self, plugin: &str) -> Result<Vec<McpServerRecord>, ApiError> {
        let prefix = record_id(plugin, "");
        let mut all = self.config.list_mcp_servers().await?;
        all.retain(|s| s.id.starts_with(&prefix));
        Ok(all)
    }

    async fn plugin_presets(&self, plugin: &str) -> Result<Vec<PresetRecord>, ApiError> {
        let prefix = record_id(plugin, "");
        let mut all = self.config.list_presets().await?;
        all.retain(|p| p.id.starts_with(&prefix));
        Ok(all)
    }

    async fn switch_off(&self, plugin: &str) -> Result<(), ApiError> {
        for mut s in self.plugin_mcp_servers(plugin).await? {
            if s.is_enabled {
                s.is_enabled = false;
                s.updated_at = crate::now_ms();
                self.config.update_mcp_server(&s).await?;
                self.pool.evict(&s.id).await;
            }
        }
        self.stickers.set_plugin_available(plugin, false).await?;
        // Presets have no switch; they come back with the same ids.
        for p in self.plugin_presets(plugin).await? {
            self.config.delete_preset(&p.id).await?;
        }
        Ok(())
    }

    /// Deletes everything an uninstalled plugin provided.
    pub(super) async fn drop_plugin_records(&self, plugin: &str) -> Result<(), ApiError> {
        self.switch_off(plugin).await?;
        for s in self.plugin_mcp_servers(plugin).await? {
            match self.config.delete_mcp_server(&s.id).await {
                // A preset of the user still names it: it stays, switched off.
                Ok(()) | Err(StoreError::Conflict(_)) => {}
                Err(e) => return Err(e.into()),
            }
        }
        self.stickers.drop_plugin(plugin).await?;
        for t in self.triggers.list_triggers().await? {
            if t.plugin_id.as_deref() == Some(plugin) {
                self.triggers.delete_trigger(&t.id).await?;
            }
        }
        Ok(())
    }

    async fn sync_mcp(
        &self,
        plugin: &Plugin,
        switch_on: bool,
        warnings: &mut Vec<String>,
    ) -> Result<(), ApiError> {
        let all = self.config.list_mcp_servers().await?;
        let declared = &plugin.manifest.mcp_servers;
        for d in declared {
            let id = record_id(plugin.id(), &d.name);
            let taken = |name: &str| all.iter().any(|s| s.name == name && s.id != id);
            let mut name = d.name.clone();
            if taken(&name) {
                name = format!("{}_{}", plugin.id(), d.name);
                name.truncate(32);
                warnings.push(format!(
                    "{}: an MCP server called `{}` exists, so the plugin's is `{name}`",
                    plugin.id(),
                    d.name
                ));
            }
            let mut rec = mcp_record(plugin, d, name);
            match all.iter().find(|s| s.id == id) {
                None => self.config.create_mcp_server(&rec).await?,
                Some(cur) => {
                    rec.created_at = cur.created_at;
                    rec.auth = cur.auth.clone();
                    rec.is_enabled = cur.is_enabled || switch_on;
                    rec.updated_at = cur.updated_at;
                    if rec != *cur {
                        rec.updated_at = crate::now_ms().max(cur.updated_at + 1);
                        self.config.update_mcp_server(&rec).await?;
                        self.pool.evict(&id).await;
                    }
                }
            }
        }
        for mut s in self.plugin_mcp_servers(plugin.id()).await? {
            let kept = declared
                .iter()
                .any(|d| record_id(plugin.id(), &d.name) == s.id);
            if kept {
                continue;
            }
            self.pool.evict(&s.id).await;
            if let Err(StoreError::Conflict(_)) = self.config.delete_mcp_server(&s.id).await {
                s.is_enabled = false;
                self.config.update_mcp_server(&s).await?;
            }
        }
        Ok(())
    }

    async fn sync_presets(
        &self,
        plugin: &Plugin,
        warnings: &mut Vec<String>,
    ) -> Result<(), ApiError> {
        let existing = self.plugin_presets(plugin.id()).await?;
        let mut kept = Vec::new();
        for file in &plugin.presets {
            let rec = match self.preset_record(plugin, file).await? {
                Ok(r) => r,
                Err(w) => {
                    warnings.push(format!("{}:{}: {w}", plugin.id(), file.name));
                    continue;
                }
            };
            kept.push(rec.id.clone());
            match existing.iter().find(|p| p.id == rec.id) {
                None => match self.config.create_preset(&rec).await {
                    Err(StoreError::Conflict(m)) => warnings.push(m),
                    r => r?,
                },
                Some(cur) => {
                    let mut rec = rec;
                    rec.created_at = cur.created_at;
                    rec.updated_at = crate::now_ms().max(cur.updated_at + 1);
                    self.config.update_preset(&rec).await?;
                }
            }
        }
        for p in existing.iter().filter(|p| !kept.contains(&p.id)) {
            self.config.delete_preset(&p.id).await?;
        }
        Ok(())
    }

    /// The inner error is the plugin's fault (or a missing provider), not the server's.
    async fn preset_record(
        &self,
        plugin: &Plugin,
        file: &PresetFile,
    ) -> Result<Result<PresetRecord, String>, ApiError> {
        let providers = self.config.list_providers().await?;
        let provider = match &file.provider {
            Some(wanted) => providers
                .iter()
                .find(|p| p.id == *wanted || p.name.eq_ignore_ascii_case(wanted)),
            None => providers.iter().find(|p| p.is_enabled),
        };
        let Some(provider) = provider else {
            return Ok(Err(match &file.provider {
                Some(p) => format!("there is no provider `{p}`"),
                None => "no provider is set up yet".into(),
            }));
        };
        let servers = self.config.list_mcp_servers().await?;
        let mut mcp_server_ids = Vec::new();
        for name in &file.mcp_servers {
            let own = record_id(plugin.id(), name);
            match servers
                .iter()
                .find(|s| s.id == own)
                .or_else(|| servers.iter().find(|s| s.name == *name))
            {
                Some(s) => mcp_server_ids.push(s.id.clone()),
                None => return Ok(Err(format!("there is no MCP server `{name}`"))),
            }
        }
        let skills = self.skills.list().await?;
        let mut skill_ids = Vec::new();
        for name in &file.skills {
            let own = format!("{}:{name}", plugin.id());
            match skills
                .iter()
                .find(|s| s.name == own)
                .or_else(|| skills.iter().find(|s| s.name == *name))
            {
                Some(s) => skill_ids.push(s.id.clone()),
                None => return Ok(Err(format!("there is no skill `{name}`"))),
            }
        }
        let sticker_packs = match &file.sticker_packs {
            Some(names) => {
                let catalog = self.stickers.catalog().await?;
                let mut ids = Vec::new();
                for name in names {
                    let own = crate::stickers::plugin::pack_id(plugin.id(), name);
                    match catalog.pack(&own).or_else(|| catalog.pack(name)) {
                        Some(p) => ids.push(p.id.clone()),
                        None => return Ok(Err(format!("there is no sticker pack `{name}`"))),
                    }
                }
                Some(ids)
            }
            None => None,
        };
        if let Err(e) = parse_groups(&file.builtin_groups) {
            return Ok(Err(e.to_string()));
        }
        let approval_policy: ApprovalPolicyKind = match &file.approval_policy {
            None => Default::default(),
            Some(v) => match parse(v) {
                Some(p) => p,
                None => return Ok(Err(format!("unknown approval_policy `{v}`"))),
            },
        };
        let reasoning_effort: ReasoningEffort = match &file.reasoning_effort {
            None => Default::default(),
            Some(v) => match parse(v) {
                Some(p) => p,
                None => return Ok(Err(format!("unknown reasoning_effort `{v}`"))),
            },
        };
        let session_mode: SessionMode = match &file.session_mode {
            None => Default::default(),
            Some(v) => match parse(v) {
                Some(p) => p,
                None => return Ok(Err(format!("unknown session_mode `{v}`"))),
            },
        };
        let now = crate::now_ms();
        Ok(Ok(PresetRecord {
            workspace_roots: Vec::new(),
            id: record_id(plugin.id(), &file.name),
            name: format!("{}:{}", plugin.id(), file.name),
            description: file.description.clone(),
            provider_id: provider.id.clone(),
            model: file.model.clone(),
            system_prompt: file.system_prompt.clone(),
            mcp_server_ids,
            builtin_tools: true,
            approval_policy,
            skill_ids,
            builtin_groups: file.builtin_groups.clone(),
            workspace_root: None,
            reasoning_effort,
            visuals: Default::default(),
            enabled_server_tools: None,
            sticker_packs,
            session_mode,
            bot: Default::default(),
            created_at: now,
            updated_at: now,
        }))
    }

    async fn sync_triggers(
        &self,
        plugin: &Plugin,
        warnings: &mut Vec<String>,
    ) -> Result<(), ApiError> {
        let all = self.triggers.list_triggers().await?;
        for t in &plugin.manifest.triggers {
            let known = all.iter().any(|r| {
                r.plugin_id.as_deref() == Some(plugin.id())
                    && r.plugin_trigger_id.as_deref() == Some(&t.id)
            });
            if known {
                continue;
            }
            let input = trigger_input(plugin, t);
            let long = format!("{}-{}", plugin.id(), t.id);
            let id = match all.iter().any(|r| r.id == t.id) {
                true => &long,
                false => &t.id,
            };
            match self.triggers.create_trigger(id, &input).await {
                Err(StoreError::Conflict(m)) => warnings.push(m),
                r => drop(r?),
            }
        }
        for r in &all {
            let gone = r.plugin_id.as_deref() == Some(plugin.id())
                && !plugin
                    .manifest
                    .triggers
                    .iter()
                    .any(|t| r.plugin_trigger_id.as_deref() == Some(&t.id));
            if gone {
                self.triggers.delete_trigger(&r.id).await?;
            }
        }
        Ok(())
    }
}

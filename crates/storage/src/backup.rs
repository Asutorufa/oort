//! Configuration backup and restore (#72): a versioned JSON bundle of the workbench
//! configuration (providers, presets, MCP servers, database skills, memories, custom prices and
//! the monthly budget) and a transactional, previewable import.
//!
//! Literal secrets are replaced by [`REDACTED`] unless the export asks for them; `env:NAME`
//! references are always kept. MCP OAuth tokens are never exported.

use std::collections::{BTreeMap, HashMap, HashSet};

use async_trait::async_trait;
use oort_agent::secret::env_name;
use oort_agent::{
    McpAuth, McpServerRecord, MemoryRecord, MemoryVisibility, PresetRecord, ProviderRecord,
    SkillRecord, StoreError,
};
use serde::{Deserialize, Serialize};
use sqlx::Row;

use crate::analytics::BudgetSettings;
use crate::config::{
    insert_mcp_server, insert_memory, insert_preset, insert_provider, mcp_from_row,
    memory_from_row, preset_from_row, provider_from_row, update_mcp_server, update_memory,
    update_preset, update_provider,
};
use crate::skills::{insert_skill, skill_from_row, update_skill};
use crate::{SqliteSessionStore, backend, classify, now_ms};

/// Current bundle format.
pub const SCHEMA_VERSION: u32 = 1;
/// `format` of every bundle.
pub const BUNDLE_FORMAT: &str = "oort.config";
/// Stands in for a literal secret left out of an export.
pub const REDACTED: &str = "<redacted>";

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExportOptions {
    /// Keep literal API keys, bearer tokens, header and env values.
    #[serde(default)]
    pub include_secrets: bool,
    #[serde(default)]
    pub include_memories: bool,
}

/// A custom model price as it is exported (without its timestamp).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PricingEntry {
    pub model_pattern: String,
    pub input_per_m: Option<f64>,
    pub cached_input_per_m: Option<f64>,
    pub cache_write_per_m: Option<f64>,
    pub output_per_m: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ConfigBundle {
    pub format: String,
    pub schema_version: u32,
    #[serde(default)]
    pub exported_at: i64,
    /// Whether literal secrets were kept (informational).
    #[serde(default)]
    pub includes_secrets: bool,
    #[serde(default)]
    pub providers: Vec<ProviderRecord>,
    #[serde(default)]
    pub presets: Vec<PresetRecord>,
    #[serde(default)]
    pub mcp_servers: Vec<McpServerRecord>,
    #[serde(default)]
    pub skills: Vec<SkillRecord>,
    /// `None`: memories were not exported (the import leaves them alone).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memories: Option<Vec<MemoryRecord>>,
    #[serde(default)]
    pub pricing: Vec<PricingEntry>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub budget: Option<BudgetSettings>,
}

/// What to do with an incoming item whose id or name already exists.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConflictStrategy {
    /// Keep the existing row.
    #[default]
    Skip,
    /// Replace the existing row (its id stays; references are remapped).
    Overwrite,
    /// Import as a new row with a fresh id and a unique name.
    Rename,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ImportKind {
    Provider,
    McpServer,
    Skill,
    Preset,
    Memory,
    Pricing,
    Budget,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ImportAction {
    Create,
    Update,
    Skip,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ImportItem {
    pub kind: ImportKind,
    /// Name as it will be stored (renamed items show the new name).
    pub name: String,
    pub action: ImportAction,
    /// Why an item is skipped, or how it was renamed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct ImportCounts {
    pub created: usize,
    pub updated: usize,
    pub skipped: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ImportReport {
    pub dry_run: bool,
    pub strategy: ConflictStrategy,
    pub counts: ImportCounts,
    pub items: Vec<ImportItem>,
}

#[async_trait]
pub trait ConfigBackupStore: Send + Sync {
    async fn export_config(&self, opts: ExportOptions) -> Result<ConfigBundle, StoreError>;
    /// Validates and plans the import; unless `dry_run`, applies it in one transaction (any
    /// failure leaves the database unchanged).
    async fn import_config(
        &self,
        bundle: ConfigBundle,
        strategy: ConflictStrategy,
        dry_run: bool,
    ) -> Result<ImportReport, StoreError>;
}

// ----- secrets -------------------------------------------------------------------------------

fn redact(v: &str) -> String {
    if v.is_empty() || env_name(v).is_some() {
        v.to_string()
    } else {
        REDACTED.to_string()
    }
}

fn redact_map(m: &BTreeMap<String, String>) -> BTreeMap<String, String> {
    m.iter().map(|(k, v)| (k.clone(), redact(v))).collect()
}

/// MCP `env` values are mostly plain settings; only keys that look secret are redacted.
fn redact_env(m: &BTreeMap<String, String>) -> BTreeMap<String, String> {
    m.iter()
        .map(|(k, v)| {
            let v = if looks_secret(k) {
                redact(v)
            } else {
                v.clone()
            };
            (k.clone(), v)
        })
        .collect()
}

fn looks_secret(key: &str) -> bool {
    let k = key.to_ascii_lowercase();
    [
        "key",
        "token",
        "secret",
        "password",
        "passwd",
        "auth",
        "credential",
        "cookie",
    ]
    .iter()
    .any(|w| k.contains(w))
}

fn redact_provider(mut p: ProviderRecord) -> ProviderRecord {
    p.api_key = p.api_key.as_deref().map(redact);
    p.extra_headers = redact_map(&p.extra_headers);
    p
}

fn redact_mcp(mut m: McpServerRecord) -> McpServerRecord {
    m.headers = redact_map(&m.headers);
    m.env = redact_env(&m.env);
    if let McpAuth::Bearer { token } = &m.auth {
        m.auth = McpAuth::Bearer {
            token: redact(token),
        };
    }
    m
}

/// Replaces [`REDACTED`] values with the existing row's value for the same key, or drops them.
fn restore_map(
    incoming: &BTreeMap<String, String>,
    existing: Option<&BTreeMap<String, String>>,
) -> BTreeMap<String, String> {
    incoming
        .iter()
        .filter_map(|(k, v)| {
            if v == REDACTED {
                existing
                    .and_then(|e| e.get(k))
                    .map(|old| (k.clone(), old.clone()))
            } else {
                Some((k.clone(), v.clone()))
            }
        })
        .collect()
}

fn restore_provider(mut p: ProviderRecord, existing: Option<&ProviderRecord>) -> ProviderRecord {
    if p.api_key.as_deref() == Some(REDACTED) {
        p.api_key = existing.and_then(|e| e.api_key.clone());
    }
    p.extra_headers = restore_map(&p.extra_headers, existing.map(|e| &e.extra_headers));
    p
}

fn restore_mcp(mut m: McpServerRecord, existing: Option<&McpServerRecord>) -> McpServerRecord {
    m.headers = restore_map(&m.headers, existing.map(|e| &e.headers));
    m.env = restore_map(&m.env, existing.map(|e| &e.env));
    if matches!(&m.auth, McpAuth::Bearer { token } if token == REDACTED) {
        m.auth = match existing.map(|e| &e.auth) {
            Some(a @ McpAuth::Bearer { .. }) => a.clone(),
            _ => McpAuth::None,
        };
    }
    m
}

// ----- export --------------------------------------------------------------------------------

impl SqliteSessionStore {
    async fn all<T>(
        &self,
        sql: &str,
        map: fn(&sqlx::sqlite::SqliteRow) -> Result<T, StoreError>,
    ) -> Result<Vec<T>, StoreError> {
        let rows = sqlx::query(sql)
            .fetch_all(&self.read_pool)
            .await
            .map_err(backend)?;
        rows.iter().map(map).collect()
    }

    async fn pricing_entries(&self) -> Result<Vec<PricingEntry>, StoreError> {
        let rows = sqlx::query("SELECT * FROM model_pricing_overrides ORDER BY model_pattern")
            .fetch_all(&self.read_pool)
            .await
            .map_err(backend)?;
        Ok(rows
            .iter()
            .map(|r| PricingEntry {
                model_pattern: r.get("model_pattern"),
                input_per_m: r.get("input_per_m"),
                cached_input_per_m: r.get("cached_input_per_m"),
                cache_write_per_m: r.get("cache_write_per_m"),
                output_per_m: r.get("output_per_m"),
            })
            .collect())
    }

    async fn budget(&self) -> Result<BudgetSettings, StoreError> {
        crate::analytics::AnalyticsStore::budget_settings(self).await
    }
}

// ----- import planning -----------------------------------------------------------------------

/// `base`, or `base-2`, `base-3`, … whichever is not taken (case-insensitive).
/// A memory from a bundle as this database stores it: a pre-#257 private bot notebook
/// (`scope = "bot:<id>"`) moves to `bot_only`, and bot ids follow the presets the import renamed.
fn upgrade_memory(m: &mut MemoryRecord, preset_ids: &HashMap<String, String>) {
    if let Some(bot) = m.scope.strip_prefix("bot:")
        && m.scope_type == MemoryVisibility::Global
    {
        m.allowed_bot_ids = vec![bot.to_string()];
        m.scope_type = MemoryVisibility::BotOnly;
        m.scope = "global".into();
    }
    for id in &mut m.allowed_bot_ids {
        if let Some(to) = preset_ids.get(id) {
            *id = to.clone();
        }
    }
}

fn unique_name(base: &str, taken: &HashSet<String>) -> String {
    let mut n = 2;
    loop {
        let candidate = format!("{base}-{n}");
        if !taken.contains(&candidate.to_lowercase()) {
            return candidate;
        }
        n += 1;
    }
}

/// One planned write.
enum Op {
    InsertProvider(ProviderRecord),
    UpdateProvider(ProviderRecord),
    InsertMcp(McpServerRecord),
    UpdateMcp(McpServerRecord),
    InsertSkill(SkillRecord),
    UpdateSkill(SkillRecord),
    InsertPreset(PresetRecord),
    UpdatePreset(PresetRecord),
    InsertMemory(MemoryRecord),
    UpdateMemory(MemoryRecord),
    PutPricing(PricingEntry),
    Budget(BudgetSettings),
}

struct Plan {
    items: Vec<ImportItem>,
    ops: Vec<Op>,
}

impl Plan {
    fn push(&mut self, kind: ImportKind, name: &str, action: ImportAction, note: Option<String>) {
        self.items.push(ImportItem {
            kind,
            name: name.to_string(),
            action,
            note,
        });
    }
}

/// Where an incoming named record goes.
enum Target<'a, T> {
    New,
    Existing(&'a T),
    /// The id matches one row and the name another: cannot overwrite either cleanly.
    Ambiguous,
}

fn target<'a, T>(
    existing: &'a [T],
    id: &str,
    name: &str,
    id_of: fn(&T) -> &str,
    name_of: fn(&T) -> &str,
) -> Target<'a, T> {
    let by_id = existing.iter().find(|e| id_of(e) == id);
    let by_name = existing
        .iter()
        .find(|e| name_of(e).eq_ignore_ascii_case(name));
    match (by_id, by_name) {
        (None, None) => Target::New,
        (Some(a), Some(b)) if id_of(a) != id_of(b) => Target::Ambiguous,
        (Some(a), _) | (None, Some(a)) => Target::Existing(a),
    }
}

/// Shared conflict handling for providers, MCP servers and skills. Returns the final id the
/// bundle's id maps to (for remapping preset references), or `None` when nothing usable exists.
#[allow(clippy::too_many_arguments)]
fn plan_named<T: Clone>(
    plan: &mut Plan,
    kind: ImportKind,
    strategy: ConflictStrategy,
    existing: &[T],
    taken: &mut HashSet<String>,
    taken_ids: &mut HashSet<String>,
    mut rec: T,
    id_of: fn(&T) -> &str,
    name_of: fn(&T) -> &str,
    set_id_name: fn(&mut T, String, String),
    restore: impl Fn(T, Option<&T>) -> T,
    insert: fn(T) -> Op,
    update: fn(T) -> Op,
) -> Option<String> {
    let id = id_of(&rec).to_string();
    let name = name_of(&rec).to_string();
    match target(existing, &id, &name, id_of, name_of) {
        Target::New => {
            if taken_ids.contains(&id) || taken.contains(&name.to_lowercase()) {
                plan.push(
                    kind,
                    &name,
                    ImportAction::Skip,
                    Some("duplicate in bundle".into()),
                );
                return None;
            }
            taken.insert(name.to_lowercase());
            taken_ids.insert(id.clone());
            rec = restore(rec, None);
            plan.push(kind, &name, ImportAction::Create, None);
            plan.ops.push(insert(rec));
            Some(id)
        }
        Target::Existing(cur) => match strategy {
            ConflictStrategy::Skip => {
                plan.push(
                    kind,
                    &name,
                    ImportAction::Skip,
                    Some("already exists".into()),
                );
                Some(id_of(cur).to_string())
            }
            ConflictStrategy::Overwrite => {
                let cur_id = id_of(cur).to_string();
                set_id_name(&mut rec, cur_id.clone(), name.clone());
                rec = restore(rec, Some(cur));
                plan.push(kind, &name, ImportAction::Update, None);
                plan.ops.push(update(rec));
                Some(cur_id)
            }
            ConflictStrategy::Rename => Some(rename(
                plan,
                kind,
                taken,
                taken_ids,
                rec,
                &name,
                set_id_name,
                restore,
                insert,
            )),
        },
        Target::Ambiguous => match strategy {
            ConflictStrategy::Rename => Some(rename(
                plan,
                kind,
                taken,
                taken_ids,
                rec,
                &name,
                set_id_name,
                restore,
                insert,
            )),
            _ => {
                plan.push(
                    kind,
                    &name,
                    ImportAction::Skip,
                    Some("id and name match different existing items".into()),
                );
                existing
                    .iter()
                    .find(|e| id_of(e) == id)
                    .map(|e| id_of(e).to_string())
            }
        },
    }
}

#[allow(clippy::too_many_arguments)]
fn rename<T>(
    plan: &mut Plan,
    kind: ImportKind,
    taken: &mut HashSet<String>,
    taken_ids: &mut HashSet<String>,
    mut rec: T,
    name: &str,
    set_id_name: fn(&mut T, String, String),
    restore: impl Fn(T, Option<&T>) -> T,
    insert: fn(T) -> Op,
) -> String {
    let new_name = unique_name(name, taken);
    let new_id = uuid::Uuid::now_v7().to_string();
    taken.insert(new_name.to_lowercase());
    taken_ids.insert(new_id.clone());
    set_id_name(&mut rec, new_id.clone(), new_name.clone());
    rec = restore(rec, None);
    plan.push(
        kind,
        &new_name,
        ImportAction::Create,
        Some(format!("renamed from {name}")),
    );
    plan.ops.push(insert(rec));
    new_id
}

fn validate(bundle: &ConfigBundle) -> Result<(), StoreError> {
    let bad = |m: String| Err(StoreError::Conflict(format!("invalid bundle: {m}")));
    if bundle.format != BUNDLE_FORMAT {
        return bad(format!(
            "format is {:?}, expected {BUNDLE_FORMAT:?}",
            bundle.format
        ));
    }
    if bundle.schema_version == 0 || bundle.schema_version > SCHEMA_VERSION {
        return bad(format!(
            "schema_version {} is not supported (this server reads up to {SCHEMA_VERSION})",
            bundle.schema_version
        ));
    }
    let named = bundle
        .providers
        .iter()
        .map(|p| ("provider", &p.id, &p.name))
        .chain(
            bundle
                .mcp_servers
                .iter()
                .map(|m| ("MCP server", &m.id, &m.name)),
        )
        .chain(bundle.skills.iter().map(|s| ("skill", &s.id, &s.name)))
        .chain(bundle.presets.iter().map(|p| ("preset", &p.id, &p.name)));
    for (kind, id, name) in named {
        if id.trim().is_empty() || name.trim().is_empty() {
            return bad(format!("a {kind} has an empty id or name"));
        }
    }
    for m in bundle.memories.iter().flatten() {
        if m.id.trim().is_empty() {
            return bad("a memory has an empty id".into());
        }
    }
    for p in &bundle.pricing {
        if p.model_pattern.trim().is_empty() {
            return bad("a price has an empty model_pattern".into());
        }
    }
    Ok(())
}

impl SqliteSessionStore {
    async fn plan_import(
        &self,
        bundle: ConfigBundle,
        strategy: ConflictStrategy,
    ) -> Result<Plan, StoreError> {
        validate(&bundle)?;
        let providers = self
            .all("SELECT * FROM providers", provider_from_row)
            .await?;
        let mcps = self.all("SELECT * FROM mcp_servers", mcp_from_row).await?;
        let skills = self.all("SELECT * FROM skills", skill_from_row).await?;
        let presets = self.all("SELECT * FROM presets", preset_from_row).await?;
        let now = now_ms();
        let mut plan = Plan {
            items: Vec::new(),
            ops: Vec::new(),
        };

        let names = |v: Vec<&str>| v.into_iter().map(str::to_lowercase).collect::<HashSet<_>>();
        let ids = |v: Vec<&str>| v.into_iter().map(str::to_string).collect::<HashSet<_>>();

        // Providers.
        let mut provider_ids: HashMap<String, String> = HashMap::new();
        let mut taken = names(providers.iter().map(|p| p.name.as_str()).collect());
        let mut taken_ids = ids(providers.iter().map(|p| p.id.as_str()).collect());
        for mut p in bundle.providers {
            p.updated_at = now;
            let from = p.id.clone();
            if let Some(to) = plan_named(
                &mut plan,
                ImportKind::Provider,
                strategy,
                &providers,
                &mut taken,
                &mut taken_ids,
                p,
                |p| &p.id,
                |p| &p.name,
                |p, id, name| {
                    p.id = id;
                    p.name = name;
                },
                restore_provider,
                Op::InsertProvider,
                Op::UpdateProvider,
            ) {
                provider_ids.insert(from, to);
            }
        }

        // MCP servers.
        let mut mcp_ids: HashMap<String, String> = HashMap::new();
        let mut taken = names(mcps.iter().map(|m| m.name.as_str()).collect());
        let mut taken_ids = ids(mcps.iter().map(|m| m.id.as_str()).collect());
        for mut m in bundle.mcp_servers {
            m.updated_at = now;
            let from = m.id.clone();
            if let Some(to) = plan_named(
                &mut plan,
                ImportKind::McpServer,
                strategy,
                &mcps,
                &mut taken,
                &mut taken_ids,
                m,
                |m| &m.id,
                |m| &m.name,
                |m, id, name| {
                    m.id = id;
                    m.name = name;
                },
                restore_mcp,
                Op::InsertMcp,
                Op::UpdateMcp,
            ) {
                mcp_ids.insert(from, to);
            }
        }

        // Skills.
        let mut skill_ids: HashMap<String, String> = HashMap::new();
        let mut taken = names(skills.iter().map(|s| s.name.as_str()).collect());
        let mut taken_ids = ids(skills.iter().map(|s| s.id.as_str()).collect());
        for mut s in bundle.skills {
            s.updated_at = now;
            let from = s.id.clone();
            if let Some(to) = plan_named(
                &mut plan,
                ImportKind::Skill,
                strategy,
                &skills,
                &mut taken,
                &mut taken_ids,
                s,
                |s| &s.id,
                |s| &s.name,
                |s, id, name| {
                    s.id = id;
                    s.name = name;
                },
                |s, _| s,
                Op::InsertSkill,
                Op::UpdateSkill,
            ) {
                skill_ids.insert(from, to);
            }
        }

        // Presets, with references remapped to the ids the import ends up using.
        let existing_providers: HashSet<&str> = providers.iter().map(|p| p.id.as_str()).collect();
        let existing_mcps: HashSet<&str> = mcps.iter().map(|m| m.id.as_str()).collect();
        let mut taken = names(presets.iter().map(|p| p.name.as_str()).collect());
        let mut taken_ids = ids(presets.iter().map(|p| p.id.as_str()).collect());
        let mut preset_ids = HashMap::new();
        for mut p in bundle.presets {
            p.updated_at = now;
            let provider = provider_ids.get(&p.provider_id).cloned().or_else(|| {
                existing_providers
                    .contains(p.provider_id.as_str())
                    .then(|| p.provider_id.clone())
            });
            let Some(provider) = provider else {
                plan.push(
                    ImportKind::Preset,
                    &p.name,
                    ImportAction::Skip,
                    Some(format!("provider {} is missing", p.provider_id)),
                );
                continue;
            };
            p.provider_id = provider;
            p.mcp_server_ids = p
                .mcp_server_ids
                .iter()
                .filter_map(|id| {
                    mcp_ids
                        .get(id)
                        .cloned()
                        .or_else(|| existing_mcps.contains(id.as_str()).then(|| id.clone()))
                })
                .collect();
            // `file:<name>` skills live on disk and keep their ids.
            p.skill_ids = p
                .skill_ids
                .iter()
                .map(|id| skill_ids.get(id).cloned().unwrap_or_else(|| id.clone()))
                .collect();
            let from = p.id.clone();
            if let Some(to) = plan_named(
                &mut plan,
                ImportKind::Preset,
                strategy,
                &presets,
                &mut taken,
                &mut taken_ids,
                p,
                |p| &p.id,
                |p| &p.name,
                |p, id, name| {
                    p.id = id;
                    p.name = name;
                },
                |p, _| p,
                Op::InsertPreset,
                Op::UpdatePreset,
            ) {
                preset_ids.insert(from, to);
            }
        }

        // Memories (matched by id only).
        if let Some(memories) = bundle.memories {
            let existing: HashSet<String> = sqlx::query_scalar("SELECT id FROM memories")
                .fetch_all(&self.read_pool)
                .await
                .map_err(backend)?
                .into_iter()
                .collect();
            let mut seen = HashSet::new();
            let (mut created, mut updated, mut skipped) = (0usize, 0usize, 0usize);
            for mut m in memories {
                upgrade_memory(&mut m, &preset_ids);
                if !seen.insert(m.id.clone()) {
                    skipped += 1;
                    continue;
                }
                if !existing.contains(&m.id) {
                    created += 1;
                    plan.ops.push(Op::InsertMemory(m));
                    continue;
                }
                match strategy {
                    ConflictStrategy::Skip => skipped += 1,
                    ConflictStrategy::Overwrite => {
                        m.updated_at = now;
                        updated += 1;
                        plan.ops.push(Op::UpdateMemory(m));
                    }
                    ConflictStrategy::Rename => {
                        m.id = uuid::Uuid::now_v7().to_string();
                        created += 1;
                        plan.ops.push(Op::InsertMemory(m));
                    }
                }
            }
            for (n, action) in [
                (created, ImportAction::Create),
                (updated, ImportAction::Update),
                (skipped, ImportAction::Skip),
            ] {
                if n > 0 {
                    plan.items.push(ImportItem {
                        kind: ImportKind::Memory,
                        name: format!("{n} memories"),
                        action,
                        note: None,
                    });
                }
            }
        }

        // Custom prices (keyed by pattern; `rename` has no meaning and skips).
        let existing: HashSet<String> =
            sqlx::query_scalar("SELECT model_pattern FROM model_pricing_overrides")
                .fetch_all(&self.read_pool)
                .await
                .map_err(backend)?
                .into_iter()
                .collect();
        for p in bundle.pricing {
            let exists = existing.contains(&p.model_pattern);
            let action = match (exists, strategy) {
                (false, _) => ImportAction::Create,
                (true, ConflictStrategy::Overwrite) => ImportAction::Update,
                (true, _) => ImportAction::Skip,
            };
            plan.push(
                ImportKind::Pricing,
                &p.model_pattern,
                action,
                (action == ImportAction::Skip).then(|| "already priced".into()),
            );
            if action != ImportAction::Skip {
                plan.ops.push(Op::PutPricing(p));
            }
        }

        // Budget: written unless one is already set and the strategy keeps existing values.
        if let Some(b) = bundle.budget {
            let cur = self.budget().await?;
            let unset = cur == BudgetSettings::default();
            if cur == b {
                plan.push(
                    ImportKind::Budget,
                    "monthly budget",
                    ImportAction::Skip,
                    Some("unchanged".into()),
                );
            } else if unset || strategy == ConflictStrategy::Overwrite {
                plan.push(
                    ImportKind::Budget,
                    "monthly budget",
                    ImportAction::Update,
                    None,
                );
                plan.ops.push(Op::Budget(b));
            } else {
                plan.push(
                    ImportKind::Budget,
                    "monthly budget",
                    ImportAction::Skip,
                    Some("already set".into()),
                );
            }
        }

        Ok(plan)
    }

    async fn apply_import(&self, ops: Vec<Op>) -> Result<(), StoreError> {
        let mut tx = self.write_pool.begin().await.map_err(backend)?;
        let now = crate::analytics::rfc3339(now_ms());
        for op in ops {
            let c = &mut *tx;
            match op {
                Op::InsertProvider(r) => insert_provider(c, &r).await?,
                Op::UpdateProvider(r) => update_provider(c, &r).await?,
                Op::InsertMcp(r) => insert_mcp_server(c, &r).await?,
                Op::UpdateMcp(r) => update_mcp_server(c, &r).await?,
                Op::InsertSkill(r) => insert_skill(c, &r).await?,
                Op::UpdateSkill(r) => {
                    crate::found(update_skill(c, &r, None).await?, &r.id)?;
                }
                Op::InsertPreset(r) => insert_preset(c, &r).await?,
                Op::UpdatePreset(r) => update_preset(c, &r).await?,
                Op::InsertMemory(r) => insert_memory(c, &r).await?,
                Op::UpdateMemory(r) => update_memory(c, &r).await?,
                Op::PutPricing(p) => {
                    sqlx::query(
                        "INSERT OR REPLACE INTO model_pricing_overrides (model_pattern, input_per_m, \
                         cached_input_per_m, cache_write_per_m, output_per_m, updated_at) \
                         VALUES (?, ?, ?, ?, ?, ?)",
                    )
                    .bind(&p.model_pattern)
                    .bind(p.input_per_m)
                    .bind(p.cached_input_per_m)
                    .bind(p.cache_write_per_m)
                    .bind(p.output_per_m)
                    .bind(&now)
                    .execute(c)
                    .await
                    .map_err(classify)?;
                }
                Op::Budget(b) => {
                    sqlx::query(
                        "INSERT OR REPLACE INTO budget_settings \
                         (id, monthly_budget_usd, warning_threshold_pct, scoped_budgets_json) \
                         VALUES (1, ?, ?, ?)",
                    )
                    .bind(b.monthly_budget_usd)
                    .bind(i64::from(b.warning_threshold_pct))
                    .bind(b.scoped_budgets.as_ref().map(ToString::to_string))
                    .execute(c)
                    .await
                    .map_err(classify)?;
                }
            }
        }
        tx.commit().await.map_err(backend)
    }
}

#[async_trait]
impl ConfigBackupStore for SqliteSessionStore {
    async fn export_config(&self, opts: ExportOptions) -> Result<ConfigBundle, StoreError> {
        let mut providers = self
            .all("SELECT * FROM providers ORDER BY name", provider_from_row)
            .await?;
        let mut mcp_servers = self
            .all("SELECT * FROM mcp_servers ORDER BY name", mcp_from_row)
            .await?;
        if !opts.include_secrets {
            providers = providers.into_iter().map(redact_provider).collect();
            mcp_servers = mcp_servers.into_iter().map(redact_mcp).collect();
        }
        let memories = if opts.include_memories {
            Some(
                self.all(
                    "SELECT * FROM memories ORDER BY created_at",
                    memory_from_row,
                )
                .await?,
            )
        } else {
            None
        };
        let budget = self.budget().await?;
        Ok(ConfigBundle {
            format: BUNDLE_FORMAT.into(),
            schema_version: SCHEMA_VERSION,
            exported_at: now_ms(),
            includes_secrets: opts.include_secrets,
            providers,
            presets: self
                .all("SELECT * FROM presets ORDER BY name", preset_from_row)
                .await?,
            mcp_servers,
            skills: self
                .all("SELECT * FROM skills ORDER BY name", skill_from_row)
                .await?,
            memories,
            pricing: self.pricing_entries().await?,
            budget: (budget != BudgetSettings::default()).then_some(budget),
        })
    }

    async fn import_config(
        &self,
        bundle: ConfigBundle,
        strategy: ConflictStrategy,
        dry_run: bool,
    ) -> Result<ImportReport, StoreError> {
        let plan = self.plan_import(bundle, strategy).await?;
        let mut counts = ImportCounts::default();
        for it in &plan.items {
            // Memory rows are summarized: count the memories, not the summary lines.
            let n = match it.kind {
                ImportKind::Memory => it
                    .name
                    .split_whitespace()
                    .next()
                    .and_then(|n| n.parse().ok())
                    .unwrap_or(1),
                _ => 1,
            };
            match it.action {
                ImportAction::Create => counts.created += n,
                ImportAction::Update => counts.updated += n,
                ImportAction::Skip => counts.skipped += n,
            }
        }
        if !dry_run {
            self.apply_import(plan.ops).await?;
        }
        Ok(ImportReport {
            dry_run,
            strategy,
            counts,
            items: plan.items,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::analytics::AnalyticsStore;
    use oort_agent::{ConfigStore, MemoryStore, ProviderKind, SkillStore};

    async fn store() -> SqliteSessionStore {
        SqliteSessionStore::in_memory().await.unwrap()
    }

    fn provider(id: &str, name: &str, key: &str) -> ProviderRecord {
        ProviderRecord {
            id: id.into(),
            name: name.into(),
            kind: ProviderKind::OpenaiCompatible,
            vendor: Default::default(),
            base_url: None,
            api_key: Some(key.into()),
            default_model: "m".into(),
            extra_headers: BTreeMap::from([("X-Key".into(), "secret".into())]),
            default_server_tools: Default::default(),
            extra_body: None,
            is_enabled: true,
            auto_retry: Default::default(),
            defaults: Default::default(),
            created_at: 1,
            updated_at: 1,
        }
    }

    fn preset(id: &str, name: &str, provider_id: &str) -> PresetRecord {
        PresetRecord {
            workspace_roots: Vec::new(),
            id: id.into(),
            name: name.into(),
            description: String::new(),
            provider_id: provider_id.into(),
            model: String::new(),
            system_prompt: "sp".into(),
            mcp_server_ids: vec![],
            builtin_tools: false,
            approval_policy: Default::default(),
            skill_ids: vec![],
            builtin_groups: vec![],
            workspace_root: None,
            reasoning_effort: Default::default(),
            visuals: Default::default(),
            enabled_server_tools: None,
            sticker_packs: None,
            session_mode: Default::default(),
            bot: Default::default(),
            created_at: 1,
            updated_at: 1,
        }
    }

    #[tokio::test]
    async fn export_redacts_literals_and_keeps_env_refs() {
        let s = store().await;
        s.create_provider(&provider("p1", "Lit", "sk-literal"))
            .await
            .unwrap();
        s.create_provider(&provider("p2", "Env", "env:OPENAI_API_KEY"))
            .await
            .unwrap();
        let b = s.export_config(ExportOptions::default()).await.unwrap();
        assert_eq!(b.schema_version, SCHEMA_VERSION);
        assert!(b.memories.is_none());
        let lit = b.providers.iter().find(|p| p.id == "p1").unwrap();
        assert_eq!(lit.api_key.as_deref(), Some(REDACTED));
        assert_eq!(lit.extra_headers["X-Key"], REDACTED);
        let env = b.providers.iter().find(|p| p.id == "p2").unwrap();
        assert_eq!(env.api_key.as_deref(), Some("env:OPENAI_API_KEY"));

        let raw = s
            .export_config(ExportOptions {
                include_secrets: true,
                include_memories: true,
            })
            .await
            .unwrap();
        assert_eq!(
            raw.providers
                .iter()
                .find(|p| p.id == "p1")
                .unwrap()
                .api_key
                .as_deref(),
            Some("sk-literal")
        );
        assert_eq!(raw.memories, Some(vec![]));
    }

    #[tokio::test]
    async fn round_trip_into_empty_store_and_dry_run_writes_nothing() {
        let src = store().await;
        src.create_provider(&provider("p1", "Main", "env:KEY"))
            .await
            .unwrap();
        src.create_preset(&preset("s1", "Coder", "p1"))
            .await
            .unwrap();
        src.set_budget_settings(&BudgetSettings {
            monthly_budget_usd: Some(20.0),
            ..Default::default()
        })
        .await
        .unwrap();
        let bundle = src.export_config(ExportOptions::default()).await.unwrap();
        let json = serde_json::to_string(&bundle).unwrap();

        let dst = store().await;
        let bundle: ConfigBundle = serde_json::from_str(&json).unwrap();
        let preview = dst
            .import_config(bundle.clone(), ConflictStrategy::Skip, true)
            .await
            .unwrap();
        assert_eq!(preview.counts.created, 2);
        assert_eq!(preview.counts.updated, 1);
        assert!(dst.get_provider("p1").await.is_err());

        dst.import_config(bundle, ConflictStrategy::Skip, false)
            .await
            .unwrap();
        assert!(dst.get_provider("p1").await.is_ok());
        assert_eq!(dst.list_presets().await.unwrap()[0].provider_id, "p1");
        assert_eq!(
            dst.budget_settings().await.unwrap().monthly_budget_usd,
            Some(20.0)
        );
    }

    #[tokio::test]
    async fn conflicts_skip_overwrite_rename() {
        let s = store().await;
        s.create_provider(&provider("p1", "Main", "sk-keep"))
            .await
            .unwrap();
        let bundle = s.export_config(ExportOptions::default()).await.unwrap();
        let mut changed = bundle.clone();
        changed.providers.retain(|p| p.id == "p1");
        changed.providers[0].default_model = "new".into();
        changed.presets = vec![preset("s1", "Coder", "p1")];

        let r = s
            .import_config(changed.clone(), ConflictStrategy::Skip, false)
            .await
            .unwrap();
        assert_eq!(r.counts.skipped, 1);
        assert_eq!(s.get_provider("p1").await.unwrap().default_model, "m");

        s.import_config(changed.clone(), ConflictStrategy::Overwrite, false)
            .await
            .unwrap();
        let p = s.get_provider("p1").await.unwrap();
        assert_eq!(p.default_model, "new");
        // The redacted key kept the stored literal.
        assert_eq!(p.api_key.as_deref(), Some("sk-keep"));
        assert_eq!(p.extra_headers["X-Key"], "secret");

        let r = s
            .import_config(changed, ConflictStrategy::Rename, false)
            .await
            .unwrap();
        let providers = s.list_providers().await.unwrap();
        assert_eq!(
            providers
                .iter()
                .filter(|p| p.name.starts_with("Main"))
                .count(),
            2
        );
        let renamed = providers.iter().find(|p| p.name == "Main-2").unwrap();
        // A renamed provider has no secret to fall back on.
        assert_eq!(renamed.api_key, None);
        // The renamed preset points at the renamed provider.
        let presets = s.list_presets().await.unwrap();
        let coder2 = presets.iter().find(|p| p.name == "Coder-2").unwrap();
        assert_eq!(coder2.provider_id, renamed.id);
        assert!(
            r.items
                .iter()
                .any(|i| i.note.as_deref() == Some("renamed from Main"))
        );
    }

    #[tokio::test]
    async fn invalid_bundle_and_failed_import_change_nothing() {
        let s = store().await;
        let mut b = s.export_config(ExportOptions::default()).await.unwrap();
        b.schema_version = 99;
        assert!(
            s.import_config(b, ConflictStrategy::Skip, false)
                .await
                .is_err()
        );

        // A write that fails midway rolls back the writes before it.
        let ops = vec![
            Op::InsertProvider(provider("p1", "A", "k")),
            Op::InsertProvider(provider("p1", "B", "k")),
        ];
        assert!(s.apply_import(ops).await.is_err());
        assert!(s.get_provider("p1").await.is_err());

        // A preset whose provider is missing is skipped; the rest still imports.
        let mut b = s.export_config(ExportOptions::default()).await.unwrap();
        let skill = |id: &str, name: &str| SkillRecord {
            id: id.into(),
            name: name.into(),
            description: "d".into(),
            body: "b".into(),
            allowed_tools: vec![],
            tags: vec![],
            invocation: Default::default(),
            version: 1,
            author: Default::default(),
            session_id: None,
            created_at: 1,
            updated_at: 1,
        };
        b.skills = vec![skill("k1", "ok-skill")];
        b.memories = Some(vec![MemoryRecord::new("m1", "t", "c", 1)]);
        b.presets = vec![preset("s1", "Broken", "p-missing")];
        let r = s
            .import_config(b, ConflictStrategy::Skip, false)
            .await
            .unwrap();
        assert!(
            r.items
                .iter()
                .any(|i| i.kind == ImportKind::Preset && i.action == ImportAction::Skip)
        );
        assert_eq!(s.list_skills().await.unwrap().len(), 1);
        assert_eq!(s.get_memory("m1").await.unwrap().title, "t");
    }
}

//! What an import would do: validation, conflicts and renames, before anything is written.

use std::collections::{HashMap, HashSet};

use oort_agent::{
    McpServerRecord, MemoryRecord, MemoryVisibility, PresetRecord, ProviderRecord, SkillRecord,
    StoreError,
};

use super::secrets::{restore_mcp, restore_provider};
use super::{
    BUNDLE_FORMAT, ConfigBundle, ConflictStrategy, ImportAction, ImportItem, ImportKind,
    PricingEntry, SCHEMA_VERSION,
};
use crate::analytics::BudgetSettings;
use crate::config::{mcp_from_row, preset_from_row, provider_from_row};
use crate::skills::skill_from_row;
use crate::{SqliteSessionStore, backend, now_ms};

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

/// `base`, or `base-2`, `base-3`, … whichever is not taken (case-insensitive).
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
pub(super) enum Op {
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

pub(super) struct Plan {
    pub(super) items: Vec<ImportItem>,
    pub(super) ops: Vec<Op>,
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
    pub(super) async fn plan_import(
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
}

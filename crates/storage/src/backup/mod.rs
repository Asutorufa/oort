//! Configuration backup and restore (#72): a versioned JSON bundle of the workbench
//! configuration (providers, presets, MCP servers, database skills, memories, custom prices and
//! the monthly budget) and a transactional, previewable import.
//!
//! Literal secrets are replaced by [`REDACTED`] unless the export asks for them; `env:NAME`
//! references are always kept. MCP OAuth tokens are never exported.

use async_trait::async_trait;
use oort_agent::{
    McpServerRecord, MemoryRecord, PresetRecord, ProviderRecord, SkillRecord, StoreError,
};
use serde::{Deserialize, Serialize};
use sqlx::Row;

use crate::analytics::BudgetSettings;
use crate::config::{mcp_from_row, memory_from_row, preset_from_row, provider_from_row};
use crate::skills::skill_from_row;
use crate::{SqliteSessionStore, backend, now_ms};

mod apply;
mod plan;
mod secrets;
#[cfg(test)]
mod tests;

use secrets::{redact_mcp, redact_provider};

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

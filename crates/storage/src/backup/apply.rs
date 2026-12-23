//! Writes a planned import in one transaction.

use oort_agent::StoreError;

use super::plan::Op;
use crate::config::{
    insert_mcp_server, insert_memory, insert_preset, insert_provider, update_mcp_server,
    update_memory, update_preset, update_provider,
};
use crate::skills::{insert_skill, update_skill};
use crate::{SqliteSessionStore, backend, classify, now_ms};

impl SqliteSessionStore {
    pub(super) async fn apply_import(&self, ops: Vec<Op>) -> Result<(), StoreError> {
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

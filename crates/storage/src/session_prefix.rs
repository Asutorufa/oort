//! Rebuilding a session's frozen prefix on request ("Refresh tools & prompt").

use oort_agent::store::canonical_tools_json;
use oort_agent::{PrefixUpdate, StoreError};
use sqlx::types::Json;

use crate::{SqliteSessionStore, classify, found, now_ms};

impl SqliteSessionStore {
    /// One UPDATE that bumps `prefix_version`, the only write the prefix triggers let through.
    pub(crate) async fn write_prefix(
        &self,
        id: &str,
        update: &PrefixUpdate,
    ) -> Result<(), StoreError> {
        let done = sqlx::query(
            "UPDATE sessions SET system_prompt = ?, frozen_tools = ?, config_json = ?, \
             enabled_builtin_groups_json = ?, prefix_version = prefix_version + 1, \
             updated_at = ? WHERE id = ?",
        )
        .bind(&update.system_prompt)
        .bind(canonical_tools_json(&update.tools))
        .bind(Json(&update.config))
        .bind(Json(&update.builtin_groups))
        .bind(now_ms())
        .bind(id)
        .execute(&self.write_pool)
        .await
        .map_err(classify)?;
        found(done.rows_affected(), id)
    }
}

//! `plugins` and `plugin_hook_runs` (#43): what the user decided about each plugin, and what its
//! hooks did. The plugins themselves are directories (see `oort-plugins`).

use async_trait::async_trait;
use oort_agent::StoreError;
use serde::{Deserialize, Serialize};

use crate::automation::now;
use crate::{SqliteSessionStore, classify, found};

/// Hook runs kept per plugin.
const KEPT_HOOK_RUNS: i64 = 500;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, sqlx::FromRow)]
pub struct PluginRecord {
    pub id: String,
    /// `git`, `link` or `local`.
    pub source: String,
    /// The repository, or the linked directory.
    pub source_url: Option<String>,
    pub enabled: bool,
    /// Digest of the commands the user agreed to run.
    pub approved_digest: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, sqlx::FromRow)]
pub struct PluginHookRun {
    pub id: i64,
    pub plugin_id: String,
    pub event: String,
    /// `oneshot` or `persistent`.
    pub mode: String,
    pub tool: Option<String>,
    pub session_id: Option<String>,
    pub call_id: Option<String>,
    /// `allow`, `block`, `modify`, `append` or `error`.
    pub action: String,
    pub detail: Option<String>,
    pub duration_ms: i64,
    pub created_at: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NewHookRun {
    pub plugin_id: String,
    pub event: String,
    pub mode: String,
    pub tool: Option<String>,
    pub session_id: Option<String>,
    pub call_id: Option<String>,
    pub action: String,
    pub detail: Option<String>,
    pub duration_ms: i64,
}

#[async_trait]
pub trait PluginStore: Send + Sync {
    async fn list_plugin_records(&self) -> Result<Vec<PluginRecord>, StoreError>;
    /// Adds the plugin (disabled) unless it is known; an explicit source replaces the stored one.
    async fn register_plugin(
        &self,
        id: &str,
        source: Option<(&str, Option<&str>)>,
    ) -> Result<PluginRecord, StoreError>;
    /// `approved_digest`: the commands the user agreed to with this decision.
    async fn set_plugin_enabled(
        &self,
        id: &str,
        enabled: bool,
        approved_digest: Option<&str>,
    ) -> Result<PluginRecord, StoreError>;
    async fn delete_plugin_record(&self, id: &str) -> Result<(), StoreError>;
    async fn record_hook_run(&self, run: &NewHookRun) -> Result<(), StoreError>;
    async fn list_hook_runs(
        &self,
        plugin_id: &str,
        limit: i64,
    ) -> Result<Vec<PluginHookRun>, StoreError>;
    /// A session's hook runs, oldest first.
    async fn session_hook_runs(&self, session_id: &str) -> Result<Vec<PluginHookRun>, StoreError>;
}

#[async_trait]
impl PluginStore for SqliteSessionStore {
    async fn list_plugin_records(&self) -> Result<Vec<PluginRecord>, StoreError> {
        sqlx::query_as("SELECT * FROM plugins ORDER BY id")
            .fetch_all(&self.read_pool)
            .await
            .map_err(classify)
    }

    async fn register_plugin(
        &self,
        id: &str,
        source: Option<(&str, Option<&str>)>,
    ) -> Result<PluginRecord, StoreError> {
        let ts = now();
        let (kind, url) = source.unwrap_or(("local", None));
        sqlx::query_as(
            "INSERT INTO plugins (id, source, source_url, created_at, updated_at) \
             VALUES (?1, ?2, ?3, ?4, ?4) ON CONFLICT (id) DO UPDATE SET \
             source = CASE WHEN ?5 THEN excluded.source ELSE source END, \
             source_url = CASE WHEN ?5 THEN excluded.source_url ELSE source_url END \
             RETURNING *",
        )
        .bind(id)
        .bind(kind)
        .bind(url)
        .bind(&ts)
        .bind(source.is_some())
        .fetch_one(&self.write_pool)
        .await
        .map_err(classify)
    }

    async fn set_plugin_enabled(
        &self,
        id: &str,
        enabled: bool,
        approved_digest: Option<&str>,
    ) -> Result<PluginRecord, StoreError> {
        sqlx::query_as(
            "UPDATE plugins SET enabled = ?, approved_digest = COALESCE(?, approved_digest), \
             updated_at = ? WHERE id = ? RETURNING *",
        )
        .bind(enabled)
        .bind(approved_digest)
        .bind(now())
        .bind(id)
        .fetch_optional(&self.write_pool)
        .await
        .map_err(classify)?
        .ok_or_else(|| StoreError::NotFound(id.to_string()))
    }

    async fn delete_plugin_record(&self, id: &str) -> Result<(), StoreError> {
        let mut tx = self.write_pool.begin().await.map_err(classify)?;
        sqlx::query("DELETE FROM plugin_hook_runs WHERE plugin_id = ?")
            .bind(id)
            .execute(&mut *tx)
            .await
            .map_err(classify)?;
        let done = sqlx::query("DELETE FROM plugins WHERE id = ?")
            .bind(id)
            .execute(&mut *tx)
            .await
            .map_err(classify)?;
        tx.commit().await.map_err(classify)?;
        found(done.rows_affected(), id)
    }

    async fn record_hook_run(&self, r: &NewHookRun) -> Result<(), StoreError> {
        // Private chats leave no trace (#278).
        if r.session_id
            .as_deref()
            .is_some_and(oort_agent::is_private_session)
        {
            return Ok(());
        }
        let mut tx = self.write_pool.begin().await.map_err(classify)?;
        sqlx::query(
            "INSERT INTO plugin_hook_runs (plugin_id, event, mode, tool, session_id, call_id, \
             action, detail, duration_ms, created_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(&r.plugin_id)
        .bind(&r.event)
        .bind(&r.mode)
        .bind(&r.tool)
        .bind(&r.session_id)
        .bind(&r.call_id)
        .bind(&r.action)
        .bind(&r.detail)
        .bind(r.duration_ms)
        .bind(now())
        .execute(&mut *tx)
        .await
        .map_err(classify)?;
        sqlx::query(
            "DELETE FROM plugin_hook_runs WHERE plugin_id = ?1 AND id <= \
             (SELECT id FROM plugin_hook_runs WHERE plugin_id = ?1 \
              ORDER BY id DESC LIMIT 1 OFFSET ?2)",
        )
        .bind(&r.plugin_id)
        .bind(KEPT_HOOK_RUNS)
        .execute(&mut *tx)
        .await
        .map_err(classify)?;
        tx.commit().await.map_err(classify)
    }

    async fn list_hook_runs(
        &self,
        plugin_id: &str,
        limit: i64,
    ) -> Result<Vec<PluginHookRun>, StoreError> {
        sqlx::query_as(
            "SELECT * FROM plugin_hook_runs WHERE plugin_id = ? ORDER BY id DESC LIMIT ?",
        )
        .bind(plugin_id)
        .bind(limit)
        .fetch_all(&self.read_pool)
        .await
        .map_err(classify)
    }

    async fn session_hook_runs(&self, session_id: &str) -> Result<Vec<PluginHookRun>, StoreError> {
        sqlx::query_as("SELECT * FROM plugin_hook_runs WHERE session_id = ? ORDER BY id")
            .bind(session_id)
            .fetch_all(&self.read_pool)
            .await
            .map_err(classify)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn plugins_start_disabled_and_keep_their_decision() {
        let s = SqliteSessionStore::in_memory().await.unwrap();
        let p = s.register_plugin("kit", None).await.unwrap();
        assert!(!p.enabled);
        s.set_plugin_enabled("kit", true, Some("d1")).await.unwrap();
        // A rescan changes nothing; a reinstall replaces the source only.
        let p = s.register_plugin("kit", None).await.unwrap();
        assert!(p.enabled && p.source == "local");
        let p = s
            .register_plugin("kit", Some(("git", Some("https://example.com/kit"))))
            .await
            .unwrap();
        assert_eq!(p.approved_digest.as_deref(), Some("d1"));
        assert_eq!(p.source, "git");

        for i in 0..KEPT_HOOK_RUNS + 5 {
            s.record_hook_run(&NewHookRun {
                plugin_id: "kit".into(),
                event: "after_tool_call".into(),
                mode: "oneshot".into(),
                session_id: (i == 0).then(|| "first".into()),
                action: "allow".into(),
                ..Default::default()
            })
            .await
            .unwrap();
        }
        let all = s.list_hook_runs("kit", 10_000).await.unwrap();
        assert_eq!(all.len() as i64, KEPT_HOOK_RUNS);
        assert!(s.session_hook_runs("first").await.unwrap().is_empty());

        s.delete_plugin_record("kit").await.unwrap();
        assert!(s.list_hook_runs("kit", 10).await.unwrap().is_empty());
        assert!(matches!(
            s.delete_plugin_record("kit").await,
            Err(StoreError::NotFound(_))
        ));
    }
}

//! `session_automation`: the latest autonomous run of each session, and whether it was read.

use std::collections::BTreeMap;

use async_trait::async_trait;
use oort_agent::StoreError;
use serde::{Deserialize, Serialize};

use super::now;
use crate::{SqliteSessionStore, classify};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, sqlx::FromRow)]
pub struct SessionAutomation {
    #[serde(skip)]
    pub session_id: String,
    /// `schedule` or `trigger`.
    pub source: String,
    pub source_id: String,
    pub source_name: String,
    /// A schedule's local time (`08:30 JST`), or a trigger's plugin.
    pub label: String,
    /// The `schedule_runs` or `trigger_deliveries` row.
    pub run_id: String,
    pub entity_key: Option<String>,
    pub tool_policy: String,
    pub max_turns: i64,
    pub turns: i64,
    pub cost_usd: Option<f64>,
    /// `running`, `ok`, `error` or `cancelled`.
    pub status: String,
    pub error_message: Option<String>,
    #[serde(serialize_with = "raw_json", skip_deserializing)]
    pub write_back: Option<String>,
    pub unread: bool,
    pub started_at: String,
    pub finished_at: Option<String>,
}

/// Stored JSON text as the JSON it holds.
pub(super) fn raw_json<S: serde::Serializer>(v: &Option<String>, s: S) -> Result<S::Ok, S::Error> {
    v.as_deref()
        .and_then(|v| serde_json::from_str::<serde_json::Value>(v).ok())
        .serialize(s)
}

/// What is known when a run starts.
#[derive(Debug, Clone, PartialEq)]
pub struct AutomationStart {
    pub session_id: String,
    pub source: &'static str,
    pub source_id: String,
    pub source_name: String,
    pub label: String,
    pub run_id: String,
    pub entity_key: Option<String>,
    pub tool_policy: String,
    pub max_turns: i64,
}

#[async_trait]
pub trait SessionAutomationStore: Send + Sync {
    /// Replaces what an earlier run left.
    async fn begin_session_automation(&self, run: &AutomationStart) -> Result<(), StoreError>;
    /// Marks the session unread unless the run was cancelled.
    async fn finish_session_automation(
        &self,
        session_id: &str,
        status: &str,
        turns: i64,
        cost_usd: Option<f64>,
        error: Option<&str>,
    ) -> Result<(), StoreError>;
    async fn set_session_write_back(&self, session_id: &str, json: &str) -> Result<(), StoreError>;
    async fn mark_session_read(&self, session_id: &str) -> Result<(), StoreError>;
    async fn session_automation(
        &self,
        session_id: &str,
    ) -> Result<Option<SessionAutomation>, StoreError>;
    async fn all_session_automation(
        &self,
    ) -> Result<BTreeMap<String, SessionAutomation>, StoreError>;
    /// Runs an earlier process left `running` become `cancelled`.
    async fn cancel_stale_session_automation(&self) -> Result<u64, StoreError>;
}

#[async_trait]
impl SessionAutomationStore for SqliteSessionStore {
    async fn begin_session_automation(&self, r: &AutomationStart) -> Result<(), StoreError> {
        sqlx::query(
            "INSERT OR REPLACE INTO session_automation (session_id, source, source_id, \
             source_name, label, run_id, entity_key, tool_policy, max_turns, status, started_at) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, 'running', ?)",
        )
        .bind(&r.session_id)
        .bind(r.source)
        .bind(&r.source_id)
        .bind(&r.source_name)
        .bind(&r.label)
        .bind(&r.run_id)
        .bind(&r.entity_key)
        .bind(&r.tool_policy)
        .bind(r.max_turns)
        .bind(now())
        .execute(&self.write_pool)
        .await
        .map_err(classify)?;
        Ok(())
    }

    async fn finish_session_automation(
        &self,
        session_id: &str,
        status: &str,
        turns: i64,
        cost_usd: Option<f64>,
        error: Option<&str>,
    ) -> Result<(), StoreError> {
        // The session may have been deleted during the run: nothing to update then.
        sqlx::query(
            "UPDATE session_automation SET status = ?1, turns = ?2, cost_usd = ?3, \
             error_message = ?4, finished_at = ?5, unread = (?1 <> 'cancelled') \
             WHERE session_id = ?6",
        )
        .bind(status)
        .bind(turns)
        .bind(cost_usd)
        .bind(error)
        .bind(now())
        .bind(session_id)
        .execute(&self.write_pool)
        .await
        .map_err(classify)?;
        Ok(())
    }

    async fn set_session_write_back(&self, session_id: &str, json: &str) -> Result<(), StoreError> {
        sqlx::query("UPDATE session_automation SET write_back = ? WHERE session_id = ?")
            .bind(json)
            .bind(session_id)
            .execute(&self.write_pool)
            .await
            .map_err(classify)?;
        Ok(())
    }

    async fn mark_session_read(&self, session_id: &str) -> Result<(), StoreError> {
        sqlx::query("UPDATE session_automation SET unread = 0 WHERE session_id = ?")
            .bind(session_id)
            .execute(&self.write_pool)
            .await
            .map_err(classify)?;
        Ok(())
    }

    async fn session_automation(
        &self,
        session_id: &str,
    ) -> Result<Option<SessionAutomation>, StoreError> {
        sqlx::query_as("SELECT * FROM session_automation WHERE session_id = ?")
            .bind(session_id)
            .fetch_optional(&self.read_pool)
            .await
            .map_err(classify)
    }

    async fn all_session_automation(
        &self,
    ) -> Result<BTreeMap<String, SessionAutomation>, StoreError> {
        let rows: Vec<SessionAutomation> = sqlx::query_as("SELECT * FROM session_automation")
            .fetch_all(&self.read_pool)
            .await
            .map_err(classify)?;
        Ok(rows
            .into_iter()
            .map(|r| (r.session_id.clone(), r))
            .collect())
    }

    async fn cancel_stale_session_automation(&self) -> Result<u64, StoreError> {
        let done = sqlx::query(
            "UPDATE session_automation SET status = 'cancelled', finished_at = ?, \
             error_message = 'the server stopped during this run' WHERE status = 'running'",
        )
        .bind(now())
        .execute(&self.write_pool)
        .await
        .map_err(classify)?;
        Ok(done.rows_affected())
    }
}

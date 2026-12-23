//! `triggers`, `trigger_deliveries` and `trigger_entity_sessions` (#205).

use async_trait::async_trait;
use oort_agent::StoreError;
use serde::{Deserialize, Serialize};

use super::now;
use crate::{SqliteSessionStore, classify, found};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, sqlx::FromRow)]
pub struct Trigger {
    /// Also the last part of `POST /api/webhooks/<id>`.
    pub id: String,
    pub name: String,
    pub enabled: bool,
    /// `generic` or `plugin`.
    pub source: String,
    pub plugin_id: Option<String>,
    /// The `[[triggers]]` entry of the plugin.
    pub plugin_trigger_id: Option<String>,
    /// `webhook` or `poll`.
    pub kind: String,
    /// `bearer`, `hmac-sha256` or `plugin` (its command verifies the request).
    pub auth_kind: String,
    pub auth_header: Option<String>,
    pub auth_prefix: Option<String>,
    /// `env:NAME`, or the secret itself.
    pub secret_ref: Option<String>,
    pub filter_expr: Option<String>,
    pub entity_key_expr: Option<String>,
    pub dedup_key_expr: Option<String>,
    pub prompt_template: String,
    /// Passed to a polling plugin (e.g. a JQL query).
    pub query: Option<String>,
    pub interval_secs: Option<i64>,
    /// What the polling plugin returned last time.
    #[serde(skip_serializing)]
    pub cursor: Option<String>,
    pub project_id: Option<String>,
    /// `fixed` (the trigger's or the event's project) or `auto` (a classifier picks one, or
    /// none, before the session is created; #218).
    pub project_routing: String,
    /// The projects `auto` may choose from. `None` or empty: every project.
    #[sqlx(json(nullable))]
    pub routing_project_ids: Option<Vec<String>>,
    /// Hints for the classifier.
    pub routing_instructions: Option<String>,
    /// `worktree` or `new_session`.
    pub session_mode: String,
    pub reuse_session_for_entity: bool,
    pub preset_id: Option<String>,
    /// An external agent instead of Oort's own loop.
    pub driver: Option<String>,
    /// The model of Oort's own loop; `None`: the preset's or the project's.
    pub provider_id: Option<String>,
    /// `None`: the provider's default model.
    pub model: Option<String>,
    pub tool_policy: String,
    pub max_turns: i64,
    pub max_budget_usd: Option<f64>,
    pub max_concurrent: i64,
    pub cooldown_secs: i64,
    /// Off: an event is stored in its session, and no model is called (#280).
    pub auto_run: bool,
    pub last_polled_at: Option<String>,
    pub last_error: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

/// Everything about a trigger its owner decides (validated by the caller).
#[derive(Debug, Clone, PartialEq)]
pub struct TriggerInput {
    pub name: String,
    pub enabled: bool,
    pub source: String,
    pub plugin_id: Option<String>,
    pub plugin_trigger_id: Option<String>,
    pub kind: String,
    pub auth_kind: String,
    pub auth_header: Option<String>,
    pub auth_prefix: Option<String>,
    pub secret_ref: Option<String>,
    pub filter_expr: Option<String>,
    pub entity_key_expr: Option<String>,
    pub dedup_key_expr: Option<String>,
    pub prompt_template: String,
    pub query: Option<String>,
    pub interval_secs: Option<i64>,
    pub project_id: Option<String>,
    /// `fixed` or `auto`.
    pub project_routing: String,
    pub routing_project_ids: Option<Vec<String>>,
    pub routing_instructions: Option<String>,
    pub session_mode: String,
    pub reuse_session_for_entity: bool,
    pub preset_id: Option<String>,
    pub driver: Option<String>,
    /// The model of Oort's own loop; `None`: the preset's or the project's.
    pub provider_id: Option<String>,
    /// `None`: the provider's default model.
    pub model: Option<String>,
    pub tool_policy: String,
    pub max_turns: i64,
    pub max_budget_usd: Option<f64>,
    pub max_concurrent: i64,
    pub cooldown_secs: i64,
    /// Off: an event is stored in its session, and no model is called (#280).
    pub auto_run: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, sqlx::FromRow)]
pub struct TriggerDelivery {
    pub id: String,
    pub trigger_id: String,
    pub dedup_key: Option<String>,
    pub entity_key: Option<String>,
    /// `queued`, `dispatched`, `deduplicated`, `ignored`, `throttled` or `error`.
    pub status: String,
    pub session_id: Option<String>,
    pub summary: Option<String>,
    pub error_message: Option<String>,
    /// How the session's run ended: `ok`, `error` or `cancelled`; `created` when the event was
    /// only stored (`auto_run` off).
    pub run_status: Option<String>,
    /// JSON `{target, detail, ok}`.
    #[serde(serialize_with = "super::sessions::raw_json", skip_deserializing)]
    pub write_back: Option<String>,
    /// The project an `auto` trigger chose (`None` with a reason: unassigned).
    pub routed_project_id: Option<String>,
    /// Why the classifier chose it, or why it fell back.
    pub routing_reason: Option<String>,
    pub received_at: String,
    pub finished_at: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct NewDelivery {
    pub trigger_id: String,
    pub dedup_key: Option<String>,
    pub entity_key: Option<String>,
    pub summary: Option<String>,
}

#[async_trait]
pub trait TriggerStore: Send + Sync {
    async fn list_triggers(&self) -> Result<Vec<Trigger>, StoreError>;
    async fn get_trigger(&self, id: &str) -> Result<Trigger, StoreError>;
    /// Fails with `Conflict` when the id is taken.
    async fn create_trigger(&self, id: &str, input: &TriggerInput) -> Result<Trigger, StoreError>;
    async fn update_trigger(&self, id: &str, input: &TriggerInput) -> Result<Trigger, StoreError>;
    async fn delete_trigger(&self, id: &str) -> Result<(), StoreError>;
    /// Records a poll: the new cursor (`None` keeps the old one) and its error, if any.
    async fn record_trigger_poll(
        &self,
        id: &str,
        cursor: Option<&str>,
        error: Option<&str>,
    ) -> Result<(), StoreError>;
    /// Claims the delivery's dedup key: the result is `queued`, or `deduplicated` when another
    /// delivery holds the key.
    async fn claim_delivery(&self, d: &NewDelivery) -> Result<TriggerDelivery, StoreError>;
    async fn set_delivery_status(
        &self,
        id: &str,
        status: &str,
        session_id: Option<&str>,
        error: Option<&str>,
    ) -> Result<(), StoreError>;
    async fn finish_delivery(
        &self,
        id: &str,
        run_status: &str,
        error: Option<&str>,
    ) -> Result<(), StoreError>;
    async fn set_delivery_write_back(&self, id: &str, json: &str) -> Result<(), StoreError>;
    /// Records where an `auto` trigger routed the delivery, and why.
    async fn set_delivery_routing(
        &self,
        id: &str,
        project_id: Option<&str>,
        reason: &str,
    ) -> Result<(), StoreError>;
    async fn list_deliveries(
        &self,
        trigger_id: &str,
        limit: i64,
    ) -> Result<Vec<TriggerDelivery>, StoreError>;
    /// When the entity (or, without one, the trigger) last got a session to work.
    async fn last_dispatch(
        &self,
        trigger_id: &str,
        entity_key: Option<&str>,
    ) -> Result<Option<String>, StoreError>;
    async fn entity_session(
        &self,
        trigger_id: &str,
        entity_key: &str,
    ) -> Result<Option<String>, StoreError>;
    async fn set_entity_session(
        &self,
        trigger_id: &str,
        entity_key: &str,
        session_id: &str,
    ) -> Result<(), StoreError>;
    /// Deliveries an earlier process never finished: `queued` ones fail (a retry may try again)
    /// and running ones are `cancelled`.
    async fn cancel_stale_deliveries(&self) -> Result<u64, StoreError>;
}

/// `routing_project_ids` as stored: a JSON array, or NULL for every project.
fn routing_ids(t: &TriggerInput) -> Option<String> {
    t.routing_project_ids
        .as_ref()
        .filter(|ids| !ids.is_empty())
        .map(|ids| serde_json::Value::from(ids.clone()).to_string())
}

#[async_trait]
impl TriggerStore for SqliteSessionStore {
    async fn list_triggers(&self) -> Result<Vec<Trigger>, StoreError> {
        sqlx::query_as("SELECT * FROM triggers ORDER BY created_at, id")
            .fetch_all(&self.read_pool)
            .await
            .map_err(classify)
    }

    async fn get_trigger(&self, id: &str) -> Result<Trigger, StoreError> {
        sqlx::query_as("SELECT * FROM triggers WHERE id = ?")
            .bind(id)
            .fetch_optional(&self.read_pool)
            .await
            .map_err(classify)?
            .ok_or_else(|| StoreError::NotFound(id.to_string()))
    }

    async fn create_trigger(&self, id: &str, t: &TriggerInput) -> Result<Trigger, StoreError> {
        let ts = now();
        sqlx::query_as(
            "INSERT INTO triggers (name, enabled, source, plugin_id, plugin_trigger_id, kind, \
             auth_kind, auth_header, auth_prefix, secret_ref, filter_expr, entity_key_expr, \
             dedup_key_expr, prompt_template, query, interval_secs, project_id, project_routing, \
             routing_project_ids, routing_instructions, session_mode, \
             reuse_session_for_entity, preset_id, driver, provider_id, model, tool_policy, \
             max_turns, max_budget_usd, max_concurrent, cooldown_secs, auto_run, updated_at, \
             created_at, id) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, \
             ?, ?, ?, ?, ?, ?, ?, ?, ?) RETURNING *",
        )
        .bind(&t.name)
        .bind(t.enabled)
        .bind(&t.source)
        .bind(&t.plugin_id)
        .bind(&t.plugin_trigger_id)
        .bind(&t.kind)
        .bind(&t.auth_kind)
        .bind(&t.auth_header)
        .bind(&t.auth_prefix)
        .bind(&t.secret_ref)
        .bind(&t.filter_expr)
        .bind(&t.entity_key_expr)
        .bind(&t.dedup_key_expr)
        .bind(&t.prompt_template)
        .bind(&t.query)
        .bind(t.interval_secs)
        .bind(&t.project_id)
        .bind(&t.project_routing)
        .bind(routing_ids(t))
        .bind(&t.routing_instructions)
        .bind(&t.session_mode)
        .bind(t.reuse_session_for_entity)
        .bind(&t.preset_id)
        .bind(&t.driver)
        .bind(&t.provider_id)
        .bind(&t.model)
        .bind(&t.tool_policy)
        .bind(t.max_turns)
        .bind(t.max_budget_usd)
        .bind(t.max_concurrent)
        .bind(t.cooldown_secs)
        .bind(t.auto_run)
        .bind(&ts)
        .bind(&ts)
        .bind(id)
        .fetch_one(&self.write_pool)
        .await
        .map_err(classify)
    }

    async fn update_trigger(&self, id: &str, t: &TriggerInput) -> Result<Trigger, StoreError> {
        // Another query makes the old cursor meaningless.
        sqlx::query_as(
            "UPDATE triggers SET name = ?, enabled = ?, source = ?, plugin_id = ?, \
             plugin_trigger_id = ?, kind = ?, auth_kind = ?, auth_header = ?, auth_prefix = ?, \
             secret_ref = ?, filter_expr = ?, entity_key_expr = ?, dedup_key_expr = ?, \
             prompt_template = ?, cursor = CASE WHEN query IS ? THEN cursor END, query = ?, \
             interval_secs = ?, project_id = ?, project_routing = ?, routing_project_ids = ?, \
             routing_instructions = ?, session_mode = ?, reuse_session_for_entity = ?, \
             preset_id = ?, driver = ?, provider_id = ?, model = ?, tool_policy = ?, \
             max_turns = ?, max_budget_usd = ?, max_concurrent = ?, cooldown_secs = ?, auto_run = ?, \
             updated_at = ? WHERE id = ? RETURNING *",
        )
        .bind(&t.name)
        .bind(t.enabled)
        .bind(&t.source)
        .bind(&t.plugin_id)
        .bind(&t.plugin_trigger_id)
        .bind(&t.kind)
        .bind(&t.auth_kind)
        .bind(&t.auth_header)
        .bind(&t.auth_prefix)
        .bind(&t.secret_ref)
        .bind(&t.filter_expr)
        .bind(&t.entity_key_expr)
        .bind(&t.dedup_key_expr)
        .bind(&t.prompt_template)
        .bind(&t.query)
        .bind(&t.query)
        .bind(t.interval_secs)
        .bind(&t.project_id)
        .bind(&t.project_routing)
        .bind(routing_ids(t))
        .bind(&t.routing_instructions)
        .bind(&t.session_mode)
        .bind(t.reuse_session_for_entity)
        .bind(&t.preset_id)
        .bind(&t.driver)
        .bind(&t.provider_id)
        .bind(&t.model)
        .bind(&t.tool_policy)
        .bind(t.max_turns)
        .bind(t.max_budget_usd)
        .bind(t.max_concurrent)
        .bind(t.cooldown_secs)
        .bind(t.auto_run)
        .bind(now())
        .bind(id)
        .fetch_optional(&self.write_pool)
        .await
        .map_err(classify)?
        .ok_or_else(|| StoreError::NotFound(id.to_string()))
    }

    async fn delete_trigger(&self, id: &str) -> Result<(), StoreError> {
        let done = sqlx::query("DELETE FROM triggers WHERE id = ?")
            .bind(id)
            .execute(&self.write_pool)
            .await
            .map_err(classify)?;
        found(done.rows_affected(), id)
    }

    async fn record_trigger_poll(
        &self,
        id: &str,
        cursor: Option<&str>,
        error: Option<&str>,
    ) -> Result<(), StoreError> {
        let done = sqlx::query(
            "UPDATE triggers SET cursor = COALESCE(?, cursor), last_error = ?, \
             last_polled_at = ? WHERE id = ?",
        )
        .bind(cursor)
        .bind(error)
        .bind(now())
        .bind(id)
        .execute(&self.write_pool)
        .await
        .map_err(classify)?;
        found(done.rows_affected(), id)
    }

    async fn claim_delivery(&self, d: &NewDelivery) -> Result<TriggerDelivery, StoreError> {
        // The unique index decides who holds the key, so that simultaneous deliveries cannot
        // both be acted on.
        for status in ["queued", "deduplicated"] {
            let row = sqlx::query_as(
                "INSERT INTO trigger_deliveries (id, trigger_id, dedup_key, entity_key, status, \
                 summary, received_at) VALUES (?, ?, ?, ?, ?, ?, ?) \
                 ON CONFLICT DO NOTHING RETURNING *",
            )
            .bind(uuid::Uuid::now_v7().to_string())
            .bind(&d.trigger_id)
            .bind(&d.dedup_key)
            .bind(&d.entity_key)
            .bind(status)
            .bind(&d.summary)
            .bind(now())
            .fetch_optional(&self.write_pool)
            .await
            .map_err(classify)?;
            if let Some(row) = row {
                return Ok(row);
            }
        }
        Err(StoreError::Conflict("delivery was not recorded".into()))
    }

    async fn set_delivery_status(
        &self,
        id: &str,
        status: &str,
        session_id: Option<&str>,
        error: Option<&str>,
    ) -> Result<(), StoreError> {
        let done = sqlx::query(
            "UPDATE trigger_deliveries SET status = ?1, session_id = COALESCE(?2, session_id), \
             error_message = ?3, \
             finished_at = CASE WHEN ?1 IN ('queued', 'dispatched') THEN finished_at ELSE ?4 END \
             WHERE id = ?5",
        )
        .bind(status)
        .bind(session_id)
        .bind(error)
        .bind(now())
        .bind(id)
        .execute(&self.write_pool)
        .await
        .map_err(classify)?;
        found(done.rows_affected(), id)
    }

    async fn finish_delivery(
        &self,
        id: &str,
        run_status: &str,
        error: Option<&str>,
    ) -> Result<(), StoreError> {
        // The trigger, and its deliveries with it, may have been deleted during the run.
        sqlx::query(
            "UPDATE trigger_deliveries SET run_status = ?, error_message = ?, finished_at = ? \
             WHERE id = ?",
        )
        .bind(run_status)
        .bind(error)
        .bind(now())
        .bind(id)
        .execute(&self.write_pool)
        .await
        .map_err(classify)?;
        Ok(())
    }

    async fn set_delivery_write_back(&self, id: &str, json: &str) -> Result<(), StoreError> {
        sqlx::query("UPDATE trigger_deliveries SET write_back = ? WHERE id = ?")
            .bind(json)
            .bind(id)
            .execute(&self.write_pool)
            .await
            .map_err(classify)?;
        Ok(())
    }

    async fn set_delivery_routing(
        &self,
        id: &str,
        project_id: Option<&str>,
        reason: &str,
    ) -> Result<(), StoreError> {
        sqlx::query(
            "UPDATE trigger_deliveries SET routed_project_id = ?, routing_reason = ? WHERE id = ?",
        )
        .bind(project_id)
        .bind(reason)
        .bind(id)
        .execute(&self.write_pool)
        .await
        .map_err(classify)?;
        Ok(())
    }

    async fn list_deliveries(
        &self,
        trigger_id: &str,
        limit: i64,
    ) -> Result<Vec<TriggerDelivery>, StoreError> {
        sqlx::query_as(
            "SELECT * FROM trigger_deliveries WHERE trigger_id = ? \
             ORDER BY received_at DESC, id DESC LIMIT ?",
        )
        .bind(trigger_id)
        .bind(limit)
        .fetch_all(&self.read_pool)
        .await
        .map_err(classify)
    }

    async fn last_dispatch(
        &self,
        trigger_id: &str,
        entity_key: Option<&str>,
    ) -> Result<Option<String>, StoreError> {
        sqlx::query_scalar(
            "SELECT MAX(received_at) FROM trigger_deliveries WHERE trigger_id = ?1 \
             AND status = 'dispatched' AND (?2 IS NULL OR entity_key = ?2)",
        )
        .bind(trigger_id)
        .bind(entity_key)
        .fetch_one(&self.read_pool)
        .await
        .map_err(classify)
    }

    async fn entity_session(
        &self,
        trigger_id: &str,
        entity_key: &str,
    ) -> Result<Option<String>, StoreError> {
        sqlx::query_scalar(
            "SELECT session_id FROM trigger_entity_sessions WHERE trigger_id = ? AND entity_key = ?",
        )
        .bind(trigger_id)
        .bind(entity_key)
        .fetch_optional(&self.read_pool)
        .await
        .map_err(classify)
    }

    async fn set_entity_session(
        &self,
        trigger_id: &str,
        entity_key: &str,
        session_id: &str,
    ) -> Result<(), StoreError> {
        sqlx::query(
            "INSERT OR REPLACE INTO trigger_entity_sessions \
             (trigger_id, entity_key, session_id, updated_at) VALUES (?, ?, ?, ?)",
        )
        .bind(trigger_id)
        .bind(entity_key)
        .bind(session_id)
        .bind(now())
        .execute(&self.write_pool)
        .await
        .map_err(classify)?;
        Ok(())
    }

    async fn cancel_stale_deliveries(&self) -> Result<u64, StoreError> {
        let done = sqlx::query(
            "UPDATE trigger_deliveries SET \
             run_status = CASE WHEN status = 'dispatched' THEN 'cancelled' END, \
             status = CASE WHEN status = 'queued' THEN 'error' ELSE status END, \
             error_message = 'the server stopped during this run', finished_at = ? \
             WHERE status = 'queued' OR (status = 'dispatched' AND run_status IS NULL)",
        )
        .bind(now())
        .execute(&self.write_pool)
        .await
        .map_err(classify)?;
        Ok(done.rows_affected())
    }
}

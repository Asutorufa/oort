//! `schedules` and `schedule_runs` (#53).

use async_trait::async_trait;
use oort_agent::StoreError;
use serde::{Deserialize, Serialize};

use super::now;
use crate::{SqliteSessionStore, classify, found};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, sqlx::FromRow)]
pub struct Schedule {
    pub id: String,
    pub name: String,
    pub enabled: bool,
    pub cron_expr: String,
    pub timezone: String,
    pub prompt: String,
    pub preset_id: Option<String>,
    pub provider_id: Option<String>,
    pub model: Option<String>,
    /// An external agent (`acp_agents` id) instead of the preset, provider and model.
    pub driver: Option<String>,
    pub project_id: Option<String>,
    /// Without a project: a folder of its own.
    pub workspace_root: Option<String>,
    /// `new_session` or `reuse_session`.
    pub session_mode: String,
    pub target_session_id: Option<String>,
    /// `none`, `read_only` or `approval_rules`.
    pub tool_policy: String,
    pub max_turns: i64,
    pub max_budget_usd: Option<f64>,
    /// `always`, `only_on_change` or `silent`: when a finished run notifies.
    pub notify_policy: String,
    pub last_run_at: Option<String>,
    pub next_run_at: Option<String>,
    /// `ok`, `error`, `skipped` or `cancelled`.
    pub last_status: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

/// Everything about a schedule its owner decides (validated by the caller).
#[derive(Debug, Clone, PartialEq)]
pub struct ScheduleInput {
    pub name: String,
    pub enabled: bool,
    pub cron_expr: String,
    pub timezone: String,
    pub prompt: String,
    pub preset_id: Option<String>,
    pub provider_id: Option<String>,
    pub model: Option<String>,
    /// An external agent (`acp_agents` id) instead of the preset, provider and model.
    pub driver: Option<String>,
    pub project_id: Option<String>,
    /// Without a project: a folder of its own.
    pub workspace_root: Option<String>,
    pub session_mode: String,
    pub target_session_id: Option<String>,
    pub tool_policy: String,
    pub max_turns: i64,
    pub max_budget_usd: Option<f64>,
    pub next_run_at: Option<String>,
    /// `always`, `only_on_change` or `silent`.
    pub notify_policy: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, sqlx::FromRow)]
pub struct ScheduleRun {
    pub id: String,
    pub schedule_id: String,
    pub session_id: Option<String>,
    /// `running`, `ok`, `error`, `cancelled` or `skipped`.
    pub status: String,
    pub started_at: String,
    pub finished_at: Option<String>,
    pub cost_usd: Option<f64>,
    pub error_message: Option<String>,
}

#[async_trait]
pub trait ScheduleStore: Send + Sync {
    async fn list_schedules(&self) -> Result<Vec<Schedule>, StoreError>;
    async fn get_schedule(&self, id: &str) -> Result<Schedule, StoreError>;
    async fn create_schedule(&self, input: &ScheduleInput) -> Result<Schedule, StoreError>;
    async fn update_schedule(
        &self,
        id: &str,
        input: &ScheduleInput,
    ) -> Result<Schedule, StoreError>;
    async fn delete_schedule(&self, id: &str) -> Result<(), StoreError>;
    async fn set_schedule_next_run(&self, id: &str, next: Option<&str>) -> Result<(), StoreError>;
    /// The session a `reuse_session` schedule goes on in.
    async fn set_schedule_target(&self, id: &str, session_id: &str) -> Result<(), StoreError>;
    /// Records a `running` row, or one that was `skipped` right away.
    async fn begin_schedule_run(
        &self,
        schedule_id: &str,
        skipped: Option<&str>,
    ) -> Result<ScheduleRun, StoreError>;
    async fn set_schedule_run_session(&self, run: &str, session: &str) -> Result<(), StoreError>;
    async fn finish_schedule_run(
        &self,
        run_id: &str,
        status: &str,
        cost_usd: Option<f64>,
        error: Option<&str>,
    ) -> Result<(), StoreError>;
    async fn list_schedule_runs(
        &self,
        schedule_id: &str,
        since: &str,
        limit: i64,
    ) -> Result<Vec<ScheduleRun>, StoreError>;
    /// Runs an earlier process left `running` become `cancelled`.
    async fn cancel_stale_schedule_runs(&self) -> Result<u64, StoreError>;
}

#[async_trait]
impl ScheduleStore for SqliteSessionStore {
    async fn list_schedules(&self) -> Result<Vec<Schedule>, StoreError> {
        sqlx::query_as("SELECT * FROM schedules ORDER BY created_at, id")
            .fetch_all(&self.read_pool)
            .await
            .map_err(classify)
    }

    async fn get_schedule(&self, id: &str) -> Result<Schedule, StoreError> {
        sqlx::query_as("SELECT * FROM schedules WHERE id = ?")
            .bind(id)
            .fetch_optional(&self.read_pool)
            .await
            .map_err(classify)?
            .ok_or_else(|| StoreError::NotFound(id.to_string()))
    }

    async fn create_schedule(&self, s: &ScheduleInput) -> Result<Schedule, StoreError> {
        let ts = now();
        sqlx::query_as(
            "INSERT INTO schedules (id, name, enabled, cron_expr, timezone, prompt, preset_id, \
             provider_id, model, driver, project_id, workspace_root, session_mode, \
             target_session_id, tool_policy, max_turns, max_budget_usd, next_run_at, created_at, \
             updated_at, notify_policy) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?) RETURNING *",
        )
        .bind(uuid::Uuid::now_v7().to_string())
        .bind(&s.name)
        .bind(s.enabled)
        .bind(&s.cron_expr)
        .bind(&s.timezone)
        .bind(&s.prompt)
        .bind(&s.preset_id)
        .bind(&s.provider_id)
        .bind(&s.model)
        .bind(&s.driver)
        .bind(&s.project_id)
        .bind(&s.workspace_root)
        .bind(&s.session_mode)
        .bind(&s.target_session_id)
        .bind(&s.tool_policy)
        .bind(s.max_turns)
        .bind(s.max_budget_usd)
        .bind(&s.next_run_at)
        .bind(&ts)
        .bind(&ts)
        .bind(&s.notify_policy)
        .fetch_one(&self.write_pool)
        .await
        .map_err(classify)
    }

    async fn update_schedule(&self, id: &str, s: &ScheduleInput) -> Result<Schedule, StoreError> {
        sqlx::query_as(
            "UPDATE schedules SET name = ?, enabled = ?, cron_expr = ?, timezone = ?, prompt = ?, \
             preset_id = ?, provider_id = ?, model = ?, driver = ?, project_id = ?, workspace_root = ?, \
             session_mode = ?, target_session_id = ?, tool_policy = ?, max_turns = ?, max_budget_usd = ?, \
             next_run_at = ?, updated_at = ?, notify_policy = ? WHERE id = ? RETURNING *",
        )
        .bind(&s.name)
        .bind(s.enabled)
        .bind(&s.cron_expr)
        .bind(&s.timezone)
        .bind(&s.prompt)
        .bind(&s.preset_id)
        .bind(&s.provider_id)
        .bind(&s.model)
        .bind(&s.driver)
        .bind(&s.project_id)
        .bind(&s.workspace_root)
        .bind(&s.session_mode)
        .bind(&s.target_session_id)
        .bind(&s.tool_policy)
        .bind(s.max_turns)
        .bind(s.max_budget_usd)
        .bind(&s.next_run_at)
        .bind(now())
        .bind(&s.notify_policy)
        .bind(id)
        .fetch_optional(&self.write_pool)
        .await
        .map_err(classify)?
        .ok_or_else(|| StoreError::NotFound(id.to_string()))
    }

    async fn delete_schedule(&self, id: &str) -> Result<(), StoreError> {
        let done = sqlx::query("DELETE FROM schedules WHERE id = ?")
            .bind(id)
            .execute(&self.write_pool)
            .await
            .map_err(classify)?;
        found(done.rows_affected(), id)
    }

    async fn set_schedule_next_run(&self, id: &str, next: Option<&str>) -> Result<(), StoreError> {
        let done = sqlx::query("UPDATE schedules SET next_run_at = ? WHERE id = ?")
            .bind(next)
            .bind(id)
            .execute(&self.write_pool)
            .await
            .map_err(classify)?;
        found(done.rows_affected(), id)
    }

    async fn set_schedule_target(&self, id: &str, session_id: &str) -> Result<(), StoreError> {
        let done = sqlx::query("UPDATE schedules SET target_session_id = ? WHERE id = ?")
            .bind(session_id)
            .bind(id)
            .execute(&self.write_pool)
            .await
            .map_err(classify)?;
        found(done.rows_affected(), id)
    }

    async fn begin_schedule_run(
        &self,
        schedule_id: &str,
        skipped: Option<&str>,
    ) -> Result<ScheduleRun, StoreError> {
        let ts = now();
        let mut tx = self.write_pool.begin().await.map_err(classify)?;
        let run = sqlx::query_as(
            "INSERT INTO schedule_runs (id, schedule_id, status, started_at, finished_at, \
             error_message) VALUES (?, ?, ?, ?, ?, ?) RETURNING *",
        )
        .bind(uuid::Uuid::now_v7().to_string())
        .bind(schedule_id)
        .bind(if skipped.is_some() {
            "skipped"
        } else {
            "running"
        })
        .bind(&ts)
        .bind(skipped.map(|_| &ts))
        .bind(skipped)
        .fetch_one(&mut *tx)
        .await
        .map_err(classify)?;
        match skipped {
            Some(_) => sqlx::query("UPDATE schedules SET last_status = 'skipped' WHERE id = ?")
                .bind(schedule_id),
            None => sqlx::query("UPDATE schedules SET last_run_at = ? WHERE id = ?")
                .bind(&ts)
                .bind(schedule_id),
        }
        .execute(&mut *tx)
        .await
        .map_err(classify)?;
        tx.commit().await.map_err(classify)?;
        Ok(run)
    }

    async fn set_schedule_run_session(&self, run: &str, session: &str) -> Result<(), StoreError> {
        let done = sqlx::query("UPDATE schedule_runs SET session_id = ? WHERE id = ?")
            .bind(session)
            .bind(run)
            .execute(&self.write_pool)
            .await
            .map_err(classify)?;
        found(done.rows_affected(), run)
    }

    async fn finish_schedule_run(
        &self,
        run_id: &str,
        status: &str,
        cost_usd: Option<f64>,
        error: Option<&str>,
    ) -> Result<(), StoreError> {
        let mut tx = self.write_pool.begin().await.map_err(classify)?;
        let done = sqlx::query(
            "UPDATE schedule_runs SET status = ?, finished_at = ?, cost_usd = ?, \
             error_message = ? WHERE id = ? AND status = 'running'",
        )
        .bind(status)
        .bind(now())
        .bind(cost_usd)
        .bind(error)
        .bind(run_id)
        .execute(&mut *tx)
        .await
        .map_err(classify)?;
        found(done.rows_affected(), run_id)?;
        sqlx::query(
            "UPDATE schedules SET last_status = ? \
             WHERE id = (SELECT schedule_id FROM schedule_runs WHERE id = ?)",
        )
        .bind(status)
        .bind(run_id)
        .execute(&mut *tx)
        .await
        .map_err(classify)?;
        tx.commit().await.map_err(classify)
    }

    async fn list_schedule_runs(
        &self,
        schedule_id: &str,
        since: &str,
        limit: i64,
    ) -> Result<Vec<ScheduleRun>, StoreError> {
        sqlx::query_as(
            "SELECT * FROM schedule_runs WHERE schedule_id = ? AND started_at >= ? \
             ORDER BY started_at DESC, id DESC LIMIT ?",
        )
        .bind(schedule_id)
        .bind(since)
        .bind(limit)
        .fetch_all(&self.read_pool)
        .await
        .map_err(classify)
    }

    async fn cancel_stale_schedule_runs(&self) -> Result<u64, StoreError> {
        let done = sqlx::query(
            "UPDATE schedule_runs SET status = 'cancelled', finished_at = ?, \
             error_message = 'the server stopped during this run' WHERE status = 'running'",
        )
        .bind(now())
        .execute(&self.write_pool)
        .await
        .map_err(classify)?;
        Ok(done.rows_affected())
    }
}

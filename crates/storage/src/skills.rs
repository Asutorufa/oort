//! Database skills, their version history (#265) and settings.

use async_trait::async_trait;
use oort_agent::{SkillInvocation, SkillRecord, SkillSettings, SkillStore, StoreError};
use sqlx::Row;
use sqlx::sqlite::SqliteRow;

use crate::config::enum_str;
use crate::{SqliteSessionStore, backend, classify, found, from_json, to_json};

pub(crate) async fn insert_skill<'e, E>(e: E, k: &SkillRecord) -> Result<(), StoreError>
where
    E: sqlx::Executor<'e, Database = sqlx::Sqlite>,
{
    sqlx::query(
        "INSERT INTO skills (id, name, description, body, allowed_tools_json, tags_json, \
         user_invocable, argument_hint, execution_mode, subagent_profile, author, session_id, \
         created_at, updated_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&k.id)
    .bind(&k.name)
    .bind(&k.description)
    .bind(&k.body)
    .bind(to_json(&k.allowed_tools))
    .bind(to_json(&k.tags))
    .bind(k.invocation.user_invocable)
    .bind(&k.invocation.argument_hint)
    .bind(enum_str(&k.invocation.execution_mode))
    .bind(&k.invocation.subagent_profile)
    .bind(enum_str(&k.author))
    .bind(&k.session_id)
    .bind(k.created_at)
    .bind(k.updated_at)
    .execute(e)
    .await
    .map_err(classify)?;
    Ok(())
}

/// Writes `k` over the skill with its id, if that is at `base_version` (any version without one).
/// The `skills_keep_version` trigger keeps what it replaces. Returns the rows written.
pub(crate) async fn update_skill<'e, E>(
    e: E,
    k: &SkillRecord,
    base_version: Option<i64>,
) -> Result<u64, StoreError>
where
    E: sqlx::Executor<'e, Database = sqlx::Sqlite>,
{
    let done = sqlx::query(
        "UPDATE skills SET name = ?, description = ?, body = ?, allowed_tools_json = ?, \
         tags_json = ?, user_invocable = ?, argument_hint = ?, execution_mode = ?, \
         subagent_profile = ?, author = ?, session_id = ?, updated_at = ? \
         WHERE id = ? AND version = COALESCE(?, version)",
    )
    .bind(&k.name)
    .bind(&k.description)
    .bind(&k.body)
    .bind(to_json(&k.allowed_tools))
    .bind(to_json(&k.tags))
    .bind(k.invocation.user_invocable)
    .bind(&k.invocation.argument_hint)
    .bind(enum_str(&k.invocation.execution_mode))
    .bind(&k.invocation.subagent_profile)
    .bind(enum_str(&k.author))
    .bind(&k.session_id)
    .bind(k.updated_at)
    .bind(&k.id)
    .bind(base_version)
    .execute(e)
    .await
    .map_err(classify)?;
    Ok(done.rows_affected())
}

pub(crate) fn skill_from_row(r: &SqliteRow) -> Result<SkillRecord, StoreError> {
    Ok(SkillRecord {
        id: r.get("id"),
        name: r.get("name"),
        description: r.get("description"),
        body: r.get("body"),
        allowed_tools: from_json(r.get("allowed_tools_json"), "allowed_tools_json")?,
        tags: from_json(r.get("tags_json"), "tags_json")?,
        invocation: SkillInvocation {
            user_invocable: r.get("user_invocable"),
            argument_hint: r.get("argument_hint"),
            execution_mode: from_json(
                format!("\"{}\"", r.get::<String, _>("execution_mode")),
                "execution_mode",
            )?,
            subagent_profile: r.get("subagent_profile"),
        },
        version: r.get("version"),
        author: from_json(format!("\"{}\"", r.get::<String, _>("author")), "author")?,
        session_id: r.get("session_id"),
        created_at: r.get("created_at"),
        updated_at: r.get("updated_at"),
    })
}

#[async_trait]
impl SkillStore for SqliteSessionStore {
    async fn list_skills(&self) -> Result<Vec<SkillRecord>, StoreError> {
        self.fetch_all("SELECT * FROM skills ORDER BY name", skill_from_row)
            .await
    }

    async fn get_skill(&self, id: &str) -> Result<SkillRecord, StoreError> {
        self.fetch_one("SELECT * FROM skills WHERE id = ?", id, skill_from_row)
            .await
    }

    async fn create_skill(&self, k: &SkillRecord) -> Result<(), StoreError> {
        insert_skill(&self.write_pool, k).await
    }

    async fn update_skill(&self, k: &SkillRecord) -> Result<(), StoreError> {
        found(update_skill(&self.write_pool, k, None).await?, &k.id)
    }

    async fn update_skill_at(&self, k: &SkillRecord, base_version: i64) -> Result<(), StoreError> {
        if update_skill(&self.write_pool, k, Some(base_version)).await? > 0 {
            return Ok(());
        }
        // Gone, or at another version.
        let now = self.get_skill(&k.id).await?.version;
        Err(StoreError::Conflict(format!(
            "skill `{}` is at version {now} now, not {base_version}",
            k.name
        )))
    }

    async fn delete_skill(&self, id: &str) -> Result<(), StoreError> {
        self.delete_row("skills", id).await
    }

    async fn list_skill_versions(&self, id: &str) -> Result<Vec<SkillRecord>, StoreError> {
        let rows = sqlx::query(
            "SELECT *, skill_id AS id FROM skill_versions WHERE skill_id = ? ORDER BY version DESC",
        )
        .bind(id)
        .fetch_all(&self.read_pool)
        .await
        .map_err(backend)?;
        rows.iter().map(skill_from_row).collect()
    }

    async fn get_skill_settings(&self) -> Result<SkillSettings, StoreError> {
        let suggest_updates =
            sqlx::query_scalar("SELECT suggest_updates FROM skill_settings WHERE id = 1")
                .fetch_optional(&self.read_pool)
                .await
                .map_err(backend)?;
        Ok(suggest_updates
            .map(|suggest_updates| SkillSettings { suggest_updates })
            .unwrap_or_default())
    }

    async fn save_skill_settings(&self, s: &SkillSettings) -> Result<(), StoreError> {
        sqlx::query(
            "INSERT INTO skill_settings (id, suggest_updates) VALUES (1, ?) \
             ON CONFLICT (id) DO UPDATE SET suggest_updates = excluded.suggest_updates",
        )
        .bind(s.suggest_updates)
        .execute(&self.write_pool)
        .await
        .map_err(classify)?;
        Ok(())
    }
}

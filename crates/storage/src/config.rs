//! [`ConfigStore`] on the same database as the sessions.

use async_trait::async_trait;
use oort_agent::{
    ApprovalPolicyKind, AutoRetry, BotProfile, ConfigStore, McpServerRecord, McpTransportKind,
    MemoryAuthor, MemoryCategory, MemoryHit, MemoryQuery, MemoryRecord, MemoryScope, MemoryStore,
    MemoryVisibility, OAuthTokenRecord, OAuthTokenStore, PresetRecord, ProviderDefaults,
    ProviderKind, ProviderRecord, ReasoningEffort, SessionMode, SkillInvocation, SkillRecord,
    SkillStore, StoreError, Visuals,
};
use sqlx::sqlite::SqliteRow;
use sqlx::{QueryBuilder, Row, Sqlite};

use crate::{SqliteSessionStore, backend, classify, found, from_json, from_json_opt, to_json};

pub(crate) fn provider_from_row(r: &SqliteRow) -> Result<ProviderRecord, StoreError> {
    let vendor_str: String = r.get("vendor");
    let vendor = oort_agent::Vendor::parse(&vendor_str).unwrap_or(oort_agent::Vendor::Custom);
    Ok(ProviderRecord {
        id: r.get("id"),
        name: r.get("name"),
        kind: ProviderKind::parse(r.get("kind"))?,
        vendor,
        base_url: r.get("base_url"),
        api_key: r.get("api_key"),
        default_model: r.get("default_model"),
        extra_headers: from_json(r.get("extra_headers_json"), "extra_headers_json")?,
        default_server_tools: from_json(
            r.get("default_server_tools_json"),
            "default_server_tools_json",
        )?,
        extra_body: from_json_opt(r.get("extra_body_json"), "extra_body_json")?,
        is_enabled: r.get("is_enabled"),
        auto_retry: AutoRetry {
            enabled: r.get("auto_retry"),
            max_attempts: r.get::<i64, _>("auto_retry_max").clamp(1, 10) as u32,
        },
        defaults: ProviderDefaults {
            reasoning_effort: ReasoningEffort::parse(r.get("default_reasoning_effort"))?,
            temperature: r
                .get::<Option<f64>, _>("default_temperature")
                .map(|t| t as f32),
            max_output_tokens: r
                .get::<Option<i64>, _>("default_max_output_tokens")
                .map(|v| v.max(0) as u32),
            context_window: r
                .get::<Option<i64>, _>("default_context_window")
                .map(|v| v.max(0) as u64),
            timeout_secs: r.get::<i64, _>("timeout_secs").clamp(1, 3600) as u32,
            ..tuning_from_json(r.get("defaults_tuning_json"))
        },
        created_at: r.get("created_at"),
        updated_at: r.get("updated_at"),
    })
}

pub(crate) fn mcp_from_row(r: &SqliteRow) -> Result<McpServerRecord, StoreError> {
    Ok(McpServerRecord {
        id: r.get("id"),
        name: r.get("name"),
        transport: McpTransportKind::parse(r.get("transport"))?,
        url: r.get("url"),
        command: r.get("command"),
        args: from_json(r.get("args_json"), "args_json")?,
        env: from_json(r.get("env_json"), "env_json")?,
        headers: from_json(r.get("headers_json"), "headers_json")?,
        auth: from_json(r.get("auth_json"), "auth_json")?,
        is_enabled: r.get("is_enabled"),
        created_at: r.get("created_at"),
        updated_at: r.get("updated_at"),
    })
}

pub(crate) fn preset_from_row(r: &SqliteRow) -> Result<PresetRecord, StoreError> {
    Ok(PresetRecord {
        id: r.get("id"),
        name: r.get("name"),
        description: r.get("description"),
        provider_id: r.get("provider_id"),
        model: r.get("model"),
        system_prompt: r.get("system_prompt"),
        mcp_server_ids: from_json(r.get("mcp_server_ids_json"), "mcp_server_ids_json")?,
        builtin_tools: r.get("builtin_tools"),
        approval_policy: ApprovalPolicyKind::parse(r.get("approval_policy"))?,
        skill_ids: from_json(r.get("skill_ids_json"), "skill_ids_json")?,
        builtin_groups: from_json(r.get("builtin_groups_json"), "builtin_groups_json")?,
        workspace_root: r.get("workspace_root"),
        workspace_roots: from_json_opt(r.get("workspace_roots_json"), "workspace_roots_json")?
            .unwrap_or_default(),
        reasoning_effort: ReasoningEffort::parse(r.get("reasoning_effort"))?,
        visuals: Visuals::parse(r.get("visuals"))?,
        enabled_server_tools: from_json_opt(
            r.get("enabled_server_tools_json"),
            "enabled_server_tools_json",
        )?,
        sticker_packs: from_json_opt(r.get("sticker_packs_json"), "sticker_packs_json")?,
        session_mode: SessionMode::parse(r.get("session_mode"))?,
        bot: BotProfile {
            is_bot: r.get("is_bot"),
            display_name: r.get("display_name"),
            avatar_kind: r.get("avatar_kind"),
            avatar_ref: r.get("avatar_ref"),
            bio: r.get("bio"),
            memory_scope: MemoryScope::parse(r.get("memory_scope"))?,
            allowed_mcp_servers: from_json_opt(
                r.get("allowed_mcp_servers_json"),
                "allowed_mcp_servers_json",
            )?,
            allowed_tools: from_json_opt(r.get("allowed_tools_json"), "allowed_tools_json")?,
            sort_order: r.get("sort_order"),
            pending_review: from_json_opt(r.get("pending_review_json"), "pending_review_json")?,
        },
        created_at: r.get("created_at"),
        updated_at: r.get("updated_at"),
    })
}

// ----- row writers (generic over pool or transaction) ---------------------------------

/// The provider defaults kept in `defaults_tuning_json` (`None` when none is set).
#[derive(serde::Serialize, serde::Deserialize, Default)]
struct Tuning {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    top_p: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    prompt_cache_ttl: Option<oort_agent::PromptCacheTtl>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    service_tier: Option<oort_agent::ServiceTierChoice>,
}

fn tuning_json(d: &ProviderDefaults) -> Option<String> {
    let t = Tuning {
        top_p: d.top_p,
        prompt_cache_ttl: d.prompt_cache_ttl,
        service_tier: d.service_tier,
    };
    (t.top_p.is_some() || t.prompt_cache_ttl.is_some() || t.service_tier.is_some())
        .then(|| to_json(&t))
}

/// Unknown or unreadable values read as unset: a newer server's choice never breaks a load.
fn tuning_from_json(raw: Option<String>) -> ProviderDefaults {
    let t: Tuning = raw
        .and_then(|j| serde_json::from_str(&j).ok())
        .unwrap_or_default();
    ProviderDefaults {
        top_p: t.top_p,
        prompt_cache_ttl: t.prompt_cache_ttl,
        service_tier: t.service_tier,
        ..ProviderDefaults::default()
    }
}

pub(crate) async fn insert_provider<'e, E>(e: E, p: &ProviderRecord) -> Result<(), StoreError>
where
    E: sqlx::Executor<'e, Database = sqlx::Sqlite>,
{
    sqlx::query(
        "INSERT INTO providers (id, name, kind, vendor, base_url, api_key, default_model, \
         extra_headers_json, default_server_tools_json, extra_body_json, is_enabled, \
         auto_retry, auto_retry_max, default_reasoning_effort, default_temperature, \
         default_max_output_tokens, default_context_window, timeout_secs, \
         created_at, updated_at, defaults_tuning_json) \
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&p.id)
    .bind(&p.name)
    .bind(p.kind.as_str())
    .bind(p.vendor.as_str())
    .bind(&p.base_url)
    .bind(&p.api_key)
    .bind(&p.default_model)
    .bind(to_json(&p.extra_headers))
    .bind(to_json(&p.default_server_tools))
    .bind(p.extra_body.as_ref().map(to_json))
    .bind(p.is_enabled)
    .bind(p.auto_retry.enabled)
    .bind(p.auto_retry.max_attempts as i64)
    .bind(p.defaults.reasoning_effort.as_str())
    .bind(p.defaults.temperature.map(f64::from))
    .bind(p.defaults.max_output_tokens.map(i64::from))
    .bind(p.defaults.context_window.map(|v| v as i64))
    .bind(i64::from(p.defaults.timeout_secs))
    .bind(p.created_at)
    .bind(p.updated_at)
    .bind(tuning_json(&p.defaults))
    .execute(e)
    .await
    .map_err(classify)?;
    Ok(())
}

pub(crate) async fn update_provider<'e, E>(e: E, p: &ProviderRecord) -> Result<(), StoreError>
where
    E: sqlx::Executor<'e, Database = sqlx::Sqlite>,
{
    let done = sqlx::query(
        "UPDATE providers SET name = ?, kind = ?, vendor = ?, base_url = ?, api_key = ?, \
         default_model = ?, extra_headers_json = ?, default_server_tools_json = ?, \
         extra_body_json = ?, is_enabled = ?, auto_retry = ?, auto_retry_max = ?, \
         default_reasoning_effort = ?, default_temperature = ?, default_max_output_tokens = ?, \
         default_context_window = ?, timeout_secs = ?, updated_at = ?, \
         defaults_tuning_json = ? WHERE id = ?",
    )
    .bind(&p.name)
    .bind(p.kind.as_str())
    .bind(p.vendor.as_str())
    .bind(&p.base_url)
    .bind(&p.api_key)
    .bind(&p.default_model)
    .bind(to_json(&p.extra_headers))
    .bind(to_json(&p.default_server_tools))
    .bind(p.extra_body.as_ref().map(to_json))
    .bind(p.is_enabled)
    .bind(p.auto_retry.enabled)
    .bind(p.auto_retry.max_attempts as i64)
    .bind(p.defaults.reasoning_effort.as_str())
    .bind(p.defaults.temperature.map(f64::from))
    .bind(p.defaults.max_output_tokens.map(i64::from))
    .bind(p.defaults.context_window.map(|v| v as i64))
    .bind(i64::from(p.defaults.timeout_secs))
    .bind(p.updated_at)
    .bind(tuning_json(&p.defaults))
    .bind(&p.id)
    .execute(e)
    .await
    .map_err(classify)?;
    found(done.rows_affected(), &p.id)
}

pub(crate) async fn insert_mcp_server<'e, E>(e: E, m: &McpServerRecord) -> Result<(), StoreError>
where
    E: sqlx::Executor<'e, Database = sqlx::Sqlite>,
{
    sqlx::query(
        "INSERT INTO mcp_servers (id, name, transport, url, command, args_json, env_json, \
         headers_json, auth_json, is_enabled, created_at, updated_at) \
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&m.id)
    .bind(&m.name)
    .bind(m.transport.as_str())
    .bind(&m.url)
    .bind(&m.command)
    .bind(to_json(&m.args))
    .bind(to_json(&m.env))
    .bind(to_json(&m.headers))
    .bind(to_json(&m.auth))
    .bind(m.is_enabled)
    .bind(m.created_at)
    .bind(m.updated_at)
    .execute(e)
    .await
    .map_err(classify)?;
    Ok(())
}

pub(crate) async fn update_mcp_server<'e, E>(e: E, m: &McpServerRecord) -> Result<(), StoreError>
where
    E: sqlx::Executor<'e, Database = sqlx::Sqlite>,
{
    let done = sqlx::query(
        "UPDATE mcp_servers SET name = ?, transport = ?, url = ?, command = ?, args_json = ?, \
         env_json = ?, headers_json = ?, auth_json = ?, is_enabled = ?, updated_at = ? WHERE id = ?",
    )
    .bind(&m.name)
    .bind(m.transport.as_str())
    .bind(&m.url)
    .bind(&m.command)
    .bind(to_json(&m.args))
    .bind(to_json(&m.env))
    .bind(to_json(&m.headers))
    .bind(to_json(&m.auth))
    .bind(m.is_enabled)
    .bind(m.updated_at)
    .bind(&m.id)
    .execute(e)
    .await
    .map_err(classify)?;
    found(done.rows_affected(), &m.id)
}

pub(crate) async fn insert_preset<'e, E>(e: E, p: &PresetRecord) -> Result<(), StoreError>
where
    E: sqlx::Executor<'e, Database = sqlx::Sqlite>,
{
    sqlx::query(
        "INSERT INTO presets (id, name, description, provider_id, model, system_prompt, \
         mcp_server_ids_json, builtin_tools, approval_policy, skill_ids_json, builtin_groups_json, \
         workspace_root, reasoning_effort, enabled_server_tools_json, created_at, updated_at, visuals, \
         sticker_packs_json, session_mode, is_bot, display_name, avatar_kind, avatar_ref, bio, \
         memory_scope, allowed_mcp_servers_json, allowed_tools_json, sort_order, pending_review_json, \
         workspace_roots_json) \
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&p.id)
    .bind(&p.name)
    .bind(&p.description)
    .bind(&p.provider_id)
    .bind(&p.model)
    .bind(&p.system_prompt)
    .bind(to_json(&p.mcp_server_ids))
    .bind(p.builtin_tools)
    .bind(p.approval_policy.as_str())
    .bind(to_json(&p.skill_ids))
    .bind(to_json(&p.builtin_groups))
    .bind(&p.workspace_root)
    .bind(p.reasoning_effort.as_str())
    .bind(p.enabled_server_tools.as_ref().map(to_json))
    .bind(p.created_at)
    .bind(p.updated_at)
    .bind(p.visuals.as_str())
    .bind(p.sticker_packs.as_ref().map(to_json))
    .bind(p.session_mode.as_str())
    .bind(p.bot.is_bot)
    .bind(&p.bot.display_name)
    .bind(&p.bot.avatar_kind)
    .bind(&p.bot.avatar_ref)
    .bind(&p.bot.bio)
    .bind(p.bot.memory_scope.as_str())
    .bind(p.bot.allowed_mcp_servers.as_ref().map(to_json))
    .bind(p.bot.allowed_tools.as_ref().map(to_json))
    .bind(p.bot.sort_order)
    .bind(p.bot.pending_review.as_ref().map(to_json))
    .bind((!p.workspace_roots.is_empty()).then(|| to_json(&p.workspace_roots)))
    .execute(e)
    .await
    .map_err(classify)?;
    Ok(())
}

pub(crate) async fn update_preset<'e, E>(e: E, p: &PresetRecord) -> Result<(), StoreError>
where
    E: sqlx::Executor<'e, Database = sqlx::Sqlite>,
{
    let done = sqlx::query(
        "UPDATE presets SET name = ?, description = ?, provider_id = ?, model = ?, \
         system_prompt = ?, mcp_server_ids_json = ?, builtin_tools = ?, approval_policy = ?, \
         skill_ids_json = ?, builtin_groups_json = ?, workspace_root = ?, reasoning_effort = ?, \
         enabled_server_tools_json = ?, updated_at = ?, visuals = ?, sticker_packs_json = ?, \
         session_mode = ?, is_bot = ?, display_name = ?, avatar_kind = ?, avatar_ref = ?, \
         bio = ?, memory_scope = ?, allowed_mcp_servers_json = ?, allowed_tools_json = ?, \
         sort_order = ?, pending_review_json = ?, workspace_roots_json = ? WHERE id = ?",
    )
    .bind(&p.name)
    .bind(&p.description)
    .bind(&p.provider_id)
    .bind(&p.model)
    .bind(&p.system_prompt)
    .bind(to_json(&p.mcp_server_ids))
    .bind(p.builtin_tools)
    .bind(p.approval_policy.as_str())
    .bind(to_json(&p.skill_ids))
    .bind(to_json(&p.builtin_groups))
    .bind(&p.workspace_root)
    .bind(p.reasoning_effort.as_str())
    .bind(p.enabled_server_tools.as_ref().map(to_json))
    .bind(p.updated_at)
    .bind(p.visuals.as_str())
    .bind(p.sticker_packs.as_ref().map(to_json))
    .bind(p.session_mode.as_str())
    .bind(p.bot.is_bot)
    .bind(&p.bot.display_name)
    .bind(&p.bot.avatar_kind)
    .bind(&p.bot.avatar_ref)
    .bind(&p.bot.bio)
    .bind(p.bot.memory_scope.as_str())
    .bind(p.bot.allowed_mcp_servers.as_ref().map(to_json))
    .bind(p.bot.allowed_tools.as_ref().map(to_json))
    .bind(p.bot.sort_order)
    .bind(p.bot.pending_review.as_ref().map(to_json))
    .bind((!p.workspace_roots.is_empty()).then(|| to_json(&p.workspace_roots)))
    .bind(&p.id)
    .execute(e)
    .await
    .map_err(classify)?;
    found(done.rows_affected(), &p.id)
}

pub(crate) async fn insert_skill<'e, E>(e: E, k: &SkillRecord) -> Result<(), StoreError>
where
    E: sqlx::Executor<'e, Database = sqlx::Sqlite>,
{
    sqlx::query(
        "INSERT INTO skills (id, name, description, body, allowed_tools_json, tags_json, \
         user_invocable, argument_hint, execution_mode, subagent_profile, created_at, updated_at) \
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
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
    .bind(k.created_at)
    .bind(k.updated_at)
    .execute(e)
    .await
    .map_err(classify)?;
    Ok(())
}

pub(crate) async fn update_skill<'e, E>(e: E, k: &SkillRecord) -> Result<(), StoreError>
where
    E: sqlx::Executor<'e, Database = sqlx::Sqlite>,
{
    let done = sqlx::query(
        "UPDATE skills SET name = ?, description = ?, body = ?, allowed_tools_json = ?, \
         tags_json = ?, user_invocable = ?, argument_hint = ?, execution_mode = ?, \
         subagent_profile = ?, updated_at = ? WHERE id = ?",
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
    .bind(k.updated_at)
    .bind(&k.id)
    .execute(e)
    .await
    .map_err(classify)?;
    found(done.rows_affected(), &k.id)
}

pub(crate) async fn insert_memory<'e, E>(e: E, m: &MemoryRecord) -> Result<(), StoreError>
where
    E: sqlx::Executor<'e, Database = sqlx::Sqlite>,
{
    sqlx::query(
        "INSERT INTO memories (id, title, content, tags_json, scope, category, scope_type, \
         allowed_bot_ids_json, enabled, source_session_id, source_message_id, updated_by, \
         created_at, updated_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&m.id)
    .bind(&m.title)
    .bind(&m.content)
    .bind(to_json(&m.tags))
    .bind(&m.scope)
    .bind(m.category.as_str())
    .bind(m.scope_type.as_str())
    .bind(to_json(&m.allowed_bot_ids))
    .bind(m.enabled)
    .bind(&m.source_session_id)
    .bind(&m.source_message_id)
    .bind(m.updated_by.as_str())
    .bind(m.created_at)
    .bind(m.updated_at)
    .execute(e)
    .await
    .map_err(classify)?;
    Ok(())
}

pub(crate) async fn update_memory<'e, E>(e: E, m: &MemoryRecord) -> Result<(), StoreError>
where
    E: sqlx::Executor<'e, Database = sqlx::Sqlite>,
{
    let done = sqlx::query(
        "UPDATE memories SET title = ?, content = ?, tags_json = ?, scope = ?, category = ?, \
         scope_type = ?, allowed_bot_ids_json = ?, enabled = ?, source_session_id = ?, \
         source_message_id = ?, updated_by = ?, updated_at = ? WHERE id = ?",
    )
    .bind(&m.title)
    .bind(&m.content)
    .bind(to_json(&m.tags))
    .bind(&m.scope)
    .bind(m.category.as_str())
    .bind(m.scope_type.as_str())
    .bind(to_json(&m.allowed_bot_ids))
    .bind(m.enabled)
    .bind(&m.source_session_id)
    .bind(&m.source_message_id)
    .bind(m.updated_by.as_str())
    .bind(m.updated_at)
    .bind(&m.id)
    .execute(e)
    .await
    .map_err(classify)?;
    found(done.rows_affected(), &m.id)
}

impl SqliteSessionStore {
    async fn fetch_all<T>(
        &self,
        sql: &str,
        map: fn(&SqliteRow) -> Result<T, StoreError>,
    ) -> Result<Vec<T>, StoreError> {
        let rows = sqlx::query(sql)
            .fetch_all(&self.read_pool)
            .await
            .map_err(backend)?;
        rows.iter().map(map).collect()
    }

    async fn fetch_one<T>(
        &self,
        sql: &str,
        id: &str,
        map: fn(&SqliteRow) -> Result<T, StoreError>,
    ) -> Result<T, StoreError> {
        let row = sqlx::query(sql)
            .bind(id)
            .fetch_optional(&self.read_pool)
            .await
            .map_err(backend)?
            .ok_or_else(|| StoreError::NotFound(id.to_string()))?;
        map(&row)
    }

    async fn delete_row(&self, table: &str, id: &str) -> Result<(), StoreError> {
        let done = sqlx::query(&format!("DELETE FROM {table} WHERE id = ?"))
            .bind(id)
            .execute(&self.write_pool)
            .await
            .map_err(classify)?;
        found(done.rows_affected(), id)
    }

    /// Names of presets that reference `id` through `column` (an id or a JSON id array).
    async fn referencing_presets(
        &self,
        id: &str,
        json_array: bool,
    ) -> Result<Vec<String>, StoreError> {
        let sql = if json_array {
            "SELECT name FROM presets WHERE EXISTS \
             (SELECT 1 FROM json_each(presets.mcp_server_ids_json) WHERE value = ?) ORDER BY name"
        } else {
            "SELECT name FROM presets WHERE provider_id = ? ORDER BY name"
        };
        let rows = sqlx::query(sql)
            .bind(id)
            .fetch_all(&self.read_pool)
            .await
            .map_err(backend)?;
        Ok(rows.iter().map(|r| r.get("name")).collect())
    }

    async fn ensure_unreferenced(&self, id: &str, json_array: bool) -> Result<(), StoreError> {
        let names = self.referencing_presets(id, json_array).await?;
        if names.is_empty() {
            Ok(())
        } else {
            Err(StoreError::Conflict(format!(
                "still used by preset(s): {}",
                names.join(", ")
            )))
        }
    }
}

#[async_trait]
impl ConfigStore for SqliteSessionStore {
    async fn list_providers(&self) -> Result<Vec<ProviderRecord>, StoreError> {
        self.fetch_all("SELECT * FROM providers ORDER BY name", provider_from_row)
            .await
    }

    async fn get_provider(&self, id: &str) -> Result<ProviderRecord, StoreError> {
        self.fetch_one(
            "SELECT * FROM providers WHERE id = ?",
            id,
            provider_from_row,
        )
        .await
    }

    async fn create_provider(&self, p: &ProviderRecord) -> Result<(), StoreError> {
        insert_provider(&self.write_pool, p).await
    }

    async fn update_provider(&self, p: &ProviderRecord) -> Result<(), StoreError> {
        update_provider(&self.write_pool, p).await
    }

    async fn delete_provider(&self, id: &str) -> Result<(), StoreError> {
        self.ensure_unreferenced(id, false).await?;
        self.delete_row("providers", id).await
    }

    async fn list_mcp_servers(&self) -> Result<Vec<McpServerRecord>, StoreError> {
        self.fetch_all("SELECT * FROM mcp_servers ORDER BY name", mcp_from_row)
            .await
    }

    async fn get_mcp_server(&self, id: &str) -> Result<McpServerRecord, StoreError> {
        self.fetch_one("SELECT * FROM mcp_servers WHERE id = ?", id, mcp_from_row)
            .await
    }

    async fn create_mcp_server(&self, m: &McpServerRecord) -> Result<(), StoreError> {
        insert_mcp_server(&self.write_pool, m).await
    }

    async fn update_mcp_server(&self, m: &McpServerRecord) -> Result<(), StoreError> {
        update_mcp_server(&self.write_pool, m).await
    }

    async fn delete_mcp_server(&self, id: &str) -> Result<(), StoreError> {
        self.ensure_unreferenced(id, true).await?;
        self.delete_row("mcp_servers", id).await
    }

    async fn list_presets(&self) -> Result<Vec<PresetRecord>, StoreError> {
        self.fetch_all("SELECT * FROM presets ORDER BY name", preset_from_row)
            .await
    }

    async fn get_preset(&self, id: &str) -> Result<PresetRecord, StoreError> {
        self.fetch_one("SELECT * FROM presets WHERE id = ?", id, preset_from_row)
            .await
    }

    async fn create_preset(&self, p: &PresetRecord) -> Result<(), StoreError> {
        insert_preset(&self.write_pool, p).await
    }

    async fn update_preset(&self, p: &PresetRecord) -> Result<(), StoreError> {
        update_preset(&self.write_pool, p).await
    }

    async fn delete_preset(&self, id: &str) -> Result<(), StoreError> {
        self.delete_row("presets", id).await
    }
}

// ----- OAuth tokens --------------------------------------------------------------------------

fn oauth_from_row(r: &SqliteRow) -> Result<OAuthTokenRecord, StoreError> {
    let source: String = r.get("client_source");
    let status: String = r.get("status");
    Ok(OAuthTokenRecord {
        server_id: r.get("server_id"),
        issuer: r.get("issuer"),
        resource: r.get("resource"),
        token_endpoint: r.get("token_endpoint"),
        registration_endpoint: r.get("registration_endpoint"),
        client_id: r.get("client_id"),
        client_secret: r.get("client_secret"),
        client_source: from_json(format!("\"{source}\""), "client_source")?,
        redirect_uri: r.get("redirect_uri"),
        access_token: r.get("access_token"),
        refresh_token: r.get("refresh_token"),
        expires_at: r.get("expires_at"),
        scopes: r.get("scopes"),
        status: from_json(format!("\"{status}\""), "status")?,
        updated_at: r.get("updated_at"),
    })
}

fn enum_str<T: serde::Serialize>(v: &T) -> String {
    to_json(v).trim_matches('"').to_string()
}

#[async_trait]
impl OAuthTokenStore for SqliteSessionStore {
    async fn get_oauth_token(
        &self,
        server_id: &str,
    ) -> Result<Option<OAuthTokenRecord>, StoreError> {
        sqlx::query("SELECT * FROM mcp_oauth_tokens WHERE server_id = ?")
            .bind(server_id)
            .fetch_optional(&self.read_pool)
            .await
            .map_err(backend)?
            .as_ref()
            .map(oauth_from_row)
            .transpose()
    }

    async fn put_oauth_token(&self, t: &OAuthTokenRecord) -> Result<(), StoreError> {
        sqlx::query(
                "INSERT INTO mcp_oauth_tokens (server_id, issuer, resource, token_endpoint, \
             registration_endpoint, client_id, client_secret, client_source, access_token, \
             refresh_token, expires_at, scopes, status, updated_at, redirect_uri) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?) \
             ON CONFLICT (server_id) DO UPDATE SET issuer = excluded.issuer, \
             resource = excluded.resource, token_endpoint = excluded.token_endpoint, \
             registration_endpoint = excluded.registration_endpoint, client_id = excluded.client_id, \
             client_secret = excluded.client_secret, client_source = excluded.client_source, \
             access_token = excluded.access_token, refresh_token = excluded.refresh_token, \
             expires_at = excluded.expires_at, scopes = excluded.scopes, status = excluded.status, \
             updated_at = excluded.updated_at, redirect_uri = excluded.redirect_uri",
            )
            .bind(&t.server_id)
            .bind(&t.issuer)
            .bind(&t.resource)
            .bind(&t.token_endpoint)
            .bind(&t.registration_endpoint)
            .bind(&t.client_id)
            .bind(&t.client_secret)
            .bind(enum_str(&t.client_source))
            .bind(&t.access_token)
            .bind(&t.refresh_token)
            .bind(t.expires_at)
            .bind(&t.scopes)
            .bind(enum_str(&t.status))
            .bind(t.updated_at)
            .bind(&t.redirect_uri)
            .execute(&self.write_pool)
            .await
            .map_err(classify)?;
        Ok(())
    }

    async fn delete_oauth_token(&self, server_id: &str) -> Result<(), StoreError> {
        sqlx::query("DELETE FROM mcp_oauth_tokens WHERE server_id = ?")
            .bind(server_id)
            .execute(&self.write_pool)
            .await
            .map_err(classify)?;
        Ok(())
    }
}

// ----- skills --------------------------------------------------------------------------------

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
        update_skill(&self.write_pool, k).await
    }

    async fn delete_skill(&self, id: &str) -> Result<(), StoreError> {
        self.delete_row("skills", id).await
    }
}

// ----- memories ------------------------------------------------------------------------------

pub(crate) fn memory_from_row(r: &SqliteRow) -> Result<MemoryRecord, StoreError> {
    Ok(MemoryRecord {
        id: r.get("id"),
        title: r.get("title"),
        content: r.get("content"),
        tags: from_json(r.get("tags_json"), "tags_json")?,
        scope: r.get("scope"),
        category: MemoryCategory::parse(r.get("category"))?,
        scope_type: MemoryVisibility::parse(r.get("scope_type"))?,
        allowed_bot_ids: from_json(r.get("allowed_bot_ids_json"), "allowed_bot_ids_json")?,
        enabled: r.get("enabled"),
        source_session_id: r.get("source_session_id"),
        source_message_id: r.get("source_message_id"),
        updated_by: MemoryAuthor::parse(r.get("updated_by"))?,
        created_at: r.get("created_at"),
        updated_at: r.get("updated_at"),
    })
}

/// FTS5 query: every term quoted (so punctuation is literal), all terms required.
fn fts_query(text: &str) -> String {
    text.split_whitespace()
        .map(|t| format!("\"{}\"", t.replace('"', "\"\"")))
        .collect::<Vec<_>>()
        .join(" ")
}

/// Trigram FTS cannot match terms shorter than 3 characters: those fall back to `LIKE`.
fn needs_like(text: &str) -> bool {
    text.split_whitespace().any(|t| t.chars().count() < 3)
}

#[async_trait]
impl MemoryStore for SqliteSessionStore {
    async fn search_memories(&self, q: &MemoryQuery) -> Result<Vec<MemoryHit>, StoreError> {
        let limit = q.limit.unwrap_or(10).clamp(1, 500) as usize;
        let text = q.text.trim();
        let rows = if text.is_empty() {
            sqlx::query("SELECT *, 0.0 AS score FROM memories ORDER BY updated_at DESC LIMIT 500")
                .fetch_all(&self.read_pool)
                .await
        } else if needs_like(text) {
            let mut query =
                QueryBuilder::<Sqlite>::new("SELECT *, 0.0 AS score FROM memories WHERE 1 = 1");
            for t in text.split_whitespace() {
                let like = format!("%{}%", t.replace('%', "\\%").replace('_', "\\_"));
                query.push(" AND (");
                let mut any = query.separated(" OR ");
                for col in ["title", "content", "tags_json"] {
                    any.push(col)
                        .push_unseparated(" LIKE ")
                        .push_bind_unseparated(like.clone())
                        .push_unseparated(" ESCAPE '\\'");
                }
                query.push(")");
            }
            query.push(" ORDER BY updated_at DESC LIMIT 500");
            query.build().fetch_all(&self.read_pool).await
        } else {
            // bm25 is lower-is-better; expose a higher-is-better score.
            sqlx::query(
                "SELECT m.*, -bm25(memories_fts) AS score FROM memories_fts \
                 JOIN memories m ON m.rowid = memories_fts.rowid \
                 WHERE memories_fts MATCH ? ORDER BY bm25(memories_fts) LIMIT 500",
            )
            .bind(fts_query(text))
            .fetch_all(&self.read_pool)
            .await
        }
        .map_err(backend)?;
        let mut out = Vec::new();
        for r in &rows {
            let memory = memory_from_row(r)?;
            if !q.admits(&memory) {
                continue;
            }
            out.push(MemoryHit {
                score: r.get("score"),
                memory,
            });
            if out.len() == limit {
                break;
            }
        }
        Ok(out)
    }

    async fn get_memory(&self, id: &str) -> Result<MemoryRecord, StoreError> {
        self.fetch_one("SELECT * FROM memories WHERE id = ?", id, memory_from_row)
            .await
    }

    async fn create_memory(&self, m: &MemoryRecord) -> Result<(), StoreError> {
        insert_memory(&self.write_pool, m).await
    }

    async fn update_memory(&self, m: &MemoryRecord) -> Result<(), StoreError> {
        update_memory(&self.write_pool, m).await
    }

    async fn delete_memory(&self, id: &str) -> Result<(), StoreError> {
        self.delete_row("memories", id).await
    }
}

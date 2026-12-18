use axum::extract::{Json, Path, State};
use oort_agent::{McpAuth, McpServerRecord, PresetRecord, ProviderRecord};
use oort_mcp::{CallToolResult, McpError};

use super::*;
use crate::api::ApiError;
use crate::config_api::{
    McpServerInput, McpServerView, McpTestResponse, PresetInput, PromptArgInfo, PromptInfo,
    ProviderInput, ProviderView, ResourceInfo, ResourceTemplateInfo, ServerInfoView, SkillInput,
    SkillView, SkillsReload, ToolCallRequest, ToolCallResponse, ToolInfo,
};
use crate::manager::SessionManager;
use crate::oauth::{OAuthStart, OAuthView, callback_page, request_origin};
use crate::registry::ProviderTest;

pub(super) async fn list_providers(State(m): State<AppState>) -> ApiResult<Vec<ProviderView>> {
    let list = m.registry().config.list_providers().await?;
    Ok(Json(list.iter().map(ProviderView::from).collect()))
}

pub(super) async fn get_provider(
    State(m): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<ProviderView> {
    Ok(Json((&m.registry().config.get_provider(&id).await?).into()))
}

pub(super) async fn create_provider(
    State(m): State<AppState>,
    Json(input): Json<ProviderInput>,
) -> ApiResult<ProviderView> {
    let rec = input.create()?;
    m.registry().config.create_provider(&rec).await?;
    Ok(Json((&rec).into()))
}

pub(super) async fn update_provider(
    State(m): State<AppState>,
    Path(id): Path<String>,
    Json(input): Json<ProviderInput>,
) -> ApiResult<ProviderView> {
    let cfg = &m.registry().config;
    let rec = input.apply(&cfg.get_provider(&id).await?)?;
    cfg.update_provider(&rec).await?;
    Ok(Json((&rec).into()))
}

/// Sessions created with a deleted provider stay readable but cannot run again.
pub(super) async fn delete_provider(
    State(m): State<AppState>,
    Path(id): Path<String>,
) -> Result<StatusCode, ApiError> {
    m.registry().config.delete_provider(&id).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Tests the stored provider, optionally with unsaved changes from the body.
pub(super) async fn test_provider(
    State(m): State<AppState>,
    Path(id): Path<String>,
    body: Bytes,
) -> ApiResult<ProviderTest> {
    let input: ProviderInput = optional_body(&body)?;
    let ping = input.ping;
    let rec = input.apply(&m.registry().config.get_provider(&id).await?)?;
    Ok(Json(m.registry().test_provider(&rec, ping).await))
}

#[derive(serde::Serialize)]
pub(super) struct ModelList {
    models: Vec<String>,
}

/// Model ids of a saved provider (an optional body overrides unsaved fields such as the key).
pub(super) async fn provider_models(
    State(m): State<AppState>,
    Path(id): Path<String>,
    body: Bytes,
) -> ApiResult<ModelList> {
    let input: ProviderInput = optional_body(&body)?;
    let rec = input.apply(&m.registry().config.get_provider(&id).await?)?;
    Ok(Json(ModelList {
        models: m.registry().list_models(&rec).await?,
    }))
}

/// Model ids for an unsaved provider form.
pub(super) async fn models_new_provider(
    State(m): State<AppState>,
    Json(mut input): Json<ProviderInput>,
) -> ApiResult<ModelList> {
    // Listing needs no name; give the throwaway record one so validation passes.
    if input.name.as_deref().is_none_or(|n| n.trim().is_empty()) {
        input.name = Some("unsaved".into());
    }
    let rec: ProviderRecord = input.create()?;
    Ok(Json(ModelList {
        models: m.registry().list_models(&rec).await?,
    }))
}

/// Tests an unsaved provider form.
pub(super) async fn test_new_provider(
    State(m): State<AppState>,
    Json(input): Json<ProviderInput>,
) -> ApiResult<ProviderTest> {
    let ping = input.ping;
    let rec: ProviderRecord = input.create()?;
    Ok(Json(m.registry().test_provider(&rec, ping).await))
}

// ----- MCP servers ---------------------------------------------------------------------------

/// The view plus the OAuth connection state of `oauth` servers.
pub(super) async fn mcp_view(
    m: &SessionManager,
    rec: &McpServerRecord,
) -> Result<McpServerView, ApiError> {
    let mut view = McpServerView::from(rec);
    if matches!(rec.auth, McpAuth::OAuth { .. }) {
        view.oauth = m.registry().oauth.status(&rec.id).await?;
    }
    Ok(view)
}

pub(super) async fn list_mcp(State(m): State<AppState>) -> ApiResult<Vec<McpServerView>> {
    let mut out = Vec::new();
    for rec in m.registry().config.list_mcp_servers().await? {
        out.push(mcp_view(&m, &rec).await?);
    }
    Ok(Json(out))
}

pub(super) async fn get_mcp(
    State(m): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<McpServerView> {
    let rec = m.registry().config.get_mcp_server(&id).await?;
    Ok(Json(mcp_view(&m, &rec).await?))
}

pub(super) async fn create_mcp(
    State(m): State<AppState>,
    Json(input): Json<McpServerInput>,
) -> ApiResult<McpServerView> {
    let rec = input.create()?;
    m.registry().config.create_mcp_server(&rec).await?;
    Ok(Json((&rec).into()))
}

/// New sessions use the new settings; existing sessions keep their frozen tool catalog.
pub(super) async fn update_mcp(
    State(m): State<AppState>,
    Path(id): Path<String>,
    Json(input): Json<McpServerInput>,
) -> ApiResult<McpServerView> {
    let reg = m.registry();
    let rec = input.apply(&reg.config.get_mcp_server(&id).await?)?;
    reg.config.update_mcp_server(&rec).await?;
    reg.pool.evict(&id).await;
    if !rec.is_enabled {
        reg.mcp_skills.remove(reg, &id).await;
    }
    Ok(Json((&rec).into()))
}

pub(super) async fn delete_mcp(
    State(m): State<AppState>,
    Path(id): Path<String>,
) -> Result<StatusCode, ApiError> {
    let reg = m.registry();
    reg.config.delete_mcp_server(&id).await?;
    reg.pool.evict(&id).await;
    reg.mcp_skills.remove(reg, &id).await;
    Ok(StatusCode::NO_CONTENT)
}

pub(super) async fn probe(m: &SessionManager, rec: &McpServerRecord) -> McpTestResponse {
    let started = Instant::now();
    let mut opts = m.registry().pool.options().clone();
    opts.request_timeout = Duration::from_secs(15);
    let tokens = m.registry().pool.token_provider(rec);
    match oort_mcp::probe(rec, opts, tokens).await {
        Ok(p) => McpTestResponse {
            ok: true,
            latency_ms: p.latency_ms,
            server_info: Some(ServerInfoView {
                name: p.server.server_info.name,
                version: p.server.server_info.version,
                protocol_version: p.server.protocol_version,
                instructions: p.server.instructions,
            }),
            tools: p
                .tools
                .iter()
                .map(|t| ToolInfo {
                    read_only: t.is_read_only(),
                    name: t.name.clone(),
                    title: t.title.clone(),
                    description: t.description.clone(),
                    input_schema: t.input_schema.clone(),
                })
                .collect(),
            prompts: p
                .prompts
                .iter()
                .map(|pr| PromptInfo {
                    name: pr.name.clone(),
                    title: pr.title.clone(),
                    description: pr.description.clone(),
                    arguments: pr
                        .arguments
                        .iter()
                        .map(|a| PromptArgInfo {
                            name: a.name.clone(),
                            description: a.description.clone(),
                            required: a.required,
                        })
                        .collect(),
                })
                .collect(),
            resources: p
                .resources
                .iter()
                .map(|r| ResourceInfo {
                    uri: r.uri.clone(),
                    name: r.name.clone(),
                    title: r.title.clone(),
                    description: r.description.clone(),
                    mime_type: r.mime_type.clone(),
                    size: r.size,
                })
                .collect(),
            resource_templates: p
                .resource_templates
                .iter()
                .map(|t| ResourceTemplateInfo {
                    uri_template: t.uri_template.clone(),
                    name: t.name.clone(),
                    title: t.title.clone(),
                    description: t.description.clone(),
                    mime_type: t.mime_type.clone(),
                })
                .collect(),
            error: None,
        },
        Err(e) => McpTestResponse {
            ok: false,
            latency_ms: started.elapsed().as_millis() as u64,
            server_info: None,
            tools: vec![],
            prompts: vec![],
            resources: vec![],
            resource_templates: vec![],
            error: Some(e.to_string()),
        },
    }
}

/// Fresh connection: `initialize` + `tools/list`, then disconnect.
pub(super) async fn test_mcp(
    State(m): State<AppState>,
    Path(id): Path<String>,
    body: Bytes,
) -> ApiResult<McpTestResponse> {
    let input: McpServerInput = optional_body(&body)?;
    let reg = m.registry();
    let rec = input.apply(&reg.config.get_mcp_server(&id).await?)?;
    let res = probe(&m, &rec).await;
    if res.ok {
        // New sessions and the playground pick up the catalog just discovered.
        reg.pool.evict(&id).await;
    }
    Ok(Json(res))
}

pub(super) async fn test_new_mcp(
    State(m): State<AppState>,
    Json(input): Json<McpServerInput>,
) -> ApiResult<McpTestResponse> {
    let rec = input.create()?;
    Ok(Json(probe(&m, &rec).await))
}

/// Tool playground: calls one tool directly (no LLM, no approval).
pub(super) async fn call_mcp_tool(
    State(m): State<AppState>,
    Path(id): Path<String>,
    Json(req): Json<ToolCallRequest>,
) -> ApiResult<ToolCallResponse> {
    let reg = m.registry();
    let rec = reg.config.get_mcp_server(&id).await?;
    let started = Instant::now();
    let elapsed = || started.elapsed().as_millis() as u64;
    let fail = |error: String, latency_ms: u64| ToolCallResponse {
        ok: false,
        latency_ms,
        is_error: true,
        content: serde_json::Value::Null,
        structured_content: None,
        text: None,
        error: Some(error),
    };
    let executor = match reg.pool.executor_now(&rec).await {
        Ok(ex) => ex,
        Err(e) => return Ok(Json(fail(format!("connect: {e}"), elapsed()))),
    };
    let client = executor.client();
    let cancel = CancellationToken::new();
    let call = client.call_tool_raw(&req.tool_name, req.arguments, &cancel);
    let result = match req.timeout_ms {
        Some(ms) => tokio::time::timeout(Duration::from_millis(ms), call)
            .await
            .unwrap_or(Err(McpError::Transport(oort_mcp::TransportError::Timeout))),
        None => call.await,
    };
    Ok(Json(match result {
        Ok(raw) => {
            let parsed: Option<CallToolResult> = serde_json::from_value(raw.clone()).ok();
            ToolCallResponse {
                ok: true,
                latency_ms: elapsed(),
                is_error: parsed.as_ref().is_some_and(|r| r.is_error),
                content: raw.get("content").cloned().unwrap_or_default(),
                structured_content: raw.get("structuredContent").cloned(),
                text: parsed.as_ref().map(CallToolResult::to_text),
                error: None,
            }
        }
        Err(e) => {
            if matches!(e, McpError::Transport(_)) {
                reg.pool.evict(&id).await;
            }
            fail(e.to_string(), elapsed())
        }
    }))
}

// ----- presets -------------------------------------------------------------------------------

pub(super) async fn check_preset_refs(
    m: &SessionManager,
    p: &PresetRecord,
) -> Result<(), ApiError> {
    let cfg = &m.registry().config;
    m.registry()
        .skills
        .resolve(&p.skill_ids)
        .await
        .map_err(|e| ApiError::BadRequest(format!("skills: {e}")))?;
    cfg.get_provider(&p.provider_id)
        .await
        .map_err(|_| ApiError::BadRequest(format!("unknown provider {}", p.provider_id)))?;
    for id in &p.mcp_server_ids {
        cfg.get_mcp_server(id)
            .await
            .map_err(|_| ApiError::BadRequest(format!("unknown MCP server {id}")))?;
    }
    Ok(())
}

pub(super) async fn list_presets(State(m): State<AppState>) -> ApiResult<Vec<PresetRecord>> {
    Ok(Json(m.registry().config.list_presets().await?))
}

pub(super) async fn get_preset(
    State(m): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<PresetRecord> {
    Ok(Json(m.registry().config.get_preset(&id).await?))
}

pub(super) async fn create_preset(
    State(m): State<AppState>,
    Json(input): Json<PresetInput>,
) -> ApiResult<PresetRecord> {
    let rec = input.create()?;
    check_preset_refs(&m, &rec).await?;
    m.registry().config.create_preset(&rec).await?;
    remember_preset_workspace(&m, &rec).await;
    Ok(Json(rec))
}

pub(super) async fn update_preset(
    State(m): State<AppState>,
    Path(id): Path<String>,
    Json(input): Json<PresetInput>,
) -> ApiResult<PresetRecord> {
    let cfg = &m.registry().config;
    let current = cfg.get_preset(&id).await?;
    let rec = input.apply(&current)?;
    // Saving other fields of a preset is not another use of its folder.
    let workspace_changed = rec.workspace_root != current.workspace_root;
    check_preset_refs(&m, &rec).await?;
    cfg.update_preset(&rec).await?;
    if workspace_changed {
        remember_preset_workspace(&m, &rec).await;
    }
    Ok(Json(rec))
}

pub(super) async fn remember_preset_workspace(m: &SessionManager, rec: &PresetRecord) {
    if let Some(root) = &rec.workspace_root {
        crate::fs_api::remember(&m.registry().workspaces, root).await;
    }
}

pub(super) async fn delete_preset(
    State(m): State<AppState>,
    Path(id): Path<String>,
) -> Result<StatusCode, ApiError> {
    m.registry().config.delete_preset(&id).await?;
    Ok(StatusCode::NO_CONTENT)
}

// ----- MCP OAuth -----------------------------------------------------------------------------

pub(super) async fn oauth_status(
    State(m): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<Option<OAuthView>> {
    m.registry().config.get_mcp_server(&id).await?;
    Ok(Json(m.registry().oauth.status(&id).await?))
}

/// Discovery + client registration + PKCE; the UI opens `authorization_url` in a popup.
pub(super) async fn oauth_start(
    State(m): State<AppState>,
    Path(id): Path<String>,
    connection: Option<Extension<ConnectionScheme>>,
    headers: HeaderMap,
    uri: Uri,
) -> ApiResult<OAuthStart> {
    let rec = m.registry().config.get_mcp_server(&id).await?;
    let origin = request_origin(&headers, &uri, connection.map(|c| c.0));
    Ok(Json(
        m.registry().oauth.start(&rec, origin.as_deref()).await?,
    ))
}

#[derive(serde::Deserialize)]
pub(super) struct CallbackQuery {
    code: Option<String>,
    state: Option<String>,
    error: Option<String>,
    error_description: Option<String>,
}

/// Redirect target of the authorization server. Always answers with a small HTML page that
/// reports the outcome to the opener window.
pub(super) async fn oauth_callback(
    State(m): State<AppState>,
    axum::extract::Query(q): axum::extract::Query<CallbackQuery>,
) -> axum::response::Html<String> {
    let flows = &m.registry().oauth;
    let server = match &q.state {
        Some(s) => flows.pending_server(s).await,
        None => None,
    };
    if let Some(err) = q.error {
        let msg = q
            .error_description
            .map(|d| format!("{err}: {d}"))
            .unwrap_or(err);
        return axum::response::Html(callback_page(server.as_deref(), Some(&msg)));
    }
    let (Some(code), Some(state)) = (q.code, q.state) else {
        return axum::response::Html(callback_page(None, Some("missing code or state")));
    };
    match flows.callback(&code, &state).await {
        Ok(server_id) => {
            // New connections pick up the token; existing ones refresh through the provider.
            m.registry().pool.evict(&server_id).await;
            axum::response::Html(callback_page(Some(&server_id), None))
        }
        Err(e) => axum::response::Html(callback_page(server.as_deref(), Some(&e.to_string()))),
    }
}

pub(super) async fn oauth_disconnect(
    State(m): State<AppState>,
    Path(id): Path<String>,
) -> Result<StatusCode, ApiError> {
    m.registry().config.get_mcp_server(&id).await?;
    m.registry().oauth.disconnect(&id).await?;
    m.registry().pool.evict(&id).await;
    Ok(StatusCode::NO_CONTENT)
}

// ----- skills --------------------------------------------------------------------------------

pub(super) async fn list_skills(State(m): State<AppState>) -> ApiResult<Vec<SkillView>> {
    let list = m.registry().skills.list().await?;
    Ok(Json(list.into_iter().map(SkillView::from).collect()))
}

pub(super) async fn get_skill(
    State(m): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<SkillView> {
    Ok(Json(m.registry().skills.get(&id).await?.into()))
}

pub(super) fn file_skill_readonly(id: &str) -> Result<(), ApiError> {
    if id.starts_with(oort_skills::FILE_PREFIX) {
        return Err(ApiError::Conflict(
            "file skills are read-only here: edit the SKILL.md file, or copy it into a new skill"
                .into(),
        ));
    }
    Ok(())
}

pub(super) async fn create_skill(
    State(m): State<AppState>,
    Json(input): Json<SkillInput>,
) -> ApiResult<SkillView> {
    let rec = input.create()?;
    m.registry().skills.store().create_skill(&rec).await?;
    Ok(Json(oort_skills::Skill::from(rec).into()))
}

pub(super) async fn update_skill(
    State(m): State<AppState>,
    Path(id): Path<String>,
    Json(input): Json<SkillInput>,
) -> ApiResult<SkillView> {
    file_skill_readonly(&id)?;
    let store = m.registry().skills.store();
    let rec = input.apply(&store.get_skill(&id).await?)?;
    store.update_skill(&rec).await?;
    Ok(Json(oort_skills::Skill::from(rec).into()))
}

/// Sessions keep their frozen index; `load_skill` then reports that the skill is gone.
pub(super) async fn delete_skill(
    State(m): State<AppState>,
    Path(id): Path<String>,
) -> Result<StatusCode, ApiError> {
    file_skill_readonly(&id)?;
    m.registry().skills.store().delete_skill(&id).await?;
    Ok(StatusCode::NO_CONTENT)
}

pub(super) async fn reload_skills(State(m): State<AppState>) -> ApiResult<SkillsReload> {
    let skills = &m.registry().skills;
    let (file_skills, warnings) = skills.reload().await;
    Ok(Json(SkillsReload {
        file_skills,
        warnings,
        dirs: skills
            .dirs()
            .iter()
            .map(|d| d.display().to_string())
            .collect(),
    }))
}

// ----- subagents, commands, memories ---------------------------------------------------------

pub(super) async fn session_children(
    State(m): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<Vec<SessionSummary>> {
    Ok(Json(m.children(&id).await?))
}

#[derive(serde::Deserialize, Default)]
pub(super) struct SessionFileParams {
    #[serde(default)]
    q: Option<String>,
    #[serde(default)]
    limit: Option<usize>,
}

pub(super) async fn session_files(
    State(m): State<AppState>,
    Path(id): Path<String>,
    axum::extract::Query(p): axum::extract::Query<SessionFileParams>,
) -> ApiResult<Vec<crate::mentions::WorkspaceFileEntry>> {
    let q = p.q.unwrap_or_default();
    let limit = p.limit.unwrap_or(30);
    Ok(Json(m.list_workspace_files(&id, &q, limit).await?))
}

/// The `@prefix:` context providers of active plugins (#252).
pub(super) async fn session_context_providers(
    State(m): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<Vec<crate::plugins::context::ContextProviderView>> {
    m.workspace_root(&id).await?;
    Ok(Json(m.registry().plugins.context_provider_views()))
}

#[derive(serde::Deserialize)]
pub(super) struct ResolveContextRequest {
    /// `<prefix>:<ref>`, with or without `@`.
    mention: String,
    /// Fetch again even while a cached snapshot is fresh.
    #[serde(default)]
    refresh: bool,
}

/// Resolves a context mention for a preview, or to refresh its cached snapshot (#252).
pub(super) async fn resolve_session_context(
    State(m): State<AppState>,
    Path(id): Path<String>,
    Json(req): Json<ResolveContextRequest>,
) -> ApiResult<crate::plugins::context::ResolvedContext> {
    Ok(Json(
        m.resolve_context_mention(&id, &req.mention, req.refresh)
            .await?,
    ))
}

pub(super) async fn list_commands(
    State(m): State<AppState>,
) -> ApiResult<Vec<crate::commands::CommandInfo>> {
    Ok(Json(crate::commands::list(&m).await?))
}

pub(super) async fn run_command(
    State(m): State<AppState>,
    Json(req): Json<crate::commands::RunCommand>,
) -> ApiResult<crate::commands::CommandResult> {
    Ok(Json(crate::commands::run(&m, req).await?))
}

#[derive(serde::Deserialize, Default)]
pub(super) struct MemoryParams {
    #[serde(default)]
    q: Option<String>,
    #[serde(default)]
    tag: Option<String>,
    #[serde(default)]
    scope: Option<String>,
    #[serde(default)]
    limit: Option<u32>,
}

pub(super) async fn search_memories(
    State(m): State<AppState>,
    axum::extract::Query(p): axum::extract::Query<MemoryParams>,
) -> ApiResult<Vec<oort_agent::MemoryHit>> {
    let q = oort_agent::MemoryQuery {
        text: p.q.unwrap_or_default(),
        tags: p.tag.into_iter().filter(|t| !t.is_empty()).collect(),
        scope: p.scope.filter(|s| !s.is_empty()),
        limit: Some(p.limit.unwrap_or(100)),
    };
    Ok(Json(m.registry().memories.search_memories(&q).await?))
}

#[derive(serde::Deserialize, Default)]
pub(super) struct MemoryInput {
    title: Option<String>,
    content: Option<String>,
    tags: Option<Vec<String>>,
    scope: Option<String>,
}

impl MemoryInput {
    fn apply(self, cur: oort_agent::MemoryRecord) -> Result<oort_agent::MemoryRecord, ApiError> {
        let rec = oort_agent::MemoryRecord {
            title: self
                .title
                .map(|t| t.trim().to_string())
                .unwrap_or(cur.title),
            content: self.content.unwrap_or(cur.content),
            tags: self.tags.unwrap_or(cur.tags),
            scope: self
                .scope
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .unwrap_or(cur.scope),
            updated_at: crate::now_ms(),
            ..cur
        };
        if rec.title.is_empty() || rec.content.trim().is_empty() {
            return Err(ApiError::BadRequest(
                "`title` and `content` are required".into(),
            ));
        }
        Ok(rec)
    }
}

pub(super) async fn get_memory(
    State(m): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<oort_agent::MemoryRecord> {
    Ok(Json(m.registry().memories.get_memory(&id).await?))
}

pub(super) async fn create_memory(
    State(m): State<AppState>,
    Json(input): Json<MemoryInput>,
) -> ApiResult<oort_agent::MemoryRecord> {
    let now = crate::now_ms();
    let rec = input.apply(oort_agent::MemoryRecord {
        id: crate::new_id(),
        title: String::new(),
        content: String::new(),
        tags: vec![],
        scope: "global".into(),
        created_at: now,
        updated_at: now,
    })?;
    m.registry().memories.create_memory(&rec).await?;
    Ok(Json(rec))
}

pub(super) async fn update_memory(
    State(m): State<AppState>,
    Path(id): Path<String>,
    Json(input): Json<MemoryInput>,
) -> ApiResult<oort_agent::MemoryRecord> {
    let store = &m.registry().memories;
    let rec = input.apply(store.get_memory(&id).await?)?;
    store.update_memory(&rec).await?;
    Ok(Json(rec))
}

pub(super) async fn delete_memory(
    State(m): State<AppState>,
    Path(id): Path<String>,
) -> Result<StatusCode, ApiError> {
    m.registry().memories.delete_memory(&id).await?;
    Ok(StatusCode::NO_CONTENT)
}

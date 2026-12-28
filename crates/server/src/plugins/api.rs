//! Plugin management (#43).
//!
//! - `GET  /api/plugins`                    — installed plugins, and directories that failed
//! - `POST /api/plugins/install`            — `{url}`: `git clone`, left disabled for review
//! - `POST /api/plugins/link`               — `{path}`: a local directory, for development
//! - `POST /api/plugins/reload`             — read the plugin directory again
//! - `GET  /api/plugins/renderers`          — sandboxed UI renderers of the active plugins
//! - `GET  /api/plugins/{id}/renderer?tool=`— one renderer's page (always in a CSP sandbox)
//! - `GET  /api/plugins/scenes`             — chat scenes of the active plugins (#309)
//! - `GET  /api/plugins/{id}/scene?id=`     — one scene's page, sandboxed like a renderer's
//! - `POST /api/plugins/{id}/enable`        — `{digest}` of the reviewed commands
//! - `POST /api/plugins/{id}/disable`
//! - `POST /api/plugins/{id}/update`        — `git pull`
//! - `DELETE /api/plugins/{id}`
//! - `GET  /api/plugins/{id}/hook-runs`
//! - `GET  /api/sessions/{id}/hook-runs`

use std::sync::Arc;

use axum::Router;
use axum::extract::{Json, Path, Query, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use oort_plugins::{ChannelDecl, CommandDecl, HookDecl, Plugin};
use oort_storage::plugins::PluginHookRun;
use serde::{Deserialize, Serialize};

use super::Installed;
use crate::api::ApiError;
use crate::manager::SessionManager;
use crate::registry::Registry;

type AppState = Arc<SessionManager>;
type ApiResult<T> = Result<Json<T>, ApiError>;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/plugins", get(list))
        .route("/plugins/install", post(install))
        .route("/plugins/link", post(link))
        .route("/plugins/reload", post(reload))
        .route("/plugins/renderers", get(renderers))
        .route("/plugins/scenes", get(scenes))
        .route("/plugins/{id}", delete(uninstall))
        .route("/plugins/{id}/renderer", get(renderer))
        .route("/plugins/{id}/scene", get(scene))
        .route("/plugins/{id}/enable", post(enable))
        .route("/plugins/{id}/disable", post(disable))
        .route("/plugins/{id}/update", post(update))
        .route("/plugins/{id}/hook-runs", get(hook_runs))
        .route("/sessions/{id}/hook-runs", get(session_hook_runs))
}

#[derive(Debug, Serialize)]
pub struct PluginView {
    pub id: String,
    pub name: String,
    pub version: String,
    pub description: String,
    pub dir: String,
    /// `dir` with the home directory as `~`, for display.
    pub short_dir: String,
    pub source: String,
    pub source_url: Option<String>,
    pub enabled: bool,
    /// Its commands are not (or no longer) the ones the user agreed to: nothing of it runs.
    pub needs_review: bool,
    pub digest: String,
    pub commands: Vec<CommandDecl>,
    pub skills: Vec<String>,
    pub presets: Vec<String>,
    /// The manifest's entries (`stickers/cats`).
    pub sticker_packs: Vec<String>,
    pub mcp_servers: Vec<McpView>,
    pub hooks: Vec<HookDecl>,
    pub ui_renderers: Vec<oort_plugins::UiRendererDecl>,
    pub chat_scenes: Vec<oort_plugins::ChatSceneDecl>,
    pub channels: Vec<ChannelDecl>,
    pub triggers: Vec<TriggerView>,
    pub language_servers: Vec<oort_plugins::LanguageServerDecl>,
    /// `@prefix:` mention sources (#252).
    pub context_providers: Vec<oort_plugins::ContextProviderDecl>,
}

/// A path with the home directory as `~`.
pub(super) fn short(dir: &std::path::Path) -> String {
    match std::env::home_dir().and_then(|h| dir.strip_prefix(h).ok().map(|d| d.to_owned())) {
        Some(d) => format!("~/{}", d.display()),
        None => dir.display().to_string(),
    }
}

#[derive(Debug, Serialize)]
pub struct McpView {
    pub name: String,
    pub command: String,
}

#[derive(Debug, Serialize)]
pub struct TriggerView {
    pub id: String,
    pub kind: &'static str,
    pub command: String,
}

impl PluginView {
    fn of(p: &Installed) -> Self {
        let m = &p.plugin.manifest;
        let commands = m.commands();
        let stem = |path: &std::path::PathBuf| {
            let path = if path.ends_with("SKILL.md") {
                path.parent().unwrap_or(path)
            } else {
                path.as_path()
            };
            path.file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default()
        };
        Self {
            id: m.plugin.id.clone(),
            name: m.plugin.name.clone(),
            version: m.plugin.version.clone(),
            description: m.plugin.description.clone(),
            dir: p.plugin.dir.display().to_string(),
            short_dir: short(&p.plugin.dir),
            source: p.record.source.clone(),
            source_url: p.record.source_url.clone(),
            enabled: p.record.enabled,
            needs_review: p.needs_review(),
            digest: p.digest.clone(),
            skills: p.plugin.skill_files.iter().map(stem).collect(),
            presets: p.plugin.presets.iter().map(|p| p.name.clone()).collect(),
            sticker_packs: m.sticker_packs.clone(),
            mcp_servers: m
                .mcp_servers
                .iter()
                .zip(commands.iter().filter(|c| c.section == "mcp_servers"))
                .map(|(s, c)| McpView {
                    name: s.name.clone(),
                    command: c.command.clone(),
                })
                .collect(),
            hooks: m.hooks.clone(),
            ui_renderers: m.ui_renderers.clone(),
            chat_scenes: m.chat_scenes.clone(),
            channels: m.channels.clone(),
            triggers: m
                .triggers
                .iter()
                .map(|t| TriggerView {
                    id: t.id.clone(),
                    kind: t.kind.as_str(),
                    command: t.command.clone(),
                })
                .collect(),
            language_servers: m.language_servers.clone(),
            context_providers: m.context_providers.clone(),
            commands,
        }
    }
}

#[derive(Debug, Serialize)]
struct BrokenView {
    id: String,
    dir: String,
    error: String,
}

#[derive(Debug, Serialize)]
struct ListResponse {
    dir: String,
    plugins: Vec<PluginView>,
    broken: Vec<BrokenView>,
    warnings: Vec<String>,
}

fn view_all(reg: &Registry) -> ListResponse {
    ListResponse {
        dir: reg.plugins.root().display().to_string(),
        plugins: reg
            .plugins
            .installed()
            .iter()
            .map(|p| PluginView::of(p))
            .collect(),
        broken: reg
            .plugins
            .broken()
            .into_iter()
            .map(|b| BrokenView {
                id: b.id,
                dir: b.dir.display().to_string(),
                error: b.error,
            })
            .collect(),
        warnings: reg.plugins.warnings(),
    }
}

fn view(reg: &Registry, id: &str) -> Result<PluginView, ApiError> {
    if let Some(p) = reg.plugins.get(id) {
        return Ok(PluginView::of(&p));
    }
    Err(
        match reg.plugins.broken().into_iter().find(|b| b.id == id) {
            Some(b) => ApiError::BadRequest(format!("plugin `{id}`: {}", b.error)),
            None => ApiError::NotFound(format!("plugin `{id}`")),
        },
    )
}

async fn list(State(m): State<AppState>) -> Json<ListResponse> {
    Json(view_all(m.registry()))
}

async fn reload(State(m): State<AppState>) -> ApiResult<ListResponse> {
    m.registry().reload_plugins().await?;
    Ok(Json(view_all(m.registry())))
}

#[derive(Debug, Deserialize)]
struct InstallRequest {
    url: String,
}

async fn install(
    State(m): State<AppState>,
    Json(req): Json<InstallRequest>,
) -> ApiResult<PluginView> {
    let reg = m.registry();
    let _one = reg.plugins.changing.lock().await;
    let plugin = oort_plugins::clone(reg.plugins.root(), &req.url).await?;
    added(reg, plugin, "git", req.url.trim()).await
}

#[derive(Debug, Deserialize)]
struct LinkRequest {
    path: String,
}

async fn link(State(m): State<AppState>, Json(req): Json<LinkRequest>) -> ApiResult<PluginView> {
    let reg = m.registry();
    let _one = reg.plugins.changing.lock().await;
    let plugin = oort_plugins::load(&crate::fs_api::expand_path(&req.path))?;
    if reg.plugins.get(plugin.id()).is_some() {
        return Err(ApiError::Conflict(format!(
            "plugin `{}` is already installed",
            plugin.id()
        )));
    }
    let dir = plugin.dir.display().to_string();
    added(reg, plugin, "link", &dir).await
}

/// Records a new plugin. It stays off until its commands were reviewed, whatever an earlier
/// plugin of the same id was allowed to do.
async fn added(reg: &Registry, plugin: Plugin, source: &str, url: &str) -> ApiResult<PluginView> {
    let store = &reg.plugins.store;
    store
        .register_plugin(plugin.id(), Some((source, Some(url))))
        .await?;
    store.set_plugin_enabled(plugin.id(), false, None).await?;
    reg.reload_plugins_locked().await?;
    Ok(Json(view(reg, plugin.id())?))
}

#[derive(Debug, Default, Deserialize)]
struct EnableRequest {
    /// [`PluginView::digest`] as the user saw it.
    #[serde(default)]
    digest: Option<String>,
}

async fn enable(
    State(m): State<AppState>,
    Path(id): Path<String>,
    body: axum::body::Bytes,
) -> ApiResult<PluginView> {
    let req: EnableRequest = crate::routes::optional_body(&body)?;
    let reg = m.registry();
    reg.set_plugin_enabled(&id, true, req.digest.as_deref())
        .await?;
    Ok(Json(view(reg, &id)?))
}

async fn disable(State(m): State<AppState>, Path(id): Path<String>) -> ApiResult<PluginView> {
    let reg = m.registry();
    reg.set_plugin_enabled(&id, false, None).await?;
    Ok(Json(view(reg, &id)?))
}

async fn update(State(m): State<AppState>, Path(id): Path<String>) -> ApiResult<PluginView> {
    let reg = m.registry();
    let _one = reg.plugins.changing.lock().await;
    let p = reg
        .plugins
        .get(&id)
        .ok_or_else(|| ApiError::NotFound(format!("plugin `{id}`")))?;
    if p.record.source != "git" {
        return Err(ApiError::BadRequest(format!(
            "plugin `{id}` was not installed from Git; edit its files and reload"
        )));
    }
    let pulled = oort_plugins::pull(&p.plugin.dir).await;
    // Also after a failure: the files may have changed into something unusable.
    reg.reload_plugins_locked().await?;
    pulled?;
    Ok(Json(view(reg, &id)?))
}

async fn uninstall(
    State(m): State<AppState>,
    Path(id): Path<String>,
) -> Result<StatusCode, ApiError> {
    m.registry().uninstall_plugin(&id).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Debug, Serialize)]
struct RendererView {
    plugin_id: String,
    tool: String,
    entry: String,
}

async fn renderers(State(m): State<AppState>) -> Json<Vec<RendererView>> {
    Json(
        m.registry()
            .plugins
            .renderers()
            .into_iter()
            .map(|(plugin_id, r)| RendererView {
                plugin_id,
                tool: r.tool,
                entry: r.entry,
            })
            .collect(),
    )
}

#[derive(Debug, Deserialize)]
struct RendererQuery {
    tool: String,
}

/// Plugin code never runs with Oort's origin, not even when the URL is opened directly, and loads
/// nothing. No policy covers WebRTC, though.
const RENDERER_CSP: &str = "sandbox allow-scripts; default-src 'none'; script-src 'unsafe-inline'; \
     style-src 'unsafe-inline'; img-src data: blob:; font-src data:";

/// The page of a renderer or a chat scene: HTML of a plugin or a bot in a frame of its own.
///
/// A CSP does not keep a page from navigating itself, so `location = "https://…?" + result` would
/// send a tool's result out. It does limit where the frames *in* a page go: here nowhere, since
/// `default-src 'none'` covers `frame-src`. The inner page inherits [`RENDERER_CSP`]. This is not
/// a policy of the web UI, because canvases inherit that one and may embed other sites.
///
/// `script` is Oort's own and runs around that frame.
fn framed_page(html: &str, script: &str) -> String {
    // Without the `<base>`, `#id` links would resolve against Oort's URL and be blocked, too. A
    // `srcdoc` page is in standards mode whatever comes before its doctype.
    let inner = crate::canvas_preview::escape_html(html);
    format!(
        "<!doctype html><html><head><meta charset=\"utf-8\"><style>html,body{{margin:0;height:100%}}\
         iframe{{display:block;width:100%;height:100%;border:0}}</style>{script}</head><body>\
         <iframe sandbox=\"allow-scripts\" srcdoc=\"&lt;base href=&quot;about:srcdoc&quot;&gt;{inner}\"></iframe>\
         </body></html>"
    )
}

/// Hands messages on between the app and the frame, so that a scene talks to its `parent` whether
/// it is built in or a plugin's.
const RELAY: &str = "<script>addEventListener(\"message\",e=>{const f=window[0];\
     if(!f||parent===window)return;if(e.source===f)parent.postMessage(e.data,\"*\");\
     else if(e.source===parent)f.postMessage(e.data,\"*\")})</script>";

/// The page of a chat scene, whoever wrote it.
pub(crate) fn scene_page(html: &str) -> Response {
    framed(html, RELAY)
}

/// Reads `entry` of `plugin`.
async fn read_entry(plugin: &Plugin, entry: &str) -> Result<String, ApiError> {
    let path = oort_plugins::confined(&plugin.dir, entry)?;
    tokio::fs::read_to_string(&path)
        .await
        .map_err(|e| ApiError::Internal(format!("{entry}: {e}")))
}

/// Serves `html` in [`framed_page`].
fn framed(html: &str, script: &str) -> Response {
    let mut res = framed_page(html, script).into_response();
    let h = res.headers_mut();
    h.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/html; charset=utf-8"),
    );
    h.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(RENDERER_CSP),
    );
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    res
}

async fn renderer(
    State(m): State<AppState>,
    Path(id): Path<String>,
    Query(q): Query<RendererQuery>,
) -> Result<Response, ApiError> {
    let missing = || ApiError::NotFound(format!("renderer of `{}`", q.tool));
    let p = m.registry().plugins.active(&id).ok_or_else(missing)?;
    let entry = p
        .plugin
        .manifest
        .ui_renderers
        .iter()
        .find(|r| r.tool == q.tool)
        .map(|r| r.entry.clone())
        .ok_or_else(missing)?;
    Ok(framed(&read_entry(&p.plugin, &entry).await?, ""))
}

#[derive(Debug, Serialize)]
struct SceneView {
    plugin_id: String,
    id: String,
    name: String,
    schedule: Option<String>,
}

async fn scenes(State(m): State<AppState>) -> Json<Vec<SceneView>> {
    Json(
        m.registry()
            .plugins
            .chat_scenes()
            .into_iter()
            .map(|(plugin_id, s)| SceneView {
                plugin_id,
                id: s.id,
                name: s.name,
                schedule: s.schedule,
            })
            .collect(),
    )
}

#[derive(Debug, Deserialize)]
struct SceneQuery {
    id: String,
}

async fn scene(
    State(m): State<AppState>,
    Path(id): Path<String>,
    Query(q): Query<SceneQuery>,
) -> Result<Response, ApiError> {
    let missing = || ApiError::NotFound(format!("chat scene `{}`", q.id));
    let p = m.registry().plugins.active(&id).ok_or_else(missing)?;
    let scenes = &p.plugin.manifest.chat_scenes;
    let s = scenes.iter().find(|s| s.id == q.id).ok_or_else(missing)?;
    Ok(scene_page(&read_entry(&p.plugin, &s.entry).await?))
}

#[derive(Debug, Deserialize)]
struct RunsQuery {
    #[serde(default)]
    limit: Option<i64>,
}

async fn hook_runs(
    State(m): State<AppState>,
    Path(id): Path<String>,
    Query(q): Query<RunsQuery>,
) -> ApiResult<Vec<PluginHookRun>> {
    let limit = q.limit.unwrap_or(20).clamp(1, 200);
    Ok(Json(
        m.registry()
            .plugins
            .store
            .list_hook_runs(&id, limit)
            .await?,
    ))
}

async fn session_hook_runs(
    State(m): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<Vec<PluginHookRun>> {
    Ok(Json(
        m.registry().plugins.store.session_hook_runs(&id).await?,
    ))
}

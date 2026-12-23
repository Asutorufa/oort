//! - `POST /api/webhooks/{id}`          — where events arrive
//! - `GET/POST /api/triggers`, `PATCH/DELETE /api/triggers/{id}`
//! - `POST /api/triggers/{id}/test`     — a poll now; for webhooks, what a payload would do
//! - `GET  /api/triggers/{id}/deliveries`

use std::collections::BTreeMap;
use std::sync::Arc;

use axum::Router;
use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, Json, Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, patch, post};
use oort_storage::automation::{Trigger, TriggerDelivery, TriggerInput};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::dispatch::Incoming;
use super::expr::{self, Origin};
use super::verify;
use crate::api::ApiError;
use crate::automation::model::ModelChoice;
use crate::automation::schedules::merged;
use crate::automation::{check_limits, check_policy, nonempty};
use crate::manager::SessionManager;

type AppState = Arc<SessionManager>;
type ApiResult<T> = Result<Json<T>, ApiError>;

/// GitHub sends up to 25 MB; issues and pull requests are far below this.
const MAX_BODY: usize = 5 * 1024 * 1024;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route(
            "/webhooks/{id}",
            post(webhook).layer(DefaultBodyLimit::max(MAX_BODY)),
        )
        .route("/triggers", get(list).post(create))
        .route("/triggers/{id}", patch(update).delete(remove))
        .route("/triggers/{id}/test", post(test))
        .route("/triggers/{id}/deliveries", get(deliveries))
}

async fn webhook(
    State(m): State<AppState>,
    Path(id): Path<String>,
    Query(query): Query<BTreeMap<String, String>>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let t = m.registry().triggers.get_trigger(&id).await?;
    if t.kind != "webhook" {
        return Err(ApiError::NotFound(id));
    }
    verify::verify(&t, &headers, &body)?;
    if !t.enabled {
        return Err(ApiError::Conflict(format!("trigger `{id}` is off")));
    }
    let payload = payload(&headers, &body)?;
    let mut incoming = Incoming::new(&headers, json!(query), payload);
    if t.auth_kind == "plugin" {
        // The plugin checks the request, so it needs all of it.
        incoming.headers = headers
            .iter()
            .filter_map(|(k, v)| Some((k.to_string(), v.to_str().ok()?.to_string())))
            .collect::<BTreeMap<_, _>>()
            .into_iter()
            .map(|(k, v)| (k, Value::from(v)))
            .collect::<serde_json::Map<_, _>>()
            .into();
        incoming.query["_raw_body"] = String::from_utf8_lossy(&body).into();
    }
    let event = m.normalize(&t, &incoming).await?;
    let d = m.accept(&t, event).await?;
    let answer = json!({ "delivery_id": d.id, "status": d.status });
    Ok((StatusCode::ACCEPTED, Json(answer)).into_response())
}

/// JSON, also inside a form field (GitHub's `application/x-www-form-urlencoded` webhooks).
fn payload(headers: &HeaderMap, body: &[u8]) -> Result<Value, ApiError> {
    if body.iter().all(u8::is_ascii_whitespace) {
        return Ok(Value::Null);
    }
    let bad = |e: serde_json::Error| ApiError::BadRequest(format!("the body is not JSON: {e}"));
    let form = headers
        .get(axum::http::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.starts_with("application/x-www-form-urlencoded"));
    if form {
        let fields: BTreeMap<String, String> =
            url::form_urlencoded::parse(body).into_owned().collect();
        return match fields.get("payload") {
            Some(p) => serde_json::from_str(p).map_err(bad),
            None => Ok(json!(fields)),
        };
    }
    serde_json::from_slice(body).map_err(bad)
}

// ----- management ----------------------------------------------------------------------------

#[derive(Debug, Serialize)]
struct TriggerView {
    #[serde(flatten)]
    trigger: Trigger,
    /// `{public or request base}/api/webhooks/{id}`.
    endpoint_url: String,
    /// `--public-url` is set.
    public: bool,
    /// The header credentials are read from.
    effective_header: String,
    /// The secret can be read.
    secret_ready: bool,
    /// False for a trigger of a plugin that is off or needs a review.
    available: bool,
    plugin_name: Option<String>,
    command: Option<String>,
    events: Vec<String>,
    write_back: bool,
}

fn view(m: &AppState, mut t: Trigger) -> TriggerView {
    let reg = m.registry();
    let plugin = m.trigger_plugin(&t);
    let decl = plugin.as_ref().ok().and_then(Option::as_ref);
    let secret_ready = t.auth_kind == "plugin"
        || t.secret_ref
            .as_deref()
            .is_some_and(|s| oort_agent::secret::resolve(s).is_ok_and(|s| !s.is_empty()));
    TriggerView {
        endpoint_url: format!("{}/api/webhooks/{}", reg.public_base_url(), t.id),
        public: reg.public_url.is_some(),
        effective_header: verify::header_of(&t).0,
        secret_ready,
        available: plugin.is_ok(),
        plugin_name: decl.map(|(p, _)| p.plugin.manifest.plugin.name.clone()),
        command: decl.map(|(_, d)| d.command.clone()),
        events: decl.map(|(_, d)| d.events.clone()).unwrap_or_default(),
        write_back: decl.is_some_and(|(_, d)| d.write_back),
        trigger: {
            t.secret_ref = t.secret_ref.as_deref().map(oort_agent::secret::mask);
            t
        },
    }
}

async fn list(State(m): State<AppState>) -> ApiResult<Vec<TriggerView>> {
    let all = m.registry().triggers.list_triggers().await?;
    Ok(Json(all.into_iter().map(|t| view(&m, t)).collect()))
}

/// What the user may set. `PATCH` sends any part of it.
#[derive(Debug, Deserialize)]
struct TriggerBody {
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    name: Option<String>,
    #[serde(default = "yes")]
    enabled: bool,
    #[serde(default = "bearer")]
    auth_kind: String,
    #[serde(default)]
    auth_header: Option<String>,
    #[serde(default)]
    auth_prefix: Option<String>,
    #[serde(default)]
    secret_ref: Option<String>,
    #[serde(default)]
    filter_expr: Option<String>,
    #[serde(default)]
    entity_key_expr: Option<String>,
    #[serde(default)]
    dedup_key_expr: Option<String>,
    #[serde(default)]
    prompt_template: String,
    #[serde(default)]
    query: Option<String>,
    #[serde(default)]
    interval_secs: Option<i64>,
    #[serde(default)]
    project_id: Option<String>,
    #[serde(default = "fixed")]
    project_routing: String,
    #[serde(default)]
    routing_project_ids: Option<Vec<String>>,
    #[serde(default)]
    routing_instructions: Option<String>,
    #[serde(default = "worktree")]
    session_mode: String,
    #[serde(default = "yes")]
    reuse_session_for_entity: bool,
    #[serde(default)]
    preset_id: Option<String>,
    #[serde(default)]
    driver: Option<String>,
    #[serde(default)]
    provider_id: Option<String>,
    #[serde(default)]
    model: Option<String>,
    #[serde(default = "rules")]
    tool_policy: String,
    #[serde(default = "fifty")]
    max_turns: i64,
    #[serde(default)]
    max_budget_usd: Option<f64>,
    #[serde(default = "two")]
    max_concurrent: i64,
    #[serde(default)]
    cooldown_secs: i64,
    #[serde(default = "yes")]
    auto_run: bool,
}

fn yes() -> bool {
    true
}
fn bearer() -> String {
    "bearer".into()
}
fn fixed() -> String {
    "fixed".into()
}
fn worktree() -> String {
    "worktree".into()
}
fn rules() -> String {
    "approval_rules".into()
}
fn fifty() -> i64 {
    50
}
fn two() -> i64 {
    2
}

impl TriggerBody {
    /// `current`: the trigger being changed; what makes it what it is stays.
    async fn check(
        self,
        m: &AppState,
        current: Option<&Trigger>,
    ) -> Result<TriggerInput, ApiError> {
        let bad = ApiError::BadRequest;
        let reg = m.registry();
        let plugin = current.is_some_and(|c| c.source == "plugin");
        let poll = current.is_some_and(|c| c.kind == "poll");
        let name = nonempty(self.name)
            .or_else(|| nonempty(self.id))
            .ok_or_else(|| bad("`name` must not be empty".into()))?;
        if !plugin && !["bearer", "hmac-sha256"].contains(&self.auth_kind.as_str()) {
            return Err(bad(format!("unknown auth_kind `{}`", self.auth_kind)));
        }
        let secret_ref = oort_agent::secret::merge(
            current.and_then(|c| c.secret_ref.as_deref()),
            self.secret_ref.as_deref().map(str::trim),
        )
        .filter(|s| !s.is_empty());
        // An endpoint anyone can start agents with must not exist.
        let needs_secret = !poll && self.auth_kind != "plugin" && self.enabled;
        if needs_secret && secret_ref.is_none() {
            return Err(bad(
                "a webhook needs a secret (`env:NAME` or a value)".into()
            ));
        }
        let auth_header = nonempty(self.auth_header);
        if let Some(h) = &auth_header {
            axum::http::HeaderName::from_bytes(h.as_bytes())
                .map_err(|_| bad(format!("invalid header name `{h}`")))?;
        }
        let filter_expr = nonempty(self.filter_expr);
        if let Some(f) = &filter_expr {
            expr::check_filter(f).map_err(|e| bad(format!("filter: {e}")))?;
        }
        let (entity, dedup) = (
            nonempty(self.entity_key_expr),
            nonempty(self.dedup_key_expr),
        );
        for k in entity.iter().chain(&dedup) {
            expr::check_key(k).map_err(|e| bad(format!("key: {e}")))?;
        }
        expr::check_template(&self.prompt_template).map_err(|e| bad(format!("prompt: {e}")))?;
        if !plugin && self.prompt_template.trim().is_empty() {
            return Err(bad("`prompt_template` must not be empty".into()));
        }
        if !["worktree", "new_session"].contains(&self.session_mode.as_str()) {
            return Err(bad(format!("unknown session_mode `{}`", self.session_mode)));
        }
        check_policy(&self.tool_policy)?;
        check_limits(self.max_turns, self.max_budget_usd)?;
        if !(1..=20).contains(&self.max_concurrent) {
            return Err(bad("`max_concurrent` must be 1-20".into()));
        }
        if !(0..=86_400).contains(&self.cooldown_secs) {
            return Err(bad("`cooldown_secs` must be 0-86400".into()));
        }
        if poll
            && self
                .interval_secs
                .is_none_or(|s| !(10..=86_400).contains(&s))
        {
            return Err(bad("`interval_secs` must be 10-86400".into()));
        }
        let project_id = nonempty(self.project_id);
        // One that is gone must not keep the trigger from being switched off.
        if let Some(id) = project_id.as_ref().filter(|_| self.enabled) {
            reg.projects.get_project(id).await?;
        }
        let auto = match self.project_routing.as_str() {
            "fixed" => false,
            "auto" => true,
            other => return Err(bad(format!("unknown project_routing `{other}`"))),
        };
        let mut routing_ids: Vec<String> = self
            .routing_project_ids
            .unwrap_or_default()
            .into_iter()
            .filter_map(|id| nonempty(Some(id)))
            .collect();
        routing_ids.sort();
        routing_ids.dedup();
        if self.enabled {
            for id in &routing_ids {
                reg.projects.get_project(id).await?;
            }
        }
        let routing_instructions = nonempty(self.routing_instructions);
        if routing_instructions
            .as_ref()
            .is_some_and(|r| r.chars().count() > 4000)
        {
            return Err(bad(
                "`routing_instructions` must be at most 4000 characters".into(),
            ));
        }
        let preset_id = nonempty(self.preset_id);
        let preset_root = match &preset_id {
            Some(id) => reg.config.get_preset(id).await?.workspace_root,
            None => None,
        };
        // A plugin can name the project with each event, and an `auto` trigger falls back to a
        // new session when it chooses none.
        if self.enabled
            && !plugin
            && !auto
            && self.session_mode == "worktree"
            && project_id.is_none()
            && preset_root.is_none()
        {
            return Err(bad(
                "worktree sessions need a target project (or a preset with a workspace)".into(),
            ));
        }
        let driver = nonempty(self.driver).filter(|d| d != "native");
        if let Some(id) = &driver {
            reg.acp_agents.get_acp_agent(id).await?;
        }
        let choice = ModelChoice::new(self.provider_id, self.model);
        if self.enabled {
            choice.resolve(reg).await?;
        }
        Ok(TriggerInput {
            name,
            enabled: self.enabled,
            source: current.map_or("generic".into(), |c| c.source.clone()),
            plugin_id: current.and_then(|c| c.plugin_id.clone()),
            plugin_trigger_id: current.and_then(|c| c.plugin_trigger_id.clone()),
            kind: current.map_or("webhook".into(), |c| c.kind.clone()),
            // How a plugin's requests are verified is part of the plugin.
            auth_kind: match current.filter(|_| plugin) {
                Some(c) => c.auth_kind.clone(),
                None => self.auth_kind,
            },
            auth_header,
            // Spaces count: `Bearer `.
            auth_prefix: self.auth_prefix,
            secret_ref,
            filter_expr,
            entity_key_expr: entity,
            dedup_key_expr: dedup,
            prompt_template: self.prompt_template,
            query: nonempty(self.query),
            interval_secs: self.interval_secs,
            project_id,
            project_routing: self.project_routing,
            routing_project_ids: Some(routing_ids).filter(|ids| !ids.is_empty()),
            routing_instructions,
            session_mode: self.session_mode,
            reuse_session_for_entity: self.reuse_session_for_entity,
            preset_id,
            driver,
            provider_id: choice.provider_id,
            model: choice.model,
            tool_policy: self.tool_policy,
            max_turns: self.max_turns,
            max_budget_usd: self.max_budget_usd,
            max_concurrent: self.max_concurrent,
            cooldown_secs: self.cooldown_secs,
            auto_run: self.auto_run,
        })
    }
}

async fn create(
    State(m): State<AppState>,
    Json(body): Json<TriggerBody>,
) -> ApiResult<TriggerView> {
    let id = body.id.clone().unwrap_or_default().trim().to_string();
    if !oort_plugins::valid_id(&id) {
        return Err(ApiError::BadRequest(
            "`id` must be 1-64 lowercase letters, digits and -".into(),
        ));
    }
    let input = body.check(&m, None).await?;
    let t = m.registry().triggers.create_trigger(&id, &input).await?;
    Ok(Json(view(&m, t)))
}

async fn update(
    State(m): State<AppState>,
    Path(id): Path<String>,
    Json(patch): Json<Value>,
) -> ApiResult<TriggerView> {
    let store = &m.registry().triggers;
    let current = store.get_trigger(&id).await?;
    let body: TriggerBody = merged(&current, patch)?;
    let t = store
        .update_trigger(&id, &body.check(&m, Some(&current)).await?)
        .await?;
    Ok(Json(view(&m, t)))
}

async fn remove(State(m): State<AppState>, Path(id): Path<String>) -> Result<StatusCode, ApiError> {
    let store = &m.registry().triggers;
    let t = store.get_trigger(&id).await?;
    if let Some(p) = t
        .plugin_id
        .filter(|p| m.registry().plugins.get(p).is_some())
    {
        return Err(ApiError::Conflict(format!(
            "this trigger belongs to plugin `{p}`: switch it off, or uninstall the plugin"
        )));
    }
    store.delete_trigger(&id).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Debug, Default, Deserialize)]
struct TestRequest {
    #[serde(default)]
    payload: Option<Value>,
    #[serde(default)]
    headers: Option<BTreeMap<String, String>>,
}

#[derive(Debug, Default, Serialize)]
struct TestResponse {
    /// `dispatch`, `ignore` or `polled`.
    action: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    events: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    entity_key: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    dedup_key: Option<String>,
    /// The message a session would get.
    #[serde(skip_serializing_if = "Option::is_none")]
    prompt: Option<String>,
}

/// Starts no session for webhooks: it shows what the payload would do.
async fn test(
    State(m): State<AppState>,
    Path(id): Path<String>,
    body: Bytes,
) -> ApiResult<TestResponse> {
    let req: TestRequest = crate::routes::optional_body(&body)?;
    let t = m.registry().triggers.get_trigger(&id).await?;
    if t.kind == "poll" {
        return Ok(Json(TestResponse {
            action: "polled",
            events: Some(m.poll(&t).await?),
            ..Default::default()
        }));
    }
    if t.auth_kind != "plugin" {
        let secret = t.secret_ref.as_deref().unwrap_or_default();
        oort_agent::secret::resolve(secret)
            .ok()
            .filter(|s| !s.is_empty())
            .ok_or_else(|| ApiError::Conflict("the trigger's secret is not set".into()))?;
    }
    let headers: BTreeMap<String, String> = req
        .headers
        .unwrap_or_default()
        .into_iter()
        .map(|(k, v)| (k.to_ascii_lowercase(), v))
        .collect();
    let incoming = Incoming {
        headers: json!(headers),
        query: json!({}),
        payload: req.payload.unwrap_or_else(|| json!({})),
    };
    let Some(e) = m.normalize(&t, &incoming).await? else {
        return Ok(Json(TestResponse {
            action: "ignore",
            ..Default::default()
        }));
    };
    let origin = Origin {
        source: t.plugin_id.as_deref().unwrap_or(&t.id),
        delivery: "test",
        entity: e.entity_key.as_deref(),
    };
    Ok(Json(TestResponse {
        action: "dispatch",
        prompt: Some(expr::frame(&e.instructions, &e.data, &origin)),
        entity_key: e.entity_key,
        dedup_key: e.dedup_key,
        events: None,
    }))
}

#[derive(Debug, Deserialize)]
struct DeliveriesQuery {
    #[serde(default)]
    limit: Option<i64>,
}

async fn deliveries(
    State(m): State<AppState>,
    Path(id): Path<String>,
    Query(q): Query<DeliveriesQuery>,
) -> ApiResult<Vec<TriggerDelivery>> {
    let limit = q.limit.unwrap_or(30).clamp(1, 200);
    Ok(Json(
        m.registry().triggers.list_deliveries(&id, limit).await?,
    ))
}

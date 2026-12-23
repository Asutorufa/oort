//! `/api/notifications*` and `/api/channels*`.

use std::convert::Infallible;
use std::sync::Arc;

use axum::Router;
use axum::extract::{Json, Path, Query, State};
use axum::http::StatusCode;
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::routing::{delete, get, post, put};
use futures_util::Stream;
use oort_channels::adapter::{
    self, ChannelError, ChannelTarget, KindInfo, LOOPBACK, LoopbackRecord, WEB,
};
use oort_channels::event::InboundEvent;
use oort_channels::rules::{ChatPolicy, Rules, mask_config, merge_config};
use oort_storage::notifications::{
    ChannelBinding, ChannelInput, ChannelRecord, NotificationCounts, NotificationFilter,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::broadcast::error::RecvError;

use super::inbound::{self, InboundOutcome};
use super::runtime::RuntimeView;
use super::{CenterEvent, NotificationView, OutboundMessage};
use crate::api::ApiError;
use crate::manager::SessionManager;

type AppState = Arc<SessionManager>;
type ApiResult<T> = Result<Json<T>, ApiError>;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/notifications", get(list).delete(clear))
        .route("/notifications/events", get(events))
        .route("/notifications/read-all", post(read_all))
        .route("/notifications/focus", put(focus))
        .route("/notifications/{id}", delete(remove))
        .route("/notifications/{id}/read", post(read))
        .route("/notifications/{id}/approve", post(approve))
        .route("/notifications/{id}/deny", post(deny))
        .route("/channels", get(list_channels).post(create_channel))
        .route("/channels/kinds", get(kinds))
        .route(
            "/channels/{id}",
            get(get_channel).patch(patch_channel).delete(delete_channel),
        )
        .route("/channels/{id}/test", post(test_channel))
        .route("/channels/{id}/bindings", get(bindings))
        .route("/channels/{id}/bindings/{binding}", delete(unbind))
        .route("/channels/{id}/inbound", post(inbound))
        .route("/channels/{id}/outbox", get(outbox))
        .merge(super::webhook::routes())
}

// ----- notifications -------------------------------------------------------------------------

#[derive(Debug, Default, Deserialize)]
struct ListQuery {
    /// `all` (default), `unread` or `approval`.
    #[serde(default)]
    filter: Option<String>,
    #[serde(default)]
    limit: Option<i64>,
    /// `created_at` of the last item of the previous page.
    #[serde(default)]
    before: Option<i64>,
}

#[derive(Debug, Serialize)]
struct ListResponse {
    items: Vec<NotificationView>,
    counts: NotificationCounts,
}

async fn list(State(m): State<AppState>, Query(q): Query<ListQuery>) -> ApiResult<ListResponse> {
    let filter = match q.filter.as_deref().unwrap_or("all") {
        "all" => NotificationFilter::All,
        "unread" => NotificationFilter::Unread,
        "approval" => NotificationFilter::Approval,
        other => return Err(ApiError::BadRequest(format!("unknown filter `{other}`"))),
    };
    let hub = &m.registry().channels;
    let items = hub
        .notes
        .list_notifications(filter, q.limit.unwrap_or(50), q.before)
        .await?;
    Ok(Json(ListResponse {
        items: items.into_iter().map(Into::into).collect(),
        counts: hub.notes.notification_counts().await?,
    }))
}

async fn read(State(m): State<AppState>, Path(id): Path<String>) -> ApiResult<NotificationView> {
    let hub = &m.registry().channels;
    let n = hub.notes.mark_notification_read(&id).await?;
    hub.updated(vec![n.clone()]).await;
    Ok(Json(n.into()))
}

async fn read_all(State(m): State<AppState>) -> ApiResult<NotificationCounts> {
    let hub = &m.registry().channels;
    hub.notes.mark_all_notifications_read().await?;
    hub.reset().await;
    Ok(Json(hub.notes.notification_counts().await?))
}

async fn remove(State(m): State<AppState>, Path(id): Path<String>) -> Result<StatusCode, ApiError> {
    let hub = &m.registry().channels;
    hub.notes.delete_notification(&id).await?;
    hub.removed(vec![id]).await;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Debug, Deserialize)]
struct ClearQuery {
    #[serde(default)]
    read_only: bool,
}

/// `DELETE /api/notifications?read_only=true` (`Clear read`).
async fn clear(State(m): State<AppState>, Query(q): Query<ClearQuery>) -> ApiResult<Value> {
    if !q.read_only {
        return Err(ApiError::BadRequest(
            "only `read_only=true` is supported".into(),
        ));
    }
    let hub = &m.registry().channels;
    let ids = hub.notes.delete_read_notifications().await?;
    hub.removed(ids.clone()).await;
    Ok(Json(json!({ "removed": ids })))
}

async fn approve(
    State(m): State<AppState>,
    Path(id): Path<String>,
) -> Result<StatusCode, ApiError> {
    inbound::answer_approval(&m, &id, true, "the Notification Center").await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn deny(State(m): State<AppState>, Path(id): Path<String>) -> Result<StatusCode, ApiError> {
    inbound::answer_approval(&m, &id, false, "the Notification Center").await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct FocusRequest {
    /// One per browser tab.
    client_id: String,
    #[serde(default)]
    session_id: Option<String>,
    visible: bool,
}

/// `PUT /api/notifications/focus`: the session a tab shows in the foreground. It counts for 75 s
/// unless said again, and ends with the tab's event stream.
async fn focus(
    State(m): State<AppState>,
    Json(req): Json<FocusRequest>,
) -> Result<StatusCode, ApiError> {
    if req.client_id.is_empty() || req.client_id.len() > 100 {
        return Err(ApiError::BadRequest(
            "`client_id` must be 1-100 characters".into(),
        ));
    }
    m.registry()
        .channels
        .set_focus(&req.client_id, req.session_id.as_deref(), req.visible);
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Debug, Default, Deserialize)]
struct EventsQuery {
    #[serde(default)]
    client_id: Option<String>,
}

/// Forgets a tab's focus when its event stream ends.
struct FocusGuard(AppState, Option<String>);

impl Drop for FocusGuard {
    fn drop(&mut self) {
        if let Some(client) = &self.1 {
            self.0.registry().channels.set_focus(client, None, false);
        }
    }
}

/// `GET /api/notifications/events`: `reset` with the counts first, then every change.
async fn events(
    State(m): State<AppState>,
    Query(q): Query<EventsQuery>,
) -> Sse<impl Stream<Item = Result<Event, Infallible>>> {
    let guard = FocusGuard(m.clone(), q.client_id);
    let hub = &m.registry().channels;
    let rx = hub.subscribe();
    let counts = hub.notes.notification_counts().await.unwrap_or_default();
    let first = CenterEvent::Reset { counts };
    let closing = m.closing();
    let json = |e: &CenterEvent| Ok(Event::default().json_data(e).unwrap_or_default());
    let stream = futures_util::stream::unfold(
        (Some(first), rx, guard),
        move |(first, mut rx, g)| async move {
            if let Some(e) = first {
                return Some((json(&e), (None, rx, g)));
            }
            match rx.recv().await {
                Ok(e) => Some((json(&e), (None, rx, g))),
                // Missed some: the client reloads on `reset`.
                Err(RecvError::Lagged(_)) => {
                    let counts =
                        g.0.registry()
                            .channels
                            .notes
                            .notification_counts()
                            .await
                            .unwrap_or_default();
                    Some((json(&CenterEvent::Reset { counts }), (None, rx, g)))
                }
                Err(RecvError::Closed) => None,
            }
        },
    );
    use futures_util::StreamExt;
    Sse::new(stream.take_until(closing.cancelled_owned())).keep_alive(KeepAlive::default())
}

// ----- channels ------------------------------------------------------------------------------

/// A channel as the API shows it: secrets masked, JSON columns parsed.
#[derive(Debug, Serialize)]
struct ChannelView {
    id: String,
    name: String,
    kind: String,
    mode: String,
    enabled: bool,
    config: Value,
    rules: Rules,
    chat_policy: ChatPolicy,
    /// `healthy`, or why it cannot deliver.
    health: String,
    /// The plugin process of a plugin channel.
    #[serde(skip_serializing_if = "Option::is_none")]
    runtime: Option<RuntimeView>,
    binding_count: usize,
    /// Where its platform sends requests, for kinds with the `webhook` capability.
    #[serde(skip_serializing_if = "Option::is_none")]
    webhook_url: Option<String>,
    created_at: i64,
    updated_at: i64,
}

fn all_kinds(m: &SessionManager) -> Vec<KindInfo> {
    adapter::kinds(super::active(&m.registry().plugins.installed()))
}

fn schema_of(kinds: &[KindInfo], kind: &str) -> Value {
    kinds
        .iter()
        .find(|k| k.kind == kind)
        .map(|k| k.config_schema.clone())
        .unwrap_or(Value::Null)
}

async fn view(m: &SessionManager, kinds: &[KindInfo], rec: ChannelRecord) -> ChannelView {
    let hub = &m.registry().channels;
    let runtime = hub.runtime.view(&rec.id);
    let builtin = rec.kind == WEB || rec.kind == LOOPBACK;
    let health = match (&runtime, hub.adapter(&rec)) {
        (_, _) if !builtin && !kinds.iter().any(|k| k.kind == rec.kind && k.available) => {
            ChannelError::Unavailable(rec.kind.clone()).to_string()
        }
        (_, _) if !builtin && !rec.enabled => "stopped".to_string(),
        (Some(r), _) => r.detail.clone(),
        (None, _) if rec.kind == WEB => "healthy".to_string(),
        (None, Ok(_)) => "healthy".to_string(),
        (None, Err(e)) => e,
    };
    let stored: Value = serde_json::from_str(&rec.config_json).unwrap_or(json!({}));
    let binding_count = hub
        .store
        .list_bindings(&rec.id)
        .await
        .map_or(0, |b| b.len());
    ChannelView {
        config: mask_config(&schema_of(kinds, &rec.kind), &stored),
        rules: Rules::parse(&rec.rules_json),
        chat_policy: ChatPolicy::parse(&rec.chat_policy_json),
        health,
        runtime,
        binding_count,
        webhook_url: kinds
            .iter()
            .any(|k| k.kind == rec.kind && k.capabilities.webhook)
            .then(|| super::webhook::url(m, &rec.id)),
        id: rec.id,
        name: rec.name,
        kind: rec.kind,
        mode: rec.mode,
        enabled: rec.enabled,
        created_at: rec.created_at,
        updated_at: rec.updated_at,
    }
}

async fn kinds(State(m): State<AppState>) -> ApiResult<Vec<KindInfo>> {
    Ok(Json(all_kinds(&m)))
}

async fn list_channels(State(m): State<AppState>) -> ApiResult<Vec<ChannelView>> {
    let kinds = all_kinds(&m);
    let mut out = Vec::new();
    for rec in m.registry().channels.store.list_channels().await? {
        out.push(view(&m, &kinds, rec).await);
    }
    Ok(Json(out))
}

async fn load(m: &SessionManager, id: &str) -> Result<ChannelRecord, ApiError> {
    m.registry()
        .channels
        .store
        .get_channel(id)
        .await?
        .ok_or_else(|| ApiError::NotFound(format!("channel {id}")))
}

async fn get_channel(State(m): State<AppState>, Path(id): Path<String>) -> ApiResult<ChannelView> {
    let rec = load(&m, &id).await?;
    Ok(Json(view(&m, &all_kinds(&m), rec).await))
}

/// `POST /api/channels`; on `PATCH` every field is optional.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ChannelRequest {
    name: Option<String>,
    kind: Option<String>,
    mode: Option<String>,
    enabled: Option<bool>,
    config: Option<Value>,
    rules: Option<Value>,
    chat_policy: Option<Value>,
}

/// Applies `req` over `rec` (a new channel when `rec` is `None`) and checks the result.
pub(super) fn merged(
    kinds: &[KindInfo],
    rec: Option<&ChannelRecord>,
    req: ChannelRequest,
) -> Result<ChannelInput, ApiError> {
    let bad = |s: String| ApiError::BadRequest(s);
    let kind = match (rec, &req.kind) {
        (Some(r), Some(k)) if *k != r.kind => return Err(bad("the kind cannot change".into())),
        (Some(r), _) => r.kind.clone(),
        (None, Some(k)) => k.trim().to_string(),
        (None, None) => return Err(bad("`kind` is required".into())),
    };
    let gone;
    let info = match (kinds.iter().find(|k| k.kind == kind && k.available), rec) {
        (Some(info), _) => info,
        // Its plugin is off or gone: the channel can still be renamed, paused or deleted.
        (None, Some(_)) => {
            gone = adapter::orphan_kind(&kind);
            &gone
        }
        (None, None) => {
            return Err(bad(format!(
                "{}; choose another kind",
                ChannelError::Unavailable(kind.clone())
            )));
        }
    };
    if rec.is_none() && kind == WEB {
        return Err(bad("there is one Web Notification Center".into()));
    }
    let web = kind == WEB;
    let name = req
        .name
        .map(|n| n.trim().to_string())
        .or_else(|| rec.map(|r| r.name.clone()))
        .unwrap_or_else(|| info.name.clone());
    if name.is_empty() || name.chars().count() > 80 || (web && rec.is_some_and(|r| r.name != name))
    {
        return Err(bad(
            "the name must be 1-80 characters (the inbox keeps its own)".into(),
        ));
    }
    let mode = req
        .mode
        .or_else(|| rec.map(|r| r.mode.clone()))
        .unwrap_or_else(|| "notify_only".into());
    if !info.modes.contains(&mode.as_str()) {
        return Err(bad(format!("`{kind}` channels cannot be `{mode}`")));
    }
    let rules = match req.rules {
        Some(v) => serde_json::from_value::<Rules>(v).map_err(|e| bad(format!("rules: {e}")))?,
        None => rec.map(|r| Rules::parse(&r.rules_json)).unwrap_or_default(),
    };
    rules.validate().map_err(bad)?;
    let policy = match req.chat_policy {
        Some(v) => {
            serde_json::from_value::<ChatPolicy>(v).map_err(|e| bad(format!("chat_policy: {e}")))?
        }
        None => rec
            .map(|r| ChatPolicy::parse(&r.chat_policy_json))
            .unwrap_or_default(),
    };
    policy.validate().map_err(bad)?;
    let stored: Value = rec
        .and_then(|r| serde_json::from_str(&r.config_json).ok())
        .unwrap_or(json!({}));
    let config = match req.config {
        Some(v) => merge_config(&info.config_schema, &stored, &v).map_err(bad)?,
        None => stored,
    };
    Ok(ChannelInput {
        name,
        kind,
        mode,
        enabled: req.enabled.or(rec.map(|r| r.enabled)).unwrap_or(true),
        config_json: config.to_string(),
        rules_json: json_text(&rules),
        chat_policy_json: json_text(&policy),
    })
}

/// Key-sorted JSON text of a typed value.
fn json_text<T: Serialize>(v: &T) -> String {
    serde_json::to_value(v)
        .map(|v| v.to_string())
        .unwrap_or_default()
}

async fn create_channel(
    State(m): State<AppState>,
    Json(req): Json<ChannelRequest>,
) -> ApiResult<ChannelView> {
    let kinds = all_kinds(&m);
    let input = merged(&kinds, None, req)?;
    let rec = m
        .registry()
        .channels
        .store
        .create_channel(&crate::new_id(), &input)
        .await?;
    super::runtime::reconcile(&m).await;
    Ok(Json(view(&m, &kinds, rec).await))
}

async fn patch_channel(
    State(m): State<AppState>,
    Path(id): Path<String>,
    Json(req): Json<ChannelRequest>,
) -> ApiResult<ChannelView> {
    let kinds = all_kinds(&m);
    let rec = load(&m, &id).await?;
    let input = merged(&kinds, Some(&rec), req)?;
    let rec = m
        .registry()
        .channels
        .store
        .update_channel(&id, &input)
        .await?;
    super::runtime::reconcile(&m).await;
    Ok(Json(view(&m, &kinds, rec).await))
}

async fn delete_channel(
    State(m): State<AppState>,
    Path(id): Path<String>,
) -> Result<StatusCode, ApiError> {
    let hub = &m.registry().channels;
    hub.store.delete_channel(&id).await?;
    hub.outbox.forget(&id);
    super::runtime::reconcile(&m).await;
    oort_channels::files::remove_staging(&super::media::staging_dir(&m, &id));
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Debug, Serialize)]
struct TestResult {
    ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

/// `Send test`: a test notification in the inbox, or a test message through the adapter.
async fn test_channel(State(m): State<AppState>, Path(id): Path<String>) -> ApiResult<TestResult> {
    let rec = load(&m, &id).await?;
    let hub = &m.registry().channels;
    if rec.kind == WEB {
        let new = oort_storage::notifications::NewNotification {
            id: crate::new_id(),
            session_id: None,
            event_type: "test".into(),
            severity: "info".into(),
            title: "Test notification".into(),
            body: "The Web Notification Center works.".into(),
            payload_json: "{}".into(),
        };
        let n = hub.notes.insert_notification(&new).await?;
        hub.created(n).await;
        return Ok(Json(TestResult {
            ok: true,
            error: None,
        }));
    }
    // A process that was just started or changed gets to finish `init`.
    hub.runtime
        .settle(&rec.id, std::time::Duration::from_secs(10))
        .await;
    let adapter = match hub.adapter(&rec) {
        Ok(a) => a,
        Err(e) => {
            return Ok(Json(TestResult {
                ok: false,
                error: Some(e),
            }));
        }
    };
    let config: Value = serde_json::from_str(&rec.config_json).unwrap_or(json!({}));
    let msg = OutboundMessage {
        target: ChannelTarget {
            chat_id: config
                .get("chat_id")
                .and_then(Value::as_str)
                .unwrap_or("default")
                .to_string(),
            ..Default::default()
        },
        title: "Test notification".into(),
        text: format!("{} is connected to Oort.", rec.name),
        severity: "info".into(),
        ..Default::default()
    };
    let timeout = std::time::Duration::from_secs(10);
    let r = tokio::time::timeout(timeout, async {
        adapter.health_check().await?;
        adapter.send(&msg).await
    })
    .await;
    Ok(Json(match r {
        Ok(Ok(_)) => TestResult {
            ok: true,
            error: None,
        },
        Ok(Err(e)) => TestResult {
            ok: false,
            error: Some(e.to_string()),
        },
        Err(_) => TestResult {
            ok: false,
            error: Some("the channel did not answer in time".into()),
        },
    }))
}

async fn bindings(
    State(m): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<Vec<ChannelBinding>> {
    load(&m, &id).await?;
    Ok(Json(m.registry().channels.store.list_bindings(&id).await?))
}

async fn unbind(
    State(m): State<AppState>,
    Path((id, binding)): Path<(String, String)>,
) -> Result<StatusCode, ApiError> {
    m.registry()
        .channels
        .store
        .delete_binding(&id, &binding)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn loopback(m: &SessionManager, id: &str) -> Result<ChannelRecord, ApiError> {
    let rec = load(m, id).await?;
    if rec.kind != LOOPBACK {
        return Err(ApiError::BadRequest(
            "only loopback channels take events through the API".into(),
        ));
    }
    Ok(rec)
}

/// `POST /api/channels/{id}/inbound`: what a chat would send, for the loopback channel.
async fn inbound(
    State(m): State<AppState>,
    Path(id): Path<String>,
    Json(event): Json<InboundEvent>,
) -> ApiResult<InboundOutcome> {
    loopback(&m, &id).await?;
    Ok(Json(inbound::route(&m, &id, event).await?))
}

/// `GET /api/channels/{id}/outbox`: what the loopback channel delivered, oldest first.
async fn outbox(
    State(m): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<Vec<LoopbackRecord>> {
    loopback(&m, &id).await?;
    Ok(Json(m.registry().channels.outbox.list(&id)))
}

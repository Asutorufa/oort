//! From an event to a finished session.

use std::sync::Arc;
use std::time::Duration;

use axum::http::HeaderMap;
use chrono::{DateTime, Utc};
use oort_plugins::TriggerDecl;
use oort_storage::automation::{AutomationStart, NewDelivery, Trigger, TriggerDelivery};
use oort_tools::Group;
use serde::Deserialize;
use serde_json::{Map, Value, json};

use super::deferred::CREATED;
use super::expr::{self, Origin, Scope};
use super::queue::Ticket;
use super::routing::Routed;
use crate::api::{ApiError, CreateSessionRequest};
use crate::automation::guard::{Limits, ToolPolicy};
use crate::automation::model::ModelChoice;
use crate::automation::{RunRequest, RunResult, nonempty};
use crate::manager::SessionManager;
use crate::plugins::Installed;

/// Headers senders name their deliveries with.
const DELIVERY_HEADERS: [&str; 4] = [
    "x-github-delivery",
    "x-gitlab-event-uuid",
    "x-atlassian-webhook-identifier",
    "idempotency-key",
];

/// How often, and how far apart, a delivery waits for a session the user is using.
pub(super) const BUSY_RETRIES: u32 = 60;
const BUSY_WAIT: Duration = Duration::from_secs(10);

/// An event as the sender made it.
#[derive(Debug, Clone, Default)]
pub struct Incoming {
    pub headers: Value,
    pub query: Value,
    pub payload: Value,
}

/// The external agent that runs the event's session instead of Oort's own loop.
pub(super) fn external_driver<'a>(t: &'a Trigger, e: &'a Event) -> Option<&'a String> {
    let wanted = e.driver.as_ref().or(t.driver.as_ref());
    wanted.filter(|d| *d != "native")
}

/// The message a session gets for an event.
pub(super) fn framed(t: &Trigger, e: &Event, delivery: &str) -> String {
    expr::frame(
        &e.instructions,
        &e.data,
        &Origin {
            source: t.plugin_id.as_deref().unwrap_or(&t.id),
            delivery,
            entity: e.entity_key.as_deref(),
        },
    )
}

pub(super) fn automation_start(
    t: &Trigger,
    e: &Event,
    delivery: &str,
    session: &str,
) -> AutomationStart {
    AutomationStart {
        session_id: session.into(),
        source: "trigger",
        source_id: t.id.clone(),
        source_name: t.name.clone(),
        label: t.plugin_id.clone().unwrap_or_default(),
        run_id: delivery.into(),
        entity_key: e.entity_key.clone(),
        tool_policy: t.tool_policy.clone(),
        max_turns: t.max_turns,
    }
}

/// Where an event goes.
struct Target {
    session: String,
    /// The model to run it with (`None`: the session's own).
    model: Option<String>,
    /// Made for this event, rather than the entity's earlier session.
    created: bool,
}

impl Incoming {
    pub fn new(headers: &HeaderMap, query: Value, payload: Value) -> Self {
        let headers: Map<String, Value> = headers
            .iter()
            // Credentials are checked by now; nothing further on needs them.
            .filter(|(k, _)| !["authorization", "cookie"].contains(&k.as_str()))
            .filter_map(|(k, v)| Some((k.to_string(), v.to_str().ok()?.into())))
            .collect();
        Self {
            headers: headers.into(),
            query,
            payload,
        }
    }
}

/// An event ready to run.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Event {
    pub dedup_key: Option<String>,
    pub entity_key: Option<String>,
    pub summary: Option<String>,
    /// What to do, from the trigger's own template.
    pub instructions: String,
    /// What came from outside.
    pub data: String,
    pub project_id: Option<String>,
    pub preset: Option<String>,
    pub driver: Option<String>,
    pub session_mode: Option<String>,
    pub reuse: Option<bool>,
    pub metadata: Value,
}

/// What a trigger plugin answers.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct PluginEvent {
    action: String,
    reason: Option<String>,
    dedup_key: Option<String>,
    entity_key: Option<String>,
    title: Option<String>,
    project_id: Option<String>,
    session_mode: Option<String>,
    reuse_session_for_entity: Option<bool>,
    preset: Option<String>,
    driver: Option<String>,
    prompt: Option<String>,
    metadata: Value,
}

fn bad_poll() -> String {
    "the answer to a poll must be {\"cursor\": …, \"events\": [{\"action\": \"dispatch\", \
     \"prompt\": \"…\"}]}"
        .into()
}

fn one_line(s: &str) -> String {
    let words: Vec<&str> = s.split_whitespace().collect();
    words.join(" ").chars().take(120).collect()
}

/// `None`: the trigger is not interested.
fn generic_event(t: &Trigger, e: &Incoming) -> Result<Option<Event>, String> {
    if let Some(f) = nonempty(t.filter_expr.clone())
        && !expr::matches(&f, &e.payload)?
    {
        return Ok(None);
    }
    let scope = Scope {
        payload: &e.payload,
        headers: &e.headers,
        query: &e.query,
    };
    let key = |e: &Option<String>| match nonempty(e.clone()) {
        Some(k) => expr::key(&k, &scope),
        None => Ok(None),
    };
    let (instructions, data) = expr::instructions(&t.prompt_template, &scope)?;
    let summary = ["title", "name", "summary", "message"]
        .iter()
        .find_map(|k| e.payload.get(*k).and_then(Value::as_str))
        .map(one_line);
    Ok(Some(Event {
        dedup_key: key(&t.dedup_key_expr)?.or_else(|| {
            DELIVERY_HEADERS
                .iter()
                .find_map(|h| e.headers.get(*h).and_then(Value::as_str))
                .map(str::to_string)
        }),
        entity_key: key(&t.entity_key_expr)?,
        summary,
        instructions,
        data,
        ..Default::default()
    }))
}

///
/// No output at all means the same as `ignore`.
fn plugin_event(t: &Trigger, e: &Incoming, answer: Value) -> Result<Option<Event>, String> {
    if answer.is_null() {
        return Ok(None);
    }
    let p: PluginEvent = serde_json::from_value(answer).map_err(|e| format!("answer: {e}"))?;
    match p.action.as_str() {
        "dispatch" => {}
        "ignore" => return Ok(None),
        // The plugin checks requests itself (`verify = "plugin"`).
        "reject" => {
            return Err(format!(
                "rejected: {}",
                p.reason.unwrap_or_else(|| "not verified".into())
            ));
        }
        other => {
            let found = match other {
                "" => "the answer has no `action`".to_string(),
                _ => format!("unknown action `{other}`"),
            };
            return Err(format!(
                "{found}; expected {{\"action\": \"dispatch\", \"prompt\": \"…\"}}, \
                 {{\"action\": \"ignore\"}} or {{\"action\": \"reject\"}}"
            ));
        }
    }
    // Placeholders of the template see the event's metadata, then the request's body.
    let mut payload = match &e.payload {
        Value::Object(_) => e.payload.clone(),
        _ => json!({}),
    };
    if let (Value::Object(all), Value::Object(meta)) = (&mut payload, &p.metadata) {
        all.extend(meta.clone());
    }
    let scope = Scope {
        payload: &payload,
        headers: &e.headers,
        query: &e.query,
    };
    let (instructions, referenced) = expr::instructions(&t.prompt_template, &scope)?;
    let prompt = nonempty(p.prompt);
    // The plugin's text quotes issues and comments: it counts as data as a whole.
    let data = match prompt {
        Some(p) if t.prompt_template.contains("{{") => format!("{p}\n\n{referenced}"),
        Some(p) => p,
        None => referenced,
    };
    Ok(Some(Event {
        dedup_key: nonempty(p.dedup_key),
        entity_key: nonempty(p.entity_key),
        summary: p.title.as_deref().map(one_line),
        instructions,
        data,
        project_id: nonempty(p.project_id),
        preset: nonempty(p.preset),
        driver: nonempty(p.driver),
        session_mode: nonempty(p.session_mode),
        reuse: p.reuse_session_for_entity,
        metadata: p.metadata,
    }))
}

impl SessionManager {
    /// The active plugin behind a trigger, and its `[[triggers]]` entry.
    pub(super) fn trigger_plugin(
        &self,
        t: &Trigger,
    ) -> Result<Option<(Arc<Installed>, TriggerDecl)>, ApiError> {
        if t.source != "plugin" {
            return Ok(None);
        }
        let id = t.plugin_id.as_deref().unwrap_or_default();
        let off = || ApiError::Conflict(format!("plugin `{id}` is not active"));
        let p = self.registry().plugins.active(id).ok_or_else(off)?;
        let decl = p
            .plugin
            .manifest
            .triggers
            .iter()
            .find(|d| t.plugin_trigger_id.as_deref() == Some(&d.id))
            .cloned()
            .ok_or_else(off)?;
        Ok(Some((p, decl)))
    }

    async fn ask_plugin(
        &self,
        t: &Trigger,
        (p, decl): &(Arc<Installed>, TriggerDecl),
        mut input: Value,
    ) -> Result<Value, ApiError> {
        input["trigger_id"] = t.id.clone().into();
        input["query_text"] = t.query.clone().into();
        oort_plugins::run_once(
            p.plugin.id(),
            &p.plugin.dir,
            &decl.command,
            &input,
            Duration::from_millis(decl.timeout_ms),
        )
        .await
        .map_err(|e| ApiError::BadGateway(format!("plugin `{}`: {e}", p.plugin.id())))
    }

    /// Reads an event the way the trigger is set up. `Ok(None)`: not interested.
    pub(super) async fn normalize(
        &self,
        t: &Trigger,
        e: &Incoming,
    ) -> Result<Option<Event>, ApiError> {
        let event = match self.trigger_plugin(t)? {
            None => generic_event(t, e),
            Some(p) => {
                let input = json!({
                    "event": "webhook", "headers": e.headers, "query": e.query, "body": e.payload,
                });
                let answer = self.ask_plugin(t, &p, input).await?;
                plugin_event(t, e, answer)
            }
        };
        event.map_err(|m| match m.strip_prefix("rejected: ") {
            Some(_) => ApiError::Unauthorized(m),
            None => ApiError::BadGateway(m),
        })
    }

    /// Takes an event in and runs it in the background. The result says what became of it.
    pub(super) async fn accept(
        self: &Arc<Self>,
        t: &Trigger,
        event: Option<Event>,
    ) -> Result<TriggerDelivery, ApiError> {
        let store = &self.registry().triggers;
        let ignored = event.is_none();
        let event = event.unwrap_or_default();
        let mut d = store
            .claim_delivery(&NewDelivery {
                trigger_id: t.id.clone(),
                dedup_key: event.dedup_key.clone(),
                entity_key: event.entity_key.clone(),
                summary: event.summary.clone(),
            })
            .await?;
        if d.status != "queued" {
            return Ok(d);
        }
        let refuse = if ignored {
            Some(("ignored", None))
        } else if self.cooling_down(t, &event).await? {
            Some(("throttled", Some("within the cooldown")))
        } else {
            None
        };
        let ticket = match refuse {
            Some(_) => None,
            None => self.registry().trigger_queue.join(
                &t.id,
                event.entity_key.clone(),
                t.max_concurrent.try_into().unwrap_or(1),
            ),
        };
        let Some(ticket) = ticket else {
            let (status, why) = refuse.unwrap_or(("throttled", Some("too many events waiting")));
            store.set_delivery_status(&d.id, status, None, why).await?;
            d.status = status.into();
            d.error_message = why.map(str::to_string);
            return Ok(d);
        };
        let (m, t, id) = (self.clone(), t.clone(), d.id.clone());
        tokio::spawn(async move { m.carry_out_delivery(t, event, id, ticket).await });
        Ok(d)
    }

    async fn cooling_down(&self, t: &Trigger, e: &Event) -> Result<bool, ApiError> {
        if t.cooldown_secs <= 0 {
            return Ok(false);
        }
        let last = self
            .registry()
            .triggers
            .last_dispatch(&t.id, e.entity_key.as_deref())
            .await?;
        Ok(last
            .and_then(|l| DateTime::parse_from_rfc3339(&l).ok())
            .is_some_and(|l| (Utc::now() - l.to_utc()).num_seconds() < t.cooldown_secs))
    }

    async fn carry_out_delivery(
        self: Arc<Self>,
        t: Trigger,
        event: Event,
        delivery: String,
        ticket: Ticket,
    ) {
        let closing = self.closing();
        tokio::select! {
            _ = closing.cancelled() => return,
            _ = ticket.wait() => {}
        }
        let store = self.registry().triggers.clone();
        let failed = match self.trigger_session(&t, &event, &delivery).await {
            Ok(Target {
                session,
                model,
                created,
            }) => {
                if let Err(e) = store
                    .set_delivery_status(&delivery, "dispatched", Some(&session), None)
                    .await
                {
                    tracing::warn!(trigger = %t.id, error = %e, "delivery not recorded");
                }
                let run = async {
                    if t.auto_run {
                        let run = self.run_delivery(&t, &event, &delivery, &session, model);
                        return run.await.map(Some);
                    }
                    self.store_delivery(&t, &event, &delivery, &session, created)
                        .await?;
                    Ok(None)
                };
                match run.await {
                    // Stored for the user: there is no result to post.
                    Ok(None) => {
                        if let Err(e) = store.finish_delivery(&delivery, CREATED, None).await {
                            tracing::warn!(trigger = %t.id, error = %e, "delivery not recorded");
                        }
                        None
                    }
                    Ok(Some(r)) => {
                        let error = r.error.as_deref();
                        if let Err(e) = store.finish_delivery(&delivery, r.status, error).await {
                            tracing::warn!(trigger = %t.id, error = %e, "delivery not recorded");
                        }
                        // The next event of the entity waits until the result is posted.
                        self.write_back(&t, &event, &delivery, &session, &r).await;
                        None
                    }
                    Err(e) => {
                        let e = e.to_string();
                        let _ = store.finish_delivery(&delivery, "error", Some(&e)).await;
                        Some(e)
                    }
                }
            }
            Err(e) => {
                let e = e.to_string();
                let _ = store
                    .set_delivery_status(&delivery, "error", None, Some(&e))
                    .await;
                Some(e)
            }
        };
        if let Some(e) = failed {
            tracing::warn!(trigger = %t.id, %delivery, error = %e, "delivery failed");
        }
    }

    /// The entity's session, or a new one. With `auto_run` off a new one already holds the event.
    async fn trigger_session(
        &self,
        t: &Trigger,
        e: &Event,
        delivery: &str,
    ) -> Result<Target, ApiError> {
        let reg = self.registry();
        // External agents choose their own model.
        let choice = match external_driver(t, e) {
            Some(_) => ModelChoice::default(),
            None => {
                ModelChoice::new(t.provider_id.clone(), t.model.clone())
                    .resolve(reg)
                    .await?
            }
        };
        let entity = e
            .entity_key
            .as_deref()
            .filter(|_| e.reuse.unwrap_or(true) && t.reuse_session_for_entity);
        if let Some(entity) = entity
            && let Some(id) = reg.triggers.entity_session(&t.id, entity).await?
            && choice.fits(self, &id).await
        {
            return Ok(Target {
                session: id,
                model: choice.model,
                created: false,
            });
        }
        // Only a new session needs a project: the plugin's choice wins over the classifier.
        let routed = match t.project_routing.as_str() {
            "auto" if e.project_id.is_none() && !t.auto_run => Some(Routed::skipped()),
            "auto" if e.project_id.is_none() => Some(self.route_project(t, e).await),
            _ => None,
        };
        let request = self.trigger_request(t, e, &choice, routed.as_ref()).await;
        if let Some(r) = &routed {
            let reason = match &request {
                Ok(req) if req.isolation.is_none() && is_worktree(t, e) => format!(
                    "{} (no project folder: a new session instead of a worktree)",
                    r.reason
                ),
                _ => r.reason.clone(),
            };
            let saved = reg
                .triggers
                .set_delivery_routing(delivery, r.project_id.as_deref(), reason.trim())
                .await;
            if let Err(err) = saved {
                tracing::warn!(trigger = %t.id, error = %err, "routing not recorded");
            }
        }
        let mut request = request?;
        if !t.auto_run {
            request.message = Some(framed(t, e, delivery));
            request.defer_run = true;
        }
        let id = self.create(request).await?;
        if let Some(entity) = entity {
            reg.triggers.set_entity_session(&t.id, entity, &id).await?;
        }
        Ok(Target {
            session: id,
            model: choice.model,
            created: true,
        })
    }

    /// `routed`: the classifier's choice, for an `auto` trigger.
    async fn trigger_request(
        &self,
        t: &Trigger,
        e: &Event,
        choice: &ModelChoice,
        routed: Option<&Routed>,
    ) -> Result<CreateSessionRequest, ApiError> {
        let reg = self.registry();
        let preset = match e.preset.as_ref().or(t.preset_id.as_ref()) {
            Some(wanted) => {
                let own = format!("{}:{wanted}", t.plugin_id.as_deref().unwrap_or_default());
                let all = reg.config.list_presets().await?;
                let found = [wanted, &own]
                    .into_iter()
                    .find_map(|w| all.iter().find(|p| p.id == *w || p.name == *w));
                Some(
                    found
                        .ok_or_else(|| {
                            ApiError::BadRequest(format!("there is no preset `{wanted}`"))
                        })?
                        .clone(),
                )
            }
            None => None,
        };
        let acp_agent_id = match external_driver(t, e) {
            Some(wanted) => Some(
                reg.acp_agents
                    .list_acp_agents()
                    .await?
                    .into_iter()
                    .find(|a| a.id == *wanted || a.name == *wanted)
                    .ok_or_else(|| ApiError::BadRequest(format!("there is no agent `{wanted}`")))?
                    .id,
            ),
            None => None,
        };
        let project_id = match routed {
            Some(r) => r.project_id.clone(),
            None => e.project_id.clone().or_else(|| t.project_id.clone()),
        };
        let project = match &project_id {
            Some(id) => Some(reg.projects.get_project(id).await?),
            None => None,
        };
        let has_provider = preset.is_some()
            || project
                .as_ref()
                .is_some_and(|p| p.default_preset_id.is_some() || p.default_provider_id.is_some());
        let mut groups = match &preset {
            Some(p) => Some(p.builtin_groups.clone()),
            None => Some(vec![Group::Utilities.as_str().into()]),
        };
        if project
            .as_ref()
            .is_some_and(|p| p.default_preset_id.is_some())
            && preset.is_none()
        {
            groups = None;
        }
        let has_folder =
            project.is_some() || preset.as_ref().is_some_and(|p| p.workspace_root.is_some());
        // An event the classifier left unassigned runs in a plain new session.
        let mode = match is_worktree(t, e) && !has_folder && routed.is_some() {
            true => "new_session",
            false => e.session_mode.as_deref().unwrap_or(&t.session_mode),
        };
        if mode == "worktree" && !has_folder {
            return Err(ApiError::BadRequest(
                "a worktree session needs a target project: choose one in Settings → Triggers, \
                 or set the session mode to a new session"
                    .into(),
            ));
        }
        let label = e.entity_key.clone().unwrap_or_else(|| t.name.clone());
        // An external agent runs the session: it needs no native provider.
        let provider_id = match &choice.provider_id {
            None if !has_provider && acp_agent_id.is_none() => super::default_provider(reg).await?,
            id => id.clone(),
        };
        Ok(CreateSessionRequest {
            title: Some(match &e.summary {
                Some(s) if !s.starts_with(&label) => format!("{label} · {s}"),
                Some(s) => s.clone(),
                None => label.clone(),
            }),
            acp_agent_id,
            provider_id,
            model: choice.model.clone(),
            preset_id: preset.map(|p| p.id),
            project_id,
            builtin_groups: groups,
            isolation: (mode == "worktree").then(|| "worktree".into()),
            worktree_hint: Some(format!("issue {label}")),
            kind: Some("issue".into()),
            plugin_mcp: true,
            ..Default::default()
        })
    }

    async fn run_delivery(
        &self,
        t: &Trigger,
        e: &Event,
        delivery: &str,
        session: &str,
        model: Option<String>,
    ) -> Result<RunResult, ApiError> {
        let policy = ToolPolicy::parse(&t.tool_policy)
            .ok_or_else(|| ApiError::Internal(format!("tool_policy `{}`", t.tool_policy)))?;
        let prompt = framed(t, e, delivery);
        let mut tries = 0;
        loop {
            let run = self
                .run_unattended(RunRequest {
                    start: automation_start(t, e, delivery, session),
                    limits: Limits {
                        policy,
                        max_turns: t.max_turns.try_into().unwrap_or(u32::MAX),
                        max_budget_usd: t.max_budget_usd,
                    },
                    prompt: prompt.clone(),
                    model: model.clone(),
                    trusted: false,
                })
                .await;
            match run {
                // The user is working in the entity's session: their turn goes first.
                Err(ApiError::Conflict(_)) if tries < BUSY_RETRIES => tries += 1,
                done => return done,
            }
            self.wait_while_busy().await?;
        }
    }

    /// Between two tries of a delivery whose session is in use. Fails when the server stops.
    pub(super) async fn wait_while_busy(&self) -> Result<(), ApiError> {
        let closing = self.closing();
        tokio::select! {
            _ = closing.cancelled() => Err(ApiError::Conflict("the server stopped".into())),
            _ = tokio::time::sleep(BUSY_WAIT) => Ok(()),
        }
    }

    /// Lets the plugin post the result where the event came from.
    async fn write_back(
        &self,
        t: &Trigger,
        e: &Event,
        delivery: &str,
        session: &str,
        r: &RunResult,
    ) {
        let Ok(Some(p)) = self.trigger_plugin(t) else {
            return;
        };
        if !p.1.write_back || r.status == "cancelled" {
            return;
        }
        let reg = self.registry();
        let branch = match self.lineage(session).await {
            Ok(l) => l.worktree.map(|w| w.branch),
            Err(_) => None,
        };
        let input = json!({
            "event": "on_result",
            "delivery_id": delivery,
            "session_id": session,
            "session_url": format!("{}/#/chat/{session}", reg.public_base_url()),
            "entity_key": e.entity_key,
            "metadata": e.metadata,
            "status": r.status,
            "error": r.error,
            "summary": crate::plugins::clip(&r.text, 32 * 1024),
            "cost_usd": r.cost_usd,
            "branch": branch,
        });
        let done = match self.ask_plugin(t, &p, input).await {
            Ok(v) if v.get("target").is_some() => json!({
                "ok": v.get("ok").and_then(Value::as_bool).unwrap_or(true),
                "target": v["target"],
                "detail": v.get("detail"),
                "url": v.get("url"),
            }),
            // Nothing was posted.
            Ok(_) => return,
            Err(e) => {
                tracing::warn!(trigger = %t.id, error = %e, "write-back failed");
                json!({ "ok": false, "target": p.0.plugin.manifest.plugin.name, "detail": e.to_string() })
            }
        }
        .to_string();
        let saved = async {
            reg.triggers
                .set_delivery_write_back(delivery, &done)
                .await?;
            reg.automation.set_session_write_back(session, &done).await
        };
        if let Err(e) = saved.await {
            tracing::warn!(trigger = %t.id, error = %e, "write-back not recorded");
        }
        self.notify_updated(session).await;
    }

    /// Asks a polling plugin for new events. Returns how many it had.
    pub(super) async fn poll(self: &Arc<Self>, t: &Trigger) -> Result<usize, ApiError> {
        let store = self.registry().triggers.clone();
        let outcome = async {
            let Some(p) = self.trigger_plugin(t)? else {
                return Err(ApiError::BadRequest("only plugins can poll".into()));
            };
            let cursor = t.cursor.as_deref().map(|c| {
                // Opaque to Oort: JSON if the plugin sent JSON.
                serde_json::from_str::<Value>(c).unwrap_or_else(|_| c.into())
            });
            let input = json!({ "event": "poll", "cursor": cursor });
            let answer = self.ask_plugin(t, &p, input).await?;
            let (cursor, events) = match answer {
                Value::Array(a) => (None, a),
                Value::Object(mut o) => match o.remove("events") {
                    Some(Value::Array(a)) => (o.remove("cursor"), a),
                    None if o.contains_key("action") => (o.remove("cursor"), vec![o.into()]),
                    // Nothing new, with or without a new cursor.
                    None if o.keys().all(|k| k == "cursor") => (o.remove("cursor"), vec![]),
                    _ => return Err(ApiError::BadGateway(bad_poll())),
                },
                Value::Null => (None, vec![]),
                _ => return Err(ApiError::BadGateway(bad_poll())),
            };
            let mut taken = 0;
            for v in events {
                let e = Incoming {
                    payload: v.get("metadata").cloned().unwrap_or_default(),
                    ..Default::default()
                };
                // Uninteresting tickets are not worth a row every two minutes.
                if let Some(event) = plugin_event(t, &e, v).map_err(ApiError::BadGateway)? {
                    self.accept(t, Some(event)).await?;
                    taken += 1;
                }
            }
            Ok((cursor.filter(|c| !c.is_null()), taken))
        }
        .await;
        // The cursor moves only when every event was taken in.
        let (cursor, error) = match &outcome {
            Ok((c, _)) => (c.as_ref().map(Value::to_string), None),
            Err(e) => (None, Some(e.to_string())),
        };
        store
            .record_trigger_poll(&t.id, cursor.as_deref(), error.as_deref())
            .await?;
        outcome.map(|(_, n)| n)
    }
}

fn is_worktree(t: &Trigger, e: &Event) -> bool {
    e.session_mode.as_deref().unwrap_or(&t.session_mode) == "worktree"
}

/// Polls every trigger whose interval has passed.
pub(in crate::automation) async fn poll_due(m: &Arc<SessionManager>) {
    let triggers = match m.registry().triggers.list_triggers().await {
        Ok(t) => t,
        Err(e) => {
            tracing::warn!(error = %e, "triggers not read");
            return;
        }
    };
    let due = triggers.into_iter().filter(|t| {
        let interval = t.interval_secs.unwrap_or(120);
        let last = t
            .last_polled_at
            .as_deref()
            .and_then(|l| DateTime::parse_from_rfc3339(l).ok());
        t.kind == "poll"
            && t.enabled
            && m.trigger_plugin(t).is_ok()
            && last.is_none_or(|l| (Utc::now() - l.to_utc()).num_seconds() >= interval)
    });
    // One slow tracker does not hold the others up; the next round starts when all are done.
    futures_util::future::join_all(due.map(|t| async move {
        if let Err(e) = m.poll(&t).await {
            tracing::warn!(trigger = %t.id, error = %e, "poll failed");
        }
    }))
    .await;
}

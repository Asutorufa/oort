//! Scheduled sessions (#53).
//!
//! - `GET/POST /api/schedules`, `PATCH/DELETE /api/schedules/{id}`
//! - `POST /api/schedules/preview` — `{cron_expr, timezone}` → the next 3 runs
//! - `POST /api/schedules/{id}/run` — run it now
//! - `GET  /api/schedules/{id}/runs?days=`

use std::collections::BTreeSet;
use std::sync::{Arc, Mutex};

use axum::Router;
use axum::extract::{Json, Path, Query, State};
use axum::http::StatusCode;
use axum::routing::{get, patch, post};
use chrono::{DateTime, Utc};
use oort_agent::StoreError;
use oort_storage::automation::{AutomationStart, Schedule, ScheduleInput, ScheduleRun, timestamp};
use oort_tools::Group;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::cron::{Cron, parse_zone};
use super::guard::{Limits, ToolPolicy};
use super::model::ModelChoice;
use super::run::RunRequest;
use super::{check_limits, check_policy, nonempty};
use crate::api::{ApiError, CreateSessionRequest};
use crate::manager::SessionManager;

type AppState = Arc<SessionManager>;
type ApiResult<T> = Result<Json<T>, ApiError>;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/schedules", get(list).post(create))
        .route("/schedules/preview", post(preview))
        .route("/schedules/{id}", patch(update).delete(remove))
        .route("/schedules/{id}/run", post(run_now))
        .route("/schedules/{id}/runs", get(runs))
}

/// The schedules with a run going on: a second one is never started.
#[derive(Default)]
pub struct RunningSchedules(Mutex<BTreeSet<String>>);

impl RunningSchedules {
    fn set(&self) -> std::sync::MutexGuard<'_, BTreeSet<String>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// Frees the schedule when its run ends, however it ends.
struct Running(AppState, String);

impl Drop for Running {
    fn drop(&mut self) {
        self.0.registry().running_schedules.set().remove(&self.1);
    }
}

// ----- the scheduler -------------------------------------------------------------------------

pub(super) const NOTIFY_POLICIES: [&str; 3] = ["always", "only_on_change", "silent"];

/// What an `only_on_change` run is told, after its prompt: the answer itself says whether
/// there is news, so no second model call compares runs.
const NO_CHANGE_HINT: &str = "If nothing has materially changed since your previous report \
     and the user does not need to be told, start the first line of your answer with \
     `[NO_CHANGE]`.";

/// The prompt a run sends.
fn run_prompt(s: &Schedule) -> String {
    match s.notify_policy.as_str() {
        "only_on_change" => format!("{}\n\n{NO_CHANGE_HINT}", s.prompt.trim_end()),
        _ => s.prompt.clone(),
    }
}

/// Whether a finished run notifies: `silent` never does; `only_on_change` stays quiet after a
/// successful answer starting with `[NO_CHANGE]`.
pub(super) fn notifies(policy: &str, status: &str, answer: &str) -> bool {
    match policy {
        "silent" => false,
        "only_on_change" => {
            status != "ok"
                || !answer
                    .trim_start()
                    .get(..11)
                    .is_some_and(|head| head.eq_ignore_ascii_case("[no_change]"))
        }
        _ => true,
    }
}

fn next_run(cron_expr: &str, timezone: &str) -> Result<Option<String>, String> {
    let cron: Cron = cron_expr.parse()?;
    let tz = parse_zone(timezone)?;
    Ok(cron.next_after(Utc::now(), tz).map(timestamp))
}

/// Runs missed while the server was down are not made up for.
pub(super) async fn recompute_all(m: &AppState) -> Result<(), ApiError> {
    let store = &m.registry().schedules;
    for s in store.list_schedules().await? {
        let next = match s.enabled {
            true => next_run(&s.cron_expr, &s.timezone).unwrap_or_else(|e| {
                tracing::warn!(schedule = %s.name, error = %e, "schedule cannot run");
                None
            }),
            false => None,
        };
        if next != s.next_run_at {
            store.set_schedule_next_run(&s.id, next.as_deref()).await?;
        }
    }
    Ok(())
}

pub(super) async fn tick(m: &AppState) {
    let store = &m.registry().schedules;
    let schedules = match store.list_schedules().await {
        Ok(s) => s,
        Err(e) => {
            tracing::warn!(error = %e, "schedules not read");
            return;
        }
    };
    let now = timestamp(Utc::now());
    for s in schedules {
        // Both sides have the same fixed-width format.
        if !s.enabled || s.next_run_at.as_ref().is_none_or(|at| *at > now) {
            continue;
        }
        let next = next_run(&s.cron_expr, &s.timezone).unwrap_or_default();
        if let Err(e) = store.set_schedule_next_run(&s.id, next.as_deref()).await {
            // Not advanced, it would run again every second.
            tracing::warn!(schedule = %s.name, error = %e, "schedule not started");
            continue;
        }
        let name = s.name.clone();
        match start(m, s.clone()).await {
            Ok(_) => {}
            Err(ApiError::Conflict(reason)) => {
                if let Err(e) = store.begin_schedule_run(&s.id, Some(&reason)).await {
                    tracing::warn!(schedule = %name, error = %e, "skipped run not recorded");
                }
            }
            Err(e) => tracing::warn!(schedule = %name, error = %e, "schedule not started"),
        }
    }
}

/// Records a run and carries it out in the background; `Conflict` while one is going on.
async fn start(m: &AppState, s: Schedule) -> Result<ScheduleRun, ApiError> {
    let reg = m.registry();
    if !reg.running_schedules.set().insert(s.id.clone()) {
        return Err(ApiError::Conflict(
            "the previous run is still going on".into(),
        ));
    }
    let running = Running(m.clone(), s.id.clone());
    let run = reg.schedules.begin_schedule_run(&s.id, None).await?;
    let (m, row) = (m.clone(), run.clone());
    tokio::spawn(async move {
        let _running = running;
        carry_out(&m, &s, &row).await;
    });
    Ok(run)
}

async fn carry_out(m: &AppState, s: &Schedule, run: &ScheduleRun) {
    let store = &m.registry().schedules;
    let started = std::time::Instant::now();
    let (status, cost, error, session, answer) = match in_session(m, s, run).await {
        Ok(r) => (r.status, r.cost_usd, r.error, Some(r.session_id), r.text),
        // A session of the user's that is being used right now.
        Err(ApiError::Conflict(e)) => ("skipped", None, Some(e), None, String::new()),
        Err(e) => ("error", None, Some(e.to_string()), None, String::new()),
    };
    if status != "skipped" && notifies(&s.notify_policy, status, &answer) {
        let secs = started.elapsed().as_secs();
        crate::channels::dispatch::scheduled_run(
            m,
            &s.name,
            session.as_deref(),
            status,
            secs,
            cost,
            error.as_deref(),
        )
        .await;
    }
    if let Some(e) = &error {
        tracing::warn!(schedule = %s.name, status, error = %e, "scheduled run");
    }
    if let Err(e) = store
        .finish_schedule_run(&run.id, status, cost, error.as_deref())
        .await
    {
        tracing::warn!(schedule = %s.name, error = %e, "scheduled run not recorded");
    }
}

async fn in_session(
    m: &AppState,
    s: &Schedule,
    run: &ScheduleRun,
) -> Result<super::RunResult, ApiError> {
    let reg = m.registry();
    let policy = ToolPolicy::parse(&s.tool_policy)
        .ok_or_else(|| ApiError::Internal(format!("tool_policy `{}`", s.tool_policy)))?;
    let reuse = s.session_mode == "reuse_session";
    let choice = ModelChoice::new(s.provider_id.clone(), s.model.clone())
        .resolve(reg)
        .await?;
    let known = match s.target_session_id.as_deref().filter(|_| reuse) {
        Some(id) => choice.fits(m, id).await.then(|| id.into()),
        None => None,
    };
    let session_id: String = match known {
        Some(id) => id,
        None => {
            let id = m
                .create(session_request(m, s, policy, &choice).await?)
                .await?;
            if reuse {
                reg.schedules.set_schedule_target(&s.id, &id).await?;
            }
            id
        }
    };
    reg.schedules
        .set_schedule_run_session(&run.id, &session_id)
        .await?;
    let local = parse_zone(&s.timezone)
        .map(|tz| Utc::now().with_timezone(&tz).format("%H:%M %Z").to_string())
        .unwrap_or_default();
    m.run_unattended(RunRequest {
        start: AutomationStart {
            session_id,
            source: "schedule",
            source_id: s.id.clone(),
            source_name: s.name.clone(),
            label: local,
            run_id: run.id.clone(),
            entity_key: None,
            tool_policy: s.tool_policy.clone(),
            max_turns: s.max_turns,
        },
        limits: Limits {
            policy,
            max_turns: s.max_turns.try_into().unwrap_or(u32::MAX),
            max_budget_usd: s.max_budget_usd,
        },
        prompt: run_prompt(s),
        model: choice.model,
        trusted: true,
    })
    .await
}

async fn session_request(
    m: &AppState,
    s: &Schedule,
    policy: ToolPolicy,
    choice: &ModelChoice,
) -> Result<CreateSessionRequest, ApiError> {
    let reg = m.registry();
    if let Some(agent) = &s.driver {
        // The agent's own model and tools; the project or folder is still where it works.
        return Ok(CreateSessionRequest {
            title: Some(s.name.clone()),
            acp_agent_id: Some(agent.clone()),
            project_id: s.project_id.clone(),
            workspace_root: s.workspace_root.clone(),
            ..Default::default()
        });
    }
    let project = match &s.project_id {
        Some(id) => Some(reg.projects.get_project(id).await.map_err(|e| match e {
            StoreError::NotFound(_) => {
                ApiError::BadRequest("the project of this schedule was deleted".into())
            }
            e => e.into(),
        })?),
        None => None,
    };
    // The same choice `create` makes: the groups below must be those of the preset in effect.
    let preset_id = s
        .preset_id
        .as_ref()
        .or_else(|| project.as_ref()?.default_preset_id.as_ref());
    let preset = match preset_id {
        Some(id) => Some(reg.config.get_preset(id).await?),
        None => None,
    };
    let mut groups = match &preset {
        Some(p) => p.builtin_groups.clone(),
        None => vec![Group::Utilities.as_str().into()],
    };
    let workspace = Group::Workspace.as_str();
    groups.retain(|g| g != workspace || policy != ToolPolicy::None);
    // `create` adds the group by itself for the folders of a project.
    if s.workspace_root.is_some()
        && policy != ToolPolicy::None
        && !groups.iter().any(|g| g == workspace)
    {
        groups.push(workspace.into());
    }
    Ok(CreateSessionRequest {
        title: Some(s.name.clone()),
        preset_id: s.preset_id.clone(),
        provider_id: match &choice.provider_id {
            None if preset.is_none()
                && project
                    .as_ref()
                    .is_none_or(|p| p.default_provider_id.is_none()) =>
            {
                super::triggers::default_provider(reg).await?
            }
            id => id.clone(),
        },
        model: choice.model.clone(),
        project_id: s.project_id.clone(),
        workspace_root: s.workspace_root.clone(),
        builtin_groups: Some(groups),
        plugin_mcp: true,
        ..Default::default()
    })
}

// ----- API -----------------------------------------------------------------------------------

#[derive(Debug, Serialize)]
struct ScheduleView {
    #[serde(flatten)]
    schedule: Schedule,
    /// The next 3 runs.
    next_runs: Vec<String>,
    /// The zone's short name at the next run (`JST`).
    zone: String,
    running: bool,
}

fn view(m: &AppState, schedule: Schedule) -> ScheduleView {
    let next_runs = match schedule.enabled {
        true => upcoming(&schedule.cron_expr, &schedule.timezone).unwrap_or_default(),
        false => vec![],
    };
    let zone = parse_zone(&schedule.timezone)
        .map(|tz| {
            let at = next_runs
                .first()
                .and_then(|r| DateTime::parse_from_rfc3339(r).ok())
                .map_or_else(Utc::now, |r| r.to_utc());
            at.with_timezone(&tz).format("%Z").to_string()
        })
        .unwrap_or_default();
    ScheduleView {
        next_runs,
        zone,
        running: m.registry().running_schedules.set().contains(&schedule.id),
        schedule,
    }
}

fn upcoming(cron_expr: &str, timezone: &str) -> Result<Vec<String>, String> {
    let cron: Cron = cron_expr.parse()?;
    let tz = parse_zone(timezone)?;
    Ok(cron
        .upcoming(Utc::now(), tz, 3)
        .into_iter()
        .map(timestamp)
        .collect())
}

async fn list(State(m): State<AppState>) -> ApiResult<Vec<ScheduleView>> {
    let all = m.registry().schedules.list_schedules().await?;
    Ok(Json(all.into_iter().map(|s| view(&m, s)).collect()))
}

/// The body of `POST`; `PATCH` sends any part of it.
#[derive(Debug, Deserialize)]
struct ScheduleBody {
    name: String,
    #[serde(default = "yes")]
    enabled: bool,
    cron_expr: String,
    #[serde(default = "utc")]
    timezone: String,
    prompt: String,
    #[serde(default)]
    preset_id: Option<String>,
    #[serde(default)]
    provider_id: Option<String>,
    #[serde(default)]
    model: Option<String>,
    /// An external agent (`acp_agents` id) instead of the preset, provider and model.
    #[serde(default)]
    driver: Option<String>,
    #[serde(default)]
    project_id: Option<String>,
    /// A folder instead of a project.
    #[serde(default)]
    workspace_root: Option<String>,
    #[serde(default = "new_session")]
    session_mode: String,
    #[serde(default)]
    target_session_id: Option<String>,
    #[serde(default = "read_only")]
    tool_policy: String,
    #[serde(default = "ten")]
    max_turns: i64,
    #[serde(default)]
    max_budget_usd: Option<f64>,
    #[serde(default = "always")]
    notify_policy: String,
}

fn always() -> String {
    "always".into()
}

fn yes() -> bool {
    true
}
fn utc() -> String {
    "UTC".into()
}
fn new_session() -> String {
    "new_session".into()
}
fn read_only() -> String {
    "read_only".into()
}
fn ten() -> i64 {
    10
}

impl ScheduleBody {
    async fn check(self, m: &AppState) -> Result<ScheduleInput, ApiError> {
        let bad = ApiError::BadRequest;
        let required = |what: &str, v: String| {
            nonempty(Some(v)).ok_or_else(|| bad(format!("`{what}` must not be empty")))
        };
        let name = required("name", self.name)?;
        let prompt = required("prompt", self.prompt)?;
        let cron_expr = self
            .cron_expr
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        let timezone = self.timezone.trim().to_string();
        let next = next_run(&cron_expr, &timezone).map_err(bad)?;
        if !["new_session", "reuse_session"].contains(&self.session_mode.as_str()) {
            return Err(bad(format!("unknown session_mode `{}`", self.session_mode)));
        }
        check_policy(&self.tool_policy)?;
        check_limits(self.max_turns, self.max_budget_usd)?;
        if !NOTIFY_POLICIES.contains(&self.notify_policy.as_str()) {
            return Err(bad(format!(
                "unknown notify_policy `{}` (one of {})",
                self.notify_policy,
                NOTIFY_POLICIES.join(", ")
            )));
        }
        let driver = nonempty(self.driver).filter(|d| d != "native");
        // An agent brings its own model, and a preset does not apply to it.
        let (preset_id, choice) = match &driver {
            Some(id) => {
                if self.enabled {
                    m.registry().acp_agents.get_acp_agent(id).await?;
                }
                (None, ModelChoice::new(None, None))
            }
            None => (
                nonempty(self.preset_id),
                ModelChoice::new(self.provider_id, self.model),
            ),
        };
        if let Some(id) = &preset_id {
            m.registry().config.get_preset(id).await?;
        }
        if self.enabled && driver.is_none() {
            choice.resolve(m.registry()).await?;
        }
        let target_session_id = nonempty(self.target_session_id);
        if let Some(id) = &target_session_id {
            crate::manager::private::reject_private(id, "a schedule")?;
            m.store().load_state(id).await?;
        }
        let project_id = nonempty(self.project_id);
        // One that is gone must not keep the schedule from being switched off.
        if let Some(id) = project_id.as_ref().filter(|_| self.enabled) {
            m.registry().projects.get_project(id).await?;
        }
        // A project brings its own folders.
        let workspace_root = match nonempty(self.workspace_root).filter(|_| project_id.is_none()) {
            Some(root) => Some(crate::manager::canonical_workspace(&root)?),
            None => None,
        };
        Ok(ScheduleInput {
            name,
            enabled: self.enabled,
            cron_expr,
            timezone,
            prompt,
            preset_id,
            provider_id: choice.provider_id,
            model: choice.model,
            driver,
            project_id,
            workspace_root,
            session_mode: self.session_mode,
            target_session_id,
            tool_policy: self.tool_policy,
            max_turns: self.max_turns,
            max_budget_usd: self.max_budget_usd,
            next_run_at: next.filter(|_| self.enabled),
            notify_policy: self.notify_policy,
        })
    }
}

/// The stored record with the fields of a `PATCH` replaced.
pub(crate) fn merged<T: serde::de::DeserializeOwned>(
    current: &impl Serialize,
    patch: Value,
) -> Result<T, ApiError> {
    let mut all = serde_json::to_value(current).map_err(|e| ApiError::Internal(e.to_string()))?;
    let Value::Object(patch) = patch else {
        return Err(ApiError::BadRequest("expected an object".into()));
    };
    if let Value::Object(all) = &mut all {
        all.extend(patch);
    }
    serde_json::from_value(all).map_err(|e| ApiError::BadRequest(e.to_string()))
}

async fn create(
    State(m): State<AppState>,
    Json(body): Json<ScheduleBody>,
) -> ApiResult<ScheduleView> {
    let input = body.check(&m).await?;
    let s = m.registry().schedules.create_schedule(&input).await?;
    Ok(Json(view(&m, s)))
}

async fn update(
    State(m): State<AppState>,
    Path(id): Path<String>,
    Json(patch): Json<Value>,
) -> ApiResult<ScheduleView> {
    let store = &m.registry().schedules;
    let mut current = store.get_schedule(&id).await?;
    // A target that was deleted meanwhile must not block every other change.
    if let Some(target) = &current.target_session_id
        && m.store().load_state(target).await.is_err()
    {
        current.target_session_id = None;
    }
    let body: ScheduleBody = merged(&current, patch)?;
    let mut input = body.check(&m).await?;
    // A session keeps the files it started with, so another place needs another session.
    if (&input.project_id, &input.workspace_root) != (&current.project_id, &current.workspace_root)
        && input.target_session_id == current.target_session_id
    {
        input.target_session_id = None;
    }
    let s = store.update_schedule(&id, &input).await?;
    Ok(Json(view(&m, s)))
}

async fn remove(State(m): State<AppState>, Path(id): Path<String>) -> Result<StatusCode, ApiError> {
    m.registry().schedules.delete_schedule(&id).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Debug, Deserialize)]
struct PreviewRequest {
    cron_expr: String,
    #[serde(default = "utc")]
    timezone: String,
}

#[derive(Debug, Serialize)]
struct PreviewResponse {
    next_runs: Vec<String>,
}

async fn preview(Json(req): Json<PreviewRequest>) -> ApiResult<PreviewResponse> {
    let next_runs = upcoming(&req.cron_expr, &req.timezone).map_err(ApiError::BadRequest)?;
    Ok(Json(PreviewResponse { next_runs }))
}

async fn run_now(State(m): State<AppState>, Path(id): Path<String>) -> ApiResult<ScheduleRun> {
    let s = m.registry().schedules.get_schedule(&id).await?;
    Ok(Json(start(&m, s).await?))
}

#[derive(Debug, Deserialize)]
struct RunsQuery {
    #[serde(default)]
    days: Option<i64>,
    #[serde(default)]
    limit: Option<i64>,
}

async fn runs(
    State(m): State<AppState>,
    Path(id): Path<String>,
    Query(q): Query<RunsQuery>,
) -> ApiResult<Vec<ScheduleRun>> {
    let days = q.days.unwrap_or(30).clamp(1, 366);
    let since: DateTime<Utc> = Utc::now() - chrono::Duration::days(days);
    let limit = q.limit.unwrap_or(50).clamp(1, 500);
    Ok(Json(
        m.registry()
            .schedules
            .list_schedule_runs(&id, &timestamp(since), limit)
            .await?,
    ))
}

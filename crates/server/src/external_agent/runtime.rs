//! Backend-agnostic live external-agent runtime pool (#176).
//!
//! Manages one live external-agent connection per Oort session, independent of the underlying
//! wire protocol. A connection outlives the runner that uses it: a stopped turn or a closed tab
//! does not restart the agent. It is closed after the agent's `idle_ttl_secs` without use, when
//! the session is deleted, and on shutdown.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use oort_llm::UiCallPayload;
use oort_storage::acp::{AcpAgentRecord, AcpSessionBinding};
use serde::Serialize;
use serde_json::Value;
use tokio::sync::{Mutex, mpsc};

use super::bridge_auth::{BridgeAuthStore, BridgeGrant, BridgeSessionContext};
use super::driver::{
    ExternalCapabilities, ExternalConfigOption, ExternalConfigValue, ExternalDriverError,
    ExternalModeState, ExternalSession, GoalAction, GoalCapability, GoalSnapshot, GoalStatus,
};
use super::events::{ExternalEvent, ExternalRateLimits, ExternalUpdate};
use crate::api::ApiError;
use crate::registry::Registry;

/// What the chat header and composer show: modes, config options (model, thought level, …),
/// slash commands, and optional backend-managed goal state.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct LiveState {
    pub modes: Option<ExternalModeState>,
    pub config: Vec<ExternalConfigOption>,
    pub commands: Vec<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub goal: Option<GoalSnapshot>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub goal_capability: Option<GoalCapability>,
    /// The agent account's latest quota, kept in memory only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rate_limits: Option<ExternalRateLimits>,
}

/// RAII guard marking a [`LiveConn`] as actively running a turn so idle eviction will not
/// close it mid-turn. Refreshes `last_used` on both acquire and drop.
pub struct BusyGuard {
    conn: Arc<LiveConn>,
}

impl Drop for BusyGuard {
    fn drop(&mut self) {
        self.conn.touch();
        self.conn.busy.fetch_sub(1, Ordering::AcqRel);
    }
}

/// A live external-agent connection pooled for one Oort session.
pub struct LiveConn {
    pub agent_id: String,
    pub agent_name: String,
    pub session: Arc<dyn ExternalSession>,
    pub events: Mutex<mpsc::Receiver<ExternalEvent>>,
    pub acp_session_id: String,
    pub state: std::sync::Mutex<LiveState>,
    idle_ttl: Duration,
    last_used: std::sync::Mutex<Instant>,
    busy: AtomicUsize,
    eviction_scheduled: AtomicBool,
}

impl LiveConn {
    pub fn new(
        session: Arc<dyn ExternalSession>,
        events: mpsc::Receiver<ExternalEvent>,
        state: LiveState,
        idle_ttl: Duration,
    ) -> Self {
        Self {
            agent_id: session.agent_id().to_string(),
            agent_name: session.agent_name().to_string(),
            acp_session_id: session.remote_session_id().to_string(),
            session,
            events: Mutex::new(events),
            state: std::sync::Mutex::new(state),
            idle_ttl,
            last_used: std::sync::Mutex::new(Instant::now()),
            busy: AtomicUsize::new(0),
            eviction_scheduled: AtomicBool::new(false),
        }
    }

    pub fn touch(&self) {
        *self.last_used.lock().unwrap_or_else(|e| e.into_inner()) = Instant::now();
    }

    /// Marks this connection as actively in use for the lifetime of the returned guard.
    pub fn acquire_busy(self: &Arc<Self>) -> BusyGuard {
        self.busy.fetch_add(1, Ordering::AcqRel);
        self.touch();
        BusyGuard {
            conn: Arc::clone(self),
        }
    }

    pub fn is_busy(&self) -> bool {
        self.busy.load(Ordering::Acquire) > 0
    }

    fn idle_for(&self) -> Duration {
        self.last_used
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .elapsed()
    }

    /// Returns the backend-agnostic [`ExternalSession`] driver for this live connection.
    pub fn driver_session(&self) -> Arc<dyn ExternalSession> {
        Arc::clone(&self.session)
    }

    /// Normalized capabilities advertised by the underlying external agent driver.
    pub fn capabilities(&self) -> ExternalCapabilities {
        self.session.capabilities()
    }

    /// Raw capability JSON exposed to the chat UI view.
    pub fn raw_capabilities(&self) -> Value {
        self.session.raw_capabilities()
    }

    pub fn snapshot(&self) -> LiveState {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// Records the session's current goal snapshot (`None` clears it). Returns whether it changed.
    pub fn set_goal(&self, goal: Option<GoalSnapshot>) -> bool {
        let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if s.goal == goal {
            return false;
        }
        s.goal = goal;
        true
    }

    /// Whether the session has a goal the agent is still working toward by itself.
    pub fn goal_active(&self) -> bool {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .goal
            .as_ref()
            .is_some_and(|g| g.status == GoalStatus::Active)
    }

    /// Controls the session's active goal through the backend driver and keeps [`LiveState`] in
    /// sync when the backend supports goals.
    pub async fn control_goal(
        &self,
        action: GoalAction,
    ) -> Result<Option<GoalSnapshot>, ExternalDriverError> {
        let updated = self.session.control_goal(action).await?;
        self.set_goal(updated.clone());
        self.touch();
        Ok(updated)
    }

    /// Applies backend-agnostic state updates (`CurrentMode`, `AvailableCommands`,
    /// `ConfigOptions`, `RateLimits`, and optional goal updates in `SessionInfo`). Returns whether
    /// something changed.
    pub fn apply_update(&self, update: &ExternalUpdate) -> bool {
        if let ExternalUpdate::CurrentMode(mode) = update {
            return self.set_current_mode(mode);
        }
        let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
        match update {
            ExternalUpdate::AvailableCommands(commands) => {
                s.commands = commands.clone();
                true
            }
            ExternalUpdate::ConfigOptions(config) => {
                let changed = s.config != *config;
                s.config = config.clone();
                changed
            }
            ExternalUpdate::RateLimits(limits) => {
                let changed = s.rate_limits.as_ref() != Some(limits);
                s.rate_limits = Some(limits.clone());
                changed
            }
            ExternalUpdate::SessionInfo(info) => {
                if let Some(goal) = &info.goal {
                    let changed = s.goal != *goal;
                    s.goal = goal.clone();
                    changed
                } else {
                    false
                }
            }
            _ => false,
        }
    }

    /// Records the agent's current mode. Returns whether it changed.
    pub fn set_current_mode(&self, mode: &str) -> bool {
        let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
        match &mut s.modes {
            Some(modes) if modes.current_mode_id != mode => {
                modes.current_mode_id = mode.to_string();
                true
            }
            Some(_) => false,
            None => {
                s.modes = Some(ExternalModeState::new(mode.to_string(), vec![]));
                true
            }
        }
    }

    pub fn set_config(&self, config: Vec<ExternalConfigOption>) {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).config = config;
    }

    /// Updates the active session mode through the backend driver.
    pub async fn set_mode(&self, mode: &str) -> Result<(), ExternalDriverError> {
        self.session.set_mode(mode).await?;
        self.set_current_mode(mode);
        Ok(())
    }

    /// Updates a session config option through the backend driver, keeping [`LiveState`] in step
    /// with the agent's answer.
    pub async fn set_config_option(
        &self,
        config_id: &str,
        value: ExternalConfigValue,
    ) -> Result<(), ExternalDriverError> {
        let config = self.session.set_config_option(config_id, value).await?;
        // An agent that answers without the option set announces it with an update instead.
        if !config.is_empty() {
            self.set_config(config);
        }
        Ok(())
    }

    /// Forks the live remote session at `cwd`.
    pub async fn fork_session(&self, cwd: &str) -> Result<String, ExternalDriverError> {
        self.session.fork_session(cwd).await
    }

    /// Ends the connection, first attempting a graceful session close when `force` is false.
    pub async fn close(&self, force: bool) {
        self.session.close(force).await;
    }

    pub fn current_mode(&self) -> Option<String> {
        self.snapshot().modes.map(|m| m.current_mode_id)
    }
}

/// The result of [`ExternalRuntime::connect`].
pub struct Opened {
    pub conn: Arc<LiveConn>,
    /// The agent starts without the history Oort holds (new session for an existing chat).
    pub needs_handoff: bool,
}

/// Protocol-specific connector that spawns/attaches an external agent and produces a [`LiveConn`].
#[async_trait]
pub trait ExternalConnector: Send + Sync {
    #[allow(clippy::too_many_arguments)]
    async fn open(
        &self,
        runtime: &ExternalRuntime,
        registry: &Registry,
        session_id: &str,
        rec: &AcpAgentRecord,
        binding: &AcpSessionBinding,
        cwd: Option<&str>,
        has_history: bool,
        bridge_ctx: BridgeSessionContext,
    ) -> Result<(LiveConn, bool), ApiError>;
}

/// Most bridge display calls kept per session waiting for the agent's report of them.
pub const UI_CALL_CAP: usize = 64;
/// How long a bridge display call waits for the agent's report of it.
pub const UI_CALL_TTL: Duration = Duration::from_secs(5 * 60);

/// Bridge call id → when it ran and what it displays.
type UiCalls = BTreeMap<String, (Instant, UiCallPayload)>;

/// Connection pool and shared session-scoped state for external agent backends.
pub struct ExternalRuntime {
    connector: Arc<dyn ExternalConnector>,
    conns: Mutex<BTreeMap<String, Arc<LiveConn>>>,
    /// Held while a session's agent starts, so that two callers (the first turn and a goal set
    /// right after it) share one process.
    opening: std::sync::Mutex<BTreeMap<String, Arc<Mutex<()>>>>,
    /// Capability-scoped internal MCP bridge credentials and in-flight cancellations (#230).
    bridge_auth: BridgeAuthStore,
    /// What the approval card of a pending permission request shows (session → call, preview).
    previews: std::sync::Mutex<BTreeMap<String, (String, Value)>>,
    /// Agents probed in the background for their config options since the server started.
    probed: std::sync::Mutex<BTreeSet<String>>,
    /// Sessions whose agent exited on its own, waiting for an explicit restart when the agent's
    /// `auto_restart` is off.
    exited: std::sync::Mutex<BTreeSet<String>>,
    /// `render_widget` / `render_canvas` calls the internal MCP bridge ran, waiting for the
    /// agent's tool update that reports them (session → bridge call id → call).
    ui_calls: std::sync::Mutex<BTreeMap<String, UiCalls>>,
}

impl ExternalRuntime {
    pub fn new(connector: Arc<dyn ExternalConnector>) -> Self {
        Self {
            connector,
            conns: Mutex::new(BTreeMap::new()),
            opening: std::sync::Mutex::new(BTreeMap::new()),
            bridge_auth: BridgeAuthStore::default(),
            previews: std::sync::Mutex::new(BTreeMap::new()),
            probed: std::sync::Mutex::new(BTreeSet::new()),
            exited: std::sync::Mutex::new(BTreeSet::new()),
            ui_calls: std::sync::Mutex::new(BTreeMap::new()),
        }
    }

    /// Whether the background probe of `agent_id` should run now: once per agent and process.
    pub fn claim_probe(&self, agent_id: &str) -> bool {
        self.probed
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(agent_id.to_string())
    }

    /// Records that the session's agent exited without being asked to.
    pub fn mark_exited(&self, session_id: &str) {
        self.exited
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(session_id.to_string());
    }

    /// An explicit restart (Retry): the next prompt may start the agent again.
    pub fn allow_restart(&self, session_id: &str) {
        self.exited
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(session_id);
    }

    pub fn set_preview(&self, session_id: &str, call_id: &str, preview: Value) {
        self.previews
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(session_id.to_string(), (call_id.to_string(), preview));
    }

    pub fn clear_preview(&self, session_id: &str) {
        self.previews
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(session_id);
    }

    pub fn preview(&self, session_id: &str, call_id: &str) -> Option<Value> {
        self.previews
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(session_id)
            .filter(|(c, _)| c == call_id)
            .map(|(_, p)| p.clone())
    }

    /// Keeps a display call the bridge ran until the runner finds its id in the agent's report
    /// of it. Expired entries go first, then the oldest past [`UI_CALL_CAP`].
    pub fn stash_ui_call(&self, session_id: &str, call_id: &str, call: UiCallPayload) {
        let mut all = self.ui_calls.lock().unwrap_or_else(|e| e.into_inner());
        let bucket = all.entry(session_id.to_string()).or_default();
        let now = Instant::now();
        bucket.retain(|_, (at, _)| now.duration_since(*at) < UI_CALL_TTL);
        while bucket.len() >= UI_CALL_CAP {
            // Bridge call ids are UUIDv7: the smallest is the oldest.
            let Some(oldest) = bucket.keys().next().cloned() else {
                break;
            };
            bucket.remove(&oldest);
        }
        bucket.insert(call_id.to_string(), (now, call));
    }

    /// Takes the display call the bridge ran as `call_id`, if it has not expired.
    pub fn take_ui_call(&self, session_id: &str, call_id: &str) -> Option<UiCallPayload> {
        let mut all = self.ui_calls.lock().unwrap_or_else(|e| e.into_inner());
        let bucket = all.get_mut(session_id)?;
        let (at, call) = bucket.remove(call_id)?;
        if bucket.is_empty() {
            all.remove(session_id);
        }
        (at.elapsed() < UI_CALL_TTL).then_some(call)
    }

    /// Drops the session's unclaimed display calls (its turn ended, or it was closed).
    pub fn clear_ui_calls(&self, session_id: &str) {
        self.ui_calls
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(session_id);
    }

    /// How many display calls the session has waiting.
    pub fn pending_ui_calls(&self, session_id: &str) -> usize {
        self.ui_calls
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(session_id)
            .map_or(0, BTreeMap::len)
    }

    pub async fn get(&self, session_id: &str) -> Option<Arc<LiveConn>> {
        let conns = self.conns.lock().await;
        conns
            .get(session_id)
            .filter(|c| !c.session.is_closed())
            .cloned()
    }

    /// Whether `conn` is still the session's connection (not evicted or replaced), closed or not.
    pub async fn holds(&self, session_id: &str, conn: &Arc<LiveConn>) -> bool {
        self.conns
            .lock()
            .await
            .get(session_id)
            .is_some_and(|c| Arc::ptr_eq(c, conn))
    }

    pub async fn evict(&self, session_id: &str) {
        let _ = self.disconnect(session_id, false).await;
    }

    /// Evicts and terminates the session's live connection/process, returning whether one was
    /// running. When `force` is true, skips graceful close handshakes.
    pub async fn disconnect(&self, session_id: &str, force: bool) -> bool {
        let conn = self.conns.lock().await.remove(session_id);
        self.bridge_auth.revoke_session(session_id);
        self.clear_ui_calls(session_id);
        self.clear_preview(session_id);
        if let Some(c) = conn {
            c.close(force).await;
            true
        } else {
            false
        }
    }

    pub async fn close_all(&self) {
        let all = std::mem::take(&mut *self.conns.lock().await);
        futures_util::future::join_all(
            all.into_values()
                .map(|c| async move { c.close(false).await }),
        )
        .await;
    }

    async fn evict_if_idle(&self, session_id: &str, expected: &Arc<LiveConn>) -> bool {
        let conn = {
            let mut conns = self.conns.lock().await;
            let Some(c) = conns.get(session_id) else {
                return false;
            };
            if !Arc::ptr_eq(c, expected) || c.is_busy() || c.idle_for() < c.idle_ttl {
                return false;
            }
            conns.remove(session_id)
        };
        self.bridge_auth.revoke_session(session_id);
        self.clear_ui_calls(session_id);
        if let Some(c) = conn {
            c.close(false).await;
        }
        true
    }

    /// Closes the session's connection once it has been unused for its idle TTL.
    ///
    /// At most one eviction task runs per [`LiveConn`], and a connection with an active turn
    /// ([`LiveConn::acquire_busy`]) is never evicted mid-turn.
    pub fn schedule_eviction(self: &Arc<Self>, session_id: String) {
        let me = Arc::clone(self);
        tokio::spawn(async move {
            let Some(tracked) = me.get(&session_id).await else {
                return;
            };
            if tracked.idle_ttl.is_zero() || tracked.eviction_scheduled.swap(true, Ordering::AcqRel)
            {
                return;
            }
            let idle_ttl = tracked.idle_ttl;
            loop {
                let Some(conn) = me.get(&session_id).await else {
                    return;
                };
                if !Arc::ptr_eq(&conn, &tracked) {
                    return;
                }
                if conn.is_busy() {
                    drop(conn);
                    tokio::time::sleep(Duration::from_secs(5).min(idle_ttl)).await;
                    continue;
                }
                let idle = conn.idle_for();
                if idle >= idle_ttl {
                    drop(conn);
                    if me.evict_if_idle(&session_id, &tracked).await {
                        tracing::debug!(session = %session_id, "closing idle external agent");
                        return;
                    }
                    tokio::time::sleep(Duration::from_secs(5).min(idle_ttl)).await;
                    continue;
                }
                let wait = idle_ttl.saturating_sub(idle).max(Duration::from_millis(50));
                drop(conn);
                tokio::time::sleep(wait).await;
            }
        });
    }

    /// Mints a capability-scoped token for the internal MCP bridge (#230).
    pub fn mint_bridge_token(&self, grant: BridgeGrant) -> String {
        self.bridge_auth.mint(grant)
    }

    /// Resolves an internal MCP bridge token to its [`BridgeGrant`].
    pub fn bridge_grant(&self, token: &str) -> Option<BridgeGrant> {
        self.bridge_auth.lookup(token)
    }

    /// Mints a baseline token (no session-control scopes) for `session_id`.
    pub fn bridge_token(&self, session_id: &str) -> String {
        self.mint_bridge_token(BridgeGrant::for_session(session_id))
    }

    pub fn bridge_session(&self, token: &str) -> Option<String> {
        self.bridge_grant(token).map(|g| g.session_id)
    }

    /// Registers an in-flight bridge JSON-RPC request for `notifications/cancelled`.
    pub fn register_bridge_call(
        &self,
        session_id: &str,
        rpc_id: &Value,
    ) -> (String, tokio_util::sync::CancellationToken) {
        self.bridge_auth.register_call(session_id, rpc_id)
    }

    /// Marks an in-flight bridge JSON-RPC request as completed.
    pub fn finish_bridge_call(&self, session_id: &str, rpc_key: &str) {
        self.bridge_auth.finish_call(session_id, rpc_key);
    }

    /// Cancels an in-flight bridge JSON-RPC request matching `(session_id, rpc_id)`.
    pub fn cancel_bridge_call(&self, session_id: &str, rpc_id: &Value) -> bool {
        self.bridge_auth.cancel_call(session_id, rpc_id)
    }

    /// The session's live connection, starting the agent and opening (or resuming) its remote
    /// session when there is none.
    pub async fn connect(
        &self,
        registry: &Registry,
        session_id: &str,
        binding: &AcpSessionBinding,
        cwd: Option<String>,
        has_history: bool,
        bridge_ctx: BridgeSessionContext,
    ) -> Result<Opened, ApiError> {
        let opening = {
            let mut all = self.opening.lock().unwrap_or_else(|e| e.into_inner());
            all.retain(|_, lock| Arc::strong_count(lock) > 1);
            Arc::clone(all.entry(session_id.to_string()).or_default())
        };
        let _opening = opening.lock().await;
        if let Some(conn) = self.get(session_id).await {
            conn.touch();
            return Ok(Opened {
                conn,
                needs_handoff: false,
            });
        }
        // A connection still in the pool but closed: the agent exited on its own.
        let dead = {
            let mut conns = self.conns.lock().await;
            match conns.get(session_id) {
                Some(c) if c.session.is_closed() => conns.remove(session_id),
                _ => None,
            }
        };
        if dead.is_some() {
            self.mark_exited(session_id);
        }
        let agent_id = binding.acp_agent_id.as_deref().ok_or_else(|| {
            ApiError::Conflict("the ACP agent of this session was deleted".into())
        })?;
        let rec = registry
            .acp_agents
            .get_acp_agent(agent_id)
            .await
            .map_err(|e| match e {
                oort_agent::StoreError::NotFound(_) => {
                    ApiError::Conflict("the ACP agent of this session was deleted".into())
                }
                other => other.into(),
            })?;
        if !rec.enabled {
            return Err(ApiError::Conflict(format!(
                "ACP agent `{}` is disabled",
                rec.name
            )));
        }
        let exited = self
            .exited
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .contains(session_id);
        if exited {
            if !rec.options.auto_restart {
                return Err(ApiError::Conflict(format!(
                    "ACP agent `{}` exited and automatic restart is off; retry to start it again",
                    rec.name
                )));
            }
            self.allow_restart(session_id);
        }
        let (conn, needs_handoff) = self
            .connector
            .open(
                self,
                registry,
                session_id,
                &rec,
                binding,
                cwd.as_deref(),
                has_history,
                bridge_ctx,
            )
            .await?;
        let conn = Arc::new(conn);
        let snapshot = conn.snapshot();
        remember_config(registry, &rec.id, &snapshot.config).await;
        remember_commands(registry, &rec.id, &snapshot.commands).await;
        self.conns
            .lock()
            .await
            .insert(session_id.to_string(), Arc::clone(&conn));
        Ok(Opened {
            conn,
            needs_handoff,
        })
    }
}

/// What a non-conversation update changed for the chat.
#[derive(Debug, Default)]
pub struct InfoChange {
    /// Usage snapshot was stored.
    pub usage: bool,
    /// The agent's new title, when it replaced the chat's.
    pub title: Option<String>,
}

/// Stores what `Usage` and `SessionInfo` updates report. What the agent's cost grew by is added
/// to `turn_cost` during a turn, to be booked with the turn's tokens when it ends; outside a
/// turn (`None`) it is booked at once.
pub async fn record_info(
    registry: &Registry,
    session_id: &str,
    update: &ExternalUpdate,
    turn_cost: Option<&mut f64>,
) -> InfoChange {
    let mut change = InfoChange::default();
    match update {
        ExternalUpdate::Usage(u) => {
            let before = registry.acp_agents.acp_binding(session_id).await.ok();
            if let Some(delta) = super::usage::cost_delta(before.as_ref(), u.cost_usd) {
                match turn_cost {
                    Some(sum) => *sum += delta,
                    None => {
                        let agent = before.as_ref().and_then(|b| b.acp_agent_id.as_deref());
                        super::usage::book_turn(registry, session_id, agent, None, delta).await;
                    }
                }
            }
            match registry
                .acp_agents
                .set_acp_usage(session_id, &u.raw_json)
                .await
            {
                Ok(()) => change.usage = true,
                Err(e) => {
                    tracing::warn!(session = %session_id, error = %e, "external agent usage not stored")
                }
            }
        }
        ExternalUpdate::SessionInfo(i) => {
            if let Some(title) = &i.title {
                let title: String = title.trim().chars().take(200).collect();
                if !title.is_empty()
                    && matches!(
                        registry
                            .acp_agents
                            .set_agent_title(session_id, &title)
                            .await,
                        Ok(true)
                    )
                {
                    change.title = Some(title);
                }
            }
        }
        _ => {}
    }
    change
}

/// The config options stored with an agent's probe, if it recorded any.
pub fn probed_config(probe: Option<&Value>) -> Option<Vec<ExternalConfigOption>> {
    probe
        .and_then(|p| p.get("config_options"))
        .and_then(|v| serde_json::from_value::<Vec<ExternalConfigOption>>(v.clone()).ok())
        .filter(|c| !c.is_empty())
}

/// The slash commands an agent last advertised, kept with its probe so offline chats still offer
/// them.
pub fn probed_commands(probe: Option<&Value>) -> Option<Value> {
    probe
        .and_then(|p| p.get("commands"))
        .filter(|c| c.as_array().is_some_and(|a| !a.is_empty()))
        .cloned()
}

/// Stores the commands a live session advertised with the agent's probe, when they changed.
pub async fn remember_commands(registry: &Registry, agent_id: &str, commands: &[Value]) {
    if commands.is_empty() {
        return;
    }
    let value = Value::Array(commands.to_vec());
    let Ok(rec) = registry.acp_agents.get_acp_agent(agent_id).await else {
        return;
    };
    if probed_commands(rec.probe.as_ref()).as_ref() == Some(&value) {
        return;
    }
    let mut probe = match rec.probe {
        Some(p @ Value::Object(_)) => p,
        _ => serde_json::json!({}),
    };
    probe["commands"] = value;
    if let Err(e) = registry.acp_agents.set_acp_probe(agent_id, &probe).await {
        tracing::warn!(agent = %agent_id, error = %e, "could not store external agent commands");
    }
}

/// Stores the options a live session advertised with the agent's probe when they changed, so
/// new chats and offline sessions show the latest model and thinking pickers.
pub async fn remember_config(registry: &Registry, agent_id: &str, config: &[ExternalConfigOption]) {
    if config.is_empty() {
        return;
    }
    let Ok(value) = serde_json::to_value(config) else {
        return;
    };
    let Ok(rec) = registry.acp_agents.get_acp_agent(agent_id).await else {
        return;
    };
    if rec.probe.as_ref().and_then(|p| p.get("config_options")) == Some(&value) {
        return;
    }
    let mut probe = match rec.probe {
        Some(p @ Value::Object(_)) => p,
        _ => serde_json::json!({}),
    };
    probe["config_options"] = value;
    if let Err(e) = registry.acp_agents.set_acp_probe(agent_id, &probe).await {
        tracing::warn!(agent = %agent_id, error = %e, "could not store external agent config options");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    struct NoopConnector;

    #[async_trait]
    impl ExternalConnector for NoopConnector {
        async fn open(
            &self,
            _runtime: &ExternalRuntime,
            _registry: &Registry,
            _session_id: &str,
            _rec: &AcpAgentRecord,
            _binding: &AcpSessionBinding,
            _cwd: Option<&str>,
            _has_history: bool,
            _bridge_ctx: BridgeSessionContext,
        ) -> Result<(LiveConn, bool), ApiError> {
            Err(ApiError::BadGateway("noop connector".into()))
        }
    }

    fn test_runtime() -> ExternalRuntime {
        ExternalRuntime::new(Arc::new(NoopConnector))
    }

    fn ui(n: usize) -> UiCallPayload {
        UiCallPayload {
            name: "render_widget".into(),
            arguments: json!({ "n": n }),
        }
    }

    fn call_id(n: usize) -> String {
        format!("oort_mcp_{n:032x}")
    }

    #[test]
    fn ui_calls_are_taken_once() {
        let rt = test_runtime();
        rt.stash_ui_call("s", &call_id(1), ui(1));
        assert_eq!(rt.take_ui_call("other", &call_id(1)), None);
        assert_eq!(rt.take_ui_call("s", &call_id(1)), Some(ui(1)));
        assert_eq!(rt.take_ui_call("s", &call_id(1)), None);
        assert_eq!(rt.pending_ui_calls("s"), 0);
        // The emptied bucket is gone too.
        assert!(rt.ui_calls.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn ui_calls_go_with_the_turn_and_the_session() {
        let rt = test_runtime();
        rt.stash_ui_call("s", &call_id(1), ui(1));
        rt.stash_ui_call("t", &call_id(2), ui(2));
        rt.clear_ui_calls("s");
        assert_eq!(rt.pending_ui_calls("s"), 0);
        assert_eq!(rt.pending_ui_calls("t"), 1);
        rt.evict("t").await;
        assert_eq!(rt.pending_ui_calls("t"), 0);
    }

    #[test]
    fn ui_calls_are_capped_oldest_first() {
        let rt = test_runtime();
        for n in 0..UI_CALL_CAP + 3 {
            rt.stash_ui_call("s", &call_id(n), ui(n));
        }
        assert_eq!(rt.pending_ui_calls("s"), UI_CALL_CAP);
        assert_eq!(rt.take_ui_call("s", &call_id(2)), None);
        assert_eq!(rt.take_ui_call("s", &call_id(3)), Some(ui(3)));
        assert_eq!(
            rt.take_ui_call("s", &call_id(UI_CALL_CAP + 2)),
            Some(ui(UI_CALL_CAP + 2))
        );
    }

    #[test]
    fn expired_ui_calls_are_dropped() {
        let rt = test_runtime();
        let Some(long_ago) = Instant::now().checked_sub(UI_CALL_TTL + Duration::from_secs(1))
        else {
            return; // The clock started too recently to go back that far.
        };
        rt.ui_calls
            .lock()
            .unwrap()
            .entry("s".into())
            .or_default()
            .extend([
                (call_id(1), (long_ago, ui(1))),
                (call_id(2), (long_ago, ui(2))),
            ]);
        // Taking an expired call gives nothing; a new stash sweeps the rest.
        assert_eq!(rt.take_ui_call("s", &call_id(1)), None);
        rt.stash_ui_call("s", &call_id(3), ui(3));
        assert_eq!(rt.pending_ui_calls("s"), 1);
        assert_eq!(rt.take_ui_call("s", &call_id(3)), Some(ui(3)));
    }
}

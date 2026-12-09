//! Live ACP connections, one agent process (or remote connection) per Oort session.
//!
//! A connection outlives the runner that uses it: a stopped turn or a closed tab does not
//! restart the agent. It is closed after the agent's `idle_ttl_secs` without use, when the
//! session is deleted, and on shutdown; the agent's session id stays in SQLite so the next
//! prompt can `session/load` it.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use oort_acp::protocol::{
    AvailableCommand, ConfigOption, ConfigValue, InitializeResponse, McpServer, McpServerHttp,
    RequestPermissionOutcome, SessionModeState, SessionUpdate, config_view,
};
use oort_acp::{AcpClient, AcpEvent};
use oort_llm::UiCallPayload;
use oort_storage::acp::{AcpAgentRecord, AcpSessionBinding};
use serde::Serialize;
use tokio::sync::{Mutex, mpsc};

use crate::acp::driver::{
    AcpDriverSession, ExternalCapabilities, ExternalDriverError, ExternalSession, GoalAction,
    GoalCapability, GoalSnapshot,
};
use crate::api::ApiError;
use crate::registry::Registry;

/// What the chat header and composer show: modes, config options (model, thought level, …),
/// slash commands, and optional backend-managed goal state.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct LiveState {
    pub modes: Option<SessionModeState>,
    pub config: Vec<ConfigOption>,
    pub commands: Vec<AvailableCommand>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub goal: Option<GoalSnapshot>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub goal_capability: Option<GoalCapability>,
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

pub struct LiveConn {
    pub agent_id: String,
    pub agent_name: String,
    pub client: AcpClient,
    pub session: Arc<dyn ExternalSession>,
    pub events: Mutex<mpsc::Receiver<AcpEvent>>,
    pub init: InitializeResponse,
    pub acp_session_id: String,
    pub state: std::sync::Mutex<LiveState>,
    idle_ttl: Duration,
    last_used: std::sync::Mutex<Instant>,
    busy: AtomicUsize,
    eviction_scheduled: AtomicBool,
}

impl LiveConn {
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

    /// Applies state updates (`current_mode_update`, `available_commands_update`,
    /// `config_option_update`, and optional `_meta.goal` snapshots). Returns whether something
    /// changed.
    pub fn apply(&self, update: &SessionUpdate) -> bool {
        if let SessionUpdate::CurrentModeUpdate(m) = update {
            return self.set_current_mode(&m.current_mode_id.0);
        }
        let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
        match update {
            SessionUpdate::AvailableCommandsUpdate(c) => {
                s.commands = c.available_commands.clone();
                true
            }
            SessionUpdate::ConfigOptionUpdate(u) => {
                let config = config_view(&u.config_options);
                let changed = s.config != config;
                s.config = config;
                changed
            }
            SessionUpdate::SessionInfoUpdate(info) => {
                if let Some(goal) = GoalSnapshot::parse_meta_update(info.meta.as_ref()) {
                    let changed = s.goal != goal;
                    s.goal = goal;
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
            Some(modes) if &*modes.current_mode_id.0 != mode => {
                modes.current_mode_id = mode.to_string().into();
                true
            }
            Some(_) => false,
            None => {
                s.modes = Some(SessionModeState::new(mode.to_string(), vec![]));
                true
            }
        }
    }

    pub fn set_config(&self, config: Vec<ConfigOption>) {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).config = config;
    }

    /// `session/set_config_option`, keeping the live state in step with the agent's answer.
    pub async fn set_config_option(
        &self,
        config_id: &str,
        value: ConfigValue,
    ) -> Result<(), oort_acp::AcpError> {
        let config = self
            .client
            .set_config_option(&self.acp_session_id, config_id, value)
            .await?;
        // An agent that answers without the option set announces it with an update instead.
        if !config.is_empty() {
            self.set_config(config);
        }
        Ok(())
    }

    /// Ends the connection, first asking the agent to close the session (`session/close`) when
    /// it supports that and is still connected.
    pub async fn close(&self) {
        if !self.client.is_closed()
            && self
                .init
                .agent_capabilities
                .session_capabilities
                .close
                .is_some()
            && let Err(e) = self
                .client
                .close_session(&self.acp_session_id, Duration::from_secs(3))
                .await
        {
            tracing::debug!(error = %e, "session/close failed");
        }
        self.client.shutdown().await;
    }

    pub fn current_mode(&self) -> Option<String> {
        self.snapshot()
            .modes
            .map(|m| m.current_mode_id.0.to_string())
    }
}

/// The result of [`AcpRuntime::connect`].
pub struct Opened {
    pub conn: Arc<LiveConn>,
    /// The agent starts without the history Oort holds (new session for an existing chat).
    pub needs_handoff: bool,
}

/// Most bridge display calls kept per session waiting for the agent's report of them.
pub const UI_CALL_CAP: usize = 64;
/// How long a bridge display call waits for the agent's report of it.
pub const UI_CALL_TTL: Duration = Duration::from_secs(5 * 60);

/// Bridge call id → when it ran and what it displays.
type UiCalls = BTreeMap<String, (Instant, UiCallPayload)>;

#[derive(Default)]
pub struct AcpRuntime {
    conns: Mutex<BTreeMap<String, Arc<LiveConn>>>,
    /// Bridge tokens of the internal MCP server (token → session id).
    pub bridge_tokens: std::sync::Mutex<BTreeMap<String, String>>,
    /// What the approval card of a pending permission request shows (session → call, preview).
    previews: std::sync::Mutex<BTreeMap<String, (String, serde_json::Value)>>,
    /// Agents probed in the background for their config options since the server started.
    probed: std::sync::Mutex<BTreeSet<String>>,
    /// Sessions whose agent exited on its own, waiting for an explicit restart when the agent's
    /// `auto_restart` is off.
    exited: std::sync::Mutex<BTreeSet<String>>,
    /// `render_widget` / `render_canvas` calls the internal MCP bridge ran, waiting for the
    /// agent's `tool_call_update` that reports them (session → bridge call id → call).
    ui_calls: std::sync::Mutex<BTreeMap<String, UiCalls>>,
}

impl AcpRuntime {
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

    pub fn set_preview(&self, session_id: &str, call_id: &str, preview: serde_json::Value) {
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

    pub fn preview(&self, session_id: &str, call_id: &str) -> Option<serde_json::Value> {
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
            .filter(|c| !c.client.is_closed())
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

    /// Evicts and terminates the session's live ACP connection/process, returning whether one was
    /// running. When `force` is true, skips `session/close` and shuts down the transport directly.
    pub async fn disconnect(&self, session_id: &str, force: bool) -> bool {
        let conn = self.conns.lock().await.remove(session_id);
        self.bridge_tokens
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|_, s| s != session_id);
        self.clear_ui_calls(session_id);
        self.clear_preview(session_id);
        if let Some(c) = conn {
            if force {
                c.client.shutdown().await;
            } else {
                c.close().await;
            }
            true
        } else {
            false
        }
    }

    pub async fn close_all(&self) {
        let all = std::mem::take(&mut *self.conns.lock().await);
        futures_util::future::join_all(all.into_values().map(|c| async move { c.close().await }))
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
        self.bridge_tokens
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|_, s| s != session_id);
        self.clear_ui_calls(session_id);
        if let Some(c) = conn {
            c.close().await;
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
                        tracing::debug!(session = %session_id, "closing idle ACP agent");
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

    /// A token for the internal MCP bridge of this session.
    pub fn bridge_token(&self, session_id: &str) -> String {
        let mut tokens = self.bridge_tokens.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((t, _)) = tokens.iter().find(|(_, s)| *s == session_id) {
            return t.clone();
        }
        // Two v7 UUIDs: 148 random bits.
        let token = format!(
            "{}{}",
            uuid::Uuid::now_v7().simple(),
            uuid::Uuid::now_v7().simple()
        );
        tokens.insert(token.clone(), session_id.to_string());
        token
    }

    pub fn bridge_session(&self, token: &str) -> Option<String> {
        self.bridge_tokens
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(token)
            .cloned()
    }

    /// The session's live connection, starting the agent and opening (or loading) its ACP
    /// session when there is none.
    pub async fn connect(
        &self,
        registry: &Registry,
        session_id: &str,
        binding: &AcpSessionBinding,
        cwd: Option<String>,
        has_history: bool,
    ) -> Result<Opened, ApiError> {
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
                Some(c) if c.client.is_closed() => conns.remove(session_id),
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
        let cwd = super::config::working_dir(&rec, cwd.as_deref()).unwrap_or_else(|| {
            std::env::current_dir()
                .map(|p| p.display().to_string())
                .unwrap_or_else(|_| "/".into())
        });
        let (conn, needs_handoff) = self
            .open(registry, session_id, &rec, binding, &cwd, has_history)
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

    async fn open(
        &self,
        registry: &Registry,
        session_id: &str,
        rec: &AcpAgentRecord,
        binding: &AcpSessionBinding,
        cwd: &str,
        has_history: bool,
    ) -> Result<(LiveConn, bool), ApiError> {
        let spec = super::config::transport_spec(registry, rec, Some(cwd)).await?;
        let connected = oort_acp::connect_with(
            &spec,
            Duration::from_secs(rec.options.startup_timeout_secs),
            super::config::offer(rec),
        )
        .await
        .map_err(|e| ApiError::BadGateway(format!("ACP agent `{}`: {e}", rec.name)))?;
        let caps = &connected.init.agent_capabilities;
        let mut mcp =
            super::config::forwarded_mcp(registry, rec, caps.mcp_capabilities.http).await?;
        if rec.options.expose_oort_internal_mcp {
            // An SSH agent with a reverse tunnel reaches Oort through its own loopback.
            let reverse = super::config::reverse_port(registry, rec);
            let base = match reverse {
                Some(port) => format!("http://127.0.0.1:{port}"),
                None => registry.loopback_url.clone(),
            };
            let url = || format!("{base}/api/acp/mcp/{}", self.bridge_token(session_id));
            if caps.mcp_capabilities.http {
                mcp.push(McpServer::Http(McpServerHttp::new(
                    super::bridge::SERVER_NAME,
                    url(),
                )));
            } else if reverse.is_some() {
                // No HTTP MCP on the remote agent: a stdio bridge to the tunnelled URL.
                mcp.push(McpServer::Stdio(
                    oort_acp::protocol::McpServerStdio::new(super::bridge::SERVER_NAME, "npx")
                        .args(vec![
                            "-y".into(),
                            "mcp-remote".into(),
                            url(),
                            "--allow-http".into(),
                        ]),
                ));
            } else if let Some(command) = super::config::relay_command(registry, rec) {
                // Every agent takes stdio MCP servers (#124).
                mcp.push(crate::mcp_relay::stdio_server(
                    command,
                    super::bridge::SERVER_NAME,
                    &url(),
                    &BTreeMap::new(),
                ));
            }
        }
        let client = connected.client.clone();
        // `auth_required` in the message lets the chat offer the agent's sign-in methods.
        let fail = |e: oort_acp::AcpError| {
            if oort_acp::is_auth_required(&e) {
                ApiError::BadGateway(format!(
                    "ACP agent `{}` needs authentication (auth_required): {e}",
                    rec.name
                ))
            } else {
                ApiError::BadGateway(format!("ACP agent `{}`: {e}", rec.name))
            }
        };
        let mut modes = None;
        let mut config = vec![];
        let mut acp_sid = None;
        // `session/resume` reattaches without replaying the history; preferred over `load`.
        if let Some(sid) = &binding.acp_session_id
            && caps.session_capabilities.resume.is_some()
        {
            match client.resume_session(sid, cwd, mcp.clone()).await {
                Ok(r) => {
                    modes = r.modes;
                    config = r
                        .config_options
                        .as_deref()
                        .map(config_view)
                        .unwrap_or_default();
                    acp_sid = Some(sid.clone());
                }
                Err(e) => {
                    tracing::warn!(session = %session_id, error = %e, "session/resume failed; trying session/load")
                }
            }
        }
        if acp_sid.is_none()
            && let Some(sid) = &binding.acp_session_id
            && caps.load_session
        {
            match client.load_session(sid, cwd, mcp.clone()).await {
                Ok(r) => {
                    modes = r.modes;
                    config = r
                        .config_options
                        .as_deref()
                        .map(config_view)
                        .unwrap_or_default();
                    acp_sid = Some(sid.clone());
                }
                Err(e) => {
                    tracing::warn!(session = %session_id, error = %e, "session/load failed; starting a new ACP session")
                }
            }
        }
        let needs_handoff = acp_sid.is_none() && has_history;
        let fresh = acp_sid.is_none();
        let acp_sid = match acp_sid {
            Some(s) => s,
            None => {
                let r = match client.new_session(cwd, mcp).await {
                    Ok(r) => r,
                    Err(e) => {
                        client.shutdown().await;
                        return Err(fail(e));
                    }
                };
                modes = r.modes;
                config = r
                    .config_options
                    .as_deref()
                    .map(config_view)
                    .unwrap_or_default();
                registry
                    .acp_agents
                    .set_acp_session_id(session_id, Some(&r.session_id.0))
                    .await?;
                r.session_id.0.to_string()
            }
        };
        let session: Arc<dyn ExternalSession> = Arc::new(AcpDriverSession::new(
            rec.id.clone(),
            rec.name.clone(),
            acp_sid.clone(),
            client.clone(),
            &connected.init,
        ));
        let goal_capability = session.capabilities().goal;
        let conn = LiveConn {
            agent_id: rec.id.clone(),
            agent_name: rec.name.clone(),
            client: client.clone(),
            session,
            events: Mutex::new(connected.events),
            init: connected.init.clone(),
            acp_session_id: acp_sid.clone(),
            state: std::sync::Mutex::new(LiveState {
                modes,
                config,
                commands: vec![],
                goal: None,
                goal_capability,
            }),
            idle_ttl: Duration::from_secs(rec.options.idle_ttl_secs),
            last_used: std::sync::Mutex::new(Instant::now()),
            busy: AtomicUsize::new(0),
            eviction_scheduled: AtomicBool::new(false),
        };
        // `session/load` replays the conversation; Oort already shows it from SQLite, so only
        // state updates are kept.
        {
            let mut events = conn.events.lock().await;
            while let Ok(ev) = events.try_recv() {
                match ev {
                    AcpEvent::Update(n) => {
                        conn.apply(&n.update);
                        record_info(registry, session_id, &n.update, None).await;
                    }
                    AcpEvent::Permission(p) => p.respond(RequestPermissionOutcome::Cancelled),
                    // Nobody to ask yet: dropping the request answers `cancel`.
                    AcpEvent::Elicitation(_)
                    | AcpEvent::ElicitationComplete(_)
                    | AcpEvent::TerminalCreate(_)
                    | AcpEvent::TerminalOutput(_)
                    | AcpEvent::TerminalWaitForExit(_)
                    | AcpEvent::TerminalKill(_)
                    | AcpEvent::TerminalRelease(_)
                    | AcpEvent::FsRead(_)
                    | AcpEvent::FsWrite(_) => {}
                }
            }
        }
        // The mode the user last chose, else the agent's configured default.
        let wanted = binding
            .acp_mode
            .clone()
            .or_else(|| rec.options.default_mode.clone());
        if let Some(mode) = wanted
            && conn.current_mode().as_deref() != Some(mode.as_str())
            && conn
                .snapshot()
                .modes
                .is_some_and(|m| m.available_modes.iter().any(|x| *x.id.0 == *mode))
        {
            match client.set_mode(&acp_sid, &mode).await {
                Ok(()) => {
                    conn.set_current_mode(&mode);
                }
                Err(e) => tracing::warn!(error = %e, "session/set_mode failed"),
            }
        }
        // Apply model first (either the chat's choice or the agent's `default_model`) so
        // dependent options like `reasoning_effort` see the right model's available values.
        let model_opt = conn
            .snapshot()
            .config
            .into_iter()
            .find(|o| o.category.as_deref() == Some("model") || o.id == "model");
        let model_id = model_opt.as_ref().map(|o| o.id.clone());
        if let Some(opt) = model_opt {
            if let Some(v) = binding.acp_config.get(&opt.id) {
                if let Some(value) = ConfigValue::from_json(v)
                    && opt.accepts(&value)
                    && opt.current() != value
                    && let Err(e) = conn.set_config_option(&opt.id, value).await
                {
                    tracing::warn!(error = %e, config = %opt.id, "session/set_config_option failed");
                }
            } else if fresh && let Some(model) = rec.options.default_model.as_deref() {
                let value = ConfigValue::Id(model.to_string());
                if !opt.accepts(&value) {
                    tracing::warn!(agent = %rec.name, model, "default_model is not one of the agent's models");
                } else if opt.current() != value
                    && let Err(e) = conn.set_config_option(&opt.id, value).await
                {
                    tracing::warn!(error = %e, "session/set_config_option (default_model) failed");
                }
            }
        }
        // Remaining config options the user chose in this chat (thought level, toggles, …).
        for (id, v) in &binding.acp_config {
            if model_id.as_deref() == Some(id.as_str()) {
                continue;
            }
            let Some(value) = ConfigValue::from_json(v) else {
                continue;
            };
            let Some(opt) = conn.snapshot().config.into_iter().find(|o| &o.id == id) else {
                continue;
            };
            if opt.accepts(&value)
                && opt.current() != value
                && let Err(e) = conn.set_config_option(id, value).await
            {
                tracing::warn!(error = %e, config = %id, "session/set_config_option failed");
            }
        }
        Ok((conn, needs_handoff))
    }
}

/// What a `session/update` other than the conversation changed for the chat.
#[derive(Debug, Default)]
pub struct InfoChange {
    /// `usage_update` was stored.
    pub usage: bool,
    /// The agent's new title, when it replaced the chat's (`session_info_update`).
    pub title: Option<String>,
}

/// Stores what `usage_update` and `session_info_update` report. What the agent's cost grew by is
/// added to `turn_cost` during a turn, to be booked with the turn's tokens when it ends;
/// outside a turn (`None`) it is booked at once.
pub async fn record_info(
    registry: &Registry,
    session_id: &str,
    update: &SessionUpdate,
    turn_cost: Option<&mut f64>,
) -> InfoChange {
    let mut change = InfoChange::default();
    match update {
        SessionUpdate::UsageUpdate(u) => {
            let mut v = serde_json::to_value(u).unwrap_or_default();
            if let Some(o) = v.as_object_mut() {
                o.remove("_meta");
            }
            let before = registry.acp_agents.acp_binding(session_id).await.ok();
            if let Some(delta) = super::usage::cost_delta(before.as_ref(), u) {
                match turn_cost {
                    Some(sum) => *sum += delta,
                    None => {
                        let agent = before.as_ref().and_then(|b| b.acp_agent_id.as_deref());
                        super::usage::book_turn(registry, session_id, agent, None, delta).await;
                    }
                }
            }
            match registry.acp_agents.set_acp_usage(session_id, &v).await {
                Ok(()) => change.usage = true,
                Err(e) => tracing::warn!(session = %session_id, error = %e, "ACP usage not stored"),
            }
        }
        SessionUpdate::SessionInfoUpdate(i) => {
            if let oort_acp::protocol::MaybeUndefined::Value(title) = &i.title {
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
pub fn probed_config(probe: Option<&serde_json::Value>) -> Option<Vec<ConfigOption>> {
    probe
        .and_then(|p| p.get("config_options"))
        .and_then(|v| serde_json::from_value::<Vec<ConfigOption>>(v.clone()).ok())
        .filter(|c| !c.is_empty())
}

/// The slash commands an agent last advertised (`available_commands_update`), kept with its
/// probe so that chats which are not connected still offer them.
pub fn probed_commands(probe: Option<&serde_json::Value>) -> Option<serde_json::Value> {
    probe
        .and_then(|p| p.get("commands"))
        .filter(|c| c.as_array().is_some_and(|a| !a.is_empty()))
        .cloned()
}

/// Stores the commands a live session advertised with the agent's probe, when they changed.
pub async fn remember_commands(registry: &Registry, agent_id: &str, commands: &[AvailableCommand]) {
    if commands.is_empty() {
        return;
    }
    let Ok(value) = serde_json::to_value(commands) else {
        return;
    };
    let Ok(rec) = registry.acp_agents.get_acp_agent(agent_id).await else {
        return;
    };
    if probed_commands(rec.probe.as_ref()).as_ref() == Some(&value) {
        return;
    }
    let mut probe = match rec.probe {
        Some(p @ serde_json::Value::Object(_)) => p,
        _ => serde_json::json!({}),
    };
    probe["commands"] = value;
    if let Err(e) = registry.acp_agents.set_acp_probe(agent_id, &probe).await {
        tracing::warn!(agent = %agent_id, error = %e, "could not store the ACP commands");
    }
}

/// Stores the options a live session advertised with the agent's probe when they changed, so
/// new chats and offline sessions show the latest model and thinking pickers.
pub async fn remember_config(registry: &Registry, agent_id: &str, config: &[ConfigOption]) {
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
        Some(p @ serde_json::Value::Object(_)) => p,
        _ => serde_json::json!({}),
    };
    probe["config_options"] = value;
    if let Err(e) = registry.acp_agents.set_acp_probe(agent_id, &probe).await {
        tracing::warn!(agent = %agent_id, error = %e, "could not store the ACP config options");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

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
        let rt = AcpRuntime::default();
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
        let rt = AcpRuntime::default();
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
        let rt = AcpRuntime::default();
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
        let rt = AcpRuntime::default();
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

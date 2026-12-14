//! Plugin channels (#98 Phase 3): one supervised process per enabled channel whose kind an
//! active plugin declares in `[[channels]]`, speaking duplex NDJSON ([`DuplexProcess`]).
//!
//! [`reconcile`] compares what runs with what should: it runs at start-up and whenever a
//! channel or a plugin changes ([`Runtime::changed`]). A process whose plugin, command, mode or
//! (resolved) configuration changed is stopped and started again with a new `init`. What a
//! process reports as `inbound` goes to [`super::inbound::route`].

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use async_trait::async_trait;
use oort_plugins::{DuplexProcess, DuplexSpec, DuplexStatus, RunError};
use oort_storage::notifications::ChannelRecord;
use serde::Serialize;
use serde_json::{Value, json};
use tokio::sync::{Notify, mpsc};
use tokio::task::JoinHandle;

use super::adapter::{
    ChannelAdapter, ChannelError, InboundTransport, LOOPBACK, OutboundMessage, SentMessageRef, WEB,
};
use super::inbound::{InboundEvent, route};
use crate::manager::SessionManager;

/// Each request to a channel process (a delivery attempt allows 10 s).
const CALL_TIMEOUT: Duration = Duration::from_secs(8);
/// `init` may connect to the platform first.
const INIT_TIMEOUT: Duration = Duration::from_secs(20);

/// What Settings shows about a channel's process.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RuntimeView {
    pub plugin_id: String,
    pub plugin_name: String,
    /// `starting`, `healthy`, `backing_off`, `stopped` or `error`.
    pub state: String,
    /// [`DuplexStatus::describe`], or why it cannot start.
    pub detail: String,
    /// The process's last line on stderr.
    pub last_stderr: String,
}

struct Running {
    fingerprint: String,
    can_edit: bool,
    can_sticker: bool,
    can_stream: bool,
    plugin_id: String,
    plugin_name: String,
    process: Arc<DuplexProcess>,
    forward: JoinHandle<()>,
}

/// The plugin channel processes.
#[derive(Default)]
pub struct Runtime {
    running: Mutex<BTreeMap<String, Running>>,
    /// Channels that should run but cannot: `(plugin id, plugin name, why)`.
    problems: Mutex<BTreeMap<String, (String, String, String)>>,
    changed: Notify,
    /// One reconciliation at a time.
    syncing: tokio::sync::Mutex<()>,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl Runtime {
    /// Something that decides which processes run has changed.
    pub fn changed(&self) {
        self.changed.notify_one();
    }

    /// The adapter of a running channel process.
    pub fn adapter(&self, channel: &str) -> Option<PluginChannelAdapter> {
        lock(&self.running)
            .get(channel)
            .map(|r| PluginChannelAdapter {
                process: r.process.clone(),
                can_edit: r.can_edit,
                can_sticker: r.can_sticker,
                can_stream: r.can_stream,
            })
    }

    /// Waits up to `timeout` while the channel's process is starting.
    pub async fn settle(&self, channel: &str, timeout: Duration) {
        let until = tokio::time::Instant::now() + timeout;
        while tokio::time::Instant::now() < until
            && self.view(channel).is_some_and(|v| v.state == "starting")
        {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    pub fn view(&self, channel: &str) -> Option<RuntimeView> {
        if let Some(r) = lock(&self.running).get(channel) {
            let status = r.process.status();
            let state = match &status {
                DuplexStatus::Starting => "starting",
                DuplexStatus::Healthy => "healthy",
                DuplexStatus::BackingOff { .. } => "backing_off",
                DuplexStatus::Stopped => "stopped",
            };
            return Some(RuntimeView {
                plugin_id: r.plugin_id.clone(),
                plugin_name: r.plugin_name.clone(),
                state: state.into(),
                detail: status.describe(),
                last_stderr: r.process.last_stderr(),
            });
        }
        let problems = lock(&self.problems);
        let (plugin_id, plugin_name, why) = problems.get(channel)?;
        Some(RuntimeView {
            plugin_id: plugin_id.clone(),
            plugin_name: plugin_name.clone(),
            state: "error".into(),
            detail: why.clone(),
            last_stderr: String::new(),
        })
    }

    async fn stop_all(&self) {
        let all: Vec<Running> = std::mem::take(&mut *lock(&self.running))
            .into_values()
            .collect();
        for r in all {
            stop(r).await;
        }
    }
}

async fn stop(r: Running) {
    r.forward.abort();
    r.process.shutdown().await;
}

/// `env:NAME` values of the configuration, replaced by the variable's value.
pub fn resolve_env(config: &Value) -> Result<Value, String> {
    fn walk(v: &Value, at: &str) -> Result<Value, String> {
        Ok(match v {
            Value::String(s) => match s.strip_prefix("env:") {
                Some(name)
                    if !name.is_empty()
                        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') =>
                {
                    Value::String(
                        std::env::var(name)
                            .map_err(|_| format!("{at}: env:{name} is not set on the server"))?,
                    )
                }
                _ => v.clone(),
            },
            Value::Object(m) => Value::Object(
                m.iter()
                    .map(|(k, x)| Ok((k.clone(), walk(x, k)?)))
                    .collect::<Result<_, String>>()?,
            ),
            Value::Array(a) => Value::Array(
                a.iter()
                    .map(|x| walk(x, at))
                    .collect::<Result<_, String>>()?,
            ),
            other => other.clone(),
        })
    }
    walk(config, "config")
}

/// A channel's process, declared by an active plugin, ready to start.
struct Wanted {
    fingerprint: String,
    can_edit: bool,
    can_sticker: bool,
    can_stream: bool,
    plugin_id: String,
    plugin_name: String,
    spec: DuplexSpec,
}

fn wanted(
    m: &SessionManager,
    ch: &ChannelRecord,
    plugins: &[Arc<crate::plugins::Installed>],
) -> Option<Result<Wanted, (String, String, String)>> {
    let (p, decl) = plugins.iter().filter(|p| p.active()).find_map(|p| {
        let d = p
            .plugin
            .manifest
            .channels
            .iter()
            .find(|c| c.kind == ch.kind)?;
        Some((p, d))
    })?;
    let plugin_id = p.plugin.id().to_string();
    let plugin_name = p.plugin.manifest.plugin.name.clone();
    let stored: Value = serde_json::from_str(&ch.config_json).unwrap_or_else(|_| json!({}));
    let config = match resolve_env(&stored) {
        Ok(c) => c,
        Err(e) => return Some(Err((plugin_id, plugin_name, e))),
    };
    let init = json!({
        "channel_id": ch.id,
        "kind": ch.kind,
        "mode": ch.mode,
        "name": ch.name,
        "config": config,
        "public_url": m.registry().public_base_url(),
    });
    // Secrets stay in memory: this is compared, never shown.
    let fingerprint = format!(
        "{}\n{}\n{}\n{init}",
        p.digest,
        p.plugin.dir.display(),
        decl.command
    );
    Some(Ok(Wanted {
        fingerprint,
        can_edit: decl.has("edit"),
        can_sticker: decl.has("stickers"),
        can_stream: decl.has("stream"),
        plugin_id: plugin_id.clone(),
        plugin_name,
        spec: DuplexSpec {
            plugin_id,
            dir: p.plugin.dir.clone(),
            command: decl.command.clone(),
            init,
            timeout: INIT_TIMEOUT,
        },
    }))
}

/// Starts, restarts and stops channel processes to match the channels and plugins.
pub async fn reconcile(m: &Arc<SessionManager>) {
    let hub = &m.registry().channels;
    let _one = hub.runtime.syncing.lock().await;
    let channels = match hub.store.list_channels().await {
        Ok(c) => c,
        Err(e) => {
            tracing::warn!(error = %e, "channels not read");
            return;
        }
    };
    let plugins = m.registry().plugins.installed();
    let mut want = BTreeMap::new();
    let mut problems = BTreeMap::new();
    for ch in channels
        .iter()
        .filter(|c| c.enabled && c.kind != WEB && c.kind != LOOPBACK)
    {
        match wanted(m, ch, &plugins) {
            Some(Ok(w)) => {
                want.insert(ch.id.clone(), w);
            }
            Some(Err(p)) => {
                problems.insert(ch.id.clone(), p);
            }
            None => {}
        }
    }
    *lock(&hub.runtime.problems) = problems;
    let stale: Vec<Running> = {
        let mut running = lock(&hub.runtime.running);
        let ids: Vec<String> = running
            .iter()
            .filter(|(id, r)| want.get(*id).is_none_or(|w| w.fingerprint != r.fingerprint))
            .map(|(id, _)| id.clone())
            .collect();
        ids.iter().filter_map(|id| running.remove(id)).collect()
    };
    for r in stale {
        stop(r).await;
    }
    let mut running = lock(&hub.runtime.running);
    for (id, w) in want {
        if running.contains_key(&id) {
            continue;
        }
        let (process, rx) = DuplexProcess::start(w.spec);
        let forward = tokio::spawn(forward(Arc::downgrade(m), id.clone(), rx));
        running.insert(
            id,
            Running {
                fingerprint: w.fingerprint,
                can_edit: w.can_edit,
                can_sticker: w.can_sticker,
                can_stream: w.can_stream,
                plugin_id: w.plugin_id,
                plugin_name: w.plugin_name,
                process: Arc::new(process),
                forward,
            },
        );
    }
}

/// What a channel process reports, to the inbound router.
async fn forward(m: Weak<SessionManager>, channel: String, mut rx: mpsc::Receiver<Value>) {
    while let Some(payload) = rx.recv().await {
        let Some(m) = m.upgrade() else { return };
        match serde_json::from_value::<InboundEvent>(payload) {
            Ok(event) => match route(&m, &channel, event).await {
                Ok(o) if !o.accepted => {
                    tracing::debug!(%channel, reason = ?o.reason, "inbound event not accepted");
                }
                Ok(_) => {}
                Err(e) => tracing::warn!(%channel, error = %e, "inbound event failed"),
            },
            Err(e) => tracing::warn!(%channel, error = %e, "inbound event is not one Oort knows"),
        }
    }
}

/// Keeps the processes in line with the channels until the server closes.
pub fn start(m: &Arc<SessionManager>) {
    let me = Arc::downgrade(m);
    let closing = m.closing();
    tokio::spawn(async move {
        loop {
            let Some(m) = me.upgrade() else { return };
            reconcile(&m).await;
            let hub = &m.registry().channels;
            tokio::select! {
                _ = closing.cancelled() => {
                    hub.runtime.stop_all().await;
                    return;
                }
                _ = hub.runtime.changed.notified() => {}
            }
        }
    });
}

/// [`ChannelAdapter`] over a channel process.
pub struct PluginChannelAdapter {
    pub process: Arc<DuplexProcess>,
    pub can_edit: bool,
    pub can_sticker: bool,
    pub can_stream: bool,
}

fn failed(e: RunError) -> ChannelError {
    match e {
        RunError::Timeout(_) => ChannelError::Timeout,
        other => ChannelError::Delivery(other.to_string()),
    }
}

#[async_trait]
impl ChannelAdapter for PluginChannelAdapter {
    fn stickers(&self) -> bool {
        self.can_sticker
    }

    fn can_edit(&self) -> bool {
        self.can_edit
    }

    fn can_stream(&self) -> bool {
        self.can_stream
    }

    async fn stream_start(&self, msg: &OutboundMessage) -> Result<SentMessageRef, ChannelError> {
        if !self.can_stream {
            return Err(ChannelError::Unsupported("stream"));
        }
        let answer = self
            .process
            .call("stream_start", json!({ "message": msg }), CALL_TIMEOUT)
            .await
            .map_err(failed)?;
        serde_json::from_value(answer.get("ref").cloned().unwrap_or(Value::Null)).map_err(|e| {
            ChannelError::Delivery(format!(
                "the plugin's `ref` is not a message reference: {e}"
            ))
        })
    }

    async fn stream_delta(
        &self,
        stream: &SentMessageRef,
        delta: &str,
        msg: &OutboundMessage,
    ) -> Result<(), ChannelError> {
        if !self.can_stream {
            return Err(ChannelError::Unsupported("stream"));
        }
        self.process
            .call(
                "stream_delta",
                json!({ "target": stream, "delta": delta, "message": msg }),
                CALL_TIMEOUT,
            )
            .await
            .map(|_| ())
            .map_err(failed)
    }

    async fn stream_end(
        &self,
        stream: &SentMessageRef,
        msg: &OutboundMessage,
    ) -> Result<(), ChannelError> {
        if !self.can_stream {
            return Err(ChannelError::Unsupported("stream"));
        }
        self.process
            .call(
                "stream_end",
                json!({ "target": stream, "message": msg }),
                CALL_TIMEOUT,
            )
            .await
            .map(|_| ())
            .map_err(failed)
    }

    async fn send(&self, msg: &OutboundMessage) -> Result<SentMessageRef, ChannelError> {
        let answer = self
            .process
            .call("send", json!({ "message": msg }), CALL_TIMEOUT)
            .await
            .map_err(failed)?;
        serde_json::from_value(answer.get("ref").cloned().unwrap_or(Value::Null)).map_err(|e| {
            ChannelError::Delivery(format!(
                "the plugin's `ref` is not a message reference: {e}"
            ))
        })
    }

    async fn edit(
        &self,
        target: &SentMessageRef,
        msg: &OutboundMessage,
    ) -> Result<(), ChannelError> {
        if !self.can_edit {
            return Err(ChannelError::Unsupported("edit messages"));
        }
        self.process
            .call(
                "edit",
                json!({ "target": target, "message": msg }),
                CALL_TIMEOUT,
            )
            .await
            .map(|_| ())
            .map_err(failed)
    }

    async fn health_check(&self) -> Result<(), ChannelError> {
        self.process
            .call("health_check", Value::Null, CALL_TIMEOUT)
            .await
            .map(|_| ())
            .map_err(failed)
    }
}

/// Inbound events come from the process itself, through the supervisor.
#[async_trait]
impl InboundTransport for PluginChannelAdapter {
    async fn start(&self, _tx: mpsc::Sender<InboundEvent>) -> Result<(), ChannelError> {
        Ok(())
    }

    async fn shutdown(&self) {
        self.process.shutdown().await;
    }
}

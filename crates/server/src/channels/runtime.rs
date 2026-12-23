//! Plugin channels (#98 Phase 3): one supervised process per enabled channel whose kind an
//! active plugin declares in `[[channels]]`, speaking duplex NDJSON ([`DuplexProcess`]).
//!
//! [`reconcile`] compares what runs with what should: it runs at start-up and whenever a
//! channel or a plugin changes ([`Runtime::changed`]). A process whose plugin, command, mode or
//! (resolved) configuration changed is stopped and started again with a new `init`. What a
//! process reports as `inbound` goes to [`super::inbound::route`].

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use async_trait::async_trait;
use oort_plugins::{DuplexProcess, DuplexSpec, DuplexStatus, RunError};
use oort_storage::notifications::ChannelRecord;
use serde::Serialize;
use serde_json::{Value, json};
use tokio::sync::{Notify, Semaphore, mpsc};
use tokio::task::JoinHandle;

use super::adapter::{
    ATTEMPT_TIMEOUT, Capabilities, ChannelAdapter, ChannelError, ChannelTarget,
    DEFAULT_MESSAGE_LEN, InboundTransport, LOOPBACK, OutboundMessage, SentMessageRef, WEB,
};
use super::inbound::{InboundEvent, route};
use super::{chunk, commands, media, webhook};
use crate::manager::SessionManager;

/// Each request to a channel process (a delivery attempt allows 10 s).
const CALL_TIMEOUT: Duration = Duration::from_secs(8);
/// `init` may connect to the platform first.
const INIT_TIMEOUT: Duration = Duration::from_secs(20);
/// Events of one channel handled at the same time (those of one chat wait for each other).
const MAX_EVENTS: usize = 16;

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
    can: Capabilities,
    media_timeout: Duration,
    /// Where files are handed over, for kinds that take them.
    staging: Option<PathBuf>,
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
                can: r.can,
                media_timeout: r.media_timeout,
                staging: r.staging.clone(),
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
    can: Capabilities,
    media_timeout: Duration,
    /// Where files are handed over, for kinds that take them.
    staging: Option<PathBuf>,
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
    let can = Capabilities::declared(decl);
    let staging = (can.attachments || can.voice).then(|| media::staging_dir(m, &ch.id));
    let mut init = json!({
        "channel_id": ch.id,
        "kind": ch.kind,
        "mode": ch.mode,
        "name": ch.name,
        "config": config,
        "public_url": m.registry().public_base_url(),
    });
    if let Some(dir) = &staging {
        init["staging_dir"] = dir.to_string_lossy().into();
    }
    if can.webhook {
        init["webhook_url"] = webhook::url(m, &ch.id).into();
    }
    // Secrets stay in memory: this is compared, never shown.
    let fingerprint = format!(
        "{}\n{}\n{}\n{init}",
        p.digest,
        p.plugin.dir.display(),
        decl.command
    );
    Some(Ok(Wanted {
        fingerprint,
        can,
        media_timeout: decl.media_timeout(),
        staging,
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
        if let Some(dir) = &w.staging
            && let Err(e) = media::reset_staging(dir)
        {
            tracing::warn!(channel = %id, error = %e, "channel files folder not made");
        }
        let setup = match w.can.commands {
            true => vec![("set_commands".to_string(), commands::registration())],
            false => vec![],
        };
        let (process, rx) = DuplexProcess::start_with(w.spec, setup);
        let forward = tokio::spawn(forward(Arc::downgrade(m), id.clone(), rx));
        running.insert(
            id,
            Running {
                fingerprint: w.fingerprint,
                can: w.can,
                media_timeout: w.media_timeout,
                staging: w.staging,
                plugin_id: w.plugin_id,
                plugin_name: w.plugin_name,
                process: Arc::new(process),
                forward,
            },
        );
    }
}

/// What a channel process reports, to the inbound router. Files and speech take a while: the
/// events of a chat keep their order, other chats and pressed buttons do not wait for them.
async fn forward(m: Weak<SessionManager>, channel: String, mut rx: mpsc::Receiver<Value>) {
    let slots = Arc::new(Semaphore::new(MAX_EVENTS));
    let mut chats: BTreeMap<String, JoinHandle<()>> = BTreeMap::new();
    while let Some(payload) = rx.recv().await {
        let event = match serde_json::from_value::<InboundEvent>(payload) {
            Ok(e) => e,
            Err(e) => {
                tracing::warn!(%channel, error = %e, "inbound event is not one Oort knows");
                continue;
            }
        };
        let Ok(slot) = slots.clone().acquire_owned().await else {
            return;
        };
        chats.retain(|_, t| !t.is_finished());
        let button = matches!(event, InboundEvent::Action(_));
        let chat = event.chat().to_string();
        let before = if button { None } else { chats.remove(&chat) };
        let (m, channel) = (m.clone(), channel.clone());
        let task = tokio::spawn(async move {
            let _slot = slot;
            if let Some(t) = before {
                let _ = t.await;
            }
            let Some(m) = m.upgrade() else { return };
            match route(&m, &channel, event).await {
                Ok(o) if !o.accepted => {
                    tracing::debug!(%channel, reason = ?o.reason, "inbound event not accepted");
                }
                Ok(_) => {}
                Err(e) => tracing::warn!(%channel, error = %e, "inbound event failed"),
            }
        });
        if !button {
            chats.insert(chat, task);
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
    process: Arc<DuplexProcess>,
    can: Capabilities,
    media_timeout: Duration,
    staging: Option<PathBuf>,
}

fn failed(e: RunError) -> ChannelError {
    match e {
        RunError::Timeout(_) => ChannelError::Timeout,
        RunError::Retry {
            message,
            retryable,
            retry_after_ms,
        } => ChannelError::Rejected {
            message,
            retryable,
            retry_after: retry_after_ms.map(Duration::from_millis),
        },
        other => ChannelError::Delivery(other.to_string()),
    }
}

/// The message reference in an answer.
fn sent(answer: &Value) -> Result<SentMessageRef, ChannelError> {
    serde_json::from_value(answer.get("ref").cloned().unwrap_or(Value::Null)).map_err(|e| {
        ChannelError::Delivery(format!(
            "the plugin's `ref` is not a message reference: {e}"
        ))
    })
}

impl PluginChannelAdapter {
    async fn call(&self, method: &str, params: Value) -> Result<Value, ChannelError> {
        self.call_for(method, params, CALL_TIMEOUT).await
    }

    async fn call_for(
        &self,
        method: &str,
        params: Value,
        timeout: Duration,
    ) -> Result<Value, ChannelError> {
        self.process
            .call(method, params, timeout)
            .await
            .map_err(failed)
    }

    /// Nothing is asked of a channel that did not declare it.
    fn needs(&self, declared: bool, what: &'static str) -> Result<(), ChannelError> {
        match declared {
            true => Ok(()),
            false => Err(ChannelError::Unsupported(what)),
        }
    }
}

#[async_trait]
impl ChannelAdapter for PluginChannelAdapter {
    fn capabilities(&self) -> Capabilities {
        self.can
    }

    fn formats(&self) -> Vec<String> {
        let answer = self.process.init_answer();
        let list = answer.get("formats").and_then(Value::as_array);
        list.into_iter()
            .flatten()
            .filter_map(|f| f.as_str().map(str::to_string))
            .collect()
    }

    fn max_message_len(&self) -> usize {
        self.process
            .init_answer()
            .get("max_message_len")
            .and_then(Value::as_u64)
            .and_then(|n| usize::try_from(n).ok())
            .filter(|n| *n > 0)
            .map_or(DEFAULT_MESSAGE_LEN, |n| {
                n.clamp(chunk::MIN_LEN, chunk::MAX_LEN)
            })
    }

    fn staging_dir(&self) -> Option<PathBuf> {
        self.staging.clone()
    }

    fn timeout(&self, msg: &OutboundMessage) -> Duration {
        match msg.attachments.is_empty() {
            true => ATTEMPT_TIMEOUT,
            // The call itself gives up first, and says so.
            false => self.media_timeout + Duration::from_secs(2),
        }
    }

    async fn stream_start(&self, msg: &OutboundMessage) -> Result<SentMessageRef, ChannelError> {
        self.needs(self.can.stream, "stream")?;
        sent(&self.call("stream_start", json!({ "message": msg })).await?)
    }

    async fn stream_delta(
        &self,
        stream: &SentMessageRef,
        delta: &str,
        msg: &OutboundMessage,
    ) -> Result<(), ChannelError> {
        self.needs(self.can.stream, "stream")?;
        let params = json!({ "target": stream, "delta": delta, "message": msg });
        self.call("stream_delta", params).await.map(drop)
    }

    async fn stream_end(
        &self,
        stream: &SentMessageRef,
        msg: &OutboundMessage,
    ) -> Result<(), ChannelError> {
        self.needs(self.can.stream, "stream")?;
        let params = json!({ "target": stream, "message": msg });
        self.call("stream_end", params).await.map(drop)
    }

    async fn send(&self, msg: &OutboundMessage) -> Result<SentMessageRef, ChannelError> {
        let timeout = match msg.attachments.is_empty() {
            true => CALL_TIMEOUT,
            false => self.media_timeout,
        };
        sent(
            &self
                .call_for("send", json!({ "message": msg }), timeout)
                .await?,
        )
    }

    async fn edit(
        &self,
        target: &SentMessageRef,
        msg: &OutboundMessage,
    ) -> Result<(), ChannelError> {
        self.needs(self.can.edit, "edit messages")?;
        let params = json!({ "target": target, "message": msg });
        self.call("edit", params).await.map(drop)
    }

    async fn delete(&self, target: &SentMessageRef) -> Result<(), ChannelError> {
        self.needs(self.can.delete, "delete messages")?;
        self.call("delete", json!({ "target": target }))
            .await
            .map(drop)
    }

    async fn typing(&self, target: &ChannelTarget, action: &str) -> Result<(), ChannelError> {
        self.needs(self.can.typing, "show typing")?;
        self.call("typing", json!({ "target": target, "action": action }))
            .await
            .map(drop)
    }

    async fn react(
        &self,
        target: &SentMessageRef,
        emoji: &str,
        remove: bool,
    ) -> Result<(), ChannelError> {
        self.needs(self.can.reactions, "react")?;
        let params = json!({ "target": target, "emoji": emoji, "remove": remove });
        self.call("react", params).await.map(drop)
    }

    async fn webhook(&self, request: &Value) -> Result<Value, ChannelError> {
        self.needs(self.can.webhook, "take webhooks")?;
        // Nested: `method` at the top is the protocol's own.
        self.call_for("webhook", json!({ "request": request }), webhook::TIMEOUT)
            .await
    }

    async fn health_check(&self) -> Result<(), ChannelError> {
        self.call("health_check", Value::Null).await.map(drop)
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

//! Plugin channels (#98 Phase 3): one supervised process per enabled channel whose kind an
//! active plugin declares in `[[channels]]`, speaking duplex NDJSON ([`DuplexProcess`]).
//!
//! [`reconcile`] compares what runs with what should: it runs at start-up and whenever a
//! channel or a plugin changes ([`Runtime::changed`]). A process whose plugin, command, mode or
//! (resolved) configuration changed is stopped and started again with a new `init`. What a
//! process reports as `inbound` goes to [`super::inbound::route`].

use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use oort_channels::adapter::{Capabilities, LOOPBACK, WEB};
use oort_channels::event::InboundEvent;
use oort_channels::files;
use oort_channels::process::{PluginChannelAdapter, resolve_env};
use oort_plugins::{DuplexProcess, DuplexSpec, DuplexStatus};
use oort_storage::notifications::ChannelRecord;
use serde::Serialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::sync::{Notify, Semaphore, mpsc};
use tokio::task::JoinHandle;

use super::inbound::route;
use super::{commands, media, webhook};
use crate::manager::SessionManager;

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

/// Limits for hashing a plugin directory to detect code/manifest edits on reload.
const MAX_STAMP_FILES: usize = 512;
const MAX_STAMP_BYTES: u64 = 16 * 1024 * 1024;
const SKIP_STAMP_DIRS: &[&str] = &["__pycache__", ".git", "node_modules", ".venv", "target"];

/// Content fingerprint of a plugin directory (ignoring caches/build dirs) so reloading a plugin
/// after editing scripts, helper modules, or `oort-plugin.toml` restarts its channel process even
/// when the command digest (and file mtime) did not change.
fn plugin_stamp(dir: &Path) -> String {
    let mut files = Vec::new();
    collect_files(dir, dir, &mut files);
    files.sort_by(|a, b| a.0.cmp(&b.0));

    let mut hasher = Sha256::new();
    let mut total_bytes = 0u64;
    for (rel, path) in files {
        let Ok(meta) = std::fs::metadata(&path) else {
            continue;
        };
        if !meta.is_file() {
            continue;
        }
        hasher.update(rel.as_bytes());
        hasher.update([0]);
        hasher.update(meta.len().to_le_bytes());
        hasher.update([0]);
        let remaining = MAX_STAMP_BYTES.saturating_sub(total_bytes);
        if remaining > 0
            && let Ok(file) = std::fs::File::open(&path)
        {
            let mut limited = file.take(remaining);
            let mut buf = [0u8; 8192];
            while let Ok(n) = limited.read(&mut buf) {
                if n == 0 {
                    break;
                }
                hasher.update(&buf[..n]);
                total_bytes = total_bytes.saturating_add(n as u64);
            }
        }
        hasher.update([0]);
    }
    hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn collect_files(root: &Path, dir: &Path, out: &mut Vec<(String, PathBuf)>) {
    if out.len() >= MAX_STAMP_FILES {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<_> = entries.flatten().collect();
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        if out.len() >= MAX_STAMP_FILES {
            return;
        }
        let path = entry.path();
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        if ft.is_dir() {
            let name = entry.file_name();
            if SKIP_STAMP_DIRS.iter().any(|skip| name == *skip) {
                continue;
            }
            collect_files(root, &path, out);
        } else if ft.is_file()
            && let Ok(rel) = path.strip_prefix(root)
        {
            out.push((rel.to_string_lossy().into_owned(), path));
        }
    }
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
    let decl_json = serde_json::to_string(decl).unwrap_or_default();
    let stamp = plugin_stamp(&p.plugin.dir);
    // Secrets stay in memory: this is compared, never shown.
    let fingerprint = format!(
        "{}\n{}\n{}\n{}\n{decl_json}\n{init}",
        p.digest,
        p.plugin.dir.display(),
        stamp,
        p.plugin.manifest.plugin.version,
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
            && let Err(e) = files::reset_staging(dir)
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

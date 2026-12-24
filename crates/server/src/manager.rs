//! Runs one background `run_loop` per active session and fans its events out to SSE clients.
//!
//! ```text
//!  POST /input ──► inbox (mpsc) ──► run_loop ──► AgentEvent (mpsc) ──► forwarder ──► Hub ──► SSE
//!                                     │ after_step                                  (replay buffer,
//!                                     ▼                                              live turn)
//!                               SQLite (PersistenceHook) ◄── GET /sessions/:id (snapshot)
//! ```
//!
//! Sessions are activated lazily (on create, input, or when a `running` session is watched),
//! loaded from the store, and removed from the active map when their loop exits.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Weak};
use std::time::Duration;

use oort_agent::{LoopInput, SessionStatus, SessionStore};
use tokio::sync::{Mutex, broadcast, mpsc};
use tokio_util::sync::CancellationToken;

use crate::api::{
    ApiError, CheckpointView, Envelope, LoopError, PatchSessionRequest, ProviderSummary,
    RawMessage, SessionExport,
};
use crate::approval::ApprovalHandle;
use crate::config::SessionConfig;
use crate::hub::Hub;
use crate::registry::Registry;
use crate::title::{self};
use oort_agent::Lineage;

mod acp;
#[cfg(test)]
mod acp_defaults_tests;
mod create;
mod handoff;
mod history;
mod input;
mod mission;
mod plan;
mod prefix;
pub(crate) mod private;
mod refresh;
mod run;
#[cfg(test)]
mod tests;
mod view;
pub use acp::{ACP_PROVIDER, DisconnectAcpRequest, ImportAcpSession};
pub use handoff::HandoffSeed;
pub use private::Limits as PrivateLimits;
pub use refresh::{PrefixChanges, RefreshPrefixResponse};

/// Handles to a running loop.
struct ActiveSession {
    inbox: mpsc::Sender<LoopInput>,
    cancel: CancellationToken,
    approval: Arc<ApprovalHandle>,
    /// Read by the context manager on every request.
    thinking: oort_agent::LiveThinking,
    model: oort_agent::LiveModel,
    server_tools: oort_agent::LiveServerTools,
    /// Set while the session still needs a title.
    title_wanted: oort_agent::TitleRequest,
    /// Cancelled when the loop task has fully exited.
    finished: CancellationToken,
    generation: u64,
    /// Set by [`SessionManager::cancel`]: the person stopped the turn, so the loop leaves the
    /// session idle instead of running (a shutdown or an internal stop resumes it later).
    stopped_by_user: Arc<std::sync::atomic::AtomicBool>,
}

/// Everything an SSE connection starts with.
pub struct EventStream {
    pub hello: Envelope,
    pub replay: Vec<Envelope>,
    pub rx: broadcast::Receiver<Envelope>,
}

pub struct SessionManager {
    store: Arc<dyn SessionStore>,
    registry: Arc<Registry>,
    active: Arc<Mutex<BTreeMap<String, ActiveSession>>>,
    hubs: Mutex<BTreeMap<String, Arc<Hub>>>,
    generation: AtomicU64,
    /// Identifies this process in SSE ids: sequence numbers restart with the process.
    boot: String,
    /// Cancelled by [`SessionManager::shutdown`]; ends open SSE streams so the HTTP server
    /// can finish its graceful shutdown.
    closing: CancellationToken,
    /// Skill subagents running for a session (cancelled by stop / delete / shutdown).
    skill_runs: Mutex<BTreeMap<String, Vec<CancellationToken>>>,
    /// The error the last loop of a session exited with (until the loop runs again).
    errors: Arc<Mutex<BTreeMap<String, LoopError>>>,
    /// Automatic retries made since the last success or user action, per session.
    retries: Arc<Mutex<BTreeMap<String, u32>>>,
    /// Sessions whose title is being generated.
    titling: title::InFlight,
    /// User-opened PTY terminals (#107).
    terminals: Arc<oort_terminal::TerminalManager>,
    /// Lazy per-workspace LSP client pool (#240).
    lsp: Arc<oort_lsp::LspPool>,
    /// Live connections of sessions driven by external ACP agents (#118).
    acp: Arc<crate::acp::runtime::AcpRuntime>,
    /// What Mission Control (#199) learns from every session hub.
    mission: Arc<crate::mission_control::MissionTap>,
    /// Cached model-written handoff/return summaries keyed by session and message count.
    handoff_distill_cache: Mutex<crate::handoff::DistillCache>,
    /// When private chats (#278) were last used.
    private: Arc<private::Activity>,
    me: Weak<SessionManager>,
}

impl SessionManager {
    pub fn new(store: Arc<dyn SessionStore>, registry: Arc<Registry>) -> Arc<Self> {
        // Private chats (#278) go to their in-memory database, everything else to `store`.
        let store: Arc<dyn SessionStore> = Arc::new(oort_storage::private::Routed::new(
            store,
            Arc::clone(&registry.private),
        ));
        let acp = Arc::clone(&registry.acp_runtime);
        let mgr = Arc::new_cyclic(|me| Self {
            store,
            registry: Arc::clone(&registry),
            active: Arc::default(),
            hubs: Mutex::default(),
            generation: AtomicU64::new(0),
            boot: crate::new_id(),
            closing: CancellationToken::new(),
            skill_runs: Mutex::default(),
            errors: Arc::default(),
            retries: Arc::default(),
            titling: Default::default(),
            terminals: Arc::default(),
            lsp: Arc::default(),
            acp,
            mission: Arc::default(),
            handoff_distill_cache: Mutex::default(),
            private: Arc::default(),
            me: me.clone(),
        });
        registry.attach_session_manager(Arc::downgrade(&mgr));
        mgr
    }

    pub fn registry(&self) -> &Arc<Registry> {
        &self.registry
    }

    pub fn terminals(&self) -> &Arc<oort_terminal::TerminalManager> {
        &self.terminals
    }

    pub fn acp(&self) -> &Arc<crate::acp::runtime::AcpRuntime> {
        &self.acp
    }

    pub fn store(&self) -> &Arc<dyn SessionStore> {
        &self.store
    }

    pub fn boot(&self) -> &str {
        &self.boot
    }

    /// Renames and/or switches the approval policy (applies to a running loop immediately).
    pub async fn patch(&self, id: &str, req: PatchSessionRequest) -> Result<(), ApiError> {
        if req.title.is_some() || req.pinned.is_some() || req.archived.is_some() {
            private::reject_private(id, "naming or organizing the conversation")?;
        }
        if let Some(title) = &req.title {
            self.store.set_title(id, title.trim()).await?;
            if let Some(a) = self.active.lock().await.get(id) {
                a.title_wanted.store(false, Ordering::Relaxed);
            }
        }
        if let Some(mode) = &req.acp_mode {
            self.set_acp_mode(id, mode).await?;
        }
        if let Some(config) = &req.acp_config {
            for (config_id, value) in config {
                self.set_acp_config(id, config_id, value).await?;
            }
        }
        if let Some(policy) = req.approval_policy {
            self.store.set_approval_policy(id, policy).await?;
            if let Some(a) = self.active.lock().await.get(id) {
                a.approval.set(policy);
            }
        }
        if let Some(model) = &req.model {
            let model = model.trim();
            if model.is_empty() || model.len() > 200 || model.chars().any(char::is_control) {
                return Err(ApiError::BadRequest("`model` must be a model id".into()));
            }
            let meta = self.store.load_state(id).await?.meta;
            if meta.lineage.parent_session_id.is_some() {
                return Err(ApiError::Conflict(
                    "subagent sessions keep their model".into(),
                ));
            }
            self.store.set_model(id, model).await?;
            if let Some(a) = self.active.lock().await.get(id) {
                *a.model.write().unwrap_or_else(|e| e.into_inner()) = model.to_string();
            }
        }
        if let Some(effort) = req.reasoning_effort {
            self.store.set_reasoning_effort(id, effort).await?;
            let cfg = session_settings(&self.store.load_state(id).await?.meta)?;
            let fallback = self.registry.provider_defaults(&cfg).await.reasoning_effort;
            if let Some(a) = self.active.lock().await.get(id) {
                *a.thinking.write().unwrap_or_else(|e| e.into_inner()) =
                    effort.or(fallback).thinking();
            }
        }
        if let Some(server_tools) = &req.enabled_server_tools {
            self.store.set_server_tools(id, Some(server_tools)).await?;
            if let Some(a) = self.active.lock().await.get(id) {
                *a.server_tools.write().unwrap_or_else(|e| e.into_inner()) =
                    Some(server_tools.clone());
            }
        }
        if req.pinned.is_some() || req.archived.is_some() {
            self.store
                .set_organization(id, req.pinned, req.archived)
                .await?;
        }
        if req.workspace_root.is_some() || req.workspace_ssh_host_id.is_some() {
            let lineage = self.store.load_state(id).await?.meta.lineage;
            let host = match &req.workspace_ssh_host_id {
                Some(h) => Some(h.trim().to_string()).filter(|h| !h.is_empty()),
                None => lineage.workspace_ssh_host_id.clone(),
            };
            let root = req
                .workspace_root
                .clone()
                .or_else(|| lineage.workspace_root.clone())
                .unwrap_or_default();
            let trimmed = root.trim();
            if host != lineage.workspace_ssh_host_id {
                private::reject_private(id, "moving to another host")?;
            }
            let normalized = match (&host, trimmed.is_empty()) {
                (_, true) => None,
                (Some(h), false) => {
                    self.registry.ssh_target(h).await?;
                    Some(remote_workspace_path(trimmed)?)
                }
                (None, false) => Some(canonical_workspace(trimmed)?),
            };
            self.store
                .set_workspace_root(id, normalized.as_deref())
                .await?;
            let new_host = normalized.as_ref().and(host.as_deref());
            if !oort_agent::is_private_session(id) {
                self.registry
                    .ssh_hosts
                    .set_session_ssh_host(id, new_host)
                    .await?;
            }
            // MCP `roots/list` only ever carries local directories.
            self.registry
                .pool
                .set_workspace_root(normalized.as_deref().filter(|_| host.is_none()))
                .await;
        }
        let meta = self.store.load_state(id).await?.meta;
        self.hub(id).await.publish(|seq| Envelope::SessionUpdated {
            seq,
            title: meta.title,
            approval_policy: meta.approval_policy,
            reasoning_effort: meta.reasoning_effort,
            model: meta.model,
        });
        Ok(())
    }

    /// The client and model of a side ask: the session's current model, without touching the
    /// session.
    pub async fn side_ask_model(
        &self,
        id: &str,
    ) -> Result<(Arc<dyn oort_agent::ModelClient>, String), ApiError> {
        self.reject_acp(id, "a side question").await?;
        let stored = self.store.load_state(id).await?;
        let cfg = session_settings(&stored.meta)?;
        let model = self.registry.side_ask_model(&cfg, id).await?;
        Ok((model, cfg.model))
    }

    /// Names the session again on request. A rename made while the model is working wins.
    pub async fn regenerate_title(&self, id: &str) -> Result<(), ApiError> {
        self.reject_acp(id, "title generation").await?;
        private::reject_private(id, "title generation")?;
        let stored = self.store.load_state(id).await?;
        if stored.meta.lineage.parent_session_id.is_some() {
            return Err(ApiError::Conflict(
                "subagent sessions are not renamed".into(),
            ));
        }
        let (user, assistant) = title::opening(&stored.state)
            .ok_or_else(|| ApiError::BadRequest("the conversation is still empty".into()))?;
        let cfg = session_settings(&stored.meta)?;
        let user = self.registry.stickers.title_user(user).await;
        let new = match self.registry.title_model(&cfg, id).await? {
            Some(model) => title::generate(model.as_ref(), &cfg.model, &user, &assistant).await,
            None => title::fallback(&user),
        }
        .ok_or_else(|| ApiError::BadGateway("no title could be generated".into()))?;
        let meta = stored.meta;
        if self
            .store
            .replace_title(id, &new, &meta.title, meta.title_source)
            .await?
        {
            if let Some(a) = self.active.lock().await.get(id) {
                a.title_wanted.store(false, Ordering::Relaxed);
            }
            title::publish(&*self.hub(id).await, id, &new);
        }
        Ok(())
    }

    /// Stops the loops of `ids` (none may be mid-turn) and waits for them to exit, so that
    /// their tools are rebuilt with the session's current roots on the next message (#106).
    pub async fn stop_idle_loops(&self, ids: &[String]) -> Result<(), ApiError> {
        for id in ids {
            let meta = self.store.load_state(id).await?.meta;
            if matches!(
                meta.status,
                SessionStatus::Running | SessionStatus::NeedsApproval
            ) && self.active.lock().await.contains_key(id)
            {
                return Err(ApiError::Conflict(
                    "a session using this worktree is still working; stop it first".into(),
                ));
            }
        }
        for id in ids {
            let finished = self.active.lock().await.get(id).map(|a| {
                a.cancel.cancel();
                a.finished.clone()
            });
            if let Some(f) = finished
                && tokio::time::timeout(Duration::from_secs(5), f.cancelled())
                    .await
                    .is_err()
            {
                return Err(ApiError::Conflict(
                    "session loop did not stop in time; try again".into(),
                ));
            }
            self.registry.stop_session_bg_tasks(id);
            self.terminals.close_session(id);
        }
        Ok(())
    }

    /// The session's lineage (validating that it exists).
    pub async fn lineage(&self, id: &str) -> Result<Lineage, ApiError> {
        Ok(self.store.load_state(id).await?.meta.lineage)
    }

    /// The session's title, if it still exists.
    pub async fn lineage_title(&self, id: &str) -> Option<String> {
        self.store.load_state(id).await.ok().map(|s| s.meta.title)
    }

    /// Tells the session's clients that its metadata (here: its worktree) changed.
    pub async fn notify_updated(&self, id: &str) {
        if let Ok(stored) = self.store.load_state(id).await {
            let meta = stored.meta;
            self.hub(id).await.publish(|seq| Envelope::SessionUpdated {
                seq,
                title: meta.title,
                approval_policy: meta.approval_policy,
                reasoning_effort: meta.reasoning_effort,
                model: meta.model,
            });
        }
    }

    /// Cancels the loop (waiting for it to exit), then deletes the session and its history.
    /// Its Git worktree (#106) stays on disk, as `orphaned` once no session uses it.
    ///
    /// A private chat (#278) goes as a whole, with every branch of its messages.
    pub async fn delete(&self, id: &str) -> Result<(), ApiError> {
        if oort_agent::is_private_session(id) {
            return self.delete_private(id).await;
        }
        self.delete_one(id).await
    }

    async fn delete_one(&self, id: &str) -> Result<(), ApiError> {
        let meta = self.store.load_state(id).await?.meta;
        let finished = self.active.lock().await.get(id).map(|a| {
            a.cancel.cancel();
            a.finished.clone()
        });
        if let Some(f) = finished
            && tokio::time::timeout(Duration::from_secs(5), f.cancelled())
                .await
                .is_err()
        {
            return Err(ApiError::Conflict(
                "session loop did not stop in time; try again".into(),
            ));
        }
        self.registry.stop_session_bg_tasks(id);
        self.terminals.close_session(id);
        self.acp.evict(id).await;
        self.release_workspace(&meta).await;
        self.store.delete_session(id).await?;
        self.handoff_distill_cache.lock().await.remove_session(id);
        if let Some(w) = meta.lineage.worktree
            && self
                .registry
                .worktrees
                .worktree_sessions(&w.id)
                .await
                .is_ok_and(|ids| ids.is_empty())
        {
            let _ = self
                .registry
                .worktrees
                .set_worktree_status(&w.id, "orphaned")
                .await;
        }
        self.errors.lock().await.remove(id);
        if let Some(hub) = self.hubs.lock().await.remove(id) {
            hub.publish(|seq| Envelope::Deleted { seq });
        }
        Ok(())
    }

    /// The conversation as Markdown, with its file name (`{sanitized-title}.md`).
    pub async fn export_markdown(
        &self,
        id: &str,
        opts: crate::export_md::MarkdownOptions,
    ) -> Result<(String, String), ApiError> {
        let stored = self.store.load_state(id).await?;
        let cfg = session_settings(&stored.meta)?;
        let provider = match &cfg.provider_id {
            Some(pid) => self
                .registry
                .config
                .get_provider(pid)
                .await
                .ok()
                .map(|p| p.name),
            None => None,
        };
        let meta = &stored.meta;
        // What the bot sent by itself reads as its own words.
        let mut messages = stored.state.messages().to_vec();
        for (seq, tag) in self.registry.proactive.message_tags(id).await? {
            if let Some(m) = messages.get_mut(seq) {
                *m = oort_llm::Message::assistant(tag.text);
            }
        }
        let md = crate::export_md::render(
            &crate::export_md::Header {
                title: &meta.title,
                model: &meta.model,
                provider: provider.as_deref(),
                created_at: meta.created_at,
                updated_at: meta.updated_at,
            },
            &messages,
            opts,
        );
        Ok((
            format!("{}.md", crate::export_md::file_stem(&meta.title)),
            md,
        ))
    }

    pub async fn export(&self, id: &str) -> Result<SessionExport, ApiError> {
        let stored = self.store.load_state(id).await?;
        let calls = self.store.list_llm_calls(id).await?;
        let cfg = session_settings(&stored.meta)?;
        let provider = match &cfg.provider_id {
            Some(pid) => {
                self.registry
                    .config
                    .get_provider(pid)
                    .await
                    .ok()
                    .map(|p| ProviderSummary {
                        id: p.id,
                        name: p.name,
                        kind: p.kind,
                        base_url: p.base_url,
                    })
            }
            None => None,
        };
        let state = &stored.state;
        let mut tags = self.registry.proactive.message_tags(id).await?;
        Ok(SessionExport {
            format: "oort.session.v1",
            exported_at: crate::now_ms(),
            provider,
            system_prompt: state.system_prompt().to_string(),
            frozen_tools: state.tool_snapshot().map(<[_]>::to_vec).unwrap_or_default(),
            messages: state
                .messages()
                .iter()
                .enumerate()
                .map(|(seq, m)| RawMessage {
                    seq,
                    role: m.role,
                    content: m.content.clone(),
                    usage: stored.message_usage.get(seq).cloned().flatten(),
                    thinking_ms: calls
                        .iter()
                        .find(|c| c.seq == seq)
                        .and_then(|c| c.thinking_ms),
                    tag: tags.remove(&seq),
                })
                .collect(),
            notices: self.store.list_notices(id).await?,
            compactions: state
                .checkpoints()
                .iter()
                .enumerate()
                .map(|(i, c)| CheckpointView {
                    epoch: i + 1,
                    up_to_seq: c.up_to_index,
                    summary: c.summary_message.clone(),
                })
                .collect(),
            llm_calls: calls,
            phase: state.phase.clone(),
            pending_steers: state.pending_steers.iter().cloned().collect(),
            settings: cfg,
            meta: stored.meta,
        })
    }

    pub async fn cancel(&self, id: &str) -> Result<bool, ApiError> {
        if let Some(e) = self.errors.lock().await.get_mut(id) {
            e.retry_at = None;
        }
        for t in self.skill_runs.lock().await.remove(id).unwrap_or_default() {
            t.cancel();
        }
        let stopped = match self.active.lock().await.get(id) {
            Some(a) => {
                a.stopped_by_user.store(true, Ordering::SeqCst);
                a.cancel.cancel();
                true
            }
            None => false,
        };
        // No loop, but a turn left marked as running (a stop that raced the loop's end, or an
        // older stop): it must not resume on the next visit.
        if !stopped {
            self.settle_stopped(id).await?;
        }
        Ok(stopped)
    }

    async fn settle_stopped(&self, id: &str) -> Result<(), ApiError> {
        settle_stopped(self.store.as_ref(), id).await?;
        Ok(())
    }

    /// Subscribes to a session's events (resuming after `last_event_id` = `{boot}:{seq}` when
    /// possible) and resumes the loop if the session has pending work.
    pub async fn subscribe(
        &self,
        id: &str,
        last_event_id: Option<&str>,
    ) -> Result<EventStream, ApiError> {
        let stored = self.store.load_state(id).await?;
        let after = last_event_id
            .and_then(|v| v.split_once(':'))
            .filter(|(boot, _)| *boot == self.boot)
            .and_then(|(_, seq)| seq.parse::<u64>().ok());
        self.attach_private(id).await?;
        let sub = self.hub(id).await.subscribe(after);
        // A loop that failed (quota, network, …) waits for an explicit retry or new input instead
        // of being resumed by every reconnect.
        if stored.meta.status == SessionStatus::Running {
            self.activate(id, true).await?;
        }
        let active = self.active.lock().await.contains_key(id);
        Ok(EventStream {
            hello: Envelope::Hello {
                seq: sub.seq,
                boot: self.boot.clone(),
                resumed: sub.replay.is_some(),
                status: stored.meta.status,
                active,
                live: sub.live,
            },
            replay: sub.replay.unwrap_or_default(),
            rx: sub.rx,
        })
    }

    /// Cancels every loop (their state is already persisted) and closes MCP connections.
    pub fn lsp_pool(&self) -> &Arc<oort_lsp::LspPool> {
        &self.lsp
    }

    pub async fn shutdown(&self) {
        self.closing.cancel();
        self.terminals.close_all();
        self.lsp.shutdown_all().await;
        for t in std::mem::take(&mut *self.skill_runs.lock().await)
            .into_values()
            .flatten()
        {
            t.cancel();
        }
        for a in self.active.lock().await.values() {
            a.cancel.cancel();
        }
        self.acp.close_all().await;
        self.registry.close().await;
        self.registry.private.remove_files();
    }

    /// Resolves once [`SessionManager::shutdown`] has started.
    pub fn closing(&self) -> CancellationToken {
        self.closing.clone()
    }
}

/// A remote workspace path as stored: absolute (or `~`-relative), without a trailing slash.
pub(crate) fn remote_workspace_path(root: &str) -> Result<String, ApiError> {
    let t = root.trim();
    if t.is_empty() {
        return Err(ApiError::BadRequest("remote path must not be empty".into()));
    }
    if !(t.starts_with('/') || t == "~" || t.starts_with("~/")) {
        return Err(ApiError::BadRequest(format!(
            "remote path `{t}` must be absolute or start with `~/`"
        )));
    }
    if t.chars().any(char::is_control) || t.split('/').any(|c| c == "..") {
        return Err(ApiError::BadRequest(format!("invalid remote path `{t}`")));
    }
    let trimmed = t.trim_end_matches('/');
    Ok(if trimmed.is_empty() {
        "/".into()
    } else {
        trimmed.to_string()
    })
}

/// Canonical, existing directory for the workspace tools.
pub(crate) fn canonical_workspace(root: &str) -> Result<String, ApiError> {
    let p = crate::fs_api::expand_path(root)
        .canonicalize()
        .map_err(|e| ApiError::BadRequest(format!("workspace_root {root}: {e}")))?;
    if !p.is_dir() {
        return Err(ApiError::BadRequest(format!(
            "workspace_root {root} is not a directory"
        )));
    }
    Ok(p.to_string_lossy().to_string())
}

/// The session's configuration with its current model (`sessions.model` can change; the
/// stored config keeps the model the session was created with).
pub(crate) fn session_settings(meta: &oort_agent::SessionMeta) -> Result<SessionConfig, ApiError> {
    let mut cfg = settings(&meta.config)?;
    if !meta.model.trim().is_empty() {
        cfg.model = meta.model.clone();
    }
    Ok(cfg)
}

fn settings(raw: &serde_json::Value) -> Result<SessionConfig, ApiError> {
    serde_json::from_value(raw.clone())
        .map_err(|e| ApiError::Internal(format!("session config: {e}")))
}

/// A stopped session whose stored state still says "ready for the model" is made idle, so no
/// reconnect resumes the turn the person stopped. `true` when it changed.
pub(crate) async fn settle_stopped(
    store: &dyn SessionStore,
    id: &str,
) -> Result<bool, oort_agent::StoreError> {
    let mut stored = store.load_state(id).await?;
    if stored.meta.status != SessionStatus::Running
        || !matches!(stored.state.phase, oort_agent::Phase::Ready)
    {
        return Ok(false);
    }
    stored.state.phase = oort_agent::Phase::Idle;
    store
        .update_session_status(id, &oort_agent::SessionSnapshot::from_state(&stored.state))
        .await?;
    Ok(true)
}

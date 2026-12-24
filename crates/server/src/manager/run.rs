//! The background loop of an active session: activation, event forwarding and retries.

use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use oort_agent::{AgentEvent, Inbox, LoopInput, SessionStatus, TitleSource};
use oort_llm::{ContentPart, Vendor};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::api::{ApiError, Envelope, LoopError};
use crate::approval::ApprovalHandle;
use crate::hub::Hub;
use crate::session_tools::RENDER_WIDGET;
use crate::title::{self, TitleHook};

use super::{ActiveSession, SessionManager, session_settings};

impl SessionManager {
    /// Starts the loop again after it exited with an error (e.g. once a rate limit has passed).
    pub async fn retry(&self, id: &str) -> Result<(), ApiError> {
        let mut stored = self.store.load_state(id).await?;
        // An explicit retry also restarts an ACP agent that exited with `auto_restart` off.
        self.acp.allow_restart(id);
        self.retries.lock().await.remove(id);
        let had_error = self.errors.lock().await.remove(id).is_some()
            || self.store.get_last_error(id).await.ok().flatten().is_some();
        let _ = self.store.set_last_error(id, None).await;
        if matches!(stored.state.phase, oort_agent::Phase::Idle)
            && (had_error
                || matches!(
                    stored.state.messages().last().map(|m| m.role),
                    Some(oort_llm::Role::User | oort_llm::Role::Tool)
                ))
        {
            stored.state.phase = oort_agent::Phase::Ready;
            self.store
                .update_session_status(id, &oort_agent::SessionSnapshot::from_state(&stored.state))
                .await?;
        }
        self.ensure_active(id).await.map(|_| ())
    }

    /// Whether the session's failed loop starts again by itself.
    pub(crate) async fn retry_pending(&self, id: &str) -> bool {
        let errors = self.errors.lock().await;
        errors.get(id).is_some_and(|e| e.retry_at.is_some())
    }

    /// Called by the retry timer: resumes only if the same failure is still waiting for it.
    ///
    /// The boxed `Send` return type is required: `ensure_active` spawns the task that calls this,
    /// which calls `ensure_active` again, and some compilers (stable 1.98 and 1.100 among them)
    /// cannot infer `Send` through that cycle.
    pub(super) fn auto_retry<'a>(
        &'a self,
        id: &'a str,
        at: i64,
    ) -> Pin<Box<dyn Future<Output = ()> + Send + 'a>> {
        Box::pin(async move {
            {
                let mut errors = self.errors.lock().await;
                match errors.get(id) {
                    Some(e) if e.at == at && e.retry_at.is_some() => {
                        errors.remove(id);
                    }
                    _ => return,
                }
            }
            *self.retries.lock().await.entry(id.to_string()).or_default() += 1;
            if let Err(e) = self.ensure_active(id).await {
                tracing::warn!(session = %id, error = %e, "automatic retry could not start");
            }
        })
    }

    pub(crate) async fn hub(&self, id: &str) -> Arc<Hub> {
        self.hubs
            .lock()
            .await
            .entry(id.to_string())
            .or_insert_with(|| {
                // Mission Control, notifications and channels never hear of a private chat.
                Arc::new(if oort_agent::is_private_session(id) {
                    Hub::new()
                } else {
                    Hub::tapped(id, Arc::clone(&self.mission))
                })
            })
            .clone()
    }

    /// Returns the inbox of the session's loop, loading and spawning it if needed.
    pub(super) async fn ensure_active(
        &self,
        id: &str,
    ) -> Result<mpsc::Sender<LoopInput>, ApiError> {
        self.activate(id, false)
            .await
            .map(|inbox| inbox.expect("activation without resume always yields an inbox"))
    }

    /// [`Self::ensure_active`]; with `resume`, a session whose loop failed is left alone (it
    /// waits for an explicit retry or new input) and `None` comes back. The failure is checked
    /// under the active-map lock, which the finishing loop also holds while recording it.
    pub(super) async fn activate(
        &self,
        id: &str,
        resume: bool,
    ) -> Result<Option<mpsc::Sender<LoopInput>>, ApiError> {
        let mut active = self.active.lock().await;
        if let Some(a) = active.get(id) {
            if !a.inbox.is_closed() {
                return Ok(Some(a.inbox.clone()));
            }
            active.remove(id);
        }
        if resume && self.errors.lock().await.contains_key(id) {
            return Ok(None);
        }
        let stored = self.store.load_state(id).await?;
        if stored.meta.status == SessionStatus::Halted {
            return Err(ApiError::Conflict("session is halted".into()));
        }
        if self.acp_binding(id).await.is_acp() {
            return self.spawn_acp(id, stored, &mut active).await.map(Some);
        }
        // A subagent an external agent spawned is a read-only mirror its parent writes (#181).
        if stored.meta.provider == super::ACP_PROVIDER
            && stored.meta.lineage.parent_session_id.is_some()
        {
            if resume {
                return Ok(None);
            }
            return Err(ApiError::Conflict(
                "this subagent session is read-only: it is managed by its parent session".into(),
            ));
        }
        let cfg = session_settings(&stored.meta)?;
        let hub = self.hub(id).await;
        let cancel = CancellationToken::new();
        let approval = ApprovalHandle::for_session(&stored.meta);
        let provider_rec = self.registry.provider_record(&cfg).await;
        let effort = stored.meta.reasoning_effort.or(provider_rec
            .as_ref()
            .map(|p| p.defaults.reasoning_effort)
            .unwrap_or_default());
        let thinking: oort_agent::LiveThinking =
            Arc::new(std::sync::RwLock::new(effort.thinking()));
        let live_model: oort_agent::LiveModel = Arc::new(std::sync::RwLock::new(cfg.model.clone()));
        let native_title = provider_rec
            .as_ref()
            .is_some_and(|p| p.vendor == Vendor::Deepseek);
        let effective_st = stored
            .meta
            .enabled_server_tools
            .clone()
            .or_else(|| provider_rec.map(|p| p.default_server_tools));
        let live_server_tools: oort_agent::LiveServerTools =
            Arc::new(std::sync::RwLock::new(effective_st));
        // Subagent sessions keep the title their parent gave them; private chats have none.
        let title_wanted = TitleHook::wanted_flag(
            stored.meta.title_source == TitleSource::Default
                && stored.meta.lineage.parent_session_id.is_none()
                && !oort_agent::is_private_session(id),
        );
        let title_hook = if title_wanted.load(Ordering::Relaxed) {
            Some(TitleHook {
                store: Arc::clone(&self.store),
                hub: Arc::clone(&hub),
                session_id: id.to_string(),
                native: native_title,
                wanted: Arc::clone(&title_wanted),
                model: self.registry.title_model(&cfg, id).await?,
                model_id: Arc::clone(&live_model),
                in_flight: Arc::clone(&self.titling),
                stickers: Arc::clone(&self.registry.stickers),
            })
        } else {
            None
        };
        let (ev_tx, mut ev_rx) = mpsc::channel(1024);
        let agent = self
            .registry
            .build_agent(
                &cfg,
                &stored.meta.lineage,
                id,
                &stored.state,
                Arc::clone(&self.store),
                approval.clone(),
                ev_tx,
                cancel.clone(),
                Arc::clone(&thinking),
                Some(Arc::clone(&live_model)),
                Some(Arc::clone(&live_server_tools)),
                title_hook,
            )
            .await?;
        let (in_tx, in_rx) = mpsc::channel(64);
        let generation = self.generation.fetch_add(1, Ordering::Relaxed);
        let finished = CancellationToken::new();
        let stopped_by_user = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let user_stop = Arc::clone(&stopped_by_user);

        let fwd_hub = Arc::clone(&hub);
        let activity = Arc::clone(&self.private);
        let active_id = id.to_string();
        let fwd_store = Arc::clone(&self.store);
        let forwarder = tokio::spawn(async move {
            while let Some(event) = ev_rx.recv().await {
                if matches!(event, AgentEvent::AssistantMessage { .. }) {
                    activity.touch(&active_id);
                }
                let event = crate::notices::keep(&*fwd_store, &active_id, event).await;
                // Widgets are announced as soon as the assistant message declaring them is
                // committed (the history keeps them; this is a convenience for live clients).
                let widgets: Vec<(String, serde_json::Value)> = match &event {
                    AgentEvent::AssistantMessage { message } => message
                        .content
                        .iter()
                        .filter_map(|p| match p {
                            ContentPart::ToolCall(c) if c.name == RENDER_WIDGET => {
                                Some((c.id.clone(), c.arguments.clone()))
                            }
                            _ => None,
                        })
                        .collect(),
                    _ => vec![],
                };
                fwd_hub.publish(|seq| Envelope::Agent { seq, event });
                for (call_id, widget) in widgets {
                    fwd_hub.publish(|seq| Envelope::Widget {
                        seq,
                        call_id,
                        widget,
                    });
                }
            }
        });

        let registry = Arc::clone(&self.active);
        let errors = Arc::clone(&self.errors);
        errors.lock().await.remove(id);
        let _ = self.store.set_last_error(id, None).await;
        let retries = Arc::clone(&self.retries);
        let auto = self.registry.auto_retry(&cfg).await;
        let me = self.me.clone();
        let closing = self.closing.clone();
        let session_id = id.to_string();
        let store = Arc::clone(&self.store);
        let stickers = Arc::clone(&self.registry.stickers);
        let mut state = stored.state;
        let done = finished.clone();
        tokio::spawn(async move {
            let run_task = tokio::spawn(async move {
                let mut inbox = Inbox::new(in_rx);
                let result = agent.run_loop(&mut state, &mut inbox).await;
                drop(agent); // closes the event channel so the forwarder drains and ends
                (state, result)
            });
            let joined = run_task.await;
            let _ = forwarder.await;
            let (state_opt, exit_error, pending_error) = match joined {
                Ok((mut state, result)) => {
                    let mut pending_error: Option<(LoopError, Option<Duration>)> = None;
                    match &result {
                        Ok(_) => {
                            retries.lock().await.remove(&session_id);
                            let _ = store.set_last_error(&session_id, None).await;
                        }
                        Err(oort_agent::AgentError::Cancelled)
                            if user_stop.load(Ordering::SeqCst) =>
                        {
                            // Stopped by the person: idle, so no reconnect runs it again. Only a
                            // turn ready for the model (every tool call already has its result).
                            retries.lock().await.remove(&session_id);
                            let _ = store.set_last_error(&session_id, None).await;
                            if matches!(state.phase, oort_agent::Phase::Ready) {
                                state.phase = oort_agent::Phase::Idle;
                                let snap = oort_agent::SessionSnapshot::from_state(&state);
                                match store.update_session_status(&session_id, &snap).await {
                                    Ok(()) => hub.publish(|seq| Envelope::Agent {
                                        seq,
                                        event: AgentEvent::PhaseChanged {
                                            phase: oort_agent::PhaseKind::Idle,
                                        },
                                    }),
                                    Err(e) => {
                                        tracing::warn!(session = %session_id, error = %e, "stopped session not marked idle")
                                    }
                                }
                            }
                        }
                        Err(oort_agent::AgentError::Cancelled) => {}
                        Err(e) => {
                            tracing::warn!(session = %session_id, error = %e, "session loop exited with error");
                            let message = e.to_string();
                            let at = crate::now_ms();
                            let attempt =
                                retries.lock().await.get(&session_id).copied().unwrap_or(0);
                            let delay =
                                (auto.enabled && attempt < auto.max_attempts && is_transient(e))
                                    .then(|| retry_delay(&message, attempt));
                            let loop_err = LoopError {
                                message,
                                at,
                                retry_at: delay.map(|d| at + d.as_millis() as i64),
                                attempt,
                                max_attempts: auto.max_attempts,
                            };
                            if delay.is_none() {
                                if let Err(err) =
                                    super::settle_stopped(store.as_ref(), &session_id).await
                                {
                                    tracing::warn!(
                                        session = %session_id,
                                        error = %err,
                                        "failed session not marked idle"
                                    );
                                }
                                if let Ok(json) = serde_json::to_string(&loop_err) {
                                    let _ = store.set_last_error(&session_id, Some(&json)).await;
                                }
                            }
                            pending_error = Some((loop_err, delay));
                        }
                    }
                    (
                        Some(state),
                        result.err().map(|e| e.to_string()),
                        pending_error,
                    )
                }
                Err(join_err) => {
                    let message = format!("session loop panicked: {join_err}");
                    tracing::error!(session = %session_id, error = %message, "session loop task panicked");
                    let loop_err = LoopError {
                        message: message.clone(),
                        at: crate::now_ms(),
                        retry_at: None,
                        attempt: 0,
                        max_attempts: 0,
                    };
                    let _ = super::settle_stopped(store.as_ref(), &session_id).await;
                    if let Ok(json) = serde_json::to_string(&loop_err) {
                        let _ = store.set_last_error(&session_id, Some(&json)).await;
                    }
                    (None, Some(message), Some((loop_err, None)))
                }
            };
            let failed = exit_error.is_some();
            // Remove from `active` and record `errors` under the same lock ordering as `activate`,
            // after `settle_stopped` has persisted `idle`, so readers never see a torn snapshot.
            {
                let mut reg = registry.lock().await;
                if reg
                    .get(&session_id)
                    .is_some_and(|a| a.generation == generation)
                {
                    reg.remove(&session_id);
                }
                if let Some((err, delay)) = pending_error {
                    let at = err.at;
                    errors.lock().await.insert(session_id.clone(), err);
                    if let Some(delay) = delay {
                        let id = session_id.clone();
                        tokio::spawn(async move {
                            tokio::select! {
                                _ = tokio::time::sleep(delay) => {}
                                _ = closing.cancelled() => return,
                            }
                            if let Some(m) = me.upgrade() {
                                m.auto_retry(&id, at).await;
                            }
                        });
                    }
                }
            }
            hub.publish(|seq| Envelope::LoopExited {
                seq,
                error: exit_error,
            });
            // A first turn that failed or was stopped still deserves a readable title; it stays
            // undecided, so a later completed turn can replace it.
            if failed
                && !oort_agent::is_private_session(&session_id)
                && let Some(state) = &state_opt
                && let Some((user, _)) = title::opening(state)
                && let Some(provisional) = title::fallback(&stickers.title_user(user).await)
                && matches!(
                    store.set_provisional_title(&session_id, &provisional).await,
                    Ok(true)
                )
            {
                title::publish(&hub, &session_id, &provisional);
            }
            done.cancel();
        });

        active.insert(
            id.to_string(),
            ActiveSession {
                inbox: in_tx.clone(),
                cancel,
                approval,
                thinking,
                model: live_model,
                server_tools: live_server_tools,
                title_wanted,
                finished,
                generation,
                stopped_by_user,
            },
        );
        Ok(Some(in_tx))
    }
}

/// Rate limits, overloads, server errors and dropped connections: worth retrying unchanged.
/// Extends [`oort_llm::Error::is_retryable`] with stream drops and status-less quota errors.
fn is_transient(e: &oort_agent::AgentError) -> bool {
    let oort_agent::AgentError::Llm(err) = e else {
        return false;
    };
    match err {
        oort_llm::Error::Stream(_) => true,
        oort_llm::Error::Api {
            status: None,
            message,
            ..
        } => {
            let m = message.to_ascii_lowercase();
            ["rate limit", "resource_exhausted", "overloaded", "quota"]
                .iter()
                .any(|k| m.contains(k))
        }
        other => other.is_retryable(),
    }
}

/// The provider's hint (`Please retry in 13.09s`, `"retryDelay": "13s"`) plus a second, or an
/// exponential backoff (5s, 10s, 20s, …, at most 2 minutes).
fn retry_delay(message: &str, attempt: u32) -> Duration {
    let hinted = ["retry in ", "retryDelay\": \"", "retryDelay\":\""]
        .iter()
        .find_map(|k| {
            let rest = &message[message.find(k)? + k.len()..];
            let n: String = rest
                .chars()
                .take_while(|c| c.is_ascii_digit() || *c == '.')
                .collect();
            n.parse::<f64>().ok()
        });
    match hinted {
        Some(secs) if secs.is_finite() && secs >= 0.0 => {
            Duration::from_secs_f64(secs.min(600.0) + 1.0)
        }
        _ => Duration::from_secs(5u64.saturating_mul(1 << attempt.min(5)).min(120)),
    }
}

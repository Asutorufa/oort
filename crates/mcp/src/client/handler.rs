//! What the client does with server-initiated traffic: `ping`, `roots/list`,
//! `elicitation/create`, list-change, progress and task-status notifications.
//!
//! The connection may be shared by several sessions, so questions and progress go to the call
//! they belong to: the request whose response stream carried them (Streamable HTTP), the task
//! they name (`io.modelcontextprotocol/related-task`), the request a `progressToken` names, or
//! else the most recent call that can ask the user.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Instant;

use async_trait::async_trait;
use oort_agent::{ElicitationRequest, ElicitationResponse, SharedPrompter};
use serde_json::{Value, json};
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

use crate::protocol::{
    self, McpRoot, Progress, RELATED_TASK_META, RpcError, parse_elicitation, related_task,
};
use crate::transport::ServerHandler;

/// Receives a call's progress updates.
pub type ProgressSink = Arc<dyn Fn(&Progress) + Send + Sync>;

/// Who a tool call runs for: where its progress goes and who answers its questions.
#[derive(Clone, Default)]
pub struct CallContext {
    /// The host's id of the call (shown next to its questions).
    pub call_id: String,
    pub progress: Option<ProgressSink>,
    pub prompter: Option<SharedPrompter>,
}

/// An in-flight call's hooks, under each request id it uses (the call, its `tasks/result`).
pub(super) struct Hooks {
    pub(super) ctx: CallContext,
    pub(super) cancel: CancellationToken,
    pub(super) task_id: Mutex<Option<String>>,
    /// Last sign of life (progress, task status), for the inactivity timeout.
    pub(super) last_activity: Mutex<Instant>,
    /// Questions to the user still open: the call does not time out meanwhile.
    pub(super) asking: AtomicUsize,
}

impl Hooks {
    pub(super) fn new(ctx: CallContext, cancel: CancellationToken) -> Arc<Self> {
        Arc::new(Self {
            ctx,
            cancel,
            task_id: Mutex::default(),
            last_activity: Mutex::new(Instant::now()),
            asking: AtomicUsize::new(0),
        })
    }

    pub(super) fn touch(&self) {
        *self.last_activity.lock().unwrap_or_else(|e| e.into_inner()) = Instant::now();
    }

    pub(super) fn idle_for(&self) -> std::time::Duration {
        if self.asking.load(Ordering::Acquire) > 0 {
            return std::time::Duration::ZERO;
        }
        self.last_activity
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .elapsed()
    }

    pub(super) fn progress(&self, p: &Progress) {
        self.touch();
        if let Some(sink) = &self.ctx.progress {
            sink(p);
        }
    }
}

pub(super) struct Shared {
    pub(super) server: String,
    pub(super) roots: RwLock<Vec<McpRoot>>,
    pub(super) prompts_dirty: AtomicBool,
    pub(super) resources_dirty: AtomicBool,
    /// Bumped on every `notifications/tools/list_changed`.
    pub(super) tools_changed: watch::Sender<u64>,
    pub(super) calls: Mutex<BTreeMap<u64, Arc<Hooks>>>,
    seq: AtomicU64,
}

impl Shared {
    pub(super) fn new(server: String, roots: Vec<McpRoot>) -> Arc<Self> {
        Arc::new(Self {
            server,
            roots: RwLock::new(roots),
            prompts_dirty: AtomicBool::new(false),
            resources_dirty: AtomicBool::new(false),
            tools_changed: watch::channel(0).0,
            calls: Mutex::default(),
            seq: AtomicU64::new(0),
        })
    }

    fn calls(&self) -> std::sync::MutexGuard<'_, BTreeMap<u64, Arc<Hooks>>> {
        self.calls.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(super) fn register(&self, id: u64, hooks: &Arc<Hooks>) {
        self.calls().insert(id, Arc::clone(hooks));
    }

    pub(super) fn unregister(&self, id: u64) {
        self.calls().remove(&id);
    }

    fn by_task(&self, task: &str) -> Option<Arc<Hooks>> {
        self.calls()
            .values()
            .find(|h| {
                h.task_id
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .as_deref()
                    == Some(task)
            })
            .cloned()
    }

    /// The call a server request belongs to.
    fn owner(&self, origin: Option<u64>, params: &Value) -> Option<Arc<Hooks>> {
        if let Some(h) = origin.and_then(|id| self.calls().get(&id).cloned()) {
            return Some(h);
        }
        if let Some(h) = related_task(params).and_then(|t| self.by_task(&t)) {
            return Some(h);
        }
        // stdio and the standalone stream say nothing: the latest call that can ask.
        self.calls()
            .iter()
            .rev()
            .find(|(_, h)| h.ctx.prompter.is_some())
            .map(|(_, h)| Arc::clone(h))
    }

    async fn elicit(&self, origin: Option<u64>, params: Value) -> Result<Value, RpcError> {
        let (message, kind) = parse_elicitation(&params)?;
        let task = related_task(&params);
        let with_task = |mut v: Value| {
            if let Some(t) = &task {
                v["_meta"] = json!({ RELATED_TASK_META: { "taskId": t } });
            }
            v
        };
        let Some(hooks) = self.owner(origin, &params) else {
            tracing::info!(server = %self.server, "elicitation declined: no call can ask the user");
            return Ok(with_task(json!({ "action": "decline" })));
        };
        let Some(prompter) = hooks.ctx.prompter.clone() else {
            tracing::info!(server = %self.server, "elicitation declined: the call cannot ask the user");
            return Ok(with_task(json!({ "action": "decline" })));
        };
        let request = ElicitationRequest {
            source: self.server.clone(),
            message,
            kind,
        };
        hooks.asking.fetch_add(1, Ordering::AcqRel);
        let answer = prompter
            .elicit(&hooks.ctx.call_id, request, &hooks.cancel)
            .await;
        hooks.asking.fetch_sub(1, Ordering::AcqRel);
        hooks.touch();
        let answer = match answer {
            // A URL elicitation's acceptance carries no content.
            ElicitationResponse::Accept { content } => ElicitationResponse::Accept {
                content: content.filter(|c| !c.is_empty()),
            },
            other => other,
        };
        Ok(with_task(protocol::elicitation_result(&answer)))
    }
}

#[async_trait]
impl ServerHandler for Shared {
    async fn on_request(
        &self,
        origin: Option<u64>,
        method: &str,
        params: Value,
    ) -> Result<Value, RpcError> {
        match method {
            "ping" => Ok(json!({})),
            "roots/list" => {
                let roots = self.roots.read().unwrap_or_else(|e| e.into_inner()).clone();
                Ok(json!({ "roots": roots }))
            }
            "elicitation/create" => self.elicit(origin, params).await,
            _ => Err(RpcError::new(
                RpcError::METHOD_NOT_FOUND,
                format!("unsupported method: {method}"),
            )),
        }
    }

    fn on_notification(&self, method: &str, params: Value) {
        match method {
            "notifications/prompts/list_changed" => {
                self.prompts_dirty.store(true, Ordering::Release);
            }
            "notifications/resources/list_changed" => {
                self.resources_dirty.store(true, Ordering::Release);
            }
            "notifications/tools/list_changed" => {
                let n = self.seq.fetch_add(1, Ordering::AcqRel) + 1;
                tracing::info!(server = %self.server, "MCP tool list changed");
                self.tools_changed.send_replace(n);
            }
            "notifications/progress" => {
                let Some(id) = params.get("progressToken").and_then(protocol::token_id) else {
                    return;
                };
                let Ok(p) = serde_json::from_value::<Progress>(params) else {
                    return;
                };
                let hooks = self.calls().get(&id).cloned();
                if let Some(h) = hooks {
                    h.progress(&p);
                }
            }
            "notifications/tasks/status" => {
                let Some(task) = params.get("taskId").and_then(Value::as_str) else {
                    return;
                };
                if let Some(h) = self.by_task(task) {
                    h.touch();
                    if let Some(m) = params.get("statusMessage").and_then(Value::as_str) {
                        h.progress(&Progress {
                            progress: 0.0,
                            total: None,
                            message: Some(m.to_string()),
                        });
                    }
                }
            }
            "notifications/message" => {
                tracing::debug!(server = %self.server, log = %params, "MCP server log");
            }
            other => tracing::debug!(server = %self.server, method = %other, "server notification"),
        }
    }
}

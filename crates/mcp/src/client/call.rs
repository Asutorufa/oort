//! `tools/call` with progress, questions to the user and long-running tasks.
//!
//! - Every call carries `_meta.progressToken` (its request id); progress goes to the call's
//!   [`CallContext`], and so do the server's questions.
//! - A call times out only after [`ClientOptions::request_timeout`] without a sign of life.
//! - A tool that supports tasks (`execution.taskSupport`, with the server's
//!   `tasks.requests.tools.call`) runs as one: the call returns a task at once, its result is
//!   awaited with `tasks/result` while `tasks/get` polls its status, and cancelling the call
//!   sends `tasks/cancel`.
//!
//! [`ClientOptions::request_timeout`]: super::ClientOptions::request_timeout

use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use super::handler::{CallContext, Hooks};
use super::{McpClient, McpError};
use crate::protocol::{CreateTaskResult, McpTask, Progress, RpcError, TaskStatus, TaskSupport};
use crate::transport::TransportError;

/// Polling interval when the server suggests none.
const DEFAULT_POLL: Duration = Duration::from_secs(2);
const MIN_POLL: Duration = Duration::from_millis(250);
const MAX_POLL: Duration = Duration::from_secs(30);
/// Attempts to get a task's result again after the transport failed.
const RESULT_RETRIES: u32 = 3;

/// Unregisters a call's request ids when the call ends (or is dropped).
struct Registration<'a> {
    client: &'a McpClient,
    ids: Vec<u64>,
}

impl Registration<'_> {
    fn add(&mut self, id: u64, hooks: &Arc<Hooks>) {
        self.client.shared.register(id, hooks);
        self.ids.push(id);
    }
}

impl Drop for Registration<'_> {
    fn drop(&mut self) {
        for id in &self.ids {
            self.client.shared.unregister(*id);
        }
    }
}

impl McpClient {
    fn task_support(&self, tool: &str) -> TaskSupport {
        if !self.server.supports_task_tool_calls() {
            return TaskSupport::Forbidden;
        }
        self.task_support
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .get(tool)
            .copied()
            .unwrap_or_default()
    }

    /// `tools/call` on behalf of `ctx` (progress, questions), returning the result verbatim.
    pub async fn call_tool_in(
        &self,
        name: &str,
        arguments: Value,
        cancel: &CancellationToken,
        ctx: CallContext,
    ) -> Result<Value, McpError> {
        let hooks = Hooks::new(ctx, cancel.clone());
        let mut reg = Registration {
            client: self,
            ids: Vec::new(),
        };
        let id = self.next_id();
        reg.add(id, &hooks);
        let mut params = json!({
            "name": name,
            "arguments": arguments,
            "_meta": { "progressToken": id },
        });
        let as_task = self.task_support(name) != TaskSupport::Forbidden;
        if as_task {
            params["task"] = json!({ "ttl": self.options.task_ttl.as_millis() as u64 });
        }
        let result = self.tracked(id, "tools/call", params, &hooks).await?;
        if !as_task {
            return Ok(result);
        }
        match CreateTaskResult::of(&result) {
            Some(task) => self.await_task(task, &hooks, &mut reg).await,
            // The server ran it directly after all.
            None => Ok(result),
        }
    }

    /// One request that times out only after `request_timeout` without activity.
    async fn tracked(
        &self,
        id: u64,
        method: &str,
        params: Value,
        hooks: &Arc<Hooks>,
    ) -> Result<Value, McpError> {
        let timeout = self.options.request_timeout;
        let fut = self.transport.request(id, method, Some(params));
        tokio::pin!(fut);
        loop {
            let idle = hooks.idle_for();
            let wait = timeout.saturating_sub(idle);
            if wait.is_zero() && idle >= timeout {
                self.send_cancelled(id, "timeout").await;
                return Err(TransportError::Timeout.into());
            }
            tokio::select! {
                biased;
                _ = hooks.cancel.cancelled() => {
                    self.send_cancelled(id, "cancelled by client").await;
                    return Err(McpError::Cancelled);
                }
                r = &mut fut => {
                    return match r {
                        Err(e) => Err(e.into()),
                        Ok(Err(rpc)) => Err(rpc.into()),
                        Ok(Ok(v)) => Ok(v),
                    };
                }
                // Re-check: activity may have pushed the deadline back.
                _ = tokio::time::sleep(wait.max(Duration::from_millis(10))) => {}
            }
        }
    }

    /// Waits for a task's result: `tasks/result` (which also carries its questions) while
    /// `tasks/get` polls the status.
    async fn await_task(
        &self,
        task: McpTask,
        hooks: &Arc<Hooks>,
        reg: &mut Registration<'_>,
    ) -> Result<Value, McpError> {
        let task_id = task.task_id.clone();
        *hooks.task_id.lock().unwrap_or_else(|e| e.into_inner()) = Some(task_id.clone());
        tracing::debug!(server = %self.name, task = %task_id, "MCP tool call runs as a task");
        let mut shown = report(hooks, &task, "");
        let mut poll = interval(&task);
        let mut polling = true;
        let mut retries = 0;
        loop {
            let result_id = self.next_id();
            reg.add(result_id, hooks);
            let fut = self.transport.request(
                result_id,
                "tasks/result",
                Some(json!({ "taskId": task_id })),
            );
            tokio::pin!(fut);
            let failed = loop {
                tokio::select! {
                    biased;
                    _ = hooks.cancel.cancelled() => {
                        self.send_cancelled(result_id, "cancelled by client").await;
                        self.cancel_task(&task_id).await;
                        return Err(McpError::Cancelled);
                    }
                    r = &mut fut => match r {
                        Ok(Ok(v)) => return Ok(v),
                        Ok(Err(rpc)) => return Err(rpc.into()),
                        Err(e) => break e,
                    },
                    _ = tokio::time::sleep(poll), if polling => {
                        match self.get_task(&task_id).await {
                            Ok(t) => {
                                hooks.touch();
                                shown = report(hooks, &t, &shown);
                                poll = interval(&t);
                            }
                            // Polling is optional for the server: keep waiting on the result.
                            Err(McpError::Rpc(e)) if e.code == RpcError::METHOD_NOT_FOUND => {
                                polling = false;
                            }
                            Err(e) => {
                                tracing::debug!(server = %self.name, task = %task_id, error = %e, "tasks/get failed");
                            }
                        }
                    }
                }
            };
            retries += 1;
            if retries > RESULT_RETRIES {
                return Err(failed.into());
            }
            tracing::debug!(server = %self.name, task = %task_id, error = %failed, "tasks/result failed; asking again");
            tokio::select! {
                _ = hooks.cancel.cancelled() => {
                    self.cancel_task(&task_id).await;
                    return Err(McpError::Cancelled);
                }
                _ = tokio::time::sleep(poll) => {}
            }
        }
    }

    /// `tasks/get`.
    pub async fn get_task(&self, task_id: &str) -> Result<McpTask, McpError> {
        let v = self
            .call(
                "tasks/get",
                Some(json!({ "taskId": task_id })),
                &CancellationToken::new(),
            )
            .await?;
        super::decode(v)
    }

    /// `tasks/cancel` (best effort).
    async fn cancel_task(&self, task_id: &str) {
        if let Err(e) = self
            .call(
                "tasks/cancel",
                Some(json!({ "taskId": task_id })),
                &CancellationToken::new(),
            )
            .await
        {
            tracing::debug!(server = %self.name, task = %task_id, error = %e, "tasks/cancel failed");
        }
    }
}

fn interval(task: &McpTask) -> Duration {
    task.poll_interval
        .map(Duration::from_millis)
        .unwrap_or(DEFAULT_POLL)
        .clamp(MIN_POLL, MAX_POLL)
}

/// Shows a task's status as progress unless it is what was last `shown`; returns the shown line.
fn report(hooks: &Hooks, task: &McpTask, shown: &str) -> String {
    let status = match task.status {
        TaskStatus::Working => "working",
        TaskStatus::InputRequired => "waiting for input",
        TaskStatus::Completed => "completed",
        TaskStatus::Failed => "failed",
        TaskStatus::Cancelled => "cancelled",
        TaskStatus::Unknown => return shown.to_string(),
    };
    let message = match task.status_message.as_deref().map(str::trim) {
        Some(m) if !m.is_empty() => format!("task {status}: {m}"),
        _ => format!("task {status}"),
    };
    if message != shown {
        hooks.progress(&Progress {
            progress: 0.0,
            total: None,
            message: Some(message.clone()),
        });
    }
    message
}

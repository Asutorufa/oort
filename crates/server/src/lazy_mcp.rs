//! MCP servers that connect when they are first used.
//!
//! A resumed session already has its tool catalog frozen in its state, so nothing needs a
//! live server until the model actually calls one of its tools. [`LazyMcpExecutor`] serves
//! that frozen catalog and asks the pool for the connection in [`ToolExecutor::prepare`]
//! (right before approval) or at the latest when the call runs. An unreachable server then
//! costs nothing until it is used, and only the call that uses it fails.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, RwLock};

use async_trait::async_trait;
use oort_agent::composite::{Namespace, exposed_name};
use oort_agent::{
    AgentEvent, McpServerRecord, Resolution, Tool, ToolContext, ToolError, ToolExecutor,
    ToolOutput, WaitingInfo, WaitingKind,
};
use oort_llm::{ToolCall, ToolDefinition};
use oort_mcp::{McpError, McpToolExecutor, TransportError};
use tokio::sync::mpsc;

use crate::pool::McpPool;

/// One MCP server of a session: connected already, or connected by the pool when first used.
#[derive(Clone)]
pub enum McpHandle {
    Ready(Arc<McpToolExecutor>),
    Lazy {
        pool: Arc<McpPool>,
        rec: Box<McpServerRecord>,
        events: Option<mpsc::Sender<AgentEvent>>,
    },
}

impl McpHandle {
    pub fn lazy(pool: &Arc<McpPool>, rec: McpServerRecord) -> Self {
        Self::Lazy {
            pool: Arc::clone(pool),
            rec: Box::new(rec),
            events: None,
        }
    }

    /// Attaches the session's event channel so on-demand startup is shown in the chat thread.
    pub fn with_events(mut self, events: Option<mpsc::Sender<AgentEvent>>) -> Self {
        if let Self::Lazy { events: slot, .. } = &mut self {
            *slot = events;
        }
        self
    }

    pub fn name(&self) -> &str {
        match self {
            Self::Ready(ex) => ex.client().name(),
            Self::Lazy { rec, .. } => &rec.name,
        }
    }

    /// The connection, connecting now if needed.
    pub async fn get(&self) -> Result<Arc<McpToolExecutor>, McpError> {
        match self {
            Self::Ready(ex) => Ok(Arc::clone(ex)),
            Self::Lazy { pool, rec, events } => {
                let needs_connect = pool.cached(rec).is_none();
                if needs_connect && let Some(tx) = events {
                    let _ = tx
                        .send(AgentEvent::Waiting {
                            info: Some(WaitingInfo {
                                kind: WaitingKind::StartingMcp,
                                target: Some(rec.name.clone()),
                            }),
                        })
                        .await;
                }
                let res = pool.executor(rec).await;
                if needs_connect && let Some(tx) = events {
                    let _ = tx.send(AgentEvent::Waiting { info: None }).await;
                }
                res
            }
        }
    }

    /// A tool-error message for a server that could not be reached.
    pub fn unavailable(&self, e: &McpError) -> String {
        let name = self.name();
        match e {
            McpError::Transport(TransportError::Unauthorized) => format!(
                "MCP server `{name}` needs re-authorization (OAuth); ask the user to reconnect it in Tools & MCP"
            ),
            e => format!("MCP server `{name}` is not available: {e}"),
        }
    }
}

struct FrozenTool(ToolDefinition);

impl Tool for FrozenTool {
    fn definition(&self) -> ToolDefinition {
        self.0.clone()
    }

    /// Unknown until connected; [`LazyMcpExecutor::resolve`] gives the real flag by then.
    fn is_read_only(&self) -> bool {
        false
    }
}

/// The live side once connected: exposed name → (the server's name, read-only).
struct Live {
    /// Weak: an idle session does not keep the pool from closing an idle stdio server.
    executor: std::sync::Weak<McpToolExecutor>,
    /// The catalog generation `by_exposed` was built from.
    generation: u64,
    by_exposed: BTreeMap<String, (String, bool)>,
}

/// The directly listed tools of one server, by their exposed (`{prefix}__{tool}`) names,
/// served from a frozen catalog. Mount it with [`Namespace::None`].
pub struct LazyMcpExecutor {
    handle: McpHandle,
    prefix: Namespace,
    tools: Vec<Arc<dyn Tool>>,
    live: RwLock<Option<Arc<Live>>>,
    failure: Mutex<Option<String>>,
}

impl LazyMcpExecutor {
    /// `frozen` is a session's whole frozen catalog; this executor serves the tools in it that
    /// carry `prefix`.
    pub fn new(handle: McpHandle, prefix: &str, frozen: &[ToolDefinition]) -> Self {
        let ns = Namespace::Prefix(prefix.to_string());
        let start = exposed_name(&ns, "");
        let tools = frozen
            .iter()
            .filter(|d| d.name.starts_with(&start))
            .map(|d| Arc::new(FrozenTool(d.clone())) as Arc<dyn Tool>)
            .collect();
        Self {
            handle,
            prefix: ns,
            tools,
            live: RwLock::default(),
            failure: Mutex::default(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.tools.is_empty()
    }

    fn owns(&self, name: &str) -> bool {
        self.tools.iter().any(|t| t.definition().name == name)
    }

    fn current(&self) -> Option<Arc<Live>> {
        self.live.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// The live connection (the pool's current one, so a reconnect after eviction is seen).
    async fn connect(&self) -> Result<(Arc<Live>, Arc<McpToolExecutor>), String> {
        let result = self.handle.get().await;
        let mut failure = self.failure.lock().unwrap_or_else(|e| e.into_inner());
        let executor = match result {
            Ok(ex) => {
                *failure = None;
                ex
            }
            Err(e) => {
                let msg = self.handle.unavailable(&e);
                *failure = Some(msg.clone());
                return Err(msg);
            }
        };
        drop(failure);
        let generation = executor.generation();
        if let Some(live) = self.current()
            && std::ptr::eq(live.executor.as_ptr(), Arc::as_ptr(&executor))
            && live.generation == generation
        {
            return Ok((live, executor));
        }
        // New connection, or the server's tool list changed: map the frozen names again.
        let by_exposed = executor
            .tools()
            .iter()
            .map(|t| {
                let name = t.definition().name;
                (exposed_name(&self.prefix, &name), (name, t.is_read_only()))
            })
            .collect();
        let live = Arc::new(Live {
            executor: Arc::downgrade(&executor),
            generation,
            by_exposed,
        });
        *self.live.write().unwrap_or_else(|e| e.into_inner()) = Some(Arc::clone(&live));
        Ok((live, executor))
    }
}

fn gone(name: &str) -> String {
    format!(
        "tool `{name}` is no longer available (its server was changed after this session started)"
    )
}

#[async_trait]
impl ToolExecutor for LazyMcpExecutor {
    fn tools(&self) -> Vec<Arc<dyn Tool>> {
        self.tools.clone()
    }

    fn resolve(&self, call: &ToolCall) -> Option<Resolution> {
        if !self.owns(&call.name) {
            return None;
        }
        if let Some(live) = self.current() {
            return Some(match live.by_exposed.get(&call.name) {
                Some((_, read_only)) => Resolution::Proxy {
                    call: call.clone(),
                    read_only: *read_only,
                },
                None => Resolution::Reject(gone(&call.name)),
            });
        }
        // Not connected: `prepare` tried and failed, so nobody needs to approve it.
        let failure = self.failure.lock().unwrap_or_else(|e| e.into_inner());
        failure.clone().map(Resolution::Reject)
    }

    async fn prepare(&self, calls: &[ToolCall]) {
        if calls.iter().any(|c| self.owns(&c.name)) {
            let _ = self.connect().await;
        }
    }

    async fn execute(&self, call: &ToolCall, ctx: ToolContext) -> Result<ToolOutput, ToolError> {
        let (live, executor) = self.connect().await.map_err(ToolError::Failed)?;
        let (name, _) = live
            .by_exposed
            .get(&call.name)
            .ok_or_else(|| ToolError::Failed(gone(&call.name)))?;
        let mut inner = call.clone();
        inner.name = name.clone();
        executor.execute(&inner, ctx).await
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use oort_agent::{McpAuth, McpTransportKind};
    use oort_mcp::ClientOptions;
    use serde_json::json;
    use tokio_util::sync::CancellationToken;

    use super::*;

    fn unreachable() -> McpServerRecord {
        McpServerRecord {
            id: "s1".into(),
            name: "down".into(),
            transport: McpTransportKind::Stdio,
            url: None,
            command: Some("/nonexistent/oort-mcp-test-server".into()),
            args: Vec::new(),
            env: BTreeMap::new(),
            headers: BTreeMap::new(),
            auth: McpAuth::None,
            is_enabled: true,
            created_at: 0,
            updated_at: 1,
        }
    }

    fn call(name: &str) -> ToolCall {
        ToolCall {
            id: "c1".into(),
            name: name.into(),
            arguments: json!({}),
            signature: None,
        }
    }

    #[tokio::test]
    async fn an_unreachable_server_is_only_tried_when_its_tool_is_called() {
        let pool = Arc::new(McpPool::new(ClientOptions::default(), None));
        let frozen = [
            ToolDefinition::new("down__ping", "", json!({ "type": "object" })),
            ToolDefinition::new("other__ping", "", json!({ "type": "object" })),
        ];
        let ex = LazyMcpExecutor::new(McpHandle::lazy(&pool, unreachable()), "down", &frozen);

        // The catalog comes from the frozen one, without connecting.
        let names: Vec<_> = ex.tools().iter().map(|t| t.definition().name).collect();
        assert_eq!(names, ["down__ping"]);
        assert!(ex.resolve(&call("down__ping")).is_none());

        // Calls of other servers do not connect it either.
        ex.prepare(&[call("other__ping")]).await;
        assert!(ex.resolve(&call("down__ping")).is_none());

        // Its own call does; the failure is then a tool error that needs no approval.
        ex.prepare(&[call("down__ping")]).await;
        assert!(matches!(
            ex.resolve(&call("down__ping")),
            Some(Resolution::Reject(m)) if m.contains("`down` is not available")
        ));
        let err = ex
            .execute(
                &call("down__ping"),
                ToolContext::new("c1", CancellationToken::new()),
            )
            .await
            .unwrap_err();
        // The pool remembers the failure instead of trying again at once.
        assert!(
            matches!(&err, ToolError::Failed(m) if m.contains("retrying in")),
            "{err:?}"
        );
    }
}

//! [`ToolExecutor`] backed by one MCP server.

use std::collections::BTreeSet;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, RwLock, Weak};

use async_trait::async_trait;
use oort_agent::{Tool, ToolContext, ToolError, ToolExecutor, ToolOutput};
use oort_llm::{ToolCall, ToolDefinition};
use serde_json::{Value, json};

use crate::client::{CallContext, McpClient, McpError};
use crate::protocol::{McpTool, RpcError};
use crate::transport::TransportError;

/// Tool metadata from `tools/list`.
pub struct McpToolSpec {
    definition: ToolDefinition,
    read_only: bool,
}

impl Tool for McpToolSpec {
    fn definition(&self) -> ToolDefinition {
        self.definition.clone()
    }

    fn is_read_only(&self) -> bool {
        self.read_only
    }
}

impl McpToolSpec {
    pub fn from_mcp(tool: &McpTool) -> Self {
        Self {
            definition: ToolDefinition::new(
                &tool.name,
                tool.description
                    .clone()
                    .or_else(|| tool.title.clone())
                    .unwrap_or_default(),
                normalize_schema(&tool.input_schema),
            ),
            read_only: tool.is_read_only(),
        }
    }
}

/// An object schema is required by every provider; a missing/invalid one becomes `{"type":"object"}`.
fn normalize_schema(schema: &Value) -> Value {
    match schema {
        Value::Object(map) if !map.is_empty() => oort_llm::canonical::canonical(schema.clone()),
        _ => json!({ "type": "object" }),
    }
}

/// Exposes the tools of one MCP server, sorted by name.
///
/// The catalog is listed at connect time and listed again whenever the server sends
/// `notifications/tools/list_changed` ([`Self::generation`] counts the changes). A session's
/// frozen catalog — and its prompt prefix — never changes: only new sessions, the on-demand
/// MCP tools and the mapping of calls to the server's current tools see the new list.
pub struct McpToolExecutor {
    client: Arc<McpClient>,
    catalog: Arc<Catalog>,
    refresher: Option<tokio::task::JoinHandle<()>>,
}

struct Catalog {
    tools: RwLock<Vec<Arc<McpToolSpec>>>,
    generation: AtomicU64,
}

fn build(mut listed: Vec<McpTool>) -> Result<Vec<Arc<McpToolSpec>>, McpError> {
    listed.sort_by(|a, b| a.name.cmp(&b.name));
    let mut seen = BTreeSet::new();
    let mut tools = Vec::with_capacity(listed.len());
    for t in &listed {
        if !seen.insert(t.name.clone()) {
            return Err(McpError::Decode(format!(
                "server listed tool `{}` twice",
                t.name
            )));
        }
        tools.push(Arc::new(McpToolSpec::from_mcp(t)));
    }
    Ok(tools)
}

impl McpToolExecutor {
    pub async fn new(client: Arc<McpClient>) -> Result<Self, McpError> {
        let mut changes = client.tools_changed();
        changes.mark_unchanged();
        let tools = build(client.list_tools().await?)?;
        let catalog = Arc::new(Catalog {
            tools: RwLock::new(tools),
            generation: AtomicU64::new(0),
        });
        let refresher = Some(tokio::spawn(refresh_loop(
            Arc::downgrade(&client),
            Arc::downgrade(&catalog),
            changes,
        )));
        Ok(Self {
            client,
            catalog,
            refresher,
        })
    }

    pub fn client(&self) -> &Arc<McpClient> {
        &self.client
    }

    /// How many times the catalog was listed again since connecting.
    pub fn generation(&self) -> u64 {
        self.catalog.generation.load(Ordering::Acquire)
    }
}

impl Drop for McpToolExecutor {
    fn drop(&mut self) {
        if let Some(t) = &self.refresher {
            t.abort();
        }
    }
}

/// Lists the tools again after each `notifications/tools/list_changed`.
async fn refresh_loop(
    client: Weak<McpClient>,
    catalog: Weak<Catalog>,
    mut changes: tokio::sync::watch::Receiver<u64>,
) {
    while changes.changed().await.is_ok() {
        changes.mark_unchanged();
        let (Some(client), Some(catalog)) = (client.upgrade(), catalog.upgrade()) else {
            return;
        };
        match client.list_tools().await.and_then(build) {
            Ok(tools) => {
                tracing::info!(server = %client.name(), tools = tools.len(), "MCP tool catalog refreshed");
                *catalog.tools.write().unwrap_or_else(|e| e.into_inner()) = tools;
                catalog.generation.fetch_add(1, Ordering::AcqRel);
            }
            Err(e) => {
                tracing::warn!(server = %client.name(), error = %e, "could not refresh the MCP tool catalog");
            }
        }
    }
}

#[async_trait]
impl ToolExecutor for McpToolExecutor {
    fn tools(&self) -> Vec<Arc<dyn Tool>> {
        self.catalog
            .tools
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .map(|t| Arc::clone(t) as Arc<dyn Tool>)
            .collect()
    }

    async fn execute(&self, call: &ToolCall, ctx: ToolContext) -> Result<ToolOutput, ToolError> {
        let server = self.client.name();
        let output = ctx.output.clone();
        let call_ctx = CallContext {
            call_id: ctx.call_id.clone(),
            progress: output.map(|sink| {
                Arc::new(move |p: &crate::protocol::Progress| {
                    sink.emit("progress", &format!("{}\n", p.line()));
                }) as crate::client::ProgressSink
            }),
            prompter: ctx.prompter.clone(),
        };
        let result = self
            .client
            .call_tool_in(&call.name, call.arguments.clone(), &ctx.cancel, call_ctx)
            .await
            .and_then(|v| {
                serde_json::from_value::<crate::protocol::CallToolResult>(v)
                    .map_err(|e| McpError::Decode(e.to_string()))
            });
        match result {
            Ok(result) => {
                let text = result.to_text();
                let mut output = if result.is_error {
                    ToolOutput::error(text)
                } else {
                    ToolOutput::ok(text)
                };
                output.files = result.files();
                Ok(output)
            }
            Err(McpError::Cancelled) => Err(ToolError::Cancelled),
            Err(McpError::Rpc(e)) if e.code == RpcError::INVALID_PARAMS => {
                Err(ToolError::InvalidArguments(e.message))
            }
            Err(McpError::Rpc(e)) => Err(ToolError::Failed(format!(
                "MCP server error {}: {}",
                e.code, e.message
            ))),
            Err(McpError::Transport(TransportError::Unauthorized)) => {
                Err(ToolError::Failed(format!(
                    "MCP server `{server}` needs re-authorization (OAuth); ask the user to reconnect it in Tools & MCP"
                )))
            }
            Err(McpError::Transport(e)) => {
                tracing::error!(%server, tool = %call.name, kind = e.kind(), error = %e, "MCP transport failure");
                Err(ToolError::Failed(format!(
                    "MCP transport error ({}): {e}",
                    e.kind()
                )))
            }
            Err(McpError::Decode(e)) => {
                tracing::error!(%server, tool = %call.name, error = %e, "invalid MCP tool result");
                Err(ToolError::Failed(format!("invalid MCP tool result: {e}")))
            }
            Err(e @ McpError::Config(_)) => Err(ToolError::Failed(e.to_string())),
        }
    }
}

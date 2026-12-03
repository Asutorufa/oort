//! MCP session: handshake, tools, prompts, resources, roots, timeout and cancellation.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

use serde_json::{Value, json};
use thiserror::Error;
use tokio::sync::Mutex;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

use crate::protocol::{
    CallToolResult, GetPromptResult, InitializeResult, ListPromptsResult,
    ListResourceTemplatesResult, ListResourcesResult, ListToolsResult, McpPrompt, McpResource,
    McpResourceTemplate, McpRoot, McpTool, PROTOCOL_VERSION, ReadResourceResult, RpcError,
};
use crate::transport::{McpTransport, TransportError};

#[derive(Debug, Clone, Error)]
pub enum McpError {
    #[error(transparent)]
    Transport(#[from] TransportError),
    #[error(transparent)]
    Rpc(#[from] RpcError),
    #[error("cancelled")]
    Cancelled,
    #[error("invalid response: {0}")]
    Decode(String),
    /// The server configuration cannot be used (missing field, unresolved secret, …).
    #[error("invalid configuration: {0}")]
    Config(String),
}

/// Client options.
#[derive(Debug, Clone)]
pub struct ClientOptions {
    /// Per-request timeout (handshake and `tools/list` included).
    pub request_timeout: Duration,
    pub client_name: String,
    /// Initial workspace roots advertised on `roots/list`.
    pub roots: Vec<McpRoot>,
}

impl Default for ClientOptions {
    fn default() -> Self {
        Self {
            request_timeout: Duration::from_secs(60),
            client_name: "oort".into(),
            roots: Vec::new(),
        }
    }
}

/// An initialized MCP session over some [`McpTransport`].
pub struct McpClient {
    name: String,
    transport: Arc<dyn McpTransport>,
    next_id: AtomicU64,
    options: ClientOptions,
    server: InitializeResult,
    prompts_cache: Mutex<Option<Vec<McpPrompt>>>,
    prompts_dirty: Arc<AtomicBool>,
    resources_cache: Mutex<Option<Vec<McpResource>>>,
    resources_dirty: Arc<AtomicBool>,
    notif_task: Option<JoinHandle<()>>,
}

impl McpClient {
    /// Runs the `initialize` / `notifications/initialized` handshake.
    pub async fn connect(
        name: impl Into<String>,
        transport: Arc<dyn McpTransport>,
        options: ClientOptions,
    ) -> Result<Self, McpError> {
        transport.set_roots(options.roots.clone());
        let prompts_dirty = Arc::new(AtomicBool::new(false));
        let resources_dirty = Arc::new(AtomicBool::new(false));
        let notif_task = transport.subscribe_notifications().map(|mut rx| {
            let p_dirty = prompts_dirty.clone();
            let r_dirty = resources_dirty.clone();
            tokio::spawn(async move {
                loop {
                    match rx.recv().await {
                        Ok(method) => match method.as_str() {
                            "notifications/prompts/list_changed" => {
                                p_dirty.store(true, Ordering::Release);
                            }
                            "notifications/resources/list_changed" => {
                                r_dirty.store(true, Ordering::Release);
                            }
                            _ => {}
                        },
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                            p_dirty.store(true, Ordering::Release);
                            r_dirty.store(true, Ordering::Release);
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                    }
                }
            })
        });

        let mut client = Self {
            name: name.into(),
            transport,
            next_id: AtomicU64::new(1),
            options,
            server: InitializeResult {
                protocol_version: String::new(),
                capabilities: Value::Null,
                server_info: crate::protocol::Implementation {
                    name: String::new(),
                    version: String::new(),
                },
                instructions: None,
            },
            prompts_cache: Mutex::new(None),
            prompts_dirty,
            resources_cache: Mutex::new(None),
            resources_dirty,
            notif_task,
        };
        let params = json!({
            "protocolVersion": PROTOCOL_VERSION,
            "capabilities": {
                "roots": { "listChanged": true }
            },
            "clientInfo": { "name": client.options.client_name, "version": env!("CARGO_PKG_VERSION") },
        });
        let result = client
            .call("initialize", Some(params), &CancellationToken::new())
            .await?;
        client.server = decode(result)?;
        client
            .transport
            .notify("notifications/initialized", None)
            .await?;
        tracing::info!(server = %client.name, info = ?client.server.server_info, version = %client.server.protocol_version, "MCP connected");
        Ok(client)
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn server_info(&self) -> &InitializeResult {
        &self.server
    }

    /// Updates advertised filesystem roots and emits `notifications/roots/list_changed`.
    pub async fn set_roots(&self, roots: Vec<McpRoot>) -> Result<(), McpError> {
        self.transport.set_roots(roots);
        self.transport
            .notify("notifications/roots/list_changed", None)
            .await?;
        Ok(())
    }

    /// All tools, following `nextCursor` pagination.
    pub async fn list_tools(&self) -> Result<Vec<McpTool>, McpError> {
        let mut tools = Vec::new();
        let mut cursor: Option<String> = None;
        loop {
            let params = cursor.as_ref().map(|c| json!({ "cursor": c }));
            let page: ListToolsResult = decode(
                self.call("tools/list", params, &CancellationToken::new())
                    .await?,
            )?;
            tools.extend(page.tools);
            match page.next_cursor {
                Some(next) if Some(&next) != cursor.as_ref() => cursor = Some(next),
                _ => return Ok(tools),
            }
        }
    }

    pub async fn call_tool(
        &self,
        name: &str,
        arguments: Value,
        cancel: &CancellationToken,
    ) -> Result<CallToolResult, McpError> {
        decode(self.call_tool_raw(name, arguments, cancel).await?)
    }

    /// `tools/call` returning the result object verbatim (binary content included).
    pub async fn call_tool_raw(
        &self,
        name: &str,
        arguments: Value,
        cancel: &CancellationToken,
    ) -> Result<Value, McpError> {
        let params = json!({ "name": name, "arguments": arguments });
        self.call("tools/call", Some(params), cancel).await
    }

    /// All prompts, following `nextCursor` pagination. Returns empty if server doesn't advertise `prompts`.
    pub async fn list_prompts(&self) -> Result<Vec<McpPrompt>, McpError> {
        if !self.server.supports_prompts() {
            return Ok(Vec::new());
        }
        let mut prompts = Vec::new();
        let mut cursor: Option<String> = None;
        loop {
            let params = cursor.as_ref().map(|c| json!({ "cursor": c }));
            let raw = match self
                .call("prompts/list", params, &CancellationToken::new())
                .await
            {
                Ok(v) => v,
                Err(McpError::Rpc(ref r)) if r.code == RpcError::METHOD_NOT_FOUND => {
                    return Ok(Vec::new());
                }
                Err(e) => return Err(e),
            };
            let page: ListPromptsResult = decode(raw)?;
            prompts.extend(page.prompts);
            match page.next_cursor {
                Some(next) if Some(&next) != cursor.as_ref() => cursor = Some(next),
                _ => {
                    *self.prompts_cache.lock().await = Some(prompts.clone());
                    self.prompts_dirty.store(false, Ordering::Release);
                    return Ok(prompts);
                }
            }
        }
    }

    /// Returns cached prompts, automatically refreshing if `notifications/prompts/list_changed` arrived.
    pub async fn cached_prompts(&self) -> Result<Vec<McpPrompt>, McpError> {
        if !self.server.supports_prompts() {
            return Ok(Vec::new());
        }
        if !self.prompts_dirty.load(Ordering::Acquire)
            && let Some(cached) = self.prompts_cache.lock().await.clone()
        {
            return Ok(cached);
        }
        self.list_prompts().await
    }

    /// Resolves a prompt template with optional string arguments via `prompts/get`.
    pub async fn get_prompt(
        &self,
        name: &str,
        arguments: Option<BTreeMap<String, String>>,
        cancel: &CancellationToken,
    ) -> Result<GetPromptResult, McpError> {
        let mut params = json!({ "name": name });
        if let Some(args) = arguments
            && !args.is_empty()
        {
            params["arguments"] = json!(args);
        }
        decode(self.call("prompts/get", Some(params), cancel).await?)
    }

    /// All resources, following `nextCursor` pagination. Returns empty if server doesn't advertise `resources`.
    pub async fn list_resources(&self) -> Result<Vec<McpResource>, McpError> {
        if !self.server.supports_resources() {
            return Ok(Vec::new());
        }
        let mut resources = Vec::new();
        let mut cursor: Option<String> = None;
        loop {
            let params = cursor.as_ref().map(|c| json!({ "cursor": c }));
            let raw = match self
                .call("resources/list", params, &CancellationToken::new())
                .await
            {
                Ok(v) => v,
                Err(McpError::Rpc(ref r)) if r.code == RpcError::METHOD_NOT_FOUND => {
                    return Ok(Vec::new());
                }
                Err(e) => return Err(e),
            };
            let page: ListResourcesResult = decode(raw)?;
            resources.extend(page.resources);
            match page.next_cursor {
                Some(next) if Some(&next) != cursor.as_ref() => cursor = Some(next),
                _ => {
                    *self.resources_cache.lock().await = Some(resources.clone());
                    self.resources_dirty.store(false, Ordering::Release);
                    return Ok(resources);
                }
            }
        }
    }

    /// Returns cached resources, automatically refreshing if `notifications/resources/list_changed` arrived.
    pub async fn cached_resources(&self) -> Result<Vec<McpResource>, McpError> {
        if !self.server.supports_resources() {
            return Ok(Vec::new());
        }
        if !self.resources_dirty.load(Ordering::Acquire)
            && let Some(cached) = self.resources_cache.lock().await.clone()
        {
            return Ok(cached);
        }
        self.list_resources().await
    }

    /// All resource URI templates, following `nextCursor` pagination.
    pub async fn list_resource_templates(&self) -> Result<Vec<McpResourceTemplate>, McpError> {
        if !self.server.supports_resources() {
            return Ok(Vec::new());
        }
        let mut templates = Vec::new();
        let mut cursor: Option<String> = None;
        loop {
            let params = cursor.as_ref().map(|c| json!({ "cursor": c }));
            let raw = match self
                .call(
                    "resources/templates/list",
                    params,
                    &CancellationToken::new(),
                )
                .await
            {
                Ok(v) => v,
                Err(McpError::Rpc(ref r)) if r.code == RpcError::METHOD_NOT_FOUND => {
                    return Ok(Vec::new());
                }
                Err(e) => return Err(e),
            };
            let page: ListResourceTemplatesResult = decode(raw)?;
            templates.extend(page.resource_templates);
            match page.next_cursor {
                Some(next) if Some(&next) != cursor.as_ref() => cursor = Some(next),
                _ => return Ok(templates),
            }
        }
    }

    /// Reads one resource by URI via `resources/read`.
    pub async fn read_resource(
        &self,
        uri: &str,
        cancel: &CancellationToken,
    ) -> Result<ReadResourceResult, McpError> {
        let params = json!({ "uri": uri });
        decode(self.call("resources/read", Some(params), cancel).await?)
    }

    pub async fn close(&self) {
        if let Some(t) = &self.notif_task {
            t.abort();
        }
        self.transport.close().await;
    }

    /// One request with timeout and cooperative cancellation (`notifications/cancelled`).
    async fn call(
        &self,
        method: &str,
        params: Option<Value>,
        cancel: &CancellationToken,
    ) -> Result<Value, McpError> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let fut = tokio::time::timeout(
            self.options.request_timeout,
            self.transport.request(id, method, params),
        );
        let outcome = tokio::select! {
            biased;
            _ = cancel.cancelled() => {
                self.send_cancelled(id, "cancelled by client").await;
                return Err(McpError::Cancelled);
            }
            r = fut => r,
        };
        match outcome {
            Err(_elapsed) => {
                self.send_cancelled(id, "timeout").await;
                Err(TransportError::Timeout.into())
            }
            Ok(Err(e)) => Err(e.into()),
            Ok(Ok(Err(rpc))) => Err(rpc.into()),
            Ok(Ok(Ok(v))) => Ok(v),
        }
    }

    async fn send_cancelled(&self, id: u64, reason: &str) {
        let params = json!({ "requestId": id, "reason": reason });
        if let Err(e) = self
            .transport
            .notify("notifications/cancelled", Some(params))
            .await
        {
            tracing::debug!(server = %self.name, error = %e, "could not send cancellation");
        }
    }
}

impl Drop for McpClient {
    fn drop(&mut self) {
        if let Some(t) = &self.notif_task {
            t.abort();
        }
    }
}

fn decode<T: serde::de::DeserializeOwned>(v: Value) -> Result<T, McpError> {
    serde_json::from_value(v).map_err(|e| McpError::Decode(e.to_string()))
}

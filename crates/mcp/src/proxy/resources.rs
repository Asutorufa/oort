//! `list_mcp_resources` and `read_mcp_resource` over a session's MCP servers.

use super::*;

/// One connected MCP server that advertises the `resources` capability.
pub struct ResourceServer {
    pub name: String,
    pub id: String,
    pub handle: McpHandle,
}

impl ResourceServer {
    /// Its client, if it is reachable and serves resources.
    async fn client(&self) -> Result<Arc<McpClient>, String> {
        let ex = self
            .handle
            .get()
            .await
            .map_err(|e| self.handle.unavailable(&e))?;
        let client = ex.client().clone();
        if client.server_info().supports_resources() {
            Ok(client)
        } else {
            Err(format!(
                "MCP server `{}` does not serve resources",
                self.name
            ))
        }
    }
}

pub(super) fn list_resources_definition() -> ToolDefinition {
    ToolDefinition::new(
        LIST_MCP_RESOURCES,
        "List available MCP resources and URI templates across connected MCP servers. Optionally \
         filter by `server` name or substring `query`.",
        json!({
            "type": "object",
            "properties": {
                "server": { "type": "string", "description": "only list resources from this MCP server" },
                "query": { "type": "string", "description": "optional case-insensitive substring filter" }
            }
        }),
    )
}

pub(super) fn read_resource_definition() -> ToolDefinition {
    ToolDefinition::new(
        READ_MCP_RESOURCE,
        "Read an MCP resource by URI from a connected MCP server (read-only). Large outputs are \
         automatically guarded by output limits.",
        json!({
            "type": "object",
            "properties": {
                "server": { "type": "string", "description": "MCP server name" },
                "uri": { "type": "string", "description": "resource URI to read" }
            },
            "required": ["server", "uri"]
        }),
    )
}

/// Exposes read-only `list_mcp_resources` and `read_mcp_resource` tools for a session's
/// resource-capable MCP servers.
pub struct McpResourceProxy {
    servers: Vec<ResourceServer>,
    config: Arc<dyn ConfigStore>,
}

impl McpResourceProxy {
    pub fn new(mut servers: Vec<ResourceServer>, config: Arc<dyn ConfigStore>) -> Self {
        servers.sort_by(|a, b| a.name.cmp(&b.name));
        Self { servers, config }
    }

    fn server(&self, name: &str) -> Result<&ResourceServer, String> {
        self.servers.iter().find(|s| s.name == name).ok_or_else(|| {
            let known: Vec<&str> = self.servers.iter().map(|s| s.name.as_str()).collect();
            format!(
                "unknown resource-capable MCP server `{name}` (available: {})",
                known.join(", ")
            )
        })
    }
}

#[async_trait]
impl ToolExecutor for McpResourceProxy {
    fn tools(&self) -> Vec<Arc<dyn Tool>> {
        vec![
            Arc::new(MetaTool {
                definition: list_resources_definition(),
                read_only: true,
            }),
            Arc::new(MetaTool {
                definition: read_resource_definition(),
                read_only: true,
            }),
        ]
    }

    async fn execute(&self, call: &ToolCall, ctx: ToolContext) -> Result<ToolOutput, ToolError> {
        match call.name.as_str() {
            LIST_MCP_RESOURCES => {
                let filter_server = call
                    .arguments
                    .get("server")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty());
                let needle = call
                    .arguments
                    .get("query")
                    .and_then(Value::as_str)
                    .map(|q| q.trim().to_ascii_lowercase())
                    .unwrap_or_default();
                let targets: Vec<&ResourceServer> = match filter_server {
                    Some(name) => vec![self.server(name).map_err(ToolError::InvalidArguments)?],
                    None => self.servers.iter().collect(),
                };
                let mut resources = Vec::new();
                let mut templates = Vec::new();
                let clients =
                    futures_util::future::join_all(targets.iter().map(|s| s.client())).await;
                for (srv, client) in targets.into_iter().zip(clients) {
                    let Ok(client) = client else {
                        continue;
                    };
                    if let Ok(list) = client.cached_resources().await {
                        for r in list {
                            let ok = needle.is_empty()
                                || r.name.to_ascii_lowercase().contains(&needle)
                                || r.uri.to_ascii_lowercase().contains(&needle)
                                || r.description
                                    .as_deref()
                                    .is_some_and(|d| d.to_ascii_lowercase().contains(&needle));
                            if ok {
                                resources.push(json!({
                                    "server": srv.name,
                                    "uri": r.uri,
                                    "name": r.name,
                                    "description": r.description,
                                    "mimeType": r.mime_type,
                                }));
                            }
                        }
                    }
                    if let Ok(list) = client.list_resource_templates().await {
                        for t in list {
                            let ok = needle.is_empty()
                                || t.name.to_ascii_lowercase().contains(&needle)
                                || t.uri_template.to_ascii_lowercase().contains(&needle)
                                || t.description
                                    .as_deref()
                                    .is_some_and(|d| d.to_ascii_lowercase().contains(&needle));
                            if ok {
                                templates.push(json!({
                                    "server": srv.name,
                                    "uriTemplate": t.uri_template,
                                    "name": t.name,
                                    "description": t.description,
                                    "mimeType": t.mime_type,
                                }));
                            }
                        }
                    }
                }
                Ok(ToolOutput::ok(
                    json!({ "resources": resources, "resourceTemplates": templates }).to_string(),
                ))
            }
            READ_MCP_RESOURCE => {
                let server_name =
                    string(&call.arguments, "server").map_err(ToolError::InvalidArguments)?;
                let uri = string(&call.arguments, "uri").map_err(ToolError::InvalidArguments)?;
                let srv = self
                    .server(server_name)
                    .map_err(ToolError::InvalidArguments)?;
                match self.config.get_mcp_server(&srv.id).await {
                    Ok(rec) if rec.is_enabled => {}
                    _ => {
                        return Err(ToolError::Failed(format!(
                            "MCP server `{}` was disabled or removed",
                            srv.name
                        )));
                    }
                }
                let client = srv.client().await.map_err(ToolError::Failed)?;
                let res = client
                    .read_resource(uri, &ctx.cancel)
                    .await
                    .map_err(|e| ToolError::Failed(format!("read_mcp_resource `{uri}`: {e}")))?;
                let mut text_parts = Vec::new();
                let mut files = Vec::new();
                for item in &res.contents {
                    if let Some(t) = &item.text {
                        text_parts.push(t.clone());
                    } else if let Some(b64) = &item.blob {
                        let mime = item
                            .mime_type
                            .clone()
                            .unwrap_or_else(|| "application/octet-stream".into());
                        if let Ok(bytes) = STANDARD.decode(b64)
                            && !bytes.is_empty()
                        {
                            text_parts.push(format!(
                                "[binary resource: {} ({}, {} bytes)]",
                                item.uri,
                                mime,
                                bytes.len()
                            ));
                            files.push(ToolFile {
                                mime_type: mime,
                                filename: item
                                    .uri
                                    .rsplit('/')
                                    .next()
                                    .filter(|n| !n.is_empty())
                                    .map(str::to_string),
                                bytes,
                            });
                        }
                    }
                }
                Ok(ToolOutput {
                    images: Vec::new(),
                    content: text_parts.join("\n\n"),
                    is_error: false,
                    files,
                })
            }
            other => Err(ToolError::NotFound(other.to_string())),
        }
    }
}

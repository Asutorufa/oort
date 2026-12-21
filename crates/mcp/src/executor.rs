//! [`ToolExecutor`] backed by one MCP server.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, RwLock, Weak};

use async_trait::async_trait;
use oort_agent::{Tool, ToolContext, ToolError, ToolExecutor, ToolFile, ToolOutput};
use oort_llm::{ToolCall, ToolDefinition};
use serde_json::{Value, json};

use crate::client::{CallContext, McpClient, McpError};
use crate::protocol::{CallToolResult, McpContent, McpTool, RpcError};
use crate::transport::TransportError;

const MAX_TEMP_IMAGES: usize = 4;
const MAX_TEMP_IMAGE_BYTES: u64 = 5 * 1024 * 1024;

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
                    ToolOutput::error(text.clone())
                } else {
                    ToolOutput::ok(text.clone())
                };
                let mut files = result.files();
                if !result.is_error
                    && files.is_empty()
                    && let Some(temp_dir) = self.client.temp_dir()
                {
                    files.extend(collect_temp_images(temp_dir, &result, &text));
                }
                output.files = files;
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

fn sniff_image(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("image/png")
    } else if bytes.starts_with(&[0xff, 0xd8, 0xff]) {
        Some("image/jpeg")
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        Some("image/gif")
    } else if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        Some("image/webp")
    } else {
        None
    }
}

/// Bridges image files that a local stdio MCP server saved into its own private `TMPDIR`
/// (e.g. `chrome-devtools-mcp` falling back to disk when a screenshot exceeds its inline limit)
/// so Oort can attach them for the model even in sessions without a workspace.
///
/// Only files whose canonical path stays strictly inside `temp_dir` and whose bytes match a
/// supported image signature are read.
fn collect_temp_images(temp_dir: &Path, result: &CallToolResult, text: &str) -> Vec<ToolFile> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    for item in &result.content {
        if let McpContent::ResourceLink { uri } = item
            && uri.starts_with("file://")
            && let Ok(url) = url::Url::parse(uri)
            && let Ok(path) = url.to_file_path()
        {
            candidates.push(path);
        }
    }

    let prefix = temp_dir.to_string_lossy();
    if !prefix.is_empty() {
        let mut rest = text;
        while let Some(idx) = rest.find(prefix.as_ref()) {
            let slice = &rest[idx..];
            let end = slice
                .find(|c: char| {
                    c.is_whitespace()
                        || matches!(c, '\'' | '"' | '`' | ')' | ']' | '}' | '>' | ',' | ';')
                })
                .unwrap_or(slice.len());
            let raw = &slice[..end];
            if !raw.is_empty() {
                let mut path = PathBuf::from(raw);
                if !path.exists()
                    && let Some(trimmed) = raw.strip_suffix('.')
                {
                    path = PathBuf::from(trimmed);
                }
                candidates.push(path);
            }
            rest = &slice[end.max(1)..];
        }
    }

    let mut seen = BTreeSet::new();
    let mut files = Vec::new();
    for candidate in candidates {
        if files.len() >= MAX_TEMP_IMAGES {
            break;
        }
        let Ok(canon) = std::fs::canonicalize(&candidate) else {
            continue;
        };
        if !canon.starts_with(temp_dir) || !seen.insert(canon.clone()) {
            continue;
        }
        let Ok(meta) = std::fs::metadata(&canon) else {
            continue;
        };
        if !meta.is_file() || meta.len() == 0 || meta.len() > MAX_TEMP_IMAGE_BYTES {
            continue;
        }
        let Ok(bytes) = std::fs::read(&canon) else {
            continue;
        };
        let Some(mime_type) = sniff_image(&bytes) else {
            continue;
        };
        let filename = canon.file_name().map(|n| n.to_string_lossy().into_owned());
        files.push(ToolFile {
            mime_type: mime_type.to_string(),
            filename,
            bytes,
        });
    }
    files
}

#[cfg(test)]
mod tests {
    use super::*;

    const PNG_BYTES: &[u8] = b"\x89PNG\r\n\x1a\nfake-png-body";

    fn fresh_dir(tag: &str) -> PathBuf {
        let mut rnd = [0u8; 4];
        getrandom::fill(&mut rnd).unwrap();
        let dir = std::env::temp_dir().join(format!(
            "oort-mcp-exec-test-{tag}-{:02x}{:02x}{:02x}{:02x}",
            rnd[0], rnd[1], rnd[2], rnd[3]
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir.canonicalize().unwrap()
    }

    #[test]
    fn collects_png_written_inside_private_temp_dir() {
        let root = fresh_dir("ok");
        let sub = root.join("chrome-devtools-mcp-abc");
        std::fs::create_dir_all(&sub).unwrap();
        let shot = sub.join("screenshot.png");
        std::fs::write(&shot, PNG_BYTES).unwrap();

        let text = format!("Saved screenshot to {}.", shot.display());
        let res = CallToolResult {
            content: vec![McpContent::Text { text: text.clone() }],
            ..Default::default()
        };
        let files = collect_temp_images(&root, &res, &text);
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].mime_type, "image/png");
        assert_eq!(files[0].filename.as_deref(), Some("screenshot.png"));
        assert_eq!(files[0].bytes, PNG_BYTES);

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn ignores_non_images_and_paths_outside_temp_dir() {
        let root = fresh_dir("confined");
        let outside = fresh_dir("outside");
        let outside_png = outside.join("secret.png");
        std::fs::write(&outside_png, PNG_BYTES).unwrap();

        let fake_png = root.join("not-an-image.png");
        std::fs::write(&fake_png, b"plain text").unwrap();

        let traversal = format!(
            "{}/../{}/secret.png",
            root.display(),
            outside.file_name().unwrap().to_string_lossy()
        );
        let text = format!(
            "{} {} {}",
            outside_png.display(),
            fake_png.display(),
            traversal
        );
        let res = CallToolResult {
            content: vec![McpContent::Text { text: text.clone() }],
            ..Default::default()
        };
        assert!(collect_temp_images(&root, &res, &text).is_empty());

        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(&outside);
    }
}

//! Lightweight MCP (Model Context Protocol) client, exposed as an [`oort_agent::ToolExecutor`].
//!
//! - Transports: [`StdioTransport`] (local subprocess) and [`StreamableHttpTransport`] (remote,
//!   custom headers + pluggable [`TokenProvider`] for bearer/OAuth tokens).
//! - [`McpToolExecutor`]: snapshots `tools/list` (sorted, deterministic schemas) and maps
//!   `annotations.readOnlyHint` to `Tool::is_read_only` (missing ⇒ not read-only).
//! - Prompts, Resources & Roots: `prompts/list`, `prompts/get`, `resources/list`,
//!   `resources/templates/list`, `resources/read`, and `roots/list` + `notifications/roots/list_changed`.
//! - Server-initiated traffic: `elicitation/create` (form and URL, routed to the call it belongs
//!   to), `notifications/progress`, `notifications/tools/list_changed` (the catalog is listed
//!   again), tasks (`tasks/get`, `tasks/result`, `tasks/cancel`) and the skills extension
//!   (`skills/list`, `skills/get`, verified `skill://` reads).
//! - Many servers: [`pool`] shares connections, [`lazy`] connects on first use and [`proxy`]
//!   reaches tools on demand through two meta tools.
//! - Errors: `isError: true` and JSON-RPC errors become `is_error` tool results; transport
//!   failures are classified ([`TransportError::kind`]) and logged.
//!
//! Combine several servers (and local tools) with [`oort_agent::CompositeToolExecutor`] or
//! [`McpConfig::connect_into`].

pub mod client;
pub mod config;
pub mod executor;
pub mod lazy;
pub mod oauth;
pub mod pool;
pub mod protocol;
pub mod proxy;
pub mod record;
pub mod transport;

pub use client::{CallContext, ClientOptions, LoadedSkill, McpClient, McpError, ProgressSink};
pub use config::{McpConfig, ServerEntry};
pub use executor::{McpToolExecutor, McpToolSpec};
pub use protocol::{
    CallToolResult, GetPromptResult, Implementation, InitializeResult, ListPromptsResult,
    ListResourceTemplatesResult, ListResourcesResult, McpContent, McpPrompt, McpPromptArgument,
    McpResource, McpResourceTemplate, McpRoot, McpSkill, McpTask, McpTool, PROTOCOL_VERSION,
    Progress, PromptMessage, ReadResourceResult, ResourceContents, RpcError, SKILLS_EXTENSION,
    SkillResource, SkillResources, TaskStatus, TaskSupport, ToolAnnotations,
};
pub use record::{Probe, connect_record, probe, transport_for};
pub use transport::{
    HttpServerConfig, McpTransport, ServerHandler, StaticToken, StdioServerConfig, StdioTransport,
    StreamableHttpTransport, TokenProvider, TransportError,
};

#[cfg(test)]
mod tests;

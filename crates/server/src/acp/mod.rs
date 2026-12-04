//! Sessions driven by external Agent Client Protocol agents (#118): agent configuration, the
//! connection pool, the runner that maps ACP updates onto Oort's session state, the REST API,
//! the internal Oort MCP bridge exposed to agents, and the `spawn_acp_subagent` tool.

pub mod api;
pub mod bridge;
pub mod config;
pub mod runner;
pub mod runtime;
pub mod subagent;

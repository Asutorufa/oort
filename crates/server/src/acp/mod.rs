//! Sessions driven by external Agent Client Protocol agents (#118): agent configuration, the
//! connection pool, the backend-agnostic driver seam (`driver`, #176), the runner that maps
//! updates onto Oort's session state, the REST API, the internal Oort MCP bridge exposed to
//! agents, the `spawn_acp_subagent` tool, and (#126) the client-side `fs/*`, prompt content,
//! session discovery and usage booking.

mod agent_term;
pub mod api;
pub mod bridge;
pub mod config;
pub mod discovery;
pub mod driver;
mod fs;
mod prompt;
pub mod runner;
pub mod runtime;
pub mod subagent;
mod usage;

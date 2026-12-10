//! Agent Client Protocol (ACP) adapter (#118, #176): agent configuration, ACP driver and event
//! bridge (`driver`), ACP connector (`runtime`), REST API (`api`), internal Oort MCP bridge
//! (`bridge`), session discovery (`discovery`), and the `spawn_acp_subagent` tool (`subagent`).
//!
//! Protocol-agnostic external-agent orchestration (`Runner`, `ExternalSession`, `ExternalEvent`,
//! `ExternalRuntime`, `fs/*`, `prompt`, `usage`, `agent_term`) lives in [`crate::external_agent`].

pub mod api;
pub mod bridge;
pub mod config;
pub mod discovery;
pub mod driver;
pub mod runtime;
pub mod subagent;

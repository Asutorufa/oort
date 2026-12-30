//! Wire client for OpenAI Codex's native `codex app-server` protocol (#176).
//!
//! Speaks newline-delimited JSON-RPC over stdio (with `"jsonrpc": "2.0"` omitted on the wire per
//! the Codex app-server specification), handling request/response correlation, `-32001` overload
//! retry with bounded exponential backoff + jitter, server-initiated approval/elicitation requests,
//! and schema-resilient notification/item deserialization.

pub mod client;
pub mod error;
pub mod protocol;
pub mod rollout;
pub mod transport;

pub use client::{CodexClient, CodexEvent, CodexServerRequestHandle, ConnectedCodex, connect};
pub use error::CodexError;
pub use transport::{LaunchSpec, ProcessSpec};

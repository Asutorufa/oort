//! OpenAI Codex `codex app-server` driver, connector, and discovery integration (#176).
//!
//! Speaks directly to `codex app-server` over stdio via [`oort_codex_app_server`] and plugs into
//! Oort's protocol-agnostic [`crate::external_agent`] orchestration layer with zero frontend
//! changes.

pub mod bridge;
mod bridge_children;
mod bridge_items;
mod bridge_requests;
mod bridge_stream;
pub mod commands;
pub mod config;
pub mod discovery;
pub mod driver;
pub(crate) mod oneshot;
pub mod runtime;
mod title;

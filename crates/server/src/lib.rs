#![recursion_limit = "256"]
//! Workbench backend: an axum server that assembles the agent engine, the SQLite session and
//! configuration stores, LLM providers and tool executors (built-in + MCP), runs sessions in
//! the background, and streams their events over SSE.

pub mod acp;
pub mod analytics_api;
pub mod api;
pub mod approval;
pub mod approval_api;
mod approval_state;
pub mod apps_preflight;
pub mod attachments;
pub mod audio_api;
pub mod automation;
pub mod backup_api;
pub mod bots;
pub mod canvas;
pub mod canvas_file;
pub mod canvas_preview;
pub mod catalog;
pub mod channels;
pub mod codex_app_server;
pub mod commands;
pub mod config;
pub mod config_api;
pub mod deliverables;
pub mod desktop_api;
pub mod elicitation;
pub mod export_md;
pub mod external_agent;
pub mod fs_api;
pub mod handoff;
pub mod hub;
pub mod library;
pub mod listener;
pub mod manager;
pub mod mcp_relay;
pub mod mcp_skills;
pub mod mentions;
pub mod metering;
pub mod mission_control;
pub mod mock_model;
pub mod nodes;
pub mod notices;
pub mod oauth;
pub mod openrouter_api;
pub mod plan_mode;
pub mod plugins;
pub mod preset_roots;
pub mod proactive;
pub mod project_docs_api;
pub mod projects_api;
pub mod registry;
pub mod routes;
pub mod sandbox_api;
pub mod save_attachment;
pub mod session_control_tools;
pub mod session_mentions;
pub mod session_tools;
mod share;
pub mod side_ask;
pub mod ssh_api;
pub mod stickers;
pub mod subagent;
pub mod terminal_api;
pub mod title;
pub mod tls;
pub mod tools;
pub mod tts;
mod web;
pub mod web_search_api;
pub mod workspace_obs;
pub mod workspace_wb;
pub mod worktree_api;

pub use config::{ServerConfig, SessionConfig};
pub use listener::{ConnectionScheme, serve};
pub use manager::{PrivateLimits, SessionManager};
pub use registry::Registry;
pub use routes::router;
pub use tls::{Protocols, TlsMode, TlsSettings};

/// Time-ordered unique id (UUID v7).
pub fn new_id() -> String {
    uuid::Uuid::now_v7().to_string()
}

/// Unix milliseconds.
pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or_default()
}

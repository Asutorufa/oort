//! The internal Oort MCP server offered to ACP agents (#118, `expose_oort_internal_mcp`).
//!
//! A minimal Streamable HTTP MCP endpoint (`POST /api/acp/mcp/{token}`, JSON responses only)
//! with Oort's `memory_search`, `memory_save`, `render_widget`, `render_canvas`, and (when AI
//! stickers are enabled for the session) `search_stickers`. The token is minted per session
//! when the agent's ACP session is opened and names that session; it is the only credential,
//! so it never leaves the server except in `session/new`.
//!
//! The agent reports a widget or canvas call as an ACP `tool_call`, but ACP does not say how
//! its title and raw input name an MCP call (`codex-acp` wraps the arguments in
//! `{ server, tool, arguments }`). So the bridge keeps the arguments it validated, in memory
//! under the call id its answer names (`oort_mcp_<uuid>`), and the runner attaches them to the
//! call's result (`ToolResult::ui_call`) when the agent's `tool_call_update` repeats that id.

use std::sync::Arc;

use axum::extract::{Json, Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use oort_agent::{LocalToolExecutor, SessionStore, ToolContext, ToolExecutor};
use oort_llm::{ToolCall, UiCallPayload};
use oort_tools::Group;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use crate::config::SessionConfig;
use crate::manager::SessionManager;
use crate::session_tools::{RENDER_CANVAS, RENDER_WIDGET, RenderCanvas, RenderWidget};
use crate::stickers::{
    SEARCH_STICKERS, SearchStickers, StickerScope, StickerService, prompt_section,
};

pub const SERVER_NAME: &str = "oort";

/// MCP revision answered when the client asks for one this server does not know.
const PROTOCOL_VERSION: &str = "2025-06-18";
const KNOWN_VERSIONS: [&str; 3] = ["2024-11-05", "2025-03-26", "2025-06-18"];

const BASE_INSTRUCTIONS: &str = "Oort's own tools: search and save cross-session memories, and \
    render interactive widgets or canvases in the Oort chat the user is looking at.";

/// Tool names exposed, in `tools/list` order.
pub const TOOLS: [&str; 5] = [
    "memory_search",
    "memory_save",
    "render_widget",
    "render_canvas",
    SEARCH_STICKERS,
];

async fn sticker_scope_from_store(store: &dyn SessionStore, session_id: &str) -> StickerScope {
    let Ok(stored) = store.load_state(session_id).await else {
        return StickerScope::default();
    };
    let Ok(cfg) = serde_json::from_value::<SessionConfig>(stored.meta.config) else {
        return StickerScope::default();
    };
    StickerScope {
        packs: cfg.sticker_packs,
        choice: cfg.sticker_choice,
    }
}

async fn sticker_scope(m: &SessionManager, session_id: &str) -> StickerScope {
    sticker_scope_from_store(m.store().as_ref(), session_id).await
}

pub(super) async fn sticker_prompt_for(
    store: &dyn SessionStore,
    stickers: &StickerService,
    session_id: &str,
    searchable: bool,
) -> Option<String> {
    let scope = sticker_scope_from_store(store, session_id).await;
    let packs = scope.resolve(stickers).await.ok()?;
    if packs.is_empty() {
        return None;
    }
    let (palette, total) = stickers.palette(&packs, session_id).await.ok()?;
    prompt_section(&palette, total, searchable)
}

async fn sticker_prompt(m: &SessionManager, session_id: &str) -> Option<String> {
    sticker_prompt_for(m.store().as_ref(), &m.registry().stickers, session_id, true).await
}

async fn active_sticker_scope(m: &SessionManager, session_id: &str) -> Option<StickerScope> {
    let scope = sticker_scope(m, session_id).await;
    let stickers = &m.registry().stickers;
    let packs = scope.resolve(stickers).await.ok()?;
    if packs.is_empty() {
        return None;
    }
    let (palette, _) = stickers.palette(&packs, session_id).await.ok()?;
    (!palette.is_empty()).then_some(scope)
}

fn executor(
    m: &SessionManager,
    session_id: &str,
    stickers: Option<StickerScope>,
) -> LocalToolExecutor {
    let ctx = m
        .registry()
        .builtin_context_for_session(None, None, Some(session_id.to_string()));
    let mut ex = oort_tools::builtin::executor(&[Group::Memory], &ctx)
        .unwrap_or_default()
        .with_tool(Arc::new(RenderWidget))
        .with_tool(Arc::new(RenderCanvas));
    if let Some(scope) = stickers {
        ex = ex.with_tool(Arc::new(SearchStickers {
            service: Some(Arc::clone(&m.registry().stickers)),
            scope,
        }));
    }
    ex
}

fn rpc_result(id: Value, result: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "result": result })
}

fn rpc_error(id: Value, code: i64, message: impl Into<String>) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message.into() } })
}

pub async fn handle(
    State(m): State<Arc<SessionManager>>,
    Path(token): Path<String>,
    Json(msg): Json<Value>,
) -> Response {
    let Some(session_id) = m.acp().bridge_session(&token) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let Some(method) = msg.get("method").and_then(Value::as_str) else {
        return (
            StatusCode::BAD_REQUEST,
            Json(rpc_error(
                Value::Null,
                -32600,
                "batches and responses are not supported",
            )),
        )
            .into_response();
    };
    // Notifications (`notifications/initialized`, `notifications/cancelled`) get no body.
    let Some(id) = msg.get("id").cloned() else {
        return StatusCode::ACCEPTED.into_response();
    };
    let params = msg.get("params").cloned().unwrap_or(Value::Null);
    let reply = match method {
        "initialize" => {
            let asked = params.get("protocolVersion").and_then(Value::as_str);
            let version = asked
                .filter(|v| KNOWN_VERSIONS.contains(v))
                .unwrap_or(PROTOCOL_VERSION);
            let instructions = match sticker_prompt(&m, &session_id).await {
                Some(section) => format!("{BASE_INSTRUCTIONS}\n\n{section}"),
                None => BASE_INSTRUCTIONS.to_string(),
            };
            rpc_result(
                id,
                json!({
                    "protocolVersion": version,
                    "capabilities": { "tools": { "listChanged": false } },
                    "serverInfo": { "name": SERVER_NAME, "title": "Oort", "version": env!("CARGO_PKG_VERSION") },
                    "instructions": instructions,
                }),
            )
        }
        "ping" => rpc_result(id, json!({})),
        "tools/list" => {
            let stickers = active_sticker_scope(&m, &session_id).await;
            let ex = executor(&m, &session_id, stickers);
            let mut tools: Vec<Value> = ex
                .tools()
                .iter()
                .map(|t| t.definition())
                .filter(|d| TOOLS.contains(&d.name.as_str()))
                .map(|d| {
                    json!({ "name": d.name, "description": d.description, "inputSchema": d.parameters })
                })
                .collect();
            tools.sort_by_key(|t| {
                TOOLS
                    .iter()
                    .position(|n| Some(*n) == t["name"].as_str())
                    .unwrap_or(usize::MAX)
            });
            rpc_result(id, json!({ "tools": tools }))
        }
        "tools/call" => {
            let name = params.get("name").and_then(Value::as_str).unwrap_or("");
            let stickers = if name == SEARCH_STICKERS {
                active_sticker_scope(&m, &session_id).await
            } else {
                None
            };
            let allowed = TOOLS.contains(&name) && (name != SEARCH_STICKERS || stickers.is_some());
            if !allowed {
                return Json(rpc_error(id, -32602, format!("unknown tool `{name}`")))
                    .into_response();
            }
            let args = params
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| json!({}));
            let call_id = format!("oort_mcp_{}", uuid::Uuid::now_v7().simple());
            let call = ToolCall::new(&call_id, name, args);
            let ex = executor(&m, &session_id, stickers);
            let (text, is_error) = match ex
                .execute(&call, ToolContext::new(&call_id, CancellationToken::new()))
                .await
            {
                Ok(out) => (out.content, out.is_error),
                Err(e) => (e.to_string(), true),
            };
            if !is_error && (name == RENDER_WIDGET || name == RENDER_CANVAS) {
                m.acp().stash_ui_call(
                    &session_id,
                    &call_id,
                    UiCallPayload {
                        name: name.to_string(),
                        arguments: call.arguments,
                    },
                );
            }
            rpc_result(
                id,
                json!({ "content": [{ "type": "text", "text": text }], "isError": is_error }),
            )
        }
        other => rpc_error(id, -32601, format!("method `{other}` not found")),
    };
    Json(reply).into_response()
}

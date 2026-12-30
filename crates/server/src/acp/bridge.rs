//! The internal Oort MCP server offered to ACP and `codex app-server` agents (#118, #230,
//! `expose_oort_internal_mcp`).
//!
//! A minimal Streamable HTTP MCP endpoint (`POST /api/acp/mcp` with `Authorization: Bearer <token>`,
//! plus legacy `POST /api/acp/mcp/{token}` for non-control tools, JSON responses only)
//! with Oort's `memory_search`, `memory_save`, `render_widget`, `render_canvas`, `read_canvas`,
//! Library tools (`list_library_notebooks`, `search_library`, `read_library_item`,
//! `save_library_item` — read-only in private sessions), `channel_react`, (in a session with a
//! workspace) `save_attachment`, (when AI
//! stickers are enabled for the session) `search_stickers`, plugin tools (`list_plugins`,
//! `read_plugin`, `save_plugin` — unreviewed, so new plugins and command edits still require
//! review in Settings → Plugins), and (when opted in via [`BridgeGrant`]) session-control tools.
//!
//! The agent reports a widget or canvas call as an ACP `tool_call`, but ACP does not say how
//! its title and raw input name an MCP call (`codex-acp` wraps the arguments in
//! `{ server, tool, arguments }`). So the bridge keeps the arguments it validated, in memory
//! under the call id its answer names (`oort_mcp_<uuid>`), and the runner attaches them to the
//! call's result (`ToolResult::ui_call`) when the agent's `tool_call_update` repeats that id.

use std::net::SocketAddr;
use std::sync::Arc;

use axum::extract::{ConnectInfo, Extension, Json, Path, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use oort_agent::{LocalToolExecutor, ToolContext, ToolExecutor};
use oort_llm::{ToolCall, UiCallPayload};
use oort_tools::{Group, WorkspaceSet};
use serde_json::{Value, json};
use url::{Host, Url};

use crate::channels::react::{CHANNEL_REACT, ChannelReact};
use crate::external_agent::BridgeGrant;
use crate::external_agent::instructions::{self, Delivery};
use crate::library::{
    LIST_LIBRARY_NOTEBOOKS, LibraryScope, READ_LIBRARY_ITEM, SAVE_LIBRARY_ITEM, SEARCH_LIBRARY,
    register_library_tools,
};
use crate::manager::SessionManager;
use crate::plugins::tools::{LIST_PLUGINS, READ_PLUGIN, SAVE_PLUGIN};
use crate::save_attachment::{AttachmentSource, SAVE_ATTACHMENT, SaveAttachment};
use crate::session_control_tools::{
    CREATE_SESSION, CreateSessionTool, LIFECYCLE_TOOLS, LIST_SESSIONS, ListSessions, READ_TOOLS,
    SEND_MESSAGE, SEND_TOOLS, STOP_SESSION, ScopedReadSessionMessages, SendMessageTool,
    SessionControlScope, StopSessionTool, WAIT_SESSION, WaitSessionTool,
};
use crate::session_tools::{
    CanvasReadTarget, READ_CANVAS, READ_SESSION_MESSAGES, RENDER_CANVAS, RENDER_WIDGET, ReadCanvas,
    RenderCanvas, RenderWidget,
};
use crate::stickers::sticker_scope_from_store;
use oort_stickers::{SEARCH_STICKERS, SearchStickers, StickerScope};

pub const SERVER_NAME: &str = "oort";

/// MCP revision answered when the client asks for one this server does not know.
const PROTOCOL_VERSION: &str = "2025-06-18";
const KNOWN_VERSIONS: [&str; 3] = ["2024-11-05", "2025-03-26", "2025-06-18"];

const BASE_INSTRUCTIONS: &str = "Oort's own tools: proactively search (`memory_search`) and \
    save (`memory_save`) cross-session memories when the user shares or references durable \
    preferences, routines, people, places, or project facts (memories are not preloaded), \
    render interactive widgets or canvases in the Oort chat the user is looking at, read or \
    save persistent notes/diagrams/artifacts in the user's Library (`list_library_notebooks`, \
    `search_library`, `read_library_item`, `save_library_item`, with Markdown cross-links like \
    `[label](library:<id>)`), copy files attached in the chat into the workspace \
    (`save_attachment`), react with an emoji in the messaging-app chat this session is bound to \
    (`channel_react`), and inspect or author Oort plugins (new or modified plugin commands \
    require user review in Settings → Plugins before they run).";

/// Tool names exposed, in `tools/list` order (deterministic for prompt prefix caching).
pub const TOOLS: [&str; 24] = [
    "memory_search",
    "memory_save",
    "render_widget",
    "render_canvas",
    READ_CANVAS,
    LIST_LIBRARY_NOTEBOOKS,
    SEARCH_LIBRARY,
    READ_LIBRARY_ITEM,
    SAVE_LIBRARY_ITEM,
    SEARCH_STICKERS,
    LIST_PLUGINS,
    READ_PLUGIN,
    SAVE_PLUGIN,
    crate::bots::tools::LIST_BOTS,
    crate::bots::tools::GET_BOT,
    crate::bots::tools::SAVE_BOT,
    LIST_SESSIONS,
    READ_SESSION_MESSAGES,
    WAIT_SESSION,
    CREATE_SESSION,
    SEND_MESSAGE,
    STOP_SESSION,
    SAVE_ATTACHMENT,
    CHANNEL_REACT,
];

async fn sticker_scope(m: &SessionManager, session_id: &str) -> StickerScope {
    sticker_scope_from_store(m.store().as_ref(), session_id).await
}

/// The session's sticker and Project instructions (#245), unless the agent gets them as
/// `codex app-server` `developerInstructions`.
async fn session_instructions(m: &SessionManager, grant: &BridgeGrant) -> Vec<String> {
    let binding = m.acp_binding(&grant.session_id).await;
    if let Some(agent_id) = binding.acp_agent_id.as_deref()
        && let Ok(rec) = m.registry().acp_agents.get_acp_agent(agent_id).await
        && Delivery::for_agent(&rec) == Delivery::Native
    {
        return vec![];
    }
    instructions::sections(m.store().as_ref(), m.registry(), &grant.session_id, true).await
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

/// The workspace `save_attachment` writes to, unless the session has none or another session
/// works in it (#200).
async fn attachment_workspace(m: &SessionManager, session_id: &str) -> Option<Arc<WorkspaceSet>> {
    let lineage = m.store().load_state(session_id).await.ok()?.meta.lineage;
    if lineage.lacks_workspace() {
        return None;
    }
    m.registry().workspace_set_for_lineage(&lineage).await
}

fn is_tool_allowed(
    name: &str,
    grant: &BridgeGrant,
    has_stickers: bool,
    has_workspace: bool,
) -> bool {
    if !TOOLS.contains(&name) {
        return false;
    }
    if name == SAVE_LIBRARY_ITEM && oort_agent::is_private_session(&grant.session_id) {
        return false;
    }
    if name == SEARCH_STICKERS {
        return has_stickers;
    }
    if name == SAVE_ATTACHMENT {
        return has_workspace;
    }
    if READ_TOOLS.contains(&name) {
        return grant.can_read_sessions();
    }
    if SEND_TOOLS.contains(&name) {
        return grant.can_send_messages();
    }
    if LIFECYCLE_TOOLS.contains(&name) {
        return grant.can_manage_lifecycle();
    }
    true
}

fn executor(
    m: &Arc<SessionManager>,
    grant: &BridgeGrant,
    stickers: Option<StickerScope>,
    workspace: Option<Arc<WorkspaceSet>>,
) -> LocalToolExecutor {
    let ctx = m
        .registry()
        .builtin_context_for_session(None, None, Some(grant.session_id.clone()));
    let library = LibraryScope {
        store: m.registry().library.clone(),
        session_id: Some(grant.session_id.clone()),
        bot_id: None,
        private: oort_agent::is_private_session(&grant.session_id),
    };
    let mut ex = oort_tools::builtin::executor(&[Group::Memory], &ctx)
        .unwrap_or_default()
        .with_tool(Arc::new(RenderWidget))
        .with_tool(Arc::new(RenderCanvas {
            workspace: None,
            preview_base: Some(format!(
                "{}/api/sessions/{}/canvas/preview",
                m.registry().loopback_url,
                grant.session_id
            )),
            library: Some(library.clone()),
        }))
        .with_tool(Arc::new(ReadCanvas {
            target: Some(CanvasReadTarget {
                store: Arc::clone(m.store()) as Arc<dyn oort_agent::SessionStore>,
                session_id: grant.session_id.clone(),
            }),
            workspace: workspace.clone(),
        }))
        .with_tool(Arc::new(ChannelReact {
            target: Some((Arc::clone(&m.registry().channels), grant.session_id.clone())),
        }));
    ex = register_library_tools(ex, library);
    ex = crate::plugins::tools::add_unreviewed(ex, m.registry());
    ex = crate::bots::tools::add_unreviewed(ex, m.registry());
    if let Some(scope) = stickers {
        ex = ex.with_tool(Arc::new(SearchStickers {
            service: Some(Arc::clone(&m.registry().stickers)),
            scope,
        }));
    }
    if let Some(workspace) = workspace {
        ex = ex.with_tool(Arc::new(SaveAttachment {
            workspace,
            source: Some(AttachmentSource {
                store: Arc::clone(&m.registry().attachments),
                session_id: grant.session_id.clone(),
            }),
        }));
    }
    if grant.can_read_sessions() {
        let sc = SessionControlScope::from_bridge_grant(m, grant);
        ex = ex
            .with_tool(Arc::new(ListSessions {
                scope: Some(sc.clone()),
            }))
            .with_tool(Arc::new(ScopedReadSessionMessages { scope: sc.clone() }))
            .with_tool(Arc::new(WaitSessionTool {
                scope: Some(sc.clone()),
            }));
        if grant.can_send_messages() {
            ex = ex.with_tool(Arc::new(SendMessageTool {
                scope: Some(sc.clone()),
            }));
        }
        if grant.can_manage_lifecycle() {
            ex = ex
                .with_tool(Arc::new(CreateSessionTool {
                    scope: Some(sc.clone()),
                }))
                .with_tool(Arc::new(StopSessionTool { scope: Some(sc) }));
        }
    }
    ex
}

fn rpc_result(id: Value, result: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "result": result })
}

fn rpc_error(id: Value, code: i64, message: impl Into<String>) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message.into() } })
}

fn check_loopback_and_origin(
    peer: Option<Extension<ConnectInfo<SocketAddr>>>,
    headers: &HeaderMap,
) -> Result<(), StatusCode> {
    let Some(Extension(ConnectInfo(addr))) = peer else {
        return Err(StatusCode::FORBIDDEN);
    };
    if !addr.ip().is_loopback() {
        return Err(StatusCode::FORBIDDEN);
    }
    if let Some(origin) = headers.get(header::ORIGIN) {
        let Ok(raw) = origin.to_str() else {
            return Err(StatusCode::FORBIDDEN);
        };
        if !is_loopback_origin(raw) {
            return Err(StatusCode::FORBIDDEN);
        }
    }
    Ok(())
}

fn is_loopback_origin(raw: &str) -> bool {
    let Ok(parsed) = Url::parse(raw) else {
        return false;
    };
    if !matches!(parsed.scheme(), "http" | "https") {
        return false;
    }
    match parsed.host() {
        Some(Host::Domain(d)) => d.eq_ignore_ascii_case("localhost"),
        Some(Host::Ipv4(ip)) => ip.is_loopback(),
        Some(Host::Ipv6(ip)) => ip.is_loopback(),
        None => false,
    }
}

fn extract_bearer_token(headers: &HeaderMap) -> Option<&str> {
    let raw = headers.get(header::AUTHORIZATION)?.to_str().ok()?;
    let (scheme, token) = raw.split_once(' ')?;
    if !scheme.eq_ignore_ascii_case("bearer") {
        return None;
    }
    let token = token.trim();
    (!token.is_empty()).then_some(token)
}

struct InFlightGuard {
    manager: Arc<SessionManager>,
    session_id: String,
    rpc_key: String,
}

impl Drop for InFlightGuard {
    fn drop(&mut self) {
        self.manager
            .acp()
            .finish_bridge_call(&self.session_id, &self.rpc_key);
    }
}

/// Fixed internal MCP endpoint (`POST /api/acp/mcp`), authenticated via `Authorization: Bearer`.
pub async fn handle_bearer(
    State(m): State<Arc<SessionManager>>,
    peer: Option<Extension<ConnectInfo<SocketAddr>>>,
    headers: HeaderMap,
    Json(msg): Json<Value>,
) -> Response {
    if let Err(status) = check_loopback_and_origin(peer, &headers) {
        return status.into_response();
    }
    let Some(token) = extract_bearer_token(&headers) else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    let Some(grant) = m.acp().bridge_grant(token) else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    handle_rpc(m, grant, msg).await
}

/// Legacy URL-token endpoint (`POST /api/acp/mcp/{token}`): non-control tools only.
pub async fn handle(
    State(m): State<Arc<SessionManager>>,
    peer: Option<Extension<ConnectInfo<SocketAddr>>>,
    headers: HeaderMap,
    Path(token): Path<String>,
    Json(msg): Json<Value>,
) -> Response {
    if let Err(status) = check_loopback_and_origin(peer, &headers) {
        return status.into_response();
    }
    let Some(grant) = m.acp().bridge_grant(&token) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    handle_rpc(m, grant.without_session_scopes(), msg).await
}

async fn handle_rpc(m: Arc<SessionManager>, grant: BridgeGrant, msg: Value) -> Response {
    let session_id = grant.session_id.clone();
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
        if method == "notifications/cancelled"
            && let Some(req_id) = msg.get("params").and_then(|p| p.get("requestId"))
        {
            m.acp().cancel_bridge_call(&session_id, req_id);
        }
        return StatusCode::ACCEPTED.into_response();
    };
    let params = msg.get("params").cloned().unwrap_or(Value::Null);
    let reply = match method {
        "initialize" => {
            let asked = params.get("protocolVersion").and_then(Value::as_str);
            let version = asked
                .filter(|v| KNOWN_VERSIONS.contains(v))
                .unwrap_or(PROTOCOL_VERSION);
            let mut instructions = BASE_INSTRUCTIONS.to_string();
            if grant.can_manage_lifecycle() {
                instructions.push_str(
                    "\n\nSession control is enabled: you can list sessions, read messages, \
                     create sessions, send/steer messages, stop running sessions, and wait for \
                     sessions within your authorized project scope.",
                );
            } else if grant.can_send_messages() {
                instructions.push_str(
                    "\n\nSession messaging is enabled: you can list sessions, read messages, \
                     send/steer messages, and wait for sessions within your authorized project \
                     scope, and answer any session that wrote to you with `send_message`.",
                );
            } else if grant.can_read_sessions() {
                instructions.push_str(
                    "\n\nRead-only session inspection is enabled: you can list sessions, read \
                     messages, and wait for sessions within your authorized project scope.",
                );
            }
            if grant.can_read_sessions() {
                instructions.push_str(&format!(" Your Oort session ID is `{session_id}`."));
            }
            for section in session_instructions(&m, &grant).await {
                instructions.push_str("\n\n");
                instructions.push_str(&section);
            }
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
            let workspace = attachment_workspace(&m, &session_id).await;
            let ex = executor(&m, &grant, stickers, workspace);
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
            let workspace = if name == SAVE_ATTACHMENT {
                attachment_workspace(&m, &session_id).await
            } else {
                None
            };
            if !is_tool_allowed(name, &grant, stickers.is_some(), workspace.is_some()) {
                return Json(rpc_error(id, -32602, format!("unknown tool `{name}`")))
                    .into_response();
            }
            let args = params
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| json!({}));
            let call_id = format!("oort_mcp_{}", uuid::Uuid::now_v7().simple());
            let call = ToolCall::new(&call_id, name, args);
            let ex = executor(&m, &grant, stickers, workspace);
            let (rpc_key, cancel) = m.acp().register_bridge_call(&session_id, &id);
            let _guard = InFlightGuard {
                manager: Arc::clone(&m),
                session_id: session_id.clone(),
                rpc_key,
            };
            let (text, is_error) = match ex.execute(&call, ToolContext::new(&call_id, cancel)).await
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

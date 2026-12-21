//! On-demand MCP tools, reached through two meta tools so that the request's tool list stays
//! small and never changes during a session:
//!
//! - a bound server with many tools is "folded": its catalog stays here instead of the request;
//! - with [`LiveServers`], every MCP server enabled *now* is reachable too, including ones
//!   registered or edited after the session started (Settings or `configure_mcp_server`), so
//!   they can be used without a new session and without touching the frozen prefix (#147).
//!
//! - `search_mcp_tools` is a local lexical search that returns full input schemas.
//! - `call_mcp_tool` validates the arguments and runs the target tool. [`McpProxy::resolve`]
//!   tells the engine what that target is, so approval, read-only scheduling and metering
//!   apply to it and not to the proxy.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, RwLock};

use async_trait::async_trait;
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use oort_agent::composite::{Namespace, exposed_name};
use oort_agent::{
    AgentEvent, CALL_MCP_TOOL, ConfigStore, Resolution, SEARCH_MCP_TOOLS, Tool, ToolContext,
    ToolError, ToolExecutor, ToolFile, ToolOutput,
};
use oort_llm::{ToolCall, ToolDefinition};
use oort_mcp::{McpClient, McpToolExecutor};
use serde_json::{Value, json};
use tokio::sync::mpsc;

use crate::lazy_mcp::McpHandle;
use crate::pool::McpPool;

/// Servers with at most this many tools are listed directly.
pub const DEFAULT_FOLD_THRESHOLD: usize = 10;
pub const LIST_MCP_RESOURCES: &str = "list_mcp_resources";
pub const READ_MCP_RESOURCE: &str = "read_mcp_resource";

pub(super) const DEFAULT_LIMIT: u64 = 5;
pub(super) const MAX_LIMIT: u64 = 10;
/// Validation errors reported at once.
pub(super) const MAX_ERRORS: usize = 5;
/// Keywords describing a server in the system prompt.
pub(super) const MAX_HINTS: usize = 6;
pub(super) const SECTION_HEADING: &str = "## Additional MCP Tools (On-Demand)";

#[derive(Clone)]
pub(super) struct Entry {
    tool: Arc<dyn Tool>,
    definition: ToolDefinition,
}

/// One folded server of a session. Its catalog is read when it is first needed (a resumed
/// session connects on its first search or call).
pub struct FoldedServer {
    /// The name the session knows it by.
    name: String,
    id: String,
    /// How to reach it; `None` while it is disabled or deleted.
    handle: Option<McpHandle>,
    loaded: RwLock<Option<Loaded>>,
    /// Why the last attempt to reach it failed.
    failure: Mutex<Option<String>>,
}

#[derive(Clone)]
pub(super) struct Loaded {
    executor: Arc<dyn ToolExecutor>,
    tools: Arc<BTreeMap<String, Entry>>,
    /// The MCP connection and its catalog generation this was read at: a server that sent
    /// `notifications/tools/list_changed` since is read again.
    source: Option<(Arc<McpToolExecutor>, u64)>,
}

impl Loaded {
    fn of_mcp(executor: Arc<McpToolExecutor>) -> Self {
        let generation = executor.generation();
        let mut loaded = Self::of(executor.clone());
        loaded.source = Some((executor, generation));
        loaded
    }

    fn is_stale(&self) -> bool {
        self.source
            .as_ref()
            .is_some_and(|(ex, generation)| ex.generation() != *generation)
    }

    fn of(executor: Arc<dyn ToolExecutor>) -> Self {
        let tools = executor
            .tools()
            .into_iter()
            .map(|tool| {
                let definition = tool.definition();
                (definition.name.clone(), Entry { tool, definition })
            })
            .collect();
        Self {
            executor,
            tools: Arc::new(tools),
            source: None,
        }
    }
}

impl FoldedServer {
    fn with(name: &str, id: &str, handle: Option<McpHandle>, loaded: Option<Loaded>) -> Self {
        Self {
            name: name.to_string(),
            id: id.to_string(),
            handle,
            loaded: RwLock::new(loaded),
            failure: Mutex::default(),
        }
    }

    pub fn new(name: &str, id: &str, executor: Arc<McpToolExecutor>) -> Self {
        Self::with(name, id, None, Some(Loaded::of_mcp(executor)))
    }

    /// Connected (and its catalog read) when the model first searches or calls it.
    pub fn lazy(name: &str, id: &str, handle: McpHandle) -> Self {
        Self::with(name, id, Some(handle), None)
    }

    pub fn unavailable(name: &str, id: &str) -> Self {
        Self::with(name, id, None, None)
    }

    /// Its catalog if read, read again when the server's tool list changed since.
    fn loaded(&self) -> Option<Loaded> {
        let current = self
            .loaded
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()?;
        if !current.is_stale() {
            return Some(current);
        }
        let (ex, _) = current.source.expect("stale implies a source");
        let fresh = Loaded::of_mcp(ex);
        *self.loaded.write().unwrap_or_else(|e| e.into_inner()) = Some(fresh.clone());
        Some(fresh)
    }

    fn not_available(&self) -> String {
        self.failure
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
            .unwrap_or_else(|| {
                format!(
                    "MCP server `{}` is not available (disabled, removed or unreachable)",
                    self.name
                )
            })
    }

    /// Its catalog, connecting first if needed.
    async fn ensure(&self) -> Option<Loaded> {
        if let Some(l) = self.loaded() {
            return Some(l);
        }
        let handle = self.handle.as_ref()?;
        match handle.get().await {
            Ok(ex) => {
                let loaded = Loaded::of_mcp(ex);
                *self.loaded.write().unwrap_or_else(|e| e.into_inner()) = Some(loaded.clone());
                *self.failure.lock().unwrap_or_else(|e| e.into_inner()) = None;
                Some(loaded)
            }
            Err(e) => {
                *self.failure.lock().unwrap_or_else(|e| e.into_inner()) =
                    Some(handle.unavailable(&e));
                None
            }
        }
    }
}

/// A `call_mcp_tool` call whose target exists and whose arguments fit its schema.
pub(super) struct Target {
    server: Arc<FoldedServer>,
    executor: Arc<dyn ToolExecutor>,
    read_only: bool,
    call: ToolCall,
}

pub(super) struct MetaTool {
    definition: ToolDefinition,
    read_only: bool,
}

impl Tool for MetaTool {
    fn definition(&self) -> ToolDefinition {
        self.definition.clone()
    }

    fn is_read_only(&self) -> bool {
        self.read_only
    }
}

pub(super) fn search_definition() -> ToolDefinition {
    ToolDefinition::new(
        SEARCH_MCP_TOOLS,
        "Discover enabled MCP servers and search MCP tools that are not in your direct tool list: \
         the on-demand servers listed in the system prompt and every MCP server enabled now, \
         including ones added or changed during this session. Call with no arguments to list all \
         enabled MCP servers; pass `server` without `query` to list that server's tools; or pass \
         `query` keywords to search and return full inputSchemas ready for call_mcp_tool.",
        json!({
            "type": "object",
            "properties": {
                "query": { "type": "string", "description": "optional keywords, e.g. \"create issue\"; omit to list enabled servers (or all tools of `server`)" },
                "server": { "type": "string", "description": "only search or list tools of this server" },
                "limit": { "type": "integer", "description": "number of matches (default 5, max 10)" },
                "offset": { "type": "integer", "minimum": 0, "description": "pagination offset when listing tools of a `server` without `query` (default 0)" }
            }
        }),
    )
}

pub(super) fn call_definition() -> ToolDefinition {
    ToolDefinition::new(
        CALL_MCP_TOOL,
        "Run an MCP tool found with search_mcp_tools (works for servers added during this \
         session). `arguments` must follow the inputSchema that the search returned.",
        json!({
            "type": "object",
            "properties": {
                "server": { "type": "string" },
                "tool_name": { "type": "string" },
                "arguments": { "type": "object", "description": "the target tool's arguments; omit if it takes none" }
            },
            "required": ["server", "tool_name"]
        }),
    )
}

pub(super) fn string<'a>(args: &'a Value, key: &str) -> Result<&'a str, String> {
    args.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .ok_or_else(|| format!("missing string argument `{key}`"))
}

/// The target's arguments. Models leave them out for tools that take none, so a missing,
/// `null` or blank value means `{}`; the schema still reports required fields.
pub(super) fn target_arguments(value: Option<&Value>) -> Result<Value, String> {
    let kind = match value {
        None | Some(Value::Null) => return Ok(json!({})),
        Some(Value::String(s)) if s.trim().is_empty() => return Ok(json!({})),
        Some(v @ Value::Object(_)) => return Ok(v.clone()),
        Some(Value::String(_)) => "string",
        Some(Value::Array(_)) => "array",
        Some(Value::Number(_)) => "number",
        Some(Value::Bool(_)) => "boolean",
    };
    Err(format!("`arguments` must be a JSON object, got: {kind}"))
}

/// Checks `arguments` against the tool's schema. A schema that does not compile (e.g. one
/// referencing remote documents, which are never fetched) is left to the server to enforce.
pub(super) fn validate(definition: &ToolDefinition, arguments: &Value) -> Result<(), String> {
    let validator = match jsonschema::validator_for(&definition.parameters) {
        Ok(v) => v,
        Err(e) => {
            tracing::warn!(tool = %definition.name, error = %e, "unusable MCP input schema");
            return Ok(());
        }
    };
    let errors: Vec<String> = validator
        .iter_errors(arguments)
        .take(MAX_ERRORS)
        .map(|e| match e.instance_path().to_string() {
            path if path.is_empty() => e.to_string(),
            path => format!("{path}: {e}"),
        })
        .collect();
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors.join("; "))
    }
}

/// Lowercase words of identifiers and prose: `createPullRequest`, `list_issues`.
pub(super) fn words(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut word = String::new();
    let mut lower_before = false;
    for c in text.chars() {
        let boundary = !c.is_alphanumeric() || (c.is_uppercase() && lower_before);
        if boundary && !word.is_empty() {
            out.push(std::mem::take(&mut word));
        }
        lower_before = c.is_lowercase() || c.is_numeric();
        if c.is_alphanumeric() {
            word.extend(c.to_lowercase());
        }
    }
    if !word.is_empty() {
        out.push(word);
    }
    out
}

/// Drops a plural `s`, so that "issue" and "issues" match.
pub(super) fn stem(word: &str) -> &str {
    match word.strip_suffix('s') {
        Some(s) if s.len() > 2 && !s.ends_with('s') => s,
        _ => word,
    }
}

pub(super) fn score(terms: &[String], server: &str, definition: &ToolDefinition) -> u32 {
    let server = server.to_lowercase();
    let name = definition.name.to_lowercase();
    let name_words = words(&definition.name);
    let description = definition.description.to_lowercase();
    let description_words = words(&definition.description);
    terms
        .iter()
        .map(|term| {
            let stemmed = stem(term);
            let in_name = if name_words.iter().any(|w| stem(w) == stemmed) {
                10
            } else if name.contains(stemmed) {
                5
            } else {
                0
            };
            let in_description = if description_words.iter().any(|w| stem(w) == stemmed) {
                2
            } else {
                u32::from(description.contains(stemmed))
            };
            let in_server = if server.contains(stemmed) { 3 } else { 0 };
            in_name + in_description + in_server
        })
        .sum()
}

/// Verbs and fillers that say nothing about a server's domain.
pub(super) const STOP_WORDS: &[&str] = &[
    "a", "add", "all", "an", "and", "by", "create", "delete", "edit", "fetch", "find", "for",
    "from", "get", "in", "list", "new", "of", "on", "query", "read", "remove", "search", "set",
    "the", "to", "update", "with", "write",
];

/// The most frequent subjects of the tool names, ties by name.
pub(super) fn hints(tool_names: &[String]) -> String {
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    for name in tool_names {
        let distinct: BTreeSet<String> = words(name)
            .iter()
            .map(|w| stem(w).to_string())
            .filter(|w| w.len() > 1 && !STOP_WORDS.contains(&w.as_str()))
            .collect();
        for word in distinct {
            *counts.entry(word).or_default() += 1;
        }
    }
    let mut ranked: Vec<_> = counts.into_iter().collect();
    ranked.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    ranked
        .into_iter()
        .take(MAX_HINTS)
        .map(|(word, _)| word)
        .collect::<Vec<_>>()
        .join(", ")
}

/// The system prompt section for `(server name, tool names)` pairs, in server name order so
/// that it never changes the prompt prefix between identical setups.
pub fn prompt_section(mut servers: Vec<(String, Vec<String>)>) -> Option<String> {
    if servers.is_empty() {
        return None;
    }
    servers.sort();
    let list: Vec<String> = servers
        .iter()
        .map(|(name, tools)| {
            let hints = hints(tools);
            let about = if hints.is_empty() {
                String::new()
            } else {
                format!(" — {hints}")
            };
            format!("- `{name}` ({} tools){about}", tools.len())
        })
        .collect();
    Some(format!(
        "{SECTION_HEADING}\n\n\
         Some attached MCP servers have many tools and are hidden from the default tool list to \
         save context. They are still available via `{SEARCH_MCP_TOOLS}` and `{CALL_MCP_TOOL}`:\n\n\
         {}\n\n\
         ### Rules for using on-demand MCP tools\n\
         1. Whenever a user request involves any of the services/domains listed above (or \
         requires a capability not present in your direct tools), **call `{SEARCH_MCP_TOOLS}` \
         first** with concise keywords (and `server` filter when obvious) instead of claiming you \
         lack access.\n\
         2. Inspect the returned `inputSchema` carefully before calling `{CALL_MCP_TOOL}`. Do not \
         guess tool names or parameter schemas without searching first.\n\
         3. Prefer calling `{SEARCH_MCP_TOOLS}` once with a focused query; if the first search \
         misses, retry with broader terms or filter by `server`.",
        list.join("\n")
    ))
}

/// The section [`prompt_section`] appended to the end of a session's system prompt.
pub fn section_of(system_prompt: &str) -> Option<&str> {
    system_prompt
        .rfind(SECTION_HEADING)
        .map(|start| &system_prompt[start..])
}

/// The live side of a session's proxy: every MCP server enabled now, connected through the
/// shared pool (with its per-server locking, timeouts and failure backoff) when first used.
pub struct LiveServers {
    pub pool: Arc<McpPool>,
    /// The session's event channel, to show on-demand server startup.
    pub events: Option<mpsc::Sender<AgentEvent>>,
    /// Ids of servers whose tools the session lists directly: callable by name, not searched.
    pub direct: BTreeSet<String>,
}

/// A server found live: its record version and its session-side state.
pub(super) struct Discovered {
    version: i64,
    server: Arc<FoldedServer>,
}

/// Serves the two meta tools over a session's folded servers and, with [`LiveServers`], over
/// every MCP server enabled now.
pub struct McpProxy {
    /// The session's folded servers, sorted by name.
    servers: Vec<Arc<FoldedServer>>,
    live: Option<LiveServers>,
    /// Live servers by current name, refreshed from the configuration before each use.
    discovered: RwLock<BTreeMap<String, Discovered>>,
    config: Arc<dyn ConfigStore>,
}

impl McpProxy {
    pub fn new(
        mut servers: Vec<FoldedServer>,
        live: Option<LiveServers>,
        config: Arc<dyn ConfigStore>,
    ) -> Self {
        servers.sort_by(|a, b| a.name.cmp(&b.name));
        Self {
            servers: servers.into_iter().map(Arc::new).collect(),
            live,
            discovered: RwLock::default(),
            config,
        }
    }

    fn bound(&self, name: &str) -> Option<&Arc<FoldedServer>> {
        self.servers.iter().find(|s| s.name == name)
    }

    /// Re-reads the enabled servers. A server whose record changed gets a fresh entry (its
    /// new version connects through the pool); removed or disabled ones disappear.
    async fn discover(&self) {
        let Some(live) = &self.live else {
            return;
        };
        let records = match self.config.list_mcp_servers().await {
            Ok(r) => r,
            Err(e) => {
                tracing::warn!(error = %e, "listing MCP servers for live discovery failed");
                return;
            }
        };
        let mut map = self.discovered.write().unwrap_or_else(|e| e.into_inner());
        let mut next = BTreeMap::new();
        for rec in records.into_iter().filter(|r| r.is_enabled) {
            // The session's own folded servers keep the name and entry they were bound with.
            if self
                .servers
                .iter()
                .any(|s| s.id == rec.id || s.name == rec.name)
            {
                continue;
            }
            let entry = match map.remove(&rec.name) {
                Some(d) if d.version == rec.updated_at && d.server.id == rec.id => d,
                _ => Discovered {
                    version: rec.updated_at,
                    server: Arc::new(FoldedServer::lazy(
                        &rec.name,
                        &rec.id,
                        McpHandle::lazy(&live.pool, rec.clone()).with_events(live.events.clone()),
                    )),
                },
            };
            next.insert(rec.name, entry);
        }
        *map = next;
    }

    /// Discovers live servers unless every named server is a bound one.
    async fn discover_for<'a>(&self, names: impl IntoIterator<Item = &'a str>) {
        if self.live.is_some() && names.into_iter().any(|n| self.bound(n).is_none()) {
            self.discover().await;
        }
    }

    fn known(&self) -> Vec<String> {
        let mut names: Vec<String> = self.servers.iter().map(|s| s.name.clone()).collect();
        names.extend(
            self.discovered
                .read()
                .unwrap_or_else(|e| e.into_inner())
                .keys()
                .cloned(),
        );
        names.sort();
        names
    }

    fn server(&self, name: &str) -> Result<Arc<FoldedServer>, String> {
        if let Some(s) = self.bound(name) {
            return Ok(s.clone());
        }
        if let Some(d) = self
            .discovered
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .get(name)
        {
            return Ok(d.server.clone());
        }
        let known = self.known();
        Err(if self.live.is_some() {
            format!(
                "unknown MCP server `{name}`: it is not enabled (or was removed). Enabled \
                 servers: {}",
                if known.is_empty() {
                    "none".to_string()
                } else {
                    known.join(", ")
                }
            )
        } else {
            format!(
                "unknown on-demand MCP server `{name}` (available: {}; tools of other servers \
                 are called directly)",
                known.join(", ")
            )
        })
    }

    /// What an unfiltered search covers: folded servers, then live ones not listed directly.
    fn searchable(&self) -> Vec<Arc<FoldedServer>> {
        let mut out = self.servers.clone();
        if let Some(live) = &self.live {
            out.extend(
                self.discovered
                    .read()
                    .unwrap_or_else(|e| e.into_inner())
                    .values()
                    .filter(|d| !live.direct.contains(&d.server.id))
                    .map(|d| d.server.clone()),
            );
        }
        out
    }

    fn server_summaries(&self) -> Vec<Value> {
        let direct = self.live.as_ref().map(|l| &l.direct);
        let mut by_name: BTreeMap<String, Value> = BTreeMap::new();
        for s in &self.servers {
            by_name.insert(
                s.name.clone(),
                json!({ "name": s.name, "mode": "on_demand" }),
            );
        }
        for (name, d) in self
            .discovered
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
        {
            let mode = if direct.is_some_and(|set| set.contains(&d.server.id)) {
                "direct"
            } else {
                "on_demand"
            };
            by_name
                .entry(name.clone())
                .or_insert_with(|| json!({ "name": name, "mode": mode }));
        }
        by_name.into_values().collect()
    }

    async fn search(&self, args: &Value) -> Result<String, String> {
        let query = args
            .get("query")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|q| !q.is_empty());
        let limit = args
            .get("limit")
            .and_then(Value::as_u64)
            .unwrap_or(DEFAULT_LIMIT)
            .clamp(1, MAX_LIMIT) as usize;
        let offset = args.get("offset").and_then(Value::as_u64).unwrap_or(0) as usize;
        let filter = args
            .get("server")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|n| !n.is_empty());

        // No query and no server: list enabled MCP servers without starting lazy ones.
        let Some(query) = query else {
            return match filter {
                None => {
                    self.discover().await;
                    let out = json!({
                        "servers": self.server_summaries(),
                        "hint": "Pass `server` to list a server's tools, or `query` to search tools by keyword.",
                    });
                    Ok(out.to_string())
                }
                Some(name) => {
                    self.discover_for([name]).await;
                    let server = self.server(name)?;
                    let Some(catalog) = server.ensure().await else {
                        let out = json!({
                            "server": server.name,
                            "total_tools": 0,
                            "tools": [],
                            "unavailable_servers": [server.not_available()],
                        });
                        return Ok(out.to_string());
                    };
                    let total = catalog.tools.len();
                    let tools: Vec<Value> = catalog
                        .tools
                        .values()
                        .skip(offset)
                        .take(limit)
                        .map(|e| {
                            json!({
                                "server": server.name,
                                "tool_name": e.definition.name,
                                "description": e.definition.description,
                                "inputSchema": e.definition.parameters,
                            })
                        })
                        .collect();
                    let has_more = offset.saturating_add(tools.len()) < total;
                    let mut out = json!({
                        "server": server.name,
                        "total_tools": total,
                        "offset": offset,
                        "has_more": has_more,
                        "tools": tools,
                    });
                    if has_more {
                        out["next_offset"] = json!(offset + tools.len());
                    }
                    Ok(out.to_string())
                }
            };
        };

        match filter {
            Some(name) => self.discover_for([name]).await,
            None => self.discover().await,
        }
        let servers: Vec<Arc<FoldedServer>> = match filter {
            Some(name) => vec![self.server(name)?],
            None => self.searchable(),
        };
        let terms = words(query);
        let catalogs = futures_util::future::join_all(servers.iter().map(|s| s.ensure())).await;
        let mut matches: Vec<(u32, &str, &Entry)> = servers
            .iter()
            .zip(&catalogs)
            .filter_map(|(s, c)| c.as_ref().map(|c| (s, c)))
            .flat_map(|(s, c)| c.tools.values().map(|e| (s.name.as_str(), e)))
            .map(|(server, e)| (score(&terms, server, &e.definition), server, e))
            .filter(|m| m.0 > 0)
            .collect();
        // Stable: equal scores keep server and tool name order.
        matches.sort_by_key(|m| std::cmp::Reverse(m.0));
        let total = matches.len();
        let tools: Vec<Value> = matches
            .into_iter()
            .take(limit)
            .map(|(_, server, e)| {
                json!({
                    "server": server,
                    "tool_name": e.definition.name,
                    "description": e.definition.description,
                    "inputSchema": e.definition.parameters,
                })
            })
            .collect();
        let mut out = json!({ "total_matches": total, "tools": tools });
        let down: Vec<String> = servers
            .iter()
            .zip(&catalogs)
            .filter(|(_, c)| c.is_none())
            .map(|(s, _)| s.not_available())
            .collect();
        if !down.is_empty() {
            out["unavailable_servers"] = json!(down);
        }
        if total == 0 {
            out["servers"] = json!(self.known());
            out["hint"] = json!(
                "no match: try broader or different keywords (tool names and descriptions are searched literally), or omit `query` with `server` to browse a server's tools"
            );
        }
        Ok(out.to_string())
    }

    fn target(&self, call: &ToolCall) -> Result<Target, String> {
        let server = self.server(string(&call.arguments, "server")?)?;
        let tool_name = string(&call.arguments, "tool_name")?;
        let Some(loaded) = server.loaded() else {
            return Err(server.not_available());
        };
        let entry = loaded.tools.get(tool_name).ok_or_else(|| {
            format!(
                "MCP server `{}` has no tool `{tool_name}`; find it with {SEARCH_MCP_TOOLS}",
                server.name
            )
        })?;
        let arguments = target_arguments(call.arguments.get("arguments"))?;
        validate(&entry.definition, &arguments).map_err(|e| {
            format!(
                "arguments do not match the inputSchema of `{tool_name}`: {e}. Fix them and call \
                 again."
            )
        })?;
        let mut inner = call.clone();
        inner.name = tool_name.to_string();
        inner.arguments = arguments;
        Ok(Target {
            read_only: entry.tool.is_read_only(),
            executor: loaded.executor.clone(),
            server,
            call: inner,
        })
    }
}

#[async_trait]
impl ToolExecutor for McpProxy {
    fn tools(&self) -> Vec<Arc<dyn Tool>> {
        vec![
            Arc::new(MetaTool {
                definition: call_definition(),
                read_only: false,
            }),
            Arc::new(MetaTool {
                definition: search_definition(),
                read_only: true,
            }),
        ]
    }

    fn resolve(&self, call: &ToolCall) -> Option<Resolution> {
        if call.name != CALL_MCP_TOOL {
            return None;
        }
        Some(match self.target(call) {
            Ok(t) => {
                let mut effective = t.call;
                // The name a directly listed tool would have, which policies know it by.
                effective.name =
                    exposed_name(&Namespace::Prefix(t.server.name.clone()), &effective.name);
                Resolution::Proxy {
                    call: effective,
                    read_only: t.read_only,
                }
            }
            Err(e) => Resolution::Reject(e),
        })
    }

    async fn prepare(&self, calls: &[ToolCall]) {
        // `call_mcp_tool` targets are resolved (for approval) before they run: load them now.
        let names: Vec<&str> = calls
            .iter()
            .filter(|c| c.name == CALL_MCP_TOOL)
            .filter_map(|c| c.arguments.get("server").and_then(Value::as_str))
            .map(str::trim)
            .collect();
        if names.is_empty() {
            return;
        }
        self.discover_for(names.iter().copied()).await;
        let targets: Vec<Arc<FoldedServer>> =
            names.iter().filter_map(|n| self.server(n).ok()).collect();
        futures_util::future::join_all(targets.iter().map(|s| s.ensure())).await;
    }

    async fn execute(&self, call: &ToolCall, ctx: ToolContext) -> Result<ToolOutput, ToolError> {
        match call.name.as_str() {
            SEARCH_MCP_TOOLS => self
                .search(&call.arguments)
                .await
                .map(ToolOutput::ok)
                .map_err(ToolError::InvalidArguments),
            CALL_MCP_TOOL => {
                if let Ok(name) = string(&call.arguments, "server") {
                    self.discover_for([name]).await;
                    if let Ok(server) = self.server(name) {
                        server.ensure().await;
                    }
                }
                let t = self.target(call).map_err(ToolError::InvalidArguments)?;
                // The server may have been disabled or deleted since the session was built.
                match self.config.get_mcp_server(&t.server.id).await {
                    Ok(rec) if rec.is_enabled => {}
                    _ => {
                        return Err(ToolError::Failed(format!(
                            "MCP server `{}` was disabled or removed",
                            t.server.name
                        )));
                    }
                }
                t.executor.execute(&t.call, ctx).await
            }
            other => Err(ToolError::NotFound(other.to_string())),
        }
    }
}

// ----- MCP Resource Meta-Tools ---------------------------------------------------------------

/// One connected MCP server that advertises the `resources` capability.
pub struct ResourceServer {
    pub name: String,
    pub id: String,
    pub handle: McpHandle,
}

impl ResourceServer {
    /// Its client, if it is reachable and serves resources.
    async fn client(&self) -> Result<Arc<McpClient>, String> {
        let ex = self
            .handle
            .get()
            .await
            .map_err(|e| self.handle.unavailable(&e))?;
        let client = ex.client().clone();
        if client.server_info().supports_resources() {
            Ok(client)
        } else {
            Err(format!(
                "MCP server `{}` does not serve resources",
                self.name
            ))
        }
    }
}

pub(super) fn list_resources_definition() -> ToolDefinition {
    ToolDefinition::new(
        LIST_MCP_RESOURCES,
        "List available MCP resources and URI templates across connected MCP servers. Optionally \
         filter by `server` name or substring `query`.",
        json!({
            "type": "object",
            "properties": {
                "server": { "type": "string", "description": "only list resources from this MCP server" },
                "query": { "type": "string", "description": "optional case-insensitive substring filter" }
            }
        }),
    )
}

pub(super) fn read_resource_definition() -> ToolDefinition {
    ToolDefinition::new(
        READ_MCP_RESOURCE,
        "Read an MCP resource by URI from a connected MCP server (read-only). Large outputs are \
         automatically guarded by output limits.",
        json!({
            "type": "object",
            "properties": {
                "server": { "type": "string", "description": "MCP server name" },
                "uri": { "type": "string", "description": "resource URI to read" }
            },
            "required": ["server", "uri"]
        }),
    )
}

/// Exposes read-only `list_mcp_resources` and `read_mcp_resource` tools for a session's
/// resource-capable MCP servers.
pub struct McpResourceProxy {
    servers: Vec<ResourceServer>,
    config: Arc<dyn ConfigStore>,
}

impl McpResourceProxy {
    pub fn new(mut servers: Vec<ResourceServer>, config: Arc<dyn ConfigStore>) -> Self {
        servers.sort_by(|a, b| a.name.cmp(&b.name));
        Self { servers, config }
    }

    fn server(&self, name: &str) -> Result<&ResourceServer, String> {
        self.servers.iter().find(|s| s.name == name).ok_or_else(|| {
            let known: Vec<&str> = self.servers.iter().map(|s| s.name.as_str()).collect();
            format!(
                "unknown resource-capable MCP server `{name}` (available: {})",
                known.join(", ")
            )
        })
    }
}

#[async_trait]
impl ToolExecutor for McpResourceProxy {
    fn tools(&self) -> Vec<Arc<dyn Tool>> {
        vec![
            Arc::new(MetaTool {
                definition: list_resources_definition(),
                read_only: true,
            }),
            Arc::new(MetaTool {
                definition: read_resource_definition(),
                read_only: true,
            }),
        ]
    }

    async fn execute(&self, call: &ToolCall, ctx: ToolContext) -> Result<ToolOutput, ToolError> {
        match call.name.as_str() {
            LIST_MCP_RESOURCES => {
                let filter_server = call
                    .arguments
                    .get("server")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty());
                let needle = call
                    .arguments
                    .get("query")
                    .and_then(Value::as_str)
                    .map(|q| q.trim().to_ascii_lowercase())
                    .unwrap_or_default();
                let targets: Vec<&ResourceServer> = match filter_server {
                    Some(name) => vec![self.server(name).map_err(ToolError::InvalidArguments)?],
                    None => self.servers.iter().collect(),
                };
                let mut resources = Vec::new();
                let mut templates = Vec::new();
                let clients =
                    futures_util::future::join_all(targets.iter().map(|s| s.client())).await;
                for (srv, client) in targets.into_iter().zip(clients) {
                    let Ok(client) = client else {
                        continue;
                    };
                    if let Ok(list) = client.cached_resources().await {
                        for r in list {
                            let ok = needle.is_empty()
                                || r.name.to_ascii_lowercase().contains(&needle)
                                || r.uri.to_ascii_lowercase().contains(&needle)
                                || r.description
                                    .as_deref()
                                    .is_some_and(|d| d.to_ascii_lowercase().contains(&needle));
                            if ok {
                                resources.push(json!({
                                    "server": srv.name,
                                    "uri": r.uri,
                                    "name": r.name,
                                    "description": r.description,
                                    "mimeType": r.mime_type,
                                }));
                            }
                        }
                    }
                    if let Ok(list) = client.list_resource_templates().await {
                        for t in list {
                            let ok = needle.is_empty()
                                || t.name.to_ascii_lowercase().contains(&needle)
                                || t.uri_template.to_ascii_lowercase().contains(&needle)
                                || t.description
                                    .as_deref()
                                    .is_some_and(|d| d.to_ascii_lowercase().contains(&needle));
                            if ok {
                                templates.push(json!({
                                    "server": srv.name,
                                    "uriTemplate": t.uri_template,
                                    "name": t.name,
                                    "description": t.description,
                                    "mimeType": t.mime_type,
                                }));
                            }
                        }
                    }
                }
                Ok(ToolOutput::ok(
                    json!({ "resources": resources, "resourceTemplates": templates }).to_string(),
                ))
            }
            READ_MCP_RESOURCE => {
                let server_name =
                    string(&call.arguments, "server").map_err(ToolError::InvalidArguments)?;
                let uri = string(&call.arguments, "uri").map_err(ToolError::InvalidArguments)?;
                let srv = self
                    .server(server_name)
                    .map_err(ToolError::InvalidArguments)?;
                match self.config.get_mcp_server(&srv.id).await {
                    Ok(rec) if rec.is_enabled => {}
                    _ => {
                        return Err(ToolError::Failed(format!(
                            "MCP server `{}` was disabled or removed",
                            srv.name
                        )));
                    }
                }
                let client = srv.client().await.map_err(ToolError::Failed)?;
                let res = client
                    .read_resource(uri, &ctx.cancel)
                    .await
                    .map_err(|e| ToolError::Failed(format!("read_mcp_resource `{uri}`: {e}")))?;
                let mut text_parts = Vec::new();
                let mut files = Vec::new();
                for item in &res.contents {
                    if let Some(t) = &item.text {
                        text_parts.push(t.clone());
                    } else if let Some(b64) = &item.blob {
                        let mime = item
                            .mime_type
                            .clone()
                            .unwrap_or_else(|| "application/octet-stream".into());
                        if let Ok(bytes) = STANDARD.decode(b64)
                            && !bytes.is_empty()
                        {
                            text_parts.push(format!(
                                "[binary resource: {} ({}, {} bytes)]",
                                item.uri,
                                mime,
                                bytes.len()
                            ));
                            files.push(ToolFile {
                                mime_type: mime,
                                filename: item
                                    .uri
                                    .rsplit('/')
                                    .next()
                                    .filter(|n| !n.is_empty())
                                    .map(str::to_string),
                                bytes,
                            });
                        }
                    }
                }
                Ok(ToolOutput {
                    images: Vec::new(),
                    content: text_parts.join("\n\n"),
                    is_error: false,
                    files,
                })
            }
            other => Err(ToolError::NotFound(other.to_string())),
        }
    }
}

#[cfg(test)]
mod tests;

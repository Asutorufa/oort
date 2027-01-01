# Architecture

[← Developer guide](../DEVELOPMENT.md)

Oort is a Rust workspace plus a React app. The crates below are layered: `oort-llm` knows only
HTTP and the providers' wire formats; `oort-agent` runs the loop over traits (`ModelClient`,
`ToolExecutor`, `SessionStore`…) and knows nothing about HTTP, SQLite or the UI; `oort-server`
assembles everything, owns the HTTP API and runs one loop per active session. The library crates
use `thiserror` for their errors and `tokio` for async work.

```text
web/ (React + Vite) ──HTTP + SSE──► oort-server
                                      depends on every crate below

oort-catalog        (nothing of Oort)
oort-llm            → oort-catalog
oort-agent          → oort-llm
oort-storage        → oort-agent, oort-catalog, oort-llm
oort-mcp            → oort-agent, oort-llm
oort-skills         → oort-agent
oort-tools          → oort-agent, oort-llm, oort-mcp, oort-sandbox
oort-channels       → oort-agent, oort-plugins, oort-storage
oort-reviewer       → oort-agent, oort-llm, oort-storage
oort-approval-rules → oort-storage
oort-widgets        → oort-agent
oort-terminal       → oort-agent, oort-tools
oort-workbench      → oort-lsp, oort-tools
oort-share          → oort-agent, oort-llm
oort-stickers       → oort-agent, oort-llm, oort-plugins, oort-storage
oort-proactive      → oort-channels, oort-storage
oort-project-docs   → oort-agent, oort-llm, oort-storage, oort-tools
oort-acp, oort-codex-app-server, oort-lsp, oort-plugins, oort-sandbox, oort-tray   (stand alone)
```

## Crates

- [`crates/catalog`](../../crates/catalog) (`oort-catalog`): Vendors, models, limits, thinking levels and prices of [models.dev](https://models.dev); see [Model catalog](#model-catalog)
- [`crates/llm`](../../crates/llm) (`oort-llm`): Pure-HTTP LLM API client crate (no third-party LLM SDKs) supporting:
  - **OpenAI Chat Completions & Legacy Completions** (`/v1/chat/completions`, `/v1/completions`, `/v1/models`) & OpenAI-compatible APIs
  - **OpenAI Responses API** (`/v1/responses`, `/v1/models`)
  - **Anthropic Messages API** (`/v1/messages`, `/v1/models`)
  - **Google Gemini API** (Google AI Studio & Vertex AI: `generateContent`, `streamGenerateContent`, `models`)
  - Vendor presets orthogonal to the protocol (`Vendor`, `ProviderOptions`): OpenAI, Anthropic, Gemini, DeepSeek, OpenRouter, Qwen, Ollama, Z.ai, xAI, MiniMax, Kimi, OpenCode Zen / Go, Command Code, Azure, Cloudflare Workers AI
  - `RoutedClient` for providers that mix protocols per model; `list_model_info` over `GET /models`
  - `CloudflareAiGatewayClient` (see [below](#llm-provider-library))
  - SSE streaming with UTF-8 chunk-boundary safety and `StreamCollector` / `collect_stream`
  - Tool / function calling, extended thinking / reasoning tokens & signatures, multimodal image and PDF/document inputs
  - Prompt prefix caching (`PromptCacheConfig`) with strict deterministic serialization
  - Canonical JSON (`oort_llm::canonical`): request bodies, tool call `arguments` and the frozen tool catalog are key-sorted explicitly, so they stay byte-identical even if a dependency enables `serde_json/preserve_order` (check with `cargo test -p oort-llm --features serde_json/preserve_order`; `request_bytes_do_not_depend_on_serde_json_features` pins the bytes)
  - Provider-agnostic `CacheBreakpoint`s (translated to Anthropic `cache_control`, ignored elsewhere)
- [`crates/agent`](../../crates/agent) (`oort-agent`): Provider-, UI- and runtime-agnostic agent loop engine:
  - State machine (`Agent::step` / `Agent::run_loop`) over a serializable, append-only `AgentState`
  - `ModelClient`, `Tool` / `ToolExecutor`, `ContextManager`, `Compactor`, `LoopHook` trait boundaries (`Arc<dyn Trait>`)
  - Read-only tools run concurrently (`JoinSet`), side-effecting tools sequentially
  - `LoopInput::{Steer, Interrupt, Approval, Compact, Shutdown}` inbox and `AgentEvent` outbox over `mpsc`
  - Two-level cancellation (session / turn) with synthetic `ToolResult`s on interrupt
  - Human-in-the-loop approval with pause & resume from persisted state
  - Epoch-based compaction that never rewrites history and never splits tool-call pairs

- [`crates/storage`](../../crates/storage) (`oort-storage`): SQLite (`sqlx`) `SessionStore`:
  - `sessions` / append-only `messages` / `compactions` tables; triggers enforce append-only logs, contiguous seq and an immutable `system_prompt` / `frozen_tools` / `config_json` prefix
  - One transaction per agent step (`PersistenceHook`), WAL + foreign keys; byte-identical prefix after resume
  - Split pools: a single-connection `write_pool` (all writes; multi-statement writes use `BEGIN IMMEDIATE`; other processes wait on `busy_timeout`; statements ≥ 200 ms are logged at WARN via sqlx `log_slow_statements`) and a read-only 4-connection `read_pool`; where WAL is unavailable (some NFS/SMB/FUSE mounts) it falls back to one shared connection in `DELETE` journal mode with `synchronous = FULL`
- [`crates/mcp`](../../crates/mcp) (`oort-mcp`): lightweight MCP client as a `ToolExecutor`:
  - stdio and Streamable HTTP transports (custom headers, pluggable bearer/OAuth `TokenProvider`)
  - MCP OAuth 2.0: RFC 9728/8414 discovery, Dynamic Client Registration, PKCE `S256`, resource indicators, automatic refresh
  - Frozen, name-sorted catalogs with deterministic schemas; `readOnlyHint` → concurrent execution
  - `CompositeToolExecutor` (in `oort-agent`) combines servers and local tools with `{server}__{tool}` namespaces
- [`crates/skills`](../../crates/skills) (`oort-skills`): `SKILL.md` parsing and a `SkillRegistry` over skill directories and the database
- [`crates/plugins`](../../crates/plugins) (`oort-plugins`): `oort-plugin.toml` bundles (#43): manifest, install and link, confined writes, command digests and the hook processes (see [below](plugins.md#plugins-43))
- [`crates/channels`](../../crates/channels) (`oort-channels`): how Oort talks to IM channels: messages and inbound events, the adapter contract with the loopback and plugin-process adapters, the staging folder, message splitting, and the rules and policies a channel is stored with. It knows nothing about running sessions: routing, commands and delivery are in `crates/server/src/channels` (see [Notifications and IM channels](notifications.md))
- [`crates/reviewer`](../../crates/reviewer) (`oort-reviewer`): The model reviewer of tool calls and the local ONNX classifier (feature `local-reviewer`, turned on by the server feature of the same name)
- [`crates/approval-rules`](../../crates/approval-rules) (`oort-approval-rules`): Deterministic approval rules: matching commands, paths and hosts
- [`crates/widgets`](../../crates/widgets) (`oort-widgets`): The `render_widget` contracts: schemas, validation and the prompt section
- [`crates/terminal`](../../crates/terminal) (`oort-terminal`): PTY terminals, local, over SSH and on remote nodes, with scrollback and attach
- [`crates/workbench`](../../crates/workbench) (`oort-workbench`): What the workspace pane does: file edits, search, git and language servers over a session's folders
- [`crates/node-proto`](../../crates/node-proto) (`oort-node-proto`): Protocol between the server and a remote node (#322) and the server's side of it
- [`crates/node`](../../crates/node) (`oort-node`): The program that runs on a remote node and dials the server (see [Remote nodes](remote-nodes.md)); it depends on neither the server nor its database
- [`crates/workspace-fs`](../../crates/workspace-fs) (`oort-workspace-fs`): File operations, glob and grep in pure Rust, used by the workspace tools and by `oort-node`
- [`crates/share`](../../crates/share) (`oort-share`): What can leave Oort and how (#305): sanitizing (credentials, paths), snapshots of conversations and canvases, standalone HTML and Markdown, the versioned `.oort-share.json` schema and the PNG cards that carry it. Pure: the server reads the data, the browser draws the pictures
- [`crates/stickers`](../../crates/stickers) (`oort-stickers`): Sticker catalog, packs (the built-in one included), markers, tagging, Telegram import and the sticker tools
- [`crates/proactive`](../../crates/proactive) (`oort-proactive`): When a bot may write to a chat first (#293): limits, quiet hours and backing off
- [`crates/project-docs`](../../crates/project-docs) (`oort-project-docs`): Project knowledge base: text extraction (PDF included), chunking, ingestion and its tools

These crates have their own error type, which `crates/server/src/api/error.rs` turns into an HTTP answer. HTTP handlers and everything that needs the `SessionManager` or the `Registry` stay in the server. SSH and Git worktrees stay in `oort-tools`: its workspace tools and sandbox use both, so separate crates would depend on each other.
- [`crates/lsp`](../../crates/lsp) (`oort-lsp`): Language Server Protocol client (stdio) behind the workspace editor (#268): one process per server and project root, started on demand and stopped after 10 minutes idle, documents kept in step with the unsaved buffer, cached diagnostics (see [Code navigation](ui.md#code-navigation-and-language-servers-268))
- [`crates/tools`](../../crates/tools) (`oort-tools`): builtin tool groups (self-config, plan/ask, memory, utilities, local workspace)
- [`crates/sandbox`](../../crates/sandbox) (`oort-sandbox`): OS-level isolation for shell commands by command transformation: a `SandboxDriver` rewrites a `CommandSpec` to run inside the platform's sandbox (Settings → Sandbox shows each driver's probe)
- [`crates/tray`](../../crates/tray) (`oort-tray`): the native system tray (`--tray`, Settings → Desktop & tray)
- [`crates/acp`](../../crates/acp) (`oort-acp`): Agent Client Protocol v1 client (JSON-RPC 2.0) for external coding agents:
  - Transports: local process (stdio, process group killed on drop), SSH stdio (`ssh … -- host cmd`), stdio on a remote node, WebSocket and Streamable HTTP (`acp-session-id`, JSON or SSE replies)
  - `initialize` / `session/new` / `session/load` / `session/prompt` / `session/cancel` / `session/set_mode`; `session/update` notifications and `session/request_permission` requests surface as `AcpEvent`s
  - `oort-acp-mock`: a scripted agent used by the tests
- [`crates/codex-app-server`](../../crates/codex-app-server) (`oort-codex-app-server`): wire client for OpenAI Codex's native `codex app-server` protocol (newline-delimited JSON-RPC over stdio, #176): typed requests, notifications and server requests (`protocol/`), overload retry, and `oort-codex-app-server-mock` for the tests
- [`crates/server`](../../crates/server) (`oort-server`) + [`web/`](../../web/): Oort app (axum + SSE backend, React/Vite frontend)

## Model catalog

`oort-catalog` holds the `api.json` of models.dev, always replaced as a whole. What Oort knows beyond it (its own vendor names, endpoints models.dev leaves out, regional endpoints) is a thin overlay in `overlay.rs` and never changes the base.

- **Where it comes from**: a snapshot in the crate (`crates/catalog/data/README.md` says how to renew it), then the copy saved in `--catalog-dir`, then `--catalog-url`, asked once a day with the ETag. A download that does not parse or lacks the main vendors is thrown away and the last one stays. `--catalog-url ""` turns fetching off, logos included.
- **What it is used for**: thinking levels, default prices, the default context window (the model's, at most 200,000), and the providers beyond the built-in ones in the editor. It is advice, not a gate: `GET /models` of the provider stays the first source of model ids, and an unlisted model works.
- **Vendors**: a provider made from the catalog stores its models.dev id and a copy of the base URL, so a later catalog never moves an existing provider.
- **Logos** go through the server and are kept in `--catalog-dir`. Only ids in the catalog are asked for, and the SVG is used as an image or a mask, never put into the page.

## LLM provider library

Things `oort-llm` offers that the app does not expose in its settings:

- **Per-client options** (`with_options` / `with_identity`): Command Code Zero Data Retention (`zdr`, refuses server tools), Azure Entra ID tokens (`AuthStyle::Bearer`), `api_version`, `web_search_preview`, `compact_threshold`, Kimi's legacy `$web_search`, MiniMax `service_tier`.
- **Server tools** beyond the app's toggles: `x_search`, `remote_mcp`, `retrieval`, `tool_search`. Remote MCP on OpenAI / Azure needs `require_approval: "never"`, because approval requests are not answered.
- **Cloudflare AI Gateway**: wrap a client to rewrite its URL and send `cf-aig-*` headers; an empty upstream key means the gateway holds it (BYOK). xAI's slug is `grok`; set `upstream_slug` / `upstream_path` for anything not inferred.

```rust
use oort_llm::{AiGatewayConfig, CloudflareAiGatewayClient, OpenAIClient};

let config = AiGatewayConfig::new("account-id", "gateway-id").with_gateway_token("cf-token");
let client = CloudflareAiGatewayClient::new(OpenAIClient::new("", "gpt-5.1"), config)?;
// after a request: client.last_response_meta() -> cache status, log id, ...
```

## The server crate

`crates/server/src` is split by feature. Each module starts with a `//!` comment saying what it is
for; this table is a map, not a substitute for those comments.

| Module | What it does |
|---|---|
| `lib.rs`, `main.rs`, `routes/` | Assembles the app state and the axum router; the CLI and its subcommands (`serve`, `mcp-relay`) |
| `manager.rs`, `manager/` | Runs one background `run_loop` per active session: creation (`create.rs`), input and `/` commands (`input.rs`), the loop and retries (`run.rs`), forks and branches (`history.rs`), read-only views (`view.rs`), ACP sessions (`acp.rs`), handoff and Plan mode |
| `hub.rs` | Per-session event hub: sequence numbers, replay buffer and the live part of the current turn |
| `registry/` | Turns stored configuration into runtime objects: provider records → `ModelClient`, MCP records and built-in tools → `ToolExecutor` |
| `config.rs`, `config_api.rs`, `api.rs` | Server and per-session configuration; the JSON contract of the API (mirrored by `web/src/types`) |
| `approval*.rs` | The approval policy and its state (rules are in `oort-approval-rules`, reviewers and the local ONNX classifier in `oort-reviewer`) |
| `oauth.rs`, `mcp_relay.rs` | Browser side of MCP OAuth and the stdio relay (the pool, lazy and on-demand servers are in `oort-mcp`) |
| `tools.rs`, `session_tools.rs`, `canvas.rs`, `deliverables.rs`, `attachments.rs`, `mentions.rs` | Built-in and per-session tools, the canvas contract (widgets are in `oort-widgets`), files in and out of the chat |
| `subagent.rs`, `title.rs`, `side_ask.rs`, `commands.rs`, `plan_mode/` | Subagents, titles, side questions, `/` commands, Plan and Act |
| `external_agent/`, `acp/`, `codex_app_server/`, `handoff/` | External agents (protocol-neutral layer and the two protocols) and handoff between agents |
| `project_docs_api.rs` | REST API of the project knowledge base (#109); the rest is in `oort-project-docs` |
| `bots.rs`, `bots/` | Named Bots (#256): tool/app caps, persona prompt, memory scope, `list_bots` / `get_bot` / `save_bot`, animated avatar packs (`bots/avatar/`, #328) |
| `plugins/`, `automation/`, `channels/`, `stickers/`, `mission_control/` | Plugins, schedules and triggers, notifications and IM channels, a session's stickers and their REST API, Mission Control |
| `share/` | Sharing (#305): snapshots and files (`mod.rs`), bots, presets and templates (`bundles.rs`), pictures from other sites (`pictures.rs`), the import preview (`import.rs`), diagrams drawn by a local browser (`render.rs`, #324), `/api/shares` and the public `/s/{token}` pages (`links.rs`) |
| `metering.rs`, `analytics_api.rs` | Usage ledger and budget |
| `listener.rs`, `tls.rs`, `web.rs`, `desktop_api.rs`, `terminal_api.rs` | HTTP/HTTPS listener, certificates, the web UI, the tray and the endpoints of PTY terminals |
| `nodes/` | Remote nodes (#322): their connections, the endpoint they dial and their REST API |
| `projects_api.rs`, `worktree_api.rs`, `workspace_wb.rs`, `workspace_obs.rs`, `fs_api.rs`, `ssh_api.rs`, `sandbox_api.rs` | Projects, worktrees, workspace views, folder browsing, SSH hosts and the sandbox settings |

## From a message to the screen

```text
 POST /api/sessions/:id/input ──► inbox (mpsc) ──► run_loop ──► AgentEvent (mpsc) ──► forwarder ──► Hub ──► SSE
                                                     │ after_step                                (replay buffer,
                                                     ▼                                             live turn)
                                               SQLite (PersistenceHook) ◄── GET /api/sessions/:id (snapshot)
```

1. A session becomes active lazily: when it is created, receives input, or is watched while
   `running`. Its state is loaded from SQLite and a `run_loop` task starts.
2. Input goes into the loop's inbox as `LoopInput` (`Steer`, `Interrupt`, `Approval`, `Compact`,
   `Shutdown`). The loop calls the model, runs tools (read-only ones concurrently) and pauses
   when a tool needs approval.
3. After every step `PersistenceHook` writes the new messages in one transaction. Messages are
   append-only, so a reloaded session sends byte-identical prefixes and the provider's prompt
   cache keeps hitting.
4. Events go through the session's `Hub`, which numbers them and keeps a replay buffer: a browser
   that reconnects asks for what it missed, and one that opens mid-turn gets the live turn.
   While a compaction summary is written, `LlmCompactor` sends its reasoning and text as
   `compaction_delta {kind: thinking|text, delta}` (batched like tool output). The hub keeps the
   last 64 KB of each, with ages and a character count, in `LiveTurn.compaction`; none of it is
   stored. External agents send only `compaction_started` and `compacted`.
5. When the loop ends (idle, error or shutdown) the session leaves the active map.

## Storage

One SQLite database holds sessions and all configuration. Migrations live in
`crates/storage/migrations/` and are append-only: a schema change is a new numbered file, never
an edit of an old one. Triggers keep `messages` and `compactions` append-only and the frozen
prefix of a session (`system_prompt`, `frozen_tools`, `config_json`, builtin groups) immutable,
except for an explicit refresh, which writes all of them in one UPDATE that bumps
`prefix_version` by one (`0057_refreshable_session_prefix`, `SessionStore::update_session_prefix`).

**Notices** (`session_notices`, `0073_session_notices`) are what a chat shows between its messages
and the model never sees, so they are kept apart from `messages` and `compactions`. Each has
the `seq` of the message it follows (`after_seq`, -1 before the first), a `level` (`info` or
`warning`), a `message`, and a `kind` that says what `meta` holds: `notice` for the words of an
external agent, `thinking_adjusted` for a thinking level the provider refused (`{asked, sent}`,
which the web UI puts in its own language). `crates/server/src/notices.rs` stores one first and then
sends it as a `notice` event with the same fields. Forks, edits and regenerated answers copy the
notices of the messages they share; deleting a session deletes its own. The JSON export has them, the
Markdown export does not.

| Migration | Tables it adds |
|---|---|
| `0001_init` | `sessions`, `messages`, `compactions` |
| `0003_workbench` | `providers`, `mcp_servers`, `presets`, `llm_calls` |
| `0004_oauth_skills` | `mcp_oauth_tokens`, `skills` |
| `0005_agents_memory` | `memories` |
| `0052_memory_notebook` | `memories`: category, `scope_type` / `allowed_bot_ids_json`, `enabled`, provenance, `updated_by` (#257); moves `bot:<id>` scopes to `bot_only` |
| `0009_vendors_server_tools_and_blobs` | `tool_output_blobs` |
| `0011_usage_ledger` | `usage_ledger`, `tool_usage_ledger`, `budget_settings`, `model_pricing_overrides`, `analytics_meta` |
| `0012_attachments`, `0015_file_attachments` | `attachments` |
| `0013_recent_workspaces` | `recent_workspaces` |
| `0021_approval_rules` | `approval_rules`, `approval_reviewer_settings` |
| `0022_audio_settings` | `audio_settings` |
| `0024_projects` | `projects`, `project_roots` |
| `0025_sandbox_settings` | `sandbox_settings` |
| `0026_ssh_hosts` | `ssh_hosts` |
| `0027_session_worktrees` | `session_worktrees` |
| `0028_acp_agents` | `acp_agents` |
| `0031_desktop_settings` | `desktop_settings` |
| `0032_stickers` | `sticker_packs`, `stickers`, `sticker_settings` |
| `0034_approval_feedback_and_thresholds` | `approval_feedback` |
| `0038_automation` | `schedules`, `schedule_runs`, `triggers`, `trigger_deliveries`, `trigger_entity_sessions`, `session_automation` |
| `0039_plugins` | `plugins`, `plugin_hook_runs` |
| `0043_notifications` | `notifications`, `notification_channels`, `channel_session_bindings` |
| `0044_channel_sent_messages` | `channel_sent_messages` |
| `0065_channel_chat_settings` | `channel_chat_settings` (#282) |
| `0061_skill_versions` | `skill_versions` (filled by a trigger on `skills`), `skill_settings` (#265) |
| `0051_named_bots` | Bot columns on `presets` (#256) |
| `0073_session_notices` | `session_notices` |
| `0076_shared_snapshots` | `shared_snapshots` (#305); triggers keep the content and token of a link fixed and a revoked one revoked |
| `0083_session_reply_peers` | `session_reply_peers` (#320): who a session may answer outside its project |
| `0084_remote_nodes` | `remote_nodes`, `node_enrollments`; `remote_node_id` on `sessions` and `project_roots` (#322) |
| `0085_bot_avatar_packs` | `presets.avatar_pack_version` (#328); the files are in `<data dir>/bots/<bot id>/avatar/` |
| `0086_oort_avatar_pack` | The built-in bot shows its animated pack (#328), which is in the binary (`crates/server/assets/oort-avatar`) |

The other migrations add columns or indexes (for example `0010_title_source`, `0014_session_search_fts`
for full-text search, `0023_session_branches`, `0036_session_modes_and_handoff`).

## The web app

`web/src` is a React 19 + TypeScript app built with Vite.

| Folder | What it holds |
|---|---|
| `api/` | Typed clients for every `/api` route, one file per area |
| `types/` | Shared types mirroring the server's JSON contract |
| `views/` | Pages: the chat (`ChatView.tsx`) and every settings page; bigger areas have folders (`automation/`, `mission/`, `notifications/`, `settings/`, `usage/`) |
| `components/` | Reusable parts: the chat thread and composer (`components/chat`), notifications, generic UI controls (`components/ui`) |
| `widgets/` | Intelligent UI cards drawn from `render_widget` calls |
| `lib/` | Pure helpers; each has a `*.test.ts` run by `npm test` |
| `hooks/`, `layout/`, `theme/`, `brand/` | React hooks, the app shell, themes and icons |
| `i18n/` | Strings in English, Japanese and Korean, one file per area |
| `styles/`, `index.css` | Stylesheets |

Every user-facing string goes through `i18n/` in all three languages, and every source file stays
under 1,000 lines (split it before it gets there).

# Developing Oort

Architecture, server configuration and API notes. For what Oort is and how to start using it, see the [README](../README.md).

## Requirements

- Rust 1.88 or newer (edition 2024)
- Node.js 20.19+ or 22.12+ (for `web/`)

## Crates

- [`crates/llm`](../crates/llm) (`oort-llm`): Pure-HTTP LLM API client crate (no third-party LLM SDKs) supporting:
  - **OpenAI Chat Completions & Legacy Completions** (`/v1/chat/completions`, `/v1/completions`, `/v1/models`) & OpenAI-compatible APIs
  - **OpenAI Responses API** (`/v1/responses`, `/v1/models`)
  - **Anthropic Messages API** (`/v1/messages`, `/v1/models`)
  - **Google Gemini API** (Google AI Studio & Vertex AI: `generateContent`, `streamGenerateContent`, `models`)
  - Vendor presets orthogonal to the protocol (`Vendor`, `ProviderOptions`): OpenAI, Anthropic, Gemini, DeepSeek, OpenRouter, Qwen, Ollama, Z.ai, xAI, MiniMax, Kimi, OpenCode Zen / Go, Command Code, Azure, Cloudflare Workers AI
  - `RoutedClient` for providers that mix protocols per model; `list_model_info` over `GET /models`
  - `KimiFormulaClient` (Kimi official tools) and `CloudflareAiGatewayClient` (see [below](#llm-provider-library))
  - SSE streaming with UTF-8 chunk-boundary safety and `StreamCollector` / `collect_stream`
  - Tool / function calling, extended thinking / reasoning tokens & signatures, multimodal image and PDF/document inputs
  - Prompt prefix caching (`PromptCacheConfig`) with strict deterministic serialization
  - Canonical JSON (`oort_llm::canonical`): request bodies, tool call `arguments` and the frozen tool catalog are key-sorted explicitly, so they stay byte-identical even if a dependency enables `serde_json/preserve_order` (check with `cargo test -p oort-llm --features serde_json/preserve_order`; `request_bytes_do_not_depend_on_serde_json_features` pins the bytes)
  - Provider-agnostic `CacheBreakpoint`s (translated to Anthropic `cache_control`, ignored elsewhere)
- [`crates/agent`](../crates/agent) (`oort-agent`): Provider-, UI- and runtime-agnostic agent loop engine:
  - State machine (`Agent::step` / `Agent::run_loop`) over a serializable, append-only `AgentState`
  - `ModelClient`, `Tool` / `ToolExecutor`, `ContextManager`, `Compactor`, `LoopHook` trait boundaries (`Arc<dyn Trait>`)
  - Read-only tools run concurrently (`JoinSet`), side-effecting tools sequentially
  - `LoopInput::{Steer, Interrupt, Approval, Compact, Shutdown}` inbox and `AgentEvent` outbox over `mpsc`
  - Two-level cancellation (session / turn) with synthetic `ToolResult`s on interrupt
  - Human-in-the-loop approval with pause & resume from persisted state
  - Epoch-based compaction that never rewrites history and never splits tool-call pairs

- [`crates/storage`](../crates/storage) (`oort-storage`): SQLite (`sqlx`) `SessionStore`:
  - `sessions` / append-only `messages` / `compactions` tables; triggers enforce append-only logs, contiguous seq and an immutable `system_prompt` / `frozen_tools` / `config_json` prefix
  - One transaction per agent step (`PersistenceHook`), WAL + foreign keys; byte-identical prefix after resume
  - Split pools: a single-connection `write_pool` (all writes; multi-statement writes use `BEGIN IMMEDIATE`; other processes wait on `busy_timeout`; statements ≥ 200 ms are logged at WARN via sqlx `log_slow_statements`) and a read-only 4-connection `read_pool`; where WAL is unavailable (some NFS/SMB/FUSE mounts) it falls back to one shared connection in `DELETE` journal mode with `synchronous = FULL`
- [`crates/mcp`](../crates/mcp) (`oort-mcp`): lightweight MCP client as a `ToolExecutor`:
  - stdio and Streamable HTTP transports (custom headers, pluggable bearer/OAuth `TokenProvider`)
  - MCP OAuth 2.0: RFC 9728/8414 discovery, Dynamic Client Registration, PKCE `S256`, resource indicators, automatic refresh
  - Frozen, name-sorted catalogs with deterministic schemas; `readOnlyHint` → concurrent execution
  - `CompositeToolExecutor` (in `oort-agent`) combines servers and local tools with `{server}__{tool}` namespaces
- [`crates/skills`](../crates/skills) (`oort-skills`): `SKILL.md` parsing and a `SkillRegistry` over skill directories and the database
- [`crates/plugins`](../crates/plugins) (`oort-plugins`): `oort-plugin.toml` bundles (#43): manifest, install and link, confined writes, command digests and the hook processes (see [below](#plugins-43))
- [`crates/tools`](../crates/tools) (`oort-tools`): builtin tool groups (self-config, plan/ask, memory, utilities, local workspace)
- [`crates/acp`](../crates/acp) (`oort-acp`): Agent Client Protocol v1 client (JSON-RPC 2.0) for external coding agents:
  - Transports: local process (stdio, process group killed on drop), SSH stdio (`ssh … -- host cmd`), WebSocket and Streamable HTTP (`acp-session-id`, JSON or SSE replies)
  - `initialize` / `session/new` / `session/load` / `session/prompt` / `session/cancel` / `session/set_mode`; `session/update` notifications and `session/request_permission` requests surface as `AcpEvent`s
  - `oort-acp-mock`: a scripted agent used by the tests
- [`crates/codex-app-server`](../crates/codex-app-server) (`oort-codex-app-server`): wire client for OpenAI Codex's native `codex app-server` protocol (newline-delimited JSON-RPC over stdio, #176): typed requests, notifications and server requests (`protocol/`), overload retry, and `oort-codex-app-server-mock` for the tests
- [`crates/server`](../crates/server) (`oort-server`) + [`web/`](../web/): Oort app (axum + SSE backend, React/Vite frontend)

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

- **Kimi official tools**: `KimiFormulaClient::fetch_formula_tools("moonshot/web-search:latest")` returns declarations for `ChatRequest::tools`; run each call with `execute_formula_fiber` and send its `output` back as the tool result.

## Oort app

`web/` (React + Vite) is a consumer-style app:

- **Chat**: a centered thread with Markdown (highlighted, copyable code), Intelligent UI cards (charts, tables, forms, approval diffs, action chips), and one quiet activity line per turn (e.g. "thought and ran 2 tools (0.22s)") that expands into thinking and tool details. The floating composer completes `/` skills and commands, switches the approval policy, and while the agent works offers *queue* (Steer) and *interrupt and send* (Interrupt). The **Inspector** drawer holds the internals: prefix-cache hit rate and breakdown, TTFT and total time per call, manual compaction, raw vs active history, and the event log. Its context bar splits the latest call's prompt tokens by category (messages, tool calls and results, system prompt, skills and memories, built-in and MCP tools) and expands into per-server, per-skill and largest-tool-result rows; the split is a local estimate scaled to the provider's count (`context_breakdown` in the session detail), and shows as an estimate before the first call and right after compaction. The event stream resumes after reloads and dropped connections.
- **Sidebar** (collapsible): new chat, conversation search and list (running / waiting-for-approval indicators, rename, export JSON, delete), and one button into settings.
- **Settings** (`⌘,` / `Ctrl+,`, `Esc` to close): a full-screen workspace over the chat, which stays mounted. General & appearance (language, light / dark / system, accent theme), then the pages below.
- **Tools & MCP**: servers, connection test and tool discovery, the Tool Playground, and OAuth 2.0 (authorize in a popup, scopes and expiry, reconnect / disconnect).
- **Skills**: `SKILL.md` files and app-made skills, search, preview and editor, rescan.
- **Models** (providers) and **Presets** (provider, model, prompt, MCP servers, skills, approval policy).

### Development (two terminals)

```bash
cargo run -p oort-server
```

```bash
cd web && npm install && npm run dev
```

Open the URL Vite prints (default http://localhost:5173). Vite proxies `/api` to `http://127.0.0.1:3000` (override with `OORT_BACKEND`).

LLM providers, MCP servers and presets are managed in the workbench (stored in the same SQLite database). A `Mock (offline)` provider is built in and needs no key (keywords: `time`, `list`, `read <path>`, `note <text>`, `think`, `slow`, or any tool name).

API keys, header values, stdio `env` values and bearer tokens may be written as `env:NAME`: they are resolved from the server's environment when used, so the secret never has to be stored. Literal secrets are stored as given and always returned masked (`AIza…9x2Q`); sending back an empty or masked value keeps the stored one.

### Single process (built frontend)

```bash
cd web && npm run build && cd .. && cargo run -p oort-server -- --web-dist web/dist
```

### Single binary (embedded frontend)

`make build-release` builds `web/dist` and compiles it into `target/release/oort-server` (Cargo feature `embed-web`). The UI is chosen at startup: `--web-dist` if given, else the embedded copy, else none (API only).

The feature is off by default, so `cargo test` and backend work need no frontend build. Its handler tests run with `cargo test -p oort-server --features embed-web` after `web/dist` exists. Debug builds with the feature read `web/dist` from disk; only release builds embed it.

### Server configuration (command-line flags)

All server options are command-line flags (`oort-server --help`; `oort-server serve [FLAGS]` is the same). Environment variables are only read for OS conventions (`HOME`, `RUST_LOG`, …) and `env:NAME` secret references.

| Flag | Default | Meaning |
|---|---|---|
| `--addr <SOCKET_ADDR>` | `127.0.0.1:3000` | Listen address |
| `--db <URL>` | `sqlite://oort.db` | Database (sessions and configuration) |
| `--mcp-config <PATH>` | — | Optional `{"mcpServers": {"name": {"command": "...", "args": []} \| {"url": "...", "headers": {}, "bearerToken": "..."}}}` file, imported into the MCP server list at startup (existing names are left alone) |
| `--mcp-fold-threshold <TOOLS>` | `10` | MCP servers with more tools than this are reached [on demand](#on-demand-mcp-tools) in new sessions |
| `--workspace <PATH>` | `.` | Root directory for the built-in `list_dir` / `read_file` / `write_note` tools |
| `--web-dist <PATH>` | — | Serve the built frontend from this directory (overrides the embedded one) |
| `--public-url <URL>` | — | Fixed base URL browsers use to reach the server; the MCP OAuth redirect URI is `{public-url}/api/mcp/oauth/callback`. Unset, it follows each request (see [below](#http-and-https-on-one-port)) |
| `--tls-mode <MODE>` | `auto` | `auto`: HTTP and HTTPS on the same port. `required`: HTTPS, with plain HTTP redirected (308). `off`: HTTP only |
| `--tls-cert <PATH>` / `--tls-key <PATH>` | — | PEM certificate chain and private key (Let's Encrypt, mkcert, `tailscale cert`, …); give both or neither |
| `--tls-hosts <HOST>` | — | Extra names / IP addresses for the generated certificate (repeatable or comma-separated) |
| `--skills-dir <PATH>` | `~/.oort/skills`, `{workspace}/skills` | Directory scanned for `<skill>/SKILL.md` (repeatable; replaces the defaults) |
| `--worktree-dir <PATH>` | `~/.oort/worktrees` | Base directory for Git worktree sessions |
| `--plugin-dir <PATH>` | `~/.oort/plugins` | Directory of installed [plugins](#plugins-43) |
| `--tray [auto\|on\|off]` / `--no-tray` | saved setting (`on` inside `Oort.app`) | Native system tray for this launch; bare `--tray` means `on` |
| `--web-fetch-allow-private` | off | Lets `web_fetch` reach loopback / private addresses |
| `--deliverable-max-bytes <BYTES>` | `52428800` | Largest file [delivered into a chat](#file-delivery) |
| `--present-allow-sensitive` | off | Lets `present_file` deliver files that look like secrets |
| `--tool-output-max-bytes`, `--tool-output-turn-bytes`, `--tool-output-cache-bytes` | see [below](#tool-output-limits) | Tool output budgets |

Try MCP with the bundled mock server: `cargo build -p oort-mcp`, then add a `stdio` server with command `target/debug/oort-mcp-mock` and press *Test & Discover*.

Sessions created before the workbench keep working with `*_API_KEY` / `*_BASE_URL` environment variables.

### HTTP and HTTPS on one port

The listener peeks at the first bytes of each connection: a TLS handshake (`0x16 0x03`) is served over TLS (ALPN `h2` or `http/1.1`), anything else as plain HTTP (HTTP/1.1, or HTTP/2 with prior knowledge). So `http://127.0.0.1:3000` and `https://127.0.0.1:3000` both work. A client has 10 s to send its first bytes and finish the handshake. Handlers see `ConnectionScheme { is_tls }` in the request extensions. `GET /api/health` answers `{"status":"ok"}`. `SIGINT` / `SIGTERM` shut down gracefully; a second one forces the exit.

Without `--tls-cert`, a self-signed ECDSA P-256 certificate for `localhost`, `127.0.0.1`, `::1` and `--tls-hosts` is generated in `~/.oort/tls/` (`cert.pem`, `key.pem` with mode `0600`). Browsers warn until you accept or trust it. It is kept across restarts, and issued again with the same key when `--tls-hosts` changes or less than 30 days remain of its 825. If `cert.info` is deleted from that folder, the certificate and key there are used as they are. In `auto` mode a certificate that cannot be generated only disables HTTPS (with a warning).

Unless `--public-url` is given, the MCP OAuth redirect URI is built from the request that starts the authorization: the scheme from `X-Forwarded-Proto` (reverse proxy), else from the connection; the host from the `Host` header. A dynamically registered client is registered again when that URI changes; a manually configured `client_id` needs every URI you use registered with its authorization server.

### Session titles

A new chat is named automatically, without touching the conversation's requests (so the prefix cache is unaffected):

1. A `deepseek` provider is asked for a native title (`"title": {"enabled": true}`) with the first request only.
2. Otherwise (or when DeepSeek returns none), one small background request after the first turn: its own system prompt, no tools, thinking off, 64 output tokens, 15 s.
3. If that fails, the start of the first message.

A title the user types (or passes to `POST /api/sessions`) is never replaced (`title_source = 'manual'`), and subagent sessions are not named. The sidebar menu can regenerate a title. The offline mock provider goes straight to step 3.

### Frozen tools and configuration changes

A session's system prompt and tool catalog are frozen (sorted) when it is created, and never derived again, so the provider prefix cache stays valid. Editing, renaming or deleting an MCP server only affects new sessions: an existing session always sends its frozen catalog, served by whatever connection is live; a tool that no longer exists answers with an error result. Deleting a provider makes its sessions read-only (they cannot run again).

### MCP OAuth 2.0

Set a Streamable HTTP server's auth to `oauth` (optionally with `client_id`, `client_secret` and `scopes`) and press the OAuth connect button. The server follows the MCP Authorization spec: the `401`'s `WWW-Authenticate` points to the protected-resource metadata (RFC 9728), which names the authorization server (RFC 8414); the client is registered dynamically (RFC 7591) or the configured one is used; the code flow uses PKCE `S256` and the `resource` indicator (RFC 8707). Tokens live in `mcp_oauth_tokens`, are never returned by the API, and are refreshed shortly before expiry and after a `401`; if refreshing fails the server shows `auth_required`.

### Skills

A skill is a `SKILL.md` with YAML frontmatter (`name`, `description`, optional `allowed_tools`, `tags`) and Markdown instructions, read from the skill directories or created in the UI (stored in SQLite; a database skill shadows a file skill with the same name). A session freezes only the sorted `name: description` index of its skills into the system prompt; the model fetches a body with the read-only `load_skill` tool, and the user can type `/<skill> …` to append it to their message. Bodies therefore never enter the cached prefix, and editing a skill never rewrites a session. `load_skill` resolves names against the live registry (not the creation-time set), so a skill saved or edited mid-session is loadable at once; `search_skills {query?, limit?}` lists the current library by name, description and tags.

### Intelligent UI widgets

New sessions get a read-only `render_widget` tool. Its arguments *are* the widget, so widgets are stored in the append-only history like any tool call. Interactions come back as ordinary user messages (`[widget_response id=<call id> …]` + JSON); `approval_diff` always waits for the approval buttons, whatever the approval policy.

| `widget_type` | Notes |
|---|---|
| `metrics_chart`, `data_table`, `interactive_form`, `action_chips`, `approval_diff` | A form with `kpis` / `series` is a calculator: it stays editable and sending its values is optional |
| `columns`, `tabs`, `accordion` | `panels` of Markdown and nested blocks |
| `interactive_diagram` | Node-edge graph laid out in the browser; "Ask about this part" sends a response |
| `quiz`, `stepper` | Quiz answers are checked locally and sent once, when finished |

- **Reactive values.** `controls`, `computed`, `presets`, `expr` and `{{ expr }}` are evaluated in the browser by `web/src/widgets/expr.ts`, a small parser (never `eval`).
- **Streaming.** The agent relays the argument text of tools named in `AgentBuilder::stream_tool_arguments` as `tool_args_delta` events; the hub keeps them in `LiveTurn.tool_drafts` for reconnects. The web UI reads the unfinished JSON with `partialJson.ts` and keeps the same card when the call is committed. History and the provider prefix are unaffected.
- **Visual preference.** `visuals` (`auto` / `minimal` / `off`) on a preset or a new session. `auto` and `minimal` add a short fixed section to the system prompt when the catalog has `render_widget`; `off` removes the tool, also under `core_ux`. Both are frozen at creation, so existing sessions do not change.
- The schema, validation and prompt section are in `crates/server/src/widgets.rs`. The offline mock renders samples for `widget:<widget_type>`.

### Builtin tools

Sessions (and presets) choose builtin tool groups at creation; their tools are frozen with the session's catalog like MCP tools. Domain tools stay in MCP.

| Group | Tools | Notes |
|---|---|---|
| `self_config` | `save_skill`, `configure_mcp_server` | always ask, even under *auto all*; the result is usable in the same session through [live discovery](#live-discovery-of-skills-and-mcp-servers) |
| `core_ux` | `update_plan`, `ask_user`, `propose_plan` (+ `render_widget`) | `propose_plan` waits for a [plan review](#plan-and-act-mode-201). `ask_user` pauses like an approval and its answer becomes the result (survives restarts) |
| `memory` | `memory_save`, `memory_search` | SQLite FTS5 with trigram tokens (works for Japanese/Chinese); searched on demand, never injected into prompts |
| `utilities` | `current_time`, `web_fetch` | `web_fetch` converts HTML to Markdown, follows redirects and refuses private addresses |
| `subagent` | `spawn_subagent` | see below |
| `workspace` | `read_file`, `search_in_file`, `glob`, `grep_files`, `write_file`, `edit_file`, `run_command` | only with a `workspace_root`; paths cannot escape it (`..`, symlinks); writes and edits show a diff; `edit_file` replaces a unique `old_text` (or all with `replace_all`); `glob` and `grep_files` are read-only, honor `.gitignore`, and skip `.git`, symlinks and (`grep_files`) binary files; `run_command` always asks, has a timeout and is killed with its process group on interrupt |

### On-demand MCP tools

A new session folds every attached MCP server that has more than `--mcp-fold-threshold` tools (default 10): its schemas are left out of the request, and the model reaches them through two meta tools.

- `search_mcp_tools {query, server?, limit?}`: a local keyword search over tool names, descriptions and server names. It returns up to 10 matches (default 5), each with its full `inputSchema`.
- `call_mcp_tool {server, tool_name, arguments}`: validates `arguments` (omitted, `null` or blank means `{}`) against that schema and runs the tool. Unknown, unattached or disabled targets and mismatching arguments are answered with an error without asking for approval. Everything else (approval policy, read-only scheduling, usage ledger) applies to the target as `{server}__{tool_name}`; output limits and interrupts work as for any tool.

The system prompt ends with a list of the folded servers and how to use them. Which servers are folded is fixed at creation, so the request's tools and system prompt do not change during a session, and sessions created before this feature keep listing everything. Subagents can only run read-only targets.

Small attached servers (at most `--mcp-fold-threshold` tools) are still listed directly as `{server}__{tool}`: the model calls them without a search round trip, and stored sessions' frozen catalogs keep naming them that way, so this path stays.

### Live discovery of skills and MCP servers

Every new session that has tools (builtin tools, a tool group, skills or MCP servers) gets the fixed tools `search_skills`, `load_skill`, `search_mcp_tools` and `call_mcp_tool` in its frozen catalog. They read the live state when called, so skills and MCP servers added or changed after the session started (in Settings or with `save_skill` / `configure_mcp_server`) are usable in that session without a new one. Their definitions never change, so `system_prompt` and `frozen_tools` stay byte-identical (`sessions_prefix_immutable`) and the prompt cache is unaffected: everything new arrives as tool results at the tail of the history.

- `search_mcp_tools` covers the session's folded servers and every MCP server enabled now (except those the session lists directly, which it calls by name). Live servers are re-read from the configuration on each use; a changed record connects afresh through the shared pool, with its per-server lock, timeouts and failure backoff.
- `call_mcp_tool` resolves its target before approval exactly as for folded servers: policies, `ALWAYS_ASK`, approval cards, scheduling and the usage ledger see `{server}__{tool_name}`. A server deleted or disabled since is answered with an error naming the enabled ones; the history stays intact.
- Presets stay new-session-only: they define the initial prompt and catalog.

### Stickers (#45)

A sticker is a whole-line marker `[sticker:<pack>/<id>]` in ordinary message text (not inside code blocks): no new content part and no provider changes. The UI draws the line as the sticker (PNG/WebP/GIF as an image, WebM as a muted looping video, TGS with a lazily loaded `lottie_light`); an unknown one shows as a quiet pill. Titles, the sidebar and search results show `[label]` instead.

- **Packs.** The built-in `oort-basic` pack (20 animated TGS stickers drawn by `crates/server/stickers/gen_oort_basic.py`; edit the script, not the files) is compiled into the binary; only its rows live in SQLite. Imported packs live in `sticker_packs` / `stickers` with their files under `<data dir>/stickers/<pack>/`. Settings → Sticker packs imports a `.zip` or loose files (with or without `pack.toml`; ids come from file names), or a Telegram set (`t.me/addstickers/<name>`, Bot API `getStickerSet` + `getFile`, token saved in `sticker_settings`, `env:NAME` allowed), and exports `pack.toml` + media as a `.zip`.
- **Validation.** PNG, WebP, GIF, WebM and TGS only (never SVG): the extension must match the magic bytes; TGS must inflate to at most 4 MiB of Lottie JSON without external assets; WebM must have a `webm` EBML DocType and last at most 10 s. Uploads are limited to 64 MiB (160 MiB unpacked, 2 MiB per sticker, 1000 stickers) and zip entries that leave the archive are refused.
- **Tagging.** The browser extracts one frame per sticker (video + canvas for WebM, lottie's SVG for TGS), draws 16 of them into a numbered 4×4 sheet (1024×1024 JPEG) and `POST /api/stickers/packs/:pack/tag` asks the chosen vision model for emoji, label, words, mood tags and a "when" hint per cell (`usage_ledger` purpose `sticker_tagging`). Telegram's emoji are kept.
- **Sending.** A click in the picker adds the sticker to the message being written (up to 3, shown above the input); on sending, each becomes a marker line after the text. Shift + click sends it alone at once (as a steer while a turn runs) without touching the draft. Before a request leaves, `StickerModel` expands the user's markers for the model only (`[sticker:p/id (😒 Side-eye「…」)]`); stored history keeps the marker.
- **AI stickers** are off by default: a pack's "Allow AI" switch, or a preset's / request's `sticker_packs`, chooses the packs. A new session freezes an L1 palette of up to 30 of their stickers into its system prompt (balanced across moods, starred and recent first, shuffled with the session id as seed, so the prompt cache stays stable). Larger libraries, and every `self_config` session, also get the read-only `search_stickers` tool (FTS5 trigram over emoji, label, text, mood, hint and pack name; short terms fall back to `LIKE`), which follows the current pack switches.
- **In chat.** With the `self_config` group the assistant can `list_sticker_packs` / `read_sticker_pack`, and with `save_sticker_pack` / `save_sticker` (both in `ALWAYS_ASK`, with an approval card showing the change) add stickers from workspace files or a Telegram link, edit metadata, switch packs and delete stickers or packs. Files pass the same checks as uploads and are read from the primary local workspace only. The running session's frozen palette is never rewritten; the catalog and FTS index change at once, so `search_stickers` and markers work in the same session.

### Tool output limits

No tool result (builtin, MCP or otherwise) enters the history above a byte budget. The engine (`oort_agent::output`) applies it after the tool and its hooks:

| Limit | Default | Flag |
|---|---|---|
| One result | 32 KiB, and at most 25% of the free context window | `--tool-output-max-bytes` |
| All results of one assistant message (large ones share it equally) | 64 KiB | `--tool-output-turn-bytes` |
| Full output kept for later reading | 8 MiB | `--tool-output-cache-bytes` |

An oversized result is stored with the session (deleted with it). The model gets the head (~60%) and tail (~40%) of text, or a structural outline of JSON, and reads the rest with `read_tool_output`: `json_path` (RFC 9535) with `fields` and `max_items`, `schema_path`, `grep`, or `offset` / `limit`. Every catalog with a tool other than `render_widget` includes it; sessions created before it have it only if their frozen catalog already did. A fork also reads the outputs cached by the sessions it was forked from; they are deleted with the session that cached them. `web_fetch` and `run_command` return their text whole and are shortened like any other tool; they only stop holding more than 8 MiB in memory (`run_command` keeps the head and tail). The tool card offers the full output, and Inspector → Logs shows a `tool_output_truncated` event.

### File delivery

A session with the `workspace` tool group has `present_file {path, caption?, display?}` (`auto`, `inline` or `card`). It copies a file of the workspace into the content-addressed attachment store (`attachments.direction = 'assistant'`) and returns its id, name, MIME type and size; the history holds only that. The copy is a snapshot, so later edits or deletion do not change the card. Sessions created before the tool existed keep their frozen catalog, and subagents cannot deliver.

The path must resolve (symlinks included) to a regular file inside the workspace. Environment files, private keys, credential stores and `oort.db*` are refused. The MIME type comes from the magic bytes, then the name; DOCX, XLSX and PPTX are told apart from ZIP archives by their entries.

Images, audio and resource blobs returned by MCP tools are stored the same way. The result text keeps its placeholder and gains one `<oort_attachment>{…}</oort_attachment>` line per file (at most 10).

`GET /api/attachments/:id` always sends `nosniff`, a CSP and `Content-Disposition: attachment`; `?inline=1` shows PNG, JPEG, GIF, WebP, audio, video and PDF in place (never SVG or HTML). Byte ranges are supported. Deleting a session keeps the files a fork still refers to.

The web client picks a preview from `web/src/components/attachments/registry.ts`; anything it does not list gets a download card.

Text and code (including SVG and HTML, shown as source) open in a viewer that fetches the file and renders it as text. Over 512 KiB it is only downloaded; over 100 KiB, or with a line over 5,000 characters, it is not highlighted.

CSV, TSV, Markdown, Mermaid, HTML and SVG deliverables up to 2 MiB also have *Open in Canvas* (#41), which shows them rendered in the Canvas pane.

XLSX and DOCX open in a side pane beside the chat, in the slot the Canvas, Inspector and Changes panes share (L3). Its code and parsers are separate chunks, downloaded the first time a document is previewed; files over 25 MiB are only downloaded.

- A workbook is read in the browser (`web/src/components/attachments/office/xlsx.ts`, with `fflate` for the ZIP): sheet tabs (hidden sheets in italics, chart sheets left out), shared and inline strings, numbers, booleans, and dates, times and percentages by their number format, in the 1900 or 1904 date system. Formulas show their cached values; styles, merged cells and charts are not shown. The first 1,000 rows and 52 columns are shown, and the parts read may unpack to at most 128 MiB. A first row of text is taken as column titles; clicking a title sorts by that column (ascending, descending, off).
- A document is converted to HTML by `mammoth` (its browser build, loaded only for DOCX) with external files disabled. Only `http(s)`, `mailto` and in-document links and embedded raster images are kept. It is shown in an iframe whose `sandbox` allows nothing but opening links in a new tab, under the CSP `default-src 'none'; img-src data:; style-src 'unsafe-inline'`.
- PPTX stays a download card.

### Thinking level and provider defaults

Providers carry generation defaults: `defaults: {reasoning_effort, temperature, max_output_tokens, context_window, timeout_secs}`. `reasoning_effort` is provider-neutral (`default`, `off`, `low`, `medium`, `high`) and is resolved session → preset → provider. Each adapter maps it to its own parameter: OpenAI `reasoning_effort` (sampling parameters are dropped with it), Anthropic `thinking` with a 4k / 10k / 24k token budget (temperature and top_k dropped, `max_tokens` kept above the budget), Gemini `thinkingBudget` on 2.x models and `thinkingLevel` on later ones (Pro models cannot turn thinking off). It is a request parameter outside the cached prefix, so a chat can change it mid-conversation. `context_window` sets the compaction threshold of new sessions; `timeout_secs` is a per-read timeout.

### Web UI languages

The web UI is available in English, Japanese and Korean (`web/src/i18n`). The first visit follows the browser language; the choice is stored in `localStorage` (`oort.locale`) and sets `<html lang>`. The dictionaries are type-checked against each other, so a missing or extra key fails `tsc`. The UI language never changes prompts or history.

### Loop errors and automatic retry

When the loop stops with an error (an HTTP 429 quota error, a 5xx, a dropped connection, …) the session detail carries `last_error` (`message`, `at`, `retry_at`, `attempt`, `max_attempts`) and the session list marks it `failed`. The web UI shows the error in the conversation with a plain explanation, the provider's suggested wait and a retry button. A failed session is not resumed by reconnecting; it waits for `POST /api/sessions/:id/retry` or new input.

Each provider has an `auto_retry` setting (`{ "enabled": false, "max_attempts": 3 }` by default). When it is enabled, transient errors (408, 429, 5xx, network) are retried after the provider's hint (`Please retry in 13s`) plus a second, or after an exponential backoff (5s, 10s, … at most 2 minutes), up to `max_attempts` times. Authentication and other client errors are never retried. The offline mock model fails on purpose for a user message line `!error <status> [once] <message>`.

### Subagents

`spawn_subagent` runs an isolated child session (stored with `parent_session_id`, hidden from the session list, listed by `GET /api/sessions/:id/children`) and returns only its final report. Children are read-only: they get read-only tools, writes are refused with a message asking them to report proposed changes, they cannot ask the user, and they cannot spawn beyond `max_depth` (default 1). Several subagents in one turn run in parallel; interrupting or stopping the parent cancels them. A turn budget makes them summarize instead of failing, and a timeout returns partial findings. Profiles: `explorer`, `researcher`, `reviewer`, or `preset:<name>`. `context_mode: "fork"` copies the parent's history prefix and tool catalog byte for byte so the provider can reuse the parent's cached prefix. Child events are relayed to the parent's stream as `subagent` events.

### External ACP agents (#118)

Settings → External agents configures external coding agents (Claude Code through `claude-agent-acp`, Codex through `codex-acp`, Google Antigravity `agy acp`, or any ACP v1 agent) over local stdio, SSH (a saved host, #100), Streamable HTTP or WebSocket. Agents live in SQLite (`acp_agents`); `env` values and `headers` support `${NAME}` / `env:NAME` from oort-server's environment, and literal secrets are masked on read (sending a masked value back keeps the stored one). `Test` runs `initialize` and a throwaway `session/new` and stores what the agent reported (capabilities, modes).

**Codex app-server agents.** An agent whose `options.protocol` is `codex_app_server` (default `acp`) speaks `codex app-server` instead of ACP (#176). `crates/server/src/codex_app_server/` plugs it into the same `external_agent` layer: `driver.rs` (`CodexAppServerSession`: `turn/start`, `turn/steer`, `turn/interrupt`, `thread/fork`, native goals through `thread/goal/*`), `bridge.rs` (notifications and approval / elicitation requests → `ExternalEvent`; turn usage is the thread total minus the total at turn start; `warning` is logged; `account/rateLimits/updated` is merged into the `account/rateLimits/read` snapshot and sent as `ExternalUpdate::RateLimits`, which the session keeps in memory and shows as `SessionDetail.acp.rate_limits`, the composer's quota pill; status, hook and MCP-startup notifications are ignored), `config.rs` (model, reasoning effort, collaboration mode, approval and sandbox pickers, Oort modes), `commands.rs` (slash commands, which `codex app-server` does not list itself: `/review [base <branch> | commit <sha> | instructions]` → `review/start`, `/compact` → `thread/compact/start`, `/plan [prompt]` → the Plan `collaborationMode` for this and later turns, `/goal [objective | pause | resume | clear]` → `thread/goal/*`, and each skill from `skills/list` → a `skill` input item), `runtime.rs` (`CodexAppServerConnector`: forwarded MCP servers and the internal bridge as `-c mcp_servers.*` overrides, `thread/resume` or `thread/start`, `skills/list`) and `discovery.rs` (probe, `thread/list`, import, fork, logout). Sign-in happens with `codex login` on the agent's host.

**Codex subagents (#181).** Codex streams a spawned subagent's thread over the same connection. `bridge_children.rs` registers each child thread (from `thread/started` naming a known parent — nested subagents included — a `subAgentActivity` item, or a v1 `collabAgentToolCall`), keeps every `subAgentActivity` of one `agentThreadId` on the first activity item's card (`codex_subagent:activity`; done with the child's last answer), and turns the child's notifications into `ExternalUpdate::Subagent` events (output of a thread named later is kept and replayed). The task and follow-ups come from the v1 `prompt`, a child `userMessage`, or the child's rollout file (`thread.path`, `.jsonl` / `.jsonl.zst`, looked up with `thread/read` when missing; parsed by `oort_codex_app_server::rollout`), one delivery per `started` / `interacted`, with a placeholder when encrypted or unreadable. A child's approval or input request is shown in the parent, titled `[<agent path>] …`. In the runner, `runner/shadows.rs` mirrors each subagent into a child session (`parent_tool_call_id` = the card's call, `AutoAll`, read-only: input is refused with 409), stores its turns like the agent's own, and relays its events as `AgentEvent::Subagent` with the profile `codex:<agent path>`, so the card is a live `SubagentCard` and **Trace** opens the child in the inspector. Each interaction with a subagent (`started` / `interacted` … `completed`) has its own card. A later card, in the same turn or another, takes the live stream over and names the child session in `arguments.subSessionId`, because the child's lineage names only its first card. The task text is read only from input blocks in the rollout (`input_text`, `user_message`) whose line starts with the header. A rollout file whose size and mtime have not changed is not read again.

**Codex thread titles (#181).** After a turn of a session whose title is still the default, the runner asks the driver for a title in the background (`ExternalSession::generate_title`, once per session). For Codex (`codex_app_server/title.rs`), this applies to a new thread or a resumed one without a name. It runs one read-only turn on an ephemeral thread (`thread/start` with `ephemeral: true`). The turn uses the account's own sign-in, a `mini` / `nano` / `spark` model when the account lists one, the opening message capped at 4,000 characters, and an `outputSchema` of `{"title": string}`. The bridge passes that thread's answer to the job and shows nothing else from it. The title is stored only when the user did not choose one (`set_agent_title`), and the main thread is then named with `thread/name/set`. The fallback title from the first message stays in place until then, and it remains if generation fails.

**ACP sessions.** A chat created with `acp_agent_id` (`sessions.backend = 'acp'`) is driven by `external_agent::runner::Runner` instead of Oort's loop, behind the same `LoopInput` / `AgentEvent` contract and the same append-only history. The runner, the connection pool (`external_agent::runtime::ExternalRuntime`), workspace `fs/*` handling, prompt building and usage booking live in `crates/server/src/external_agent/` and know no wire protocol: they consume the `ExternalSession` trait and the `ExternalEvent` stream (#176). `crates/server/src/acp/` is the ACP adapter (`driver.rs`: `AcpDriverSession` and the `AcpEvent` → `ExternalEvent` bridge; `runtime.rs`: `AcpConnector`, which spawns or resumes the agent), plus the ACP REST API, MCP bridge, discovery and `spawn_acp_subagent`:

- `agent_message_chunk` / `agent_thought_chunk` stream as text and thinking deltas; each `tool_call` commits the assistant step with the call (`ToolsPending`), its terminal `tool_call_update` commits the tool result; plans become an `update_plan` call (the header plan tracker); open calls at the end of a turn get an "interrupted" result. Calls the agent makes to Oort's internal MCP keep Oort's names (`render_widget`, `render_canvas`), so widgets and canvases render as usual.
- `session/request_permission` pauses in `AwaitingApproval` and shows an approval card with the agent's options (`Deny` / `Allow always` / `Allow once`, sent as `decision: "answer"` naming the option kind; unknown answers are refused). The agent's `permission_policy` (`ask`, `auto_allow_readonly`, `delegate`) and the chat's approval policy decide what is answered automatically. Requests that need a card and arrive while one is up (an agent running tools in parallel) wait in a queue and are shown one at a time; interrupting, stopping or ending the turn answers the queued ones `cancelled` too.
- Interrupt and stop send `session/cancel`. One agent process per chat is kept in a pool and closed after `idle_ttl_secs`; the next prompt reconnects with `session/load` when the agent supports it (its replayed history is dropped), otherwise a new ACP session gets the earlier conversation as a handoff note. The mode (`PATCH /api/sessions/:id {acp_mode}`) goes through `session/set_mode` and is remembered. The agent's session config options (`configOptions`: model, thought level, toggles) are shown as the composer's model and thinking pickers (categories `model` / `thought_level`) and as header controls (the rest); `PATCH {acp_config: {id: value}}` sends `session/set_config_option`, and the choices are stored per chat (`sessions.acp_config`) and sent again after a reconnect. Unknown option types are skipped.
- Reconnecting prefers `session/resume` (no replay) when the agent advertises `sessionCapabilities.resume`, then `session/load`, then the handoff note. When the agent advertises `sessionCapabilities.close`, `session/close` is sent before its process is stopped (idle eviction, chat deletion, server shutdown). A new ACP session gets the agent's `default_model` through `session/set_config_option` when the agent has a `model`-category option and the chat has not picked one. With `auto_restart` off, an agent that exited on its own is not started again by the next prompt: the loop fails with an error and waits for Retry (`POST /api/sessions/:id/retry`); input sent meanwhile is kept for that retry. The header's stop button (and the More menu / mobile sheet item) stops the agent process on demand (`POST /api/sessions/:id/acp/disconnect`); a turn stopped that way ends as cancelled, without an error.
- Prompt content follows the agent's `promptCapabilities`: images only with `image`; attached text files as `resource` blocks with `embeddedContext`, otherwise as plain text wrapped in `<file name="…">`. Images the agent sends (message chunks, image content and image blob resources of tool calls) are stored as attachments (`agent-image.*`): message images go into the assistant message as `image` parts, tool images are appended to the result as `<oort_attachment>` references. For a local stdio agent (no sandbox, or `bwrap`), Markdown links and images in its answer that name a local image file (`/abs/x.png`, `file:///abs/x.png`, at most 20 MB) are copied into attachments when the text is committed and point at `/api/attachments/{id}`, since a browser cannot open the agent's paths.
- `usage_update` is stored per chat (`sessions.acp_usage`, migration 0030) and drives the context bar (`context.tokens` / `max_tokens`); `SessionDetail.acp.usage` also carries the cost. `session_info_update` with a title renames a chat whose title is still the default or automatic one (`TitleUpdated`).
- `elicitation/create` (the client advertises form and URL elicitation) pauses in `AwaitingApproval` as an `ask_user` call whose arguments carry `elicitation: {mode, schema | url}`; the web shows it as a form (string, enum, multi-select, boolean, number fields) or a link. The answer is `{"action": "accept", "content": {…}}`, `{"action": "decline"}` or `{"action": "cancel"}` (plain text is accepted as `{"value": text}`). Interrupting, stopping, disconnecting, or sending a new message cancels it; an elicitation left open when a turn ends normally (such as `codex-acp`'s async questions) stays answerable between turns. `elicitation/complete` is ignored.
- Native-only operations (fork, edit, regenerate, side questions, title generation, compaction) are refused or skipped; the chat header shows the agent and its modes, and the composer offers the agent's slash commands (sent to it as text). Agents send `available_commands_update` a moment after `session/new`: `Test` waits up to 1.5 s for it, and the commands a live session receives are stored with the agent's probe (`probe.commands`), so chats that are not connected offer them too. A later `Test` that sees none keeps the stored ones.

**`spawn_acp_subagent`.** With the `subagent` tool group, top-level native sessions get a tool to delegate a coding task to an enabled agent. It runs as a child ACP session in the parent's workspace (shown in the subagent card, openable with "Trace"); the parent approves the call, so the child's permission requests are granted. Its report ends with the files `git status` shows as changed.

**Internal MCP bridge.** With `expose_oort_internal_mcp`, `session/new` passes `POST {loopback}/api/acp/mcp/{token}`, a minimal MCP server with `memory_search`, `memory_save`, `render_widget` and `render_canvas`. The token is random per chat and is the only credential. Local stdio agents without HTTP MCP reach it through the stdio relay below. `render_widget` / `render_canvas` only display something, so they are allowed without a card unless the chat's approval policy is `always_ask`.

**stdio MCP relay (#124).** Agents must accept stdio MCP servers but HTTP ones only when they advertise `mcpCapabilities.http` (Antigravity does not). For a local stdio agent without it, the bridge and the forwarded Streamable HTTP MCP servers are passed as stdio servers that run `oort-server mcp-relay`. The relay reads the target from its environment (`OORT_MCP_RELAY_URL`, and `OORT_MCP_RELAY_HEADERS` as a JSON object of strings), so tokens stay out of the process list. It `POST`s each stdin line, writes JSON and `text/event-stream` answers to stdout one message per line, keeps the `Mcp-Session-Id` and protocol version from `initialize`, answers failed requests with JSON-RPC errors, and `DELETE`s the session when stdin closes. `main()` dispatches the subcommand before any server setup, on a single-threaded runtime. SSH / WebSocket / HTTP agents run elsewhere and get no relay. Forwarded servers using OAuth are still skipped.

**Protocol library.** `oort-acp` uses the official `agent-client-protocol` crate (v1 schema and JSON-RPC connection) over Oort's own transports: the stdio launcher with its sandbox and stderr capture, WebSocket, and HTTP (the crate's `process` feature stays off). The crate enables `serde_json/preserve_order` for the whole workspace, so everything that reaches a prompt prefix or is compared byte for byte sorts its keys explicitly (`oort_llm::canonical`, #120), including MCP tool schemas and structured tool results.

| Endpoint | Purpose |
|---|---|
| `GET / POST /api/acp/agents`, `GET / PATCH / DELETE /api/acp/agents/:id` | Agent CRUD (secrets masked) |
| `POST /api/acp/agents/:id/test`, `POST /api/acp/agents/test` | `initialize` + `session/new` → `{ok, protocol_version, latency_ms, agent_info, capabilities, modes, error, stderr}` |
| `POST /api/acp/agents/import` | Add or replace agents from a `{label: {name, transport, …options}}` map |
| `GET /api/acp/presets` | Quick-add templates |
| `POST /api/acp/mcp/:token` | The internal MCP bridge |

### Commands and explicit skills

`/compact`, `/approval <auto|readonly|ask>`, `/stop`, `/export` and `/new [preset]` run without the model (`POST /api/commands/run`); `GET /api/commands` lists them together with user-invocable skills. Invoking a skill (`/name args` or `invoked_skills` on input) appends `<active_skill name="…">` with `$ARGUMENTS` substituted to that user message only; a skill already loaded in the current epoch is replaced by `<skill_already_loaded name="…" />` (the set is persisted and cleared by compaction). Skills with `execution_mode: subagent` run in a subagent and their report is sent back as a message.

### Usage and budget

Every LLM call (conversation turns, subagents, compaction and title requests) and every executed tool call is appended to its own ledger (`usage_ledger`, `tool_usage_ledger`). Deleting a chat keeps those rows (`session_id` becomes `NULL`). Recording only observes the streams: requests, history and the provider's prefix cache are unchanged. A stream that is interrupted before the provider reports usage is not counted.

Costs are estimates. A price is resolved from your override, then the built-in list-price table (`crates/storage/src/pricing.rs`, a 2026-11 snapshot), then `ollama` = free; unknown models count as $0 until you set a price. The budget only warns (a dot in the settings navigation); it never stops a chat. Usage recorded before this feature is copied into the ledger once at startup.

| Endpoint | Meaning |
|---|---|
| `GET /api/analytics/usage?range=7d\|30d\|month\|20w&tz_offset_minutes=&calendar_month=YYYY-MM` | Summary, budget status, daily series, per model / tool / chat breakdown |
| `GET / PUT /api/analytics/budget` | `{monthly_budget_usd, warning_threshold_pct}` |
| `GET / PUT / DELETE /api/analytics/pricing` | Custom USD prices per 1M tokens (`model_pattern`, a trailing `*` matches a prefix); changes re-price recorded calls unless `recalculate` is `false` |

### Mission Control (#199)

Mission Control (`#/mission`, `web/src/views/mission/`) shows every top-level session (Native, ACP and Codex app-server) in one Focus layout: an upper zone with what waits for the user (approvals, questions, sessions halted in the last 24 hours) and what is running, over one dense list of everything at rest (scopes, multi-select archive and delete, `J`/`K`/`Enter`/`A`/`Esc`). It is filtered by project, backend and text, with a Quick Inspector drawer (answer, approve, steer, review and merge the worktree diff, change the approval policy) and a Dispatch modal. The backend lives in `crates/server/src/mission_control/`: a `MissionTap` on every session `Hub` marks a session dirty on coarse events only (never on text, thinking or tool-output deltas) and caches the latest reviewer verdict per pending call and a worktree diff summary (20 s while a session works, 10 min at rest; dropped when a tool finishes or the worktree is merged; at most 4 `git` runs at once); `card.rs` builds the cards, `batch.rs` decides batch eligibility. Subagent sessions are rolled up into their parent's card, not shown on their own.

The batch button appears from two pending approvals on and counts all of them, but batch approval only goes through for calls the server re-checks right before approving: an `approval` (never an `ask_user` question or a secret), a native session (external agents answer for themselves), not an always-ask tool or an approval widget, not an unsandboxed command, and a `ToolApprovalReviewer` verdict with `P(deny)` at most 0.05.

| Endpoint | Purpose |
|---|---|
| `GET /api/mission-control/snapshot?project_id=&protocol=&idle_limit=` | `{cards, account_quotas, counts, generated_at}`. Working, waiting and halted sessions always all appear; idle ones are paged by `idle_limit` (default 20; live processes and pinned first), with `counts.idle` the total and `counts.has_more_idle` set when some were left out. Cards carry a fixed `metrics.started_at` (working and waiting only) rather than a running duration, so a quiet board streams nothing |
| `GET /api/mission-control/events?idle_limit=` | SSE over every session at once: a `snapshot` first (also on every reconnect), then `card_upsert` / `card_removed` / `quota_updated` / `counts_updated` (debounced 300 ms, rechecked every 15 s); each message carries `kind` |
| `POST /api/mission-control/batch-approve` | `{items: [{session_id, request_id}]}` → `{approved, rejected, results}`; each item is re-validated, ineligible ones are rejected, not approved |
| `POST /api/mission-control/dispatch` | A `POST /api/sessions` body with a required `message` and an optional `goal` (needs `acp_agent_id`; set through the agent's goal control) → `{session_id, goal_error?}` |

### Plan and Act mode (#201)

A session is in Act (default) or Plan mode (`session_mode`; presets and `POST /api/sessions` can start one in Plan). Plan Mode is read-only, enforced when a tool is dispatched (`plan_mode::barrier`, before every approval policy and rule): only read-only tools and `run_command` calls made of known reading programs (`plan_mode/commands.rs`) go on to the usual approval, everything else is denied with a fixed text. The mode switches at any time, also in a running loop, with the composer's `Mode` menu, `Shift+Tab`, `/plan` and `/act`. The model hears of it through a `<session_mode>` block in the next user message, only when it changed in the current epoch; the system prompt and the frozen tool catalog stay the same, so prefix caches survive. Sessions created before this have no `propose_plan` and the block tells the model to describe its plan instead. External agents are switched through their own mode or Codex's `collaboration_mode`.

`propose_plan` never runs: like `ask_user` it pauses the loop, and the review becomes its result. The card in the chat (`web/src/components/chat/plan/`) lets the user edit, add, reorder, skip and annotate steps, compare with the version they sent back, and then cancel, ask for a revision (stays in Plan Mode) or approve. Approving switches to Act and starts the plan tracker with the approved steps; it can also run the plan in a new worktree, clear the exploration (a compaction that keeps the user's requests and the reviewed plan), or hand the plan off. Reviews are stored only as tool results: versions are counted from the history.

### Agent handoff (#200)

A top-level session can hand its task to another agent of any protocol (native preset or provider, ACP, Codex app-server) and get the result back (`crates/server/src/handoff/`, `manager/handoff.rs`). What crosses is a bounded text the user can edit first, never the history: about 2,000 tokens forward (`<handoff_context>`) and 1,200 back (`<handoff_return>`), each an ordinary user message. `distilled` briefs are written by the source session's model over its own cached prefix; `fast` ones are assembled without a model call, which is also the fallback.

With `takeover` the new session works in the source's files; the source becomes read-only (`BLOCKED_HANDED_OFF`, the same barrier as Plan Mode) until the work is returned or the user takes the workspace back. `fork_worktree` gives it a Git worktree on a new branch instead, optionally with the uncommitted changes. `handoff_from_session_id`, `handoff_status`, `handoff_worktree_mode` and `handoff_base_commit` in the session's lineage record the chain; `SessionDetail.handoff` is the view of it the UI shows.

### Plugins (#43)

A plugin is a directory `~/.oort/plugins/<id>/` with an `oort-plugin.toml`. Unknown keys are errors. [`examples/plugins`](../examples/plugins) has two working ones.

```toml
skills = ["skills/rust-review/SKILL.md"]   # registered as rust-dev-kit:rust-review
presets = ["presets/reviewer.toml"]
sticker_packs = ["stickers/crabs"]         # a folder or .zip with a pack.toml; its id becomes rust-dev-kit-<pack id>

[plugin]
id = "rust-dev-kit"        # [a-z0-9-], the directory's name and the namespace of everything below
name = "Rust Developer Kit"
version = "0.1.0"

[[mcp_servers]]            # `command` + `args` + `env`, or `url` + `headers`; values may be env:NAME
name = "cargo-tools"
command = "uvx"
args = ["cargo-tools-mcp"]

[[hooks]]
events = ["after_tool_call"]          # session_start, before_tool_call, after_tool_call, on_turn_complete, on_error, or "*"
match_tools = ["write_file", "cargo-tools:*"]   # also exclude_tools, skip_read_only
command = "python3 hooks/auto_fmt.py" # runs in the plugin's directory
mode = "oneshot"                      # or "persistent": one process, NDJSON, answers matched by `id`
timeout_ms = 5000
on_failure = "block"                  # before_tool_call only: what a crash or timeout means ("allow" lets the call run)

[[ui_renderers]]
tool = "cargo-tools:test_report"      # <server>:<tool>, or a builtin tool's name
entry = "ui/test_report.html"

[[triggers]]                          # see "Event triggers"
```

`[[channels]]` brings an IM channel kind (#98): see "Plugin channels" below.

**A plugin's MCP servers** come with it where nobody picks servers by hand: sessions that schedules and triggers start get those of every active plugin besides their preset's (one that does not start is left out with a warning, the run goes on), and external agents (ACP, Codex app-server) whose `forward_mcp` is `selected` get them besides the ticked ones (`none` still forwards nothing). A chat started by hand uses the servers chosen for it.

**Trust.** Plugins run commands with the server's rights, outside the sandbox. An installed plugin is off; switching it on sends back the digest of the commands the user saw, and when an update changes a command the plugin stops until it is reviewed again. The agent can write plugins with `save_plugin` (builtin group `self_config`), which is confined to the plugin's own directory and always asks, under `auto_all` too. A call that would leave an invalid plugin goes back to the agent with the error instead, before anyone is asked. Neither installing nor switching changes the frozen tools or the system prompt of running sessions; hooks apply at once, skills through `load_skill`.

**Presets** are TOML files: `name`, `description`, `provider`, `model`, `system_prompt`, `mcp_servers`, `skills`, `sticker_packs`, `builtin_groups`, `approval_policy`, `reasoning_effort`, `session_mode`. Servers, skills and sticker packs are named as in the plugin itself, or as elsewhere in Oort.

**Sticker packs** (#45) have the same layout and checks as imported ones (see "Stickers"). They are copied to the other packs whenever their files change, so the plugin decides what is in them and they can be switched off but not deleted or extended in Settings. Switches, stars and use counts stay across updates, and so do tags on stickers the plugin does not describe. While the plugin is off its packs are out of the picker and the model's reach, though old messages still show them; uninstalling deletes them. "Allow AI" starts off, as for every pack: a plugin's preset that names its packs in `sticker_packs` gets them without it.

**Hooks** get one JSON object on stdin and answer with one on stdout; no output means `allow`. `OORT_PLUGIN_ID` and `OORT_PLUGIN_DIR` are set.

| Event | Fields besides `id`, `event`, `session_id`, `workspace` | Answers |
|---|---|---|
| `session_start` | — | `append` (context for the first message) |
| `before_tool_call` | `call_id`, `tool`, `args`, `read_only` | `allow`, `block` + `reason`, `modify` + `args` |
| `after_tool_call` | `call_id`, `tool`, `args`, `output`, `is_error` | `append` + `text` (added below the result) |
| `on_turn_complete`, `on_error` | `title`, `text` (last answer), `error`, `automation` | ignored |

`before_tool_call` runs ahead of the approval, so the user approves the modified arguments; it covers subagents. External agents (ACP, Codex) run their own tools: only the session events reach plugins from them. Runs are kept in `plugin_hook_runs` and shown in Settings, in the Inspector's Logs tab and as cards in the chat.

**Sandboxed UI.** A renderer is one static HTML file, opened next to the chat in `<iframe sandbox="allow-scripts">` (never `allow-same-origin`) and served with a CSP that allows inline scripts and styles but no network. It gets one message, again after a theme change:

```js
{ type: "oort:render", tool, arguments, result, theme: { "--bg", "--surface", "--text", "--muted", "--border", "--accent", "--ok", "--warn", "--danger" } }
```

`result` is the tool's own result, parsed when it is JSON.

### Schedules (#53)

A schedule (`crates/server/src/automation/`) is a 5-field cron expression in an IANA time zone with a prompt, and optionally a preset and a Project, whose folders, instructions and defaults it uses. Each run opens a new chat or continues one; a schedule moved to another project starts a new one. If its project was deleted, runs fail with an error until another is chosen. Runs missed while the server was down are not made up for. A run that comes due while the last one is still going, or while the chat it continues is in use, is recorded as skipped. A time skipped by the change to daylight saving runs at the next valid time; a repeated one runs once.

Unattended runs (schedules and triggers) have nobody to ask, so whatever would need an approval is denied. The tool policy narrows that further: `none`, `read_only`, or `approval_rules` (what the rules and mode allow). At the turn or cost limit the run ends with an error and the chat stays usable. Costs come from the usage records, so models without a price do not count towards the budget, and the limits cannot be enforced inside external agents.

Both can name a model with `provider_id` and `model`, which win over the preset's and the project's; a provider alone means its default model. A chat that a later run continues switches to the model set by then. A session cannot change its provider, so a run with another one starts a new chat. Triggers that run an external agent ignore both.

### Event triggers (#205)

A trigger turns an event into a session, usually in its own Git worktree (`crates/server/src/automation/triggers/`): verification → normalization → deduplication → cooldown → queue → session → write-back. All deliveries are kept in `trigger_deliveries` and shown in Settings, except refused requests (401).

- **Generic webhook**: `POST /api/webhooks/<id>` with a bearer token, a token header such as `X-Gitlab-Token`, or an HMAC-SHA256 signature. `filter_expr` is a condition over the JSON body (`$.action == "opened" && $.labels[*].name contains "bug"`; operators `==`, `!=`, `contains`, `&&`, `||`), `entity_key` and `dedup_key` are a JSONPath or text with placeholders, and the prompt template takes `{{payload.a.b}}`, `{{headers.x}}` and `{{query.x}}`.
- **Plugin** (`[[triggers]]`): `kind = "webhook"` with `verify = "bearer" | "hmac-sha256" | "plugin"`, or `kind = "poll"` with `interval_secs` and `query`. Other keys: `id`, `name`, `command`, `secret_ref`, `signature_header`, `signature_prefix`, `events`, `prompt`, `timeout_ms`, `write_back`.

The command of a plugin trigger gets one of these on stdin, plus `trigger_id` and `query_text`:

| `event` | Fields | Answer |
|---|---|---|
| `webhook` | `headers`, `query`, `body` | `{"action": "dispatch", "title", "prompt", "entity_key", "dedup_key", "project_id", "preset", "driver", "session_mode", "reuse_session_for_entity", "metadata"}`, `{"action": "ignore"}` or `{"action": "reject", "reason"}`; no output means `ignore` |
| `poll` | `cursor` (what the last answer gave) | `{"cursor", "events": [<dispatch answers>]}`, or no output for nothing new; the cursor moves only when all events were accepted |
| `on_result` (`write_back = true`) | `delivery_id`, `session_id`, `session_url`, `entity_key`, `metadata`, `status`, `error`, `summary`, `cost_usd`, `branch` | `{"target": "Jira", "detail", "url", "ok"}`, or `{}` when nothing was posted |

**Untrusted data.** Text from outside never mixes with the instructions: placeholders become references (`[payload.title]`) and the values, like everything a plugin says about the event, go into one `<untrusted_trigger_payload>` block that the text cannot close. This lowers the risk of prompt injection but does not remove it; keep the tool policy as narrow as the job allows.

One run per entity at a time; later events of the same issue wait and then continue its session. `max_concurrent` and `cooldown_secs` are per trigger.

**Exposure.** Only `/api/webhooks/` verifies its callers. The rest of Oort's API has no login of its own, so a reverse proxy on the internet must forward that path and nothing else.

### Notifications & channels (#98)

`crates/server/src/channels/` turns session lifecycle events into notifications. The dispatcher follows every session hub through Mission Control's tap and makes `turn_completed` (not for subagents or unattended runs), `needs_approval` (one per call), `session_halted`, and `scheduled_run_completed` (when a schedule's run ends, ok or not). Each one is stored in the inbox (`notifications`, the newest 500 are kept) when the `web` channel's rules want it, and sent to every enabled channel whose rules match, in a detached task with a 10 s timeout and three attempts. An approval request is settled (`resolved_at`) as soon as its call runs or is refused, whoever answered it; the messages channels got for it are then edited.

Rules (`rules_json`): `events`, `min_turn_duration_secs` (for `turn_completed`), `quiet_hours` (`HH:MM-HH:MM` in the server's local time, may wrap midnight; text after the second time is ignored), `only_when_unattended` (default `true`: nothing about a session that a browser tab shows in the foreground). Each tab says what it shows with `PUT /api/notifications/focus` (`{client_id, session_id, visible}`), again every 30 s; the server forgets it after 75 s without news, and when the tab's event stream (`?client_id=`) ends. Opening a chat, or coming back to its tab or window, calls `POST /api/sessions/:id/read`, which also reads the session's notifications (open approvals stay in the Approval tab) and tells every tab through the stream. Browser popups come from the inbox's SSE stream on each device (`desktopNotify.ts`), no longer from the session list.

Channels (`notification_channels`) have a `kind` from the registry (`GET /api/channels/kinds`): the built-in `web` (the inbox itself, one row that cannot be deleted) and `loopback`, a dev adapter that keeps what it delivers in memory (`GET /api/channels/:id/outbox`) and takes inbound events through `POST /api/channels/:id/inbound`. Every other kind comes from an active plugin's `[[channels]]` (below); a channel whose plugin is off or gone delivers nothing and says so, but can still be paused or deleted. `config_json` values marked `x-secret` in the kind's schema, or named like secrets (`*token*`, `*key*`, `*_ref` …), are always returned as `••••••••`, also `env:NAME` references; sent back unchanged they keep the stored value.

A `bidirectional` channel also receives. Its `chat_policy_json` decides who: `allowed_senders` (empty: nobody), `group_policy` (`mention_only`, `open`, `direct_only`), `default_approval` (`ask_remote`: sessions started from the chat use `auto_readonly` and the chat gets Approve/Deny buttons; `always_ask`; `web_only`: no buttons, approvals are answered in Oort), plus optional `default_preset_id` / `default_project_id` / `default_provider_id` / `default_model` for `/new` (without one, the project's default, then the first enabled non-mock provider), or `default_agent_id`: an external agent (ACP or Codex app-server) that `/new` starts instead, with its own model; only the project still applies. A message goes to the session its chat and thread are bound to (`channel_session_bindings`), or to the session of the notification it replies to (which binds it); the answer of the turn comes back to the thread. Commands: `/new <prompt>`, `/bind <session id>`, `/unbind`, `/model [name]`, `/stop`, `/status`, `/help`. Messages from senders that are not allowed are dropped without an answer.

### Plugin channels (#98)

Oort has no IM platforms of its own: Telegram, Slack, Discord, webhooks and the like are plugins. A plugin declares a channel kind:

```toml
[[channels]]
kind = "telegram"                     # [a-z0-9-]; not web or loopback; once per plugin
name = "Telegram Bot"                 # shown in Settings; the kind when left out
command = "python3 channels/telegram.py"
capabilities = ["edit", "inbound", "stickers"]  # send is always there; inbound allows bidirectional
config_schema = "channels/schema.json"
```

`config_schema` is a JSON Schema file inside the plugin, checked when the plugin loads (an object schema whose `properties` are schemas). Settings draws the channel's form from it: `string` (text), `number` / `integer`, `boolean` (a switch), `enum` (a choice), and `"x-secret": true` (a masked field). `title`, `description`, `default` and `required` are used; `additionalProperties: false` makes unknown keys an error. Without `properties` the form is a JSON editor. Any string value may be `env:NAME`; it is resolved on the server when the process starts and a missing variable stops the channel with a message naming it.

Each enabled channel of a plugin kind runs one process of `command` in the plugin's directory (`crates/server/src/channels/runtime.rs`, over `oort_plugins::DuplexProcess`). It is started when the server starts and started again, stopped or replaced whenever the channel is created, changed, paused or deleted, or its plugin is switched on or off, reloaded or removed; a process whose plugin, command, mode or configuration changed gets a new `init`. It speaks NDJSON both ways, one JSON object per line:

| Oort → process (stdin) | The process answers (stdout) |
|---|---|
| `{"id", "method": "init", "channel_id", "kind", "mode", "name", "config", "public_url"}`, first, with `config` resolved; secrets never appear in arguments or logs | `{"id", "ok": true}` |
| `{"id", "method": "send", "message": {target: {chat_id, thread_id?, reply_to_message_id?}, title, text, severity, url?, actions?: [{id, label, style}], stickers?: [{pack, id, format, mime, emoji, fallback, version, data}]}}` | `{"id", "ok": true, "ref": {platform_message_id, chat_id, thread_id?}}` |
| `{"id", "method": "edit", "target": <ref>, "message": …}` (approval answered; `edit` capability only) | `{"id", "ok": true}` |
| `{"id", "method": "health_check"}` (Send test, before its message) | `{"id", "ok": true}` |
| `{"id", "method": "shutdown"}`, then the process group is killed after 2 s | `{"id", "ok": true}` |

`{"id", "ok": false, "error": "…"}` fails the request with that message. Lines without an `id` are the process's own: `{"event": "inbound", "payload": {"type": "message", sender_id, chat_id, thread_id?, message_id?, reply_to_message_id?, text, sticker?: {id, set?, emoji}, is_direct?, mentioned_bot?}}` or `{"event": "inbound", "payload": {"type": "action", sender_id, chat_id, message_id?, action_id}}` (an `actions[].id` pressed) go to the inbound router, like the loopback's `POST /api/channels/:id/inbound`; anything else is ignored. stderr is logged and its last line shown in Settings. A process that ends, or whose `init` fails or times out (20 s), is started again after 0.25 s, then twice as long after each failure in a row, up to 30 s; requests (8 s each) fail meanwhile. The channel's `health` and `runtime` (`{plugin_id, plugin_name, state: starting | healthy | backing_off | stopped | error, detail, last_stderr}`) say where it stands. What a channel called each message it sent (`channel_sent_messages`, the newest 2,000) outlives restarts, so approval cards are still edited and replies still find their session. `examples/plugins/oort-file-channel` is a working reference that uses a folder instead of an IM service.

**Stickers.** Before a message goes out (`channels/stickers.rs`), a line that is only a known `[sticker:<pack>/<id>]` marker (outside code) is taken out of `text`; a channel with the `stickers` capability (the loopback too) gets up to 3 of them in `stickers`, each with its file base64 in `data`, `version` (the sticker's `updated_at`, a cache key) and `fallback` (its emoji, else `[label]`). Every other marker, and the stickers of other channels, become their `fallback` in the text; edits carry text only. The Telegram example sends `tgs`, `webp` and `webm` with `sendSticker` (`png` as a photo, `gif` as an animation), uploads each once and reuses the `file_id` Telegram gives it, and sends the fallback when one fails. A received `sticker` (Telegram: `file_unique_id`, `set_name`, `emoji`) becomes a line of the message: the marker of the pack imported from that set (a Telegram import keeps `file_unique_id` as the sticker id), else of any pack with that id, else `(a sticker: 😳, from the set …)`; a message with neither text nor sticker is dropped.

### API

| Endpoint | Purpose |
|---|---|
| `GET / POST /api/providers`, `GET / PUT / DELETE /api/providers/:id` | Provider CRUD (`kind`: `openai` = Responses API, `openai_compatible` = Chat Completions with `base_url`, `anthropic`, `gemini`, `mock`) |
| `POST /api/providers/:id/models`, `POST /api/providers/models` | Model ids the provider offers (body may carry unsaved changes) → `{models}`; 502 with the reason when listing fails |
| `POST /api/providers/:id/test`, `POST /api/providers/test` | Connectivity test (`list_models`; `{"ping": true}` adds a 1-token chat). Body may carry unsaved changes. → `{ok, latency_ms, model_checked, model_found, models, error}` |
| `GET / POST /api/mcp-servers`, `GET / PUT / DELETE /api/mcp-servers/:id` | MCP server CRUD (`streamable_http` with `url`/`headers`/`auth`, or `stdio` with `command`/`args`/`env`) |
| `POST /api/mcp-servers/:id/test`, `POST /api/mcp-servers/test` | Fresh connection: `initialize` + `tools/list` → `{ok, latency_ms, server_info, tools: [{name, description, read_only, input_schema}], error}` |
| `POST /api/mcp-servers/:id/tools/call` | Tool playground, no LLM: `{tool_name, arguments, timeout_ms?}` → `{ok, latency_ms, is_error, content, structured_content, text, error}` |
| `GET / POST /api/presets`, `GET / PUT / DELETE /api/presets/:id` | Agent templates (provider, model, system prompt, MCP servers, skills, built-in tools, approval policy) |
| `POST /api/mcp-servers/:id/oauth/start` | Discovery + client registration + PKCE → `{authorization_url, state}` (open it in a popup) |
| `GET /api/mcp/oauth/callback` | Authorization redirect target: validates `state`, exchanges the code, posts `{type: "oort-oauth", server_id, ok}` to the opener |
| `GET /api/mcp-servers/:id/oauth`, `POST /api/mcp-servers/:id/oauth/disconnect` | Connection status (no secrets) / forget the tokens |
| `GET / POST /api/skills`, `GET / PUT / DELETE /api/skills/:id`, `POST /api/skills/reload` | Skills (file skills `file:<name>` are read-only) and directory rescan; `user_invocable`, `argument_hint`, `execution_mode`, `subagent_profile` |
| `GET / POST /api/schedules`, `PATCH / DELETE /api/schedules/:id`, `POST /api/schedules/:id/run`, `GET /api/schedules/:id/runs`, `POST /api/schedules/preview` | Schedules (#53), run now, history, next runs of a cron expression |
| `GET / POST /api/triggers`, `PATCH / DELETE /api/triggers/:id`, `POST /api/triggers/:id/test`, `GET /api/triggers/:id/deliveries` | Triggers (#205); `test` polls now or says what a payload would do. Plugin triggers come and go with their plugin |
| `GET /api/notifications?filter=all\|unread\|approval&before=`, `POST /api/notifications/read-all`, `DELETE /api/notifications?read_only=true`, `POST /api/notifications/:id/read`, `DELETE /api/notifications/:id` | Web Notification Center (#98) → `{items, counts: {all, unread, approval}}`; `Clear read` keeps open approvals |
| `GET /api/notifications/events?client_id=` | SSE: `reset` (with counts, then reload), `created`, `updated`, `removed`; the tab's focus ends with it |
| `PUT /api/notifications/focus` | `{client_id, session_id, visible}`: the session a tab shows in the foreground (75 s unless said again) |
| `POST /api/notifications/:id/approve`, `POST /api/notifications/:id/deny` | Answers the approval request of a `needs_approval` item (409 once answered) |
| `GET /api/channels/kinds`, `GET / POST /api/channels`, `GET / PATCH / DELETE /api/channels/:id`, `POST /api/channels/:id/test` | IM channels (#98): `{name, kind, mode, enabled, config, rules, chat_policy}`; secrets masked on `GET`; views add `health` and, for plugin kinds, `runtime` |
| `GET /api/channels/:id/bindings`, `DELETE /api/channels/:id/bindings/:binding` | Chats bound to sessions, and unbinding |
| `POST /api/channels/:id/inbound`, `GET /api/channels/:id/outbox` | Loopback channels only: an inbound `{"type": "message" \| "action", …}` event → `{accepted, reason, session_id, replies}`; what was delivered |
| `POST /api/webhooks/:id` | Ingress for events, verified per trigger → 202 `{delivery_id, status}` |
| `GET /api/plugins`, `POST /api/plugins/{install,link,reload}`, `POST /api/plugins/:id/{enable,disable,update}`, `DELETE /api/plugins/:id` | Plugins (#43): `install` takes a Git `url`, `link` a local `path`, `enable` the `digest` of the reviewed commands (409 when it no longer matches) |
| `GET /api/plugins/renderers`, `GET /api/plugins/:id/renderer?tool=` | Sandboxed renderers of the active plugins, and one renderer's HTML |
| `GET /api/plugins/:id/hook-runs`, `GET /api/sessions/:id/hook-runs` | Latest hook runs of a plugin or a session |
| `POST /api/sessions/:id/read` | Clears the unread mark of an unattended run and reads the session's notifications |
| `GET /api/memories?q=&tag=&scope=`, `POST /api/memories`, `GET / PUT / DELETE /api/memories/:id` | Memories (full-text search) |
| `GET /api/commands`, `POST /api/commands/run` | Slash commands (`{session_id?, name, arguments?}` → `{message, effect: {navigate_session?, download?}}`) |
| `GET /api/sessions/:id/children` | Subagent sessions of a session |
| `GET /api/sessions/:id/tool-outputs/:output_id` | Cached full text of a truncated tool result |
| `POST /api/sessions` | Create from `acp_agent_id` (an external ACP agent), or from `preset_id` and/or `provider_id`, `model`, `mcp_server_ids`, `skill_ids`, `builtin_groups`, `workspace_root`, `widgets`, `visuals`, `builtin_tools`, `system_prompt`, `approval_policy` (`auto_all` / `auto_readonly` / `always_ask`), `max_context_tokens`, `max_tokens`, `title`, `message` |
| `GET /api/sessions` | List sessions |
| `GET /api/sessions/:id` | Snapshot: raw history, active view, checkpoints, pending approvals, usage with per-call `ttft_ms`, `latency_ms` and a request summary (sizes and prefix hashes) |
| `PATCH /api/sessions/:id` | `{title?, approval_policy?, reasoning_effort?, model?, acp_mode?, acp_config?}` (applies to a running loop immediately; the thinking level and model change the next request only, never the history; `model` switches within the session's provider) |
| `PATCH /api/sessions/:id/mode` | `{mode: "act" \| "plan"}` → session detail; also sent as a `session_mode_changed` event. 409 for subagents and external agents without a plan mode |
| `POST /api/sessions/:id/plan-review/:call_id/resolve` | `{decision: "approve" \| "revise" \| "cancel", steps?, step_notes?, skipped_step_ids?, verification_commands?, overall_note?, approval_policy?, create_worktree?, clear_context?}`: answer a pending `propose_plan` call → session detail |
| `POST /api/sessions/:id/handoff/preview` | `{target_protocol, target_preset_id?, target_provider_id?, target_agent_id?, mode: "distilled" \| "fast", worktree_mode: "takeover" \| "fork_worktree", plan?}` → `{packet_markdown, estimated_tokens, token_budget, workspace_summary, branch, dirty_files_count, mode, fallback_reason?}` |
| `POST /api/sessions/:id/handoff` | The target and `worktree_mode` as above, the edited `packet_text`, and `target_model?, reasoning_effort?, acp_config?, approval_policy?, carry_uncommitted?, start_goal?, stop_source_process?, plan?` → `{session, goal_error?}` |
| `POST /api/sessions/:id/handoff/return/preview`, `POST /api/sessions/:id/handoff/return` | Draft the delivery to the parent; deliver it (`{return_text, delivery_mode: "send_now" \| "prefill_composer", stop_child_process?}`) and give the workspace back |
| `POST /api/sessions/:id/handoff/reclaim` | Take the workspace back without a delivery; 409 while the other session works |
| `POST /api/sessions/:id/title/regenerate` | Generate the title again (a rename made meanwhile wins) |
| `POST /api/sessions/:id/side-ask` | `{selection, message_excerpt?, question?}`: explain selected text with the session's model, streamed as SSE (`delta` with `text`, then `done` or `error`). No tools, thinking off; nothing is written to the session, only the call's cost is recorded |
| `DELETE /api/sessions/:id` | Stop the loop and delete the session with its history |
| `GET /api/sessions/:id/export` | Debug JSON: metadata, settings, frozen prompt and tools, raw history, compactions, LLM call metrics (no secrets) |
| `GET /api/sessions/:id/events` | SSE: `hello` (status + in-progress turn), then `agent` (including `title_updated`, `tool_args_delta` and `tool_output_truncated`) / `widget` / `loop_exited` / `session_updated` / `deleted` / `lagged`. Ids are `{boot}:{seq}`; reconnecting with `Last-Event-ID` replays missed events (`hello.resumed`), otherwise the client refetches the snapshot |
| `POST /api/sessions/:id/input` | `{"type":"steer"\|"interrupt","text","invoked_skills"?:[{name,arguments?}]}`, `{"type":"approval","call_id","decision":"approve"\|"deny"\|"answer","reason"?,"content"?}`, `{"type":"compact"}` |
| `POST /api/sessions/:id/cancel` | Stop the background loop (state is kept and can be resumed); also cancels a scheduled automatic retry |
| `POST /api/sessions/:id/retry` | Start the loop again after it stopped with an error (`last_error` in the session detail) |
| `POST /api/sessions/:id/acp/disconnect` | `{force?}`: stop the ACP session's agent process (cancelling a running turn; `session/close` first unless `force` or a turn is running) and return the session detail. The next prompt starts it again, even with `auto_restart` off; 400 for native sessions |
| `POST /api/sessions/:id/acp/goal` | `{"action": "set", "objective"} \| {"action": "pause" \| "resume" \| "clear"}`: control the external agent's goal (Codex app-server `thread/goal/*`) and return the session detail; 409 when the agent has no goal support, 400 for native sessions |
| `GET /api/approval-rules` | List global approval rules (and matching workspace rules when `?workspace=<path>` is given) |
| `POST /api/approval-rules` | Create a persistent `global` or `workspace` allow/deny rule (`prefix`, `glob`, `regex`, or `exact`) |
| `PATCH /api/approval-rules/:id` | Update a stored approval rule |
| `DELETE /api/approval-rules/:id` | Delete a stored approval rule |
| `POST /api/approval-rules/evaluate` | Dry-run evaluation (`{tool_name, args, workspace_root?, include_reviewer?}`) returning `{decision, source, target, matched_rule_id?, reason?, reviewer_verdict?, suggested_match_type, suggested_pattern}` |
| `GET /api/approval-reviewer` | Read optional `ToolApprovalReviewer` settings (disabled by default) |
| `PUT /api/approval-reviewer` | Update optional `ToolApprovalReviewer` settings (`enabled`, `kind`, `provider_id?`, `model?`, `endpoint_url?`, `max_arg_bytes`) |

### Tool approval pipeline & state transitions

`crates/server/src/approval.rs` (`DynamicApproval`), `crates/server/src/approval_rules.rs`, and `crates/server/src/approval_reviewer.rs` implement the multi-tier approval funnel:

```mermaid
stateDiagram-v2
    [*] --> PendingEvaluation: Agent emits ToolCall

    PendingEvaluation --> AutoApproved: Policy auto-allow OR Static Allow rule
    PendingEvaluation --> AutoDenied: Static Deny rule
    PendingEvaluation --> ReviewerEvaluating: Fallback to ToolApprovalReviewer
    PendingEvaluation --> AwaitingHuman: Reviewer disabled OR payload > max_arg_bytes

    ReviewerEvaluating --> AutoApproved: Verdict = Allow (cached)
    ReviewerEvaluating --> AutoDenied: Verdict = Deny (cached)
    ReviewerEvaluating --> AwaitingHuman: Verdict = Ask / Timeout / Error (Fail-Safe)

    AwaitingHuman --> HumanApproved: User clicks Allow (Once / Save Rule)
    AwaitingHuman --> HumanDenied: User clicks Deny (Once / Always Deny)
    AwaitingHuman --> Cancelled: Session / Turn interrupted

    AutoApproved --> Executing
    HumanApproved --> Executing
    Executing --> Completed: ToolResult returned to Agent

    AutoDenied --> Completed: Synthetic denial ToolResult
    HumanDenied --> Completed: Synthetic denial ToolResult
    Cancelled --> [*]
    Completed --> [*]
```

**Precedence & safety guardrails**:
1. Hard-coded invariants (`ask_user`, `save_skill`, `configure_mcp_server`, `approval_diff`) always prompt the human.
2. Explicit Deny always wins (`Global Deny` → `Workspace Deny`), checked against both full commands and every unquoted segment of chained `run_command` strings.
3. Quote-aware shell lexing bypasses static Allow rules whenever unquoted command substitution (`$(...)`, backticks), process substitution (`<(...)`, `>(...)`), or output redirection (`>`, `>>`) is present.
4. `ToolApprovalReviewer` is disabled by default. When enabled (`ChatModelReviewer`, or future `JudgementApiReviewer` for `/systemone` / `typesafe/jev` / webhooks), it receives zero conversation history, forces extended thinking off, caps output at 64 tokens, skips payloads larger than `max_arg_bytes` (default 4 KiB), caches verdicts per `(tool_name, args)` within the session, meters costs to `usage_ledger` under `purpose = 'approval_review'`, and fails safe to human `Ask` on any error or timeout.

## Releasing

1. Tag the commit and push the tag: `git tag v0.1.0 && git push origin v0.1.0`.
2. The [release workflow](../.github/workflows/release.yml) builds the web UI and `oort-server` for macOS, Linux (arm64 and x86_64) and Windows (x86_64).
3. Check the GitHub Release: five archives and `SHA256SUMS`.

Every push to `main` also rebuilds the rolling [`main` prerelease](https://github.com/Asutorufa/oort/releases/tag/main): the `main` tag moves to that commit and the archives (`oort-server-main-<target>`) are replaced. It is never marked as the latest release. Because a tag and a branch then share the name, use `refs/heads/main` or `refs/tags/main` where Git reports `main` as ambiguous.

To try the build without publishing, run the workflow by hand (*Actions → Release → Run workflow*) with `dry_run` on, the default. The archives are then only attached to the run as artifacts.

## Testing

Web unit tests (the expression evaluator and the partial JSON reader) run with `npm test` in `web/`; they need Node 22.18 or newer.

```bash
cargo test --workspace
cargo fmt --all --check
cargo clippy --workspace --all-targets --all-features -- -D warnings  # needs web/dist to exist
(cd web && npm run lint && npm run typecheck)
```

The [lint workflow](../.github/workflows/lint.yml) runs the format, lint and type checks on every pull request and push to `main`. The web UI is linted with oxlint ([`web/.oxlintrc.json`](../web/.oxlintrc.json)); its React Compiler rules (`refs`, `purity`, `set-state-in-effect`, …) are turned off.

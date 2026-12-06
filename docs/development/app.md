# Running the app

[← Developer guide](../DEVELOPMENT.md)

How to run Oort while developing, how to ship it as one binary, and every server flag. The UI
overview at the top says what each part of the app is for, so the rest of this guide can refer
to it.

## Where the code lives

| Path | What it does |
|---|---|
| `crates/server/src/main.rs` | Command-line flags and subcommands |
| `crates/server/src/listener.rs` | Accept loop: HTTP and HTTPS on one port |
| `crates/server/src/tls.rs` | User certificates or a generated self-signed one |
| `crates/server/src/web.rs` | Serving the UI from `--web-dist` or the embedded copy |
| `crates/server/src/desktop_api.rs` | Tray settings; the tray itself is `crates/tray` |
| `web/vite.config.ts` | Dev server and the `/api` proxy |

## Oort app

`web/` (React + Vite) is a consumer-style app:

- **Chat**: a centered thread with Markdown (highlighted, copyable code), Intelligent UI cards (charts, tables, forms, approval diffs, action chips), and one quiet activity line per turn (e.g. "thought and ran 2 tools (0.22s)") that expands into thinking and tool details. The floating composer completes `/` skills and commands, switches the approval policy, and while the agent works offers *queue* (Steer) and *interrupt and send* (Interrupt). The **Inspector** drawer holds the internals: prefix-cache hit rate and breakdown, TTFT and total time per call, manual compaction, raw vs active history, and the event log. Its context bar splits the latest call's prompt tokens by category (messages, tool calls and results, system prompt, skills and memories, built-in and MCP tools) and expands into per-server, per-skill and largest-tool-result rows; the split is a local estimate scaled to the provider's count (`context_breakdown` in the session detail), and shows as an estimate before the first call and right after compaction. The event stream resumes after reloads and dropped connections.
- **Sidebar** (collapsible): new chat, conversation search and list (running / waiting-for-approval indicators, rename, export JSON, delete), and one button into settings.
- **Settings** (`⌘,` / `Ctrl+,`, `Esc` to close): a full-screen workspace over the chat, which stays mounted. General & appearance (language, light / dark / system, accent theme), then the pages below.
- **Tools & MCP**: servers, connection test and tool discovery, the Tool Playground, and OAuth 2.0 (authorize in a popup, scopes and expiry, reconnect / disconnect).
- **Skills**: `SKILL.md` files and app-made skills, search, preview and editor, rescan.
- **Models** (providers) and **Presets** (provider, model, prompt, MCP servers, skills, approval policy).

## Development (two terminals)

```bash
cargo run -p oort-server
```

```bash
cd web && npm install && npm run dev
```

Open the URL Vite prints (default http://localhost:5173). Vite proxies `/api` to `http://127.0.0.1:3000` (override with `OORT_BACKEND`).

LLM providers, MCP servers and presets are managed in the workbench (stored in the same SQLite database). A `Mock (offline)` provider is built in and needs no key (keywords: `time`, `list`, `read <path>`, `note <text>`, `think`, `slow`, or any tool name).

API keys, header values, stdio `env` values and bearer tokens may be written as `env:NAME`: they are resolved from the server's environment when used, so the secret never has to be stored. Literal secrets are stored as given and always returned masked (`AIza…9x2Q`); sending back an empty or masked value keeps the stored one.

## Single process (built frontend)

```bash
cd web && npm run build && cd .. && cargo run -p oort-server -- --web-dist web/dist
```

## Single binary (embedded frontend)

`make build-release` builds `web/dist` and compiles it into `target/release/oort-server` (Cargo feature `embed-web`). The UI is chosen at startup: `--web-dist` if given, else the embedded copy, else none (API only).

The feature is off by default, so `cargo test` and backend work need no frontend build. Its handler tests run with `cargo test -p oort-server --features embed-web` after `web/dist` exists. Debug builds with the feature read `web/dist` from disk; only release builds embed it.

## Server configuration (command-line flags)

All server options are command-line flags (`oort-server --help`; `oort-server serve [FLAGS]` is the same). Environment variables are only read for OS conventions (`HOME`, `RUST_LOG`, …) and `env:NAME` secret references.

| Flag | Default | Meaning |
|---|---|---|
| `--addr <SOCKET_ADDR>` | `127.0.0.1:3000` | Listen address |
| `--db <URL>` | `sqlite://oort.db` | Database (sessions and configuration) |
| `--mcp-config <PATH>` | — | Optional `{"mcpServers": {"name": {"command": "...", "args": []} \| {"url": "...", "headers": {}, "bearerToken": "..."}}}` file, imported into the MCP server list at startup (existing names are left alone) |
| `--mcp-fold-threshold <TOOLS>` | `10` | MCP servers with more tools than this are reached [on demand](tools.md#on-demand-mcp-tools) in new sessions |
| `--workspace <PATH>` | `.` | Root directory for the built-in `list_dir` / `read_file` / `write_note` tools |
| `--web-dist <PATH>` | — | Serve the built frontend from this directory (overrides the embedded one) |
| `--public-url <URL>` | — | Fixed base URL browsers use to reach the server; the MCP OAuth redirect URI is `{public-url}/api/mcp/oauth/callback`. Unset, it follows each request (see [below](#http-and-https-on-one-port)) |
| `--tls-mode <MODE>` | `auto` | `auto`: HTTP and HTTPS on the same port. `required`: HTTPS, with plain HTTP redirected (308). `off`: HTTP only |
| `--tls-cert <PATH>` / `--tls-key <PATH>` | — | PEM certificate chain and private key (Let's Encrypt, mkcert, `tailscale cert`, …); give both or neither |
| `--tls-hosts <HOST>` | — | Extra names / IP addresses for the generated certificate (repeatable or comma-separated) |
| `--skills-dir <PATH>` | `~/.oort/skills`, `{workspace}/skills` | Directory scanned for `<skill>/SKILL.md` (repeatable; replaces the defaults) |
| `--worktree-dir <PATH>` | `~/.oort/worktrees` | Base directory for Git worktree sessions |
| `--plugin-dir <PATH>` | `~/.oort/plugins` | Directory of installed [plugins](plugins.md#plugins-43) |
| `--tray [auto\|on\|off]` / `--no-tray` | saved setting (`on` inside `Oort.app`) | Native system tray for this launch; bare `--tray` means `on` |
| `--web-fetch-allow-private` | off | Lets `web_fetch` reach loopback / private addresses |
| `--deliverable-max-bytes <BYTES>` | `52428800` | Largest file [delivered into a chat](tools.md#file-delivery) |
| `--present-allow-sensitive` | off | Lets `present_file` deliver files that look like secrets |
| `--tool-output-max-bytes`, `--tool-output-turn-bytes`, `--tool-output-cache-bytes` | see [below](tools.md#tool-output-limits) | Tool output budgets |
| `--auth-mode <MODE>` | from the flags below, else `none` | [Inbound authentication](#inbound-authentication): `none`, `password`, `token` or `proxy` |
| `--auth-password-hash <HASH>` / `--auth-password-hash-file <PATH>` | — | Argon2id PHC hash of the instance password (`oort-server hash-password`) |
| `--api-token <TOKEN>` / `--api-token-file <PATH>` | — | Fixed Bearer tokens (repeatable / one per line; ≥ 16 characters) |
| `--auth-proxy-header <HEADER>` | `Remote-User` in `proxy` mode | Identity header set by a trusted reverse proxy |
| `--trusted-proxies <IP_OR_CIDR>` | `127.0.0.1,::1` | Peers whose proxy header and `X-Forwarded-For` are believed (repeatable or comma-separated) |
| `--auth-session-ttl-days <DAYS>` | `30` | Sliding lifetime of a browser login |
| `--allow-unauthenticated` | off | Silences the warning about a non-loopback address without authentication |

Try MCP with the bundled mock server: `cargo build -p oort-mcp`, then add a `stdio` server with command `target/debug/oort-mcp-mock` and press *Test & Discover*.

Sessions created before the workbench keep working with `*_API_KEY` / `*_BASE_URL` environment variables.

## HTTP and HTTPS on one port

The listener peeks at the first bytes of each connection: a TLS handshake (`0x16 0x03`) is served over TLS (ALPN `h2` or `http/1.1`), anything else as plain HTTP (HTTP/1.1, or HTTP/2 with prior knowledge). So `http://127.0.0.1:3000` and `https://127.0.0.1:3000` both work. A client has 10 s to send its first bytes and finish the handshake. Handlers see `ConnectionScheme { is_tls }` in the request extensions. `GET /api/health` answers `{"status":"ok"}`. `SIGINT` / `SIGTERM` shut down gracefully; a second one forces the exit.

Without `--tls-cert`, a self-signed ECDSA P-256 certificate for `localhost`, `127.0.0.1`, `::1` and `--tls-hosts` is generated in `~/.oort/tls/` (`cert.pem`, `key.pem` with mode `0600`). Browsers warn until you accept or trust it. It is kept across restarts, and issued again with the same key when `--tls-hosts` changes or less than 30 days remain of its 825. If `cert.info` is deleted from that folder, the certificate and key there are used as they are. In `auto` mode a certificate that cannot be generated only disables HTTPS (with a warning).

Unless `--public-url` is given, the MCP OAuth redirect URI is built from the request that starts the authorization: the scheme from `X-Forwarded-Proto` (reverse proxy), else from the connection; the host from the `Host` header. A dynamically registered client is registered again when that URI changes; a manually configured `client_id` needs every URI you use registered with its authorization server.

## Inbound authentication

`crates/server/src/auth.rs` is an axum middleware on `/api/*` only: the UI shell, assets, manifest and service worker stay public so the login screen and PWA install work. With `--auth-mode none` (the default when no credential flag is given) every request passes; startup warns when the address is not loopback, unless `--allow-unauthenticated`.

A protected request is accepted with, in order: `Authorization: Bearer` (a `--api-token`, compared in constant time over SHA-256 digests, or an `oort_pat_…` token from `api_tokens`); in `proxy` mode, a non-empty `--auth-proxy-header` from a peer in `--trusted-proxies`; or the `oort_session` cookie (`HttpOnly; SameSite=Lax; Path=/`, `Secure` over HTTPS), looked up by SHA-256 in `auth_sessions` and slid forward at most once a minute. Cookie-authenticated `POST`/`PUT`/`PATCH`/`DELETE` must also pass the same-origin check the terminal uses (`Sec-Fetch-Site: same-origin`, or an `Origin` / `Referer` naming this server or `--public-url`). Anything else is `401 {"error", "code": "unauthorized"}`. Public: `/api/health`, `/api/auth/{status,login,logout}`, the MCP OAuth callback (guarded by its `state`) and `/api/acp/mcp/{token}` (its own secret).

`POST /api/auth/login` takes `{password}` (Argon2id, verified on a blocking thread) or `{token}`. Failures are counted per client address (the peer, or the right-most untrusted `X-Forwarded-For` entry behind a trusted proxy): after 3, each attempt waits 1, 2, 4… s (≤ 60 s); 10 within 15 minutes lock the address until the oldest one ages out. Locked attempts get `429` with `Retry-After`.

| Endpoint | Purpose |
|---|---|
| `GET /api/auth/status` | `{auth_required, authenticated, mode, methods}` (public) |
| `POST /api/auth/login` / `POST /api/auth/logout` | Start / end this browser's session |
| `POST /api/auth/logout-all` | End every login session |
| `GET /api/auth/config` | Mode, listen address, trusted proxies, TTL, and how this request was authenticated |
| `GET /api/auth/sessions`, `DELETE /api/auth/sessions/:id` | Login sessions (`current` marks this one) |
| `GET / POST /api/auth/tokens`, `DELETE /api/auth/tokens/:id` | Personal API tokens; `POST {name, expires_in_days?}` returns `token` once |

The web app checks `/api/auth/status` before mounting (`web/src/auth/AuthGate.tsx`). A wrapped `fetch` turns any other `/api` 401 into an `oort:unauthorized` event that swaps the app for the login screen, which stops all polling, SSE and sockets; a closed `EventSource` asks `/api/auth/status` before reconnecting. The hash route is untouched, so signing in returns to it.

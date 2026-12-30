# Tools, MCP and skills

[← Developer guide](../DEVELOPMENT.md)

What the model can call: Oort's built-in tool groups, MCP servers (connected up front, lazily or
on demand), skills, and the limits on what tool output may cost. Also how files get into and out
of a chat.

## Where the code lives

| Path | What it does |
|---|---|
| `crates/tools` | Built-in tool groups (self-config, plan/ask, memory, utilities, workspace) |
| `crates/mcp` | MCP client: stdio and Streamable HTTP, OAuth, elicitation, progress, tasks, skills extension |
| `crates/skills` | `SKILL.md` parser and `SkillRegistry` |
| `crates/sandbox` | Process sandbox for `run_command` |
| `crates/mcp/src/pool.rs, lazy.rs` | Shared and lazily connected MCP servers |
| `crates/mcp/src/proxy/` | On-demand MCP tools behind two meta tools |
| `crates/server/src/oauth.rs` | Browser side of MCP OAuth |
| `crates/server/src/elicitation.rs` | Questions of running MCP tools, answered from the chat |
| `crates/server/src/mcp_skills.rs`, `crates/storage/src/mcp_skills.rs` | Skills served by MCP servers and their approvals |
| `crates/server/src/session_tools.rs` | Per-session tools (`render_widget`, files, …) |
| `crates/server/src/deliverables.rs, attachments.rs, attachments/, save_attachment.rs, mentions.rs` | Files delivered to and attached in the chat, `@file` references |
| `crates/project-docs`, `crates/server/src/project_docs_api.rs`, `crates/storage/src/project_docs.rs` | Project knowledge base (#109): extraction, chunking, FTS5 index, `search_project_docs` / `read_project_doc`, `@doc` mentions |

## MCP protocol features

The client asks for revision `2025-11-25` (`oort_mcp::PROTOCOL_VERSION`; `2025-06-18`, `2025-03-26` and `2024-11-05` answers are accepted, anything else is used with a warning). `initialize` advertises `roots` (`listChanged`), `elicitation` (`form` and `url`) and `capabilities.extensions` (`io.modelcontextprotocol/skills`); the server's `capabilities.extensions` is read with `InitializeResult::extension`.

Server-initiated traffic goes to a `ServerHandler` that each transport runs off its reader (a question to the user can take minutes). The connection is shared by sessions through the pool, so requests and notifications are routed to the call they belong to: the request whose Streamable HTTP response stream carried them, the task named by `_meta["io.modelcontextprotocol/related-task"]`, the request named by a `progressToken`, or else the most recent call that can ask the user.

- **Elicitation** (`elicitation/create`, form and URL mode): the running call's `ToolContext::prompter` (`oort_agent::UserPrompter`) asks the user. In a session it is announced as the `elicitation_requested` event (kept in the live turn, so a reconnecting client still shows it), rendered as a form or a link next to the running tool, and answered with `POST /api/sessions/:id/elicitations/:request_id`; `elicitation_resolved` follows. Nothing of it enters the history: the answer goes back to the tool. An unanswered question is cancelled after 15 minutes or when the call is interrupted; calls without a prompter (the tool playground, subagents) decline.
- **Progress**: every `tools/call` carries `_meta.progressToken`; `notifications/progress` (and task status) become live tool output on the stream `progress`. A call times out only after `request_timeout` (60 s) without progress, task status or an open question.
- **Tool list changes**: `notifications/tools/list_changed` lists the tools again (`McpToolExecutor::generation` counts the changes). New sessions, folded and live servers behind `search_mcp_tools` / `call_mcp_tool`, and the mapping of a resumed session's frozen names see the new list; a session's frozen catalog — and its prompt prefix — never changes.
- **Tasks** (`2025-11-25`, experimental): a tool with `execution.taskSupport` `optional` or `required` on a server declaring `tasks.requests.tools.call` is called with `task: {ttl}`. The client then waits on `tasks/result` (which also carries the task's questions) while polling `tasks/get` at the server's `pollInterval`; status changes show as progress, a broken `tasks/result` is asked again, and cancelling sends `tasks/cancel`. Long calls therefore never hit the request timeout.
- **Local (stdio) servers**: on Unix each runs in its own process group, so what it starts goes with it (`npx` → `node` → a headless Chrome and its tabs). Closing one closes its stdin, waits 3 s for a clean exit, then sends `SIGTERM` to the group and `SIGKILL` 800 ms later; dropping it unclosed kills the group at once. A server that exits reports its last stderr lines in the error. The pool (`crates/mcp/src/pool.rs`) closes a stdio server unused for `STDIO_IDLE_TIMEOUT` (15 min) once nothing else holds it (sessions keep only a weak reference between calls, a running call a strong one); the next call starts it again.
- **Streamable HTTP**: after `notifications/initialized` a standalone `GET` event stream is kept open for messages the server sends on its own (list changes, questions) while nothing is in flight; `405` or another client error means the server has none, a dropped stream is reopened with `Last-Event-ID` and backoff. A response stream that breaks before its response is resumed with a `GET` carrying the last event id (up to 3 times).

## Skills served by MCP servers

A server declaring the skills extension (`io.modelcontextprotocol/skills`, SEP-2640) is read with `skills/list` when it connects (servers with approved skills are connected at startup). Its skills are listed in Settings → Skills under *From MCP servers*; none is offered to sessions until the user reviews and approves it. An approval (`mcp_skill_approvals`) is bound to the skill's files — every `uri`, `digest` and `size`, hashed as `McpSkill::fingerprint` — so when the server serves different files the skill is held back as `changed` until approved again. `"dynamic"` skills cannot be bound to their content and are not loaded. An approved skill's `SKILL.md` is read with `resources/read`, verified against its size and SHA-256 digest, checked against the listed frontmatter, and joins the skill registry as `<server>:<skill>` (id `mcp:<server id>:<skill>`, `allowed_tools` dropped). Supporting files are not fetched ahead: the model reads them as `skill://` resources.

## MCP OAuth 2.0

Set a Streamable HTTP server's auth to `oauth` (optionally with `client_id`, `client_secret` and `scopes`) and press the OAuth connect button. The server follows the MCP Authorization spec: the `401`'s `WWW-Authenticate` points to the protected-resource metadata (RFC 9728), which names the authorization server (RFC 8414); the client is registered dynamically (RFC 7591) or the configured one is used; the code flow uses PKCE `S256` and the `resource` indicator (RFC 8707). Tokens live in `mcp_oauth_tokens`, are never returned by the API, and are refreshed shortly before expiry and after a `401`; if refreshing fails the server shows `auth_required`.

## Skills

A skill is a `SKILL.md` with YAML frontmatter (`name`, `description`, optional `allowed_tools`, `tags`) and Markdown instructions, read from the skill directories or created in the UI (stored in SQLite; a database skill shadows a file skill with the same name). A session freezes only the sorted `name: description` index of its skills into the system prompt; the model fetches a body with the read-only `load_skill` tool, and the user can type `/<skill> …` to append it to their message. Bodies therefore never enter the cached prefix, and editing a skill never rewrites a session. `load_skill` resolves names against the live registry (not the creation-time set), so a skill saved or edited mid-session is loadable at once; `search_skills {query?, limit?}` lists the current library by name, description and tags.

## Builtin tools

Sessions (and presets) choose builtin tool groups at creation; their tools are frozen with the session's catalog like MCP tools. Domain tools stay in MCP.

| Group | Tools | Notes |
|---|---|---|
| `self_config` | `save_skill`, `configure_mcp_server` | always ask, even under *auto all*; the result is usable in the same session through [live discovery](#live-discovery-of-skills-and-mcp-servers) |
| `core_ux` | `update_plan`, `ask_user`, `propose_plan` (+ `render_widget`) | `propose_plan` waits for a [plan review](sessions.md#plan-and-act-mode-201). `ask_user` pauses like an approval and its answer becomes the result (survives restarts) |
| `memory` | `memory_save`, `memory_search` | SQLite FTS5 with trigram tokens (works for Japanese/Chinese); searched on demand, never injected into prompts. Agents only see enabled memories their bot may read (`bots::MemoryPolicy`); `memory_save` records the session and tool call it came from, returns `{status, id, title, category}` (the chat shows a "Remembered" chip) and refuses to update a memory the user edited unless `user_requested: true`. A [private chat](sessions.md#private-chats-278) only gets `memory_search` |
| `utilities` | `current_time`, `web_fetch`, `view_image`, `web_search` | `web_fetch` converts HTML to Markdown, follows redirects and refuses private addresses; `view_image` shows the model one picture from a URL or a workspace file (see below); `web_search` (see below) |
| `subagent` | `spawn_subagent` | see below |
| `workspace` | `read_file`, `search_in_file`, `glob`, `grep_files`, `write_file`, `edit_file`, `save_attachment`, `run_command` | only with a `workspace_root`; paths cannot escape it (`..`, symlinks); writes and edits show a diff; `edit_file` takes `edits` for one file, each replacing a unique `old_text` (or all with `replace_all`), applied in order as one diff and only if all of them match; `glob` and `grep_files` are read-only, honor `.gitignore`, and skip `.git`, symlinks and (`grep_files`) binary files; `run_command` asks unless an allow rule, an offline sandbox or `auto_all` approves it (`auto_all` never approves `sandbox: false`), has a timeout and is killed with its process group on interrupt |
| `session_control` | `list_sessions`, `wait_session`, `send_message`, `create_session`, `stop_session` | other Oort sessions of the same project; a session made by `create_session` has no `create_session` and `stop_session` (see [Messages between sessions](sessions.md#messages-between-sessions-230-320)). A [private chat](sessions.md#private-chats-278) has none of them |

## On-demand MCP tools

A new session folds every attached MCP server that has more than `--mcp-fold-threshold` tools (default 10): its schemas are left out of the request, and the model reaches them through two meta tools.

- `search_mcp_tools {query, server?, limit?}`: a local keyword search over tool names, descriptions and server names. It returns up to 10 matches (default 5), each with its full `inputSchema`.
- `call_mcp_tool {server, tool_name, arguments}`: validates `arguments` (omitted, `null` or blank means `{}`) against that schema and runs the tool. Unknown, unattached or disabled targets and mismatching arguments are answered with an error without asking for approval. Everything else (approval policy, read-only scheduling, usage ledger) applies to the target as `{server}__{tool_name}`; output limits and interrupts work as for any tool.

The system prompt ends with a list of the folded servers and how to use them. Which servers are folded is fixed at creation, so the request's tools and system prompt do not change during a session, and sessions created before this feature keep listing everything. Subagents can only run read-only targets.

Small attached servers (at most `--mcp-fold-threshold` tools) are still listed directly as `{server}__{tool}`: the model calls them without a search round trip, and stored sessions' frozen catalogs keep naming them that way, so this path stays.

## Improving skills in a chat (#265)

`save_skill` (`crates/tools/src/builtin/save_skill.rs`) creates an app skill or changes one. A change names the version it was made for (`base_version`, which `load_skill` shows) and gives either a whole `body` or `edits`, exact replacements whose `old_text` must occur once; fields left out stay as they are. `DynamicApproval` checks the call first, so the user is only asked about one that can be saved, and saving fails if the skill changed while the card was open. The card shows a diff, changes to `allowed_tools`, and whether the new skill would hide a file skill with its name.

**When it is proposed.** Sessions that offer `save_skill` get a short static policy in their frozen prompt (`save_skill::POLICY`): propose a fix after the user corrected a skill's procedure, or a new skill for a reusable procedure, once, at the end of the task. There is no background analysis and no extra model call. It is left out of sessions made by schedules and triggers, where nobody can approve, and when `suggest_updates` (Settings → Skills) is off. External agents do not get `save_skill`.

**History.** The `skills_keep_version` trigger copies the replaced row to `skill_versions` whenever a skill's content changes, whether from the UI, `save_skill` or a configuration import. Restoring a version saves it again as a new one. Deleting a skill deletes its history, and configuration exports leave the history out.

## Live discovery of skills and MCP servers

Every new session that has tools (builtin tools, a tool group, skills or MCP servers) gets the fixed tools `search_skills`, `load_skill`, `search_mcp_tools` and `call_mcp_tool` in its frozen catalog. They read the live state when called, so skills and MCP servers added or changed after the session started (in Settings or with `save_skill` / `configure_mcp_server`) are usable in that session without a new one. Their definitions never change, so `system_prompt` and `frozen_tools` stay byte-identical (`sessions_prefix_immutable`) and the prompt cache is unaffected: everything new arrives as tool results at the tail of the history.

- `search_mcp_tools` covers the session's folded servers and every MCP server enabled now (except those the session lists directly, which it calls by name). Live servers are re-read from the configuration on each use; a changed record connects afresh through the shared pool, with its per-server lock, timeouts and failure backoff.
- `call_mcp_tool` resolves its target before approval exactly as for folded servers: policies, `ALWAYS_ASK`, approval cards, scheduling and the usage ledger see `{server}__{tool_name}`. A server deleted or disabled since is answered with an error naming the enabled ones; the history stays intact.
- Presets stay new-session-only: they define the initial prompt and catalog.

## Tool output limits

No tool result (builtin, MCP or otherwise) enters the history above a byte budget. The engine (`oort_agent::output`) applies it after the tool and its hooks:

| Limit | Default | Flag |
|---|---|---|
| One result | 32 KiB, and at most 25% of the free context window | `--tool-output-max-bytes` |
| All results of one assistant message (large ones share it equally) | 64 KiB | `--tool-output-turn-bytes` |
| Full output kept for later reading | 8 MiB | `--tool-output-cache-bytes` |

An oversized result is stored with the session (deleted with it). The model gets the head (~60%) and tail (~40%) of text, or a structural outline of JSON, and reads the rest with `read_tool_output`: `json_path` (RFC 9535) with `fields` and `max_items`, `schema_path`, `grep`, or `offset` / `limit`. Every catalog with a tool other than `render_widget` includes it; sessions created before it have it only if their frozen catalog already did. A fork also reads the outputs cached by the sessions it was forked from; they are deleted with the session that cached them. `web_fetch` and `run_command` return their text whole and are shortened like any other tool; they only stop holding more than 8 MiB in memory (`run_command` keeps the head and tail). The tool card offers the full output, and Inspector → Logs shows a `tool_output_truncated` event.

## Attached files

Any file can be pasted, dropped or picked in the composer and when editing a message (#270), 6 per message. `POST /api/attachments` streams each one to a temporary file (`upload-*.part` in the attachment directory; leftovers are swept at startup) and types it by content: PNG, JPEG, WebP, GIF and PDF by signature, UTF-8 as text (`text/plain` when the name says nothing), the rest by signature, then name, then `application/octet-stream`. Images and PDFs are limited to 10 MB, everything else to 100 MB. Downloads are streamed too.

`AttachmentModel` (`crates/server/src/attachments/model.rs`) decides what a request carries on its own copy of the messages: images and PDFs as Base64, the first 256 KiB of a text, and for any other file only a note:

```text
[Attached file: attachment_id=…, filename="trace.tar.gz", media_type=application/gzip, size=8421376 bytes. Use save_attachment to copy it into the workspace.]
```

The note is built from immutable columns, so earlier turns keep their bytes. When the request's tools do not include `save_attachment` (no workspace, or a catalog frozen before the tool existed) it says that the file cannot be opened; `SessionDetail.can_open_files` tells the composer to say so before sending.

`save_attachment {attachment_id, path, root?, overwrite?}` copies an attachment of the same session into a local, SSH or remote node root, streamed and atomic. It has `write_file`'s path checks, read-only roots, Plan Mode and approvals, keeps an existing file unless `overwrite` is true, and never unpacks anything: that is `run_command`'s job.

## File delivery

A session with the `workspace` tool group has `present_file {path, caption?, display?}` (`auto`, `inline` or `card`). It copies a file of the workspace into the content-addressed attachment store (`attachments.direction = 'assistant'`) and returns its id, name, MIME type and size; the history holds only that. The copy is a snapshot, so later edits or deletion do not change the card. Sessions created before the tool existed keep their frozen catalog, and subagents cannot deliver.

The path must resolve (symlinks included) to a regular file inside the workspace. Environment files, private keys, credential stores and `oort.db*` are refused. The MIME type comes from the magic bytes, then the name; DOCX, XLSX and PPTX are told apart from ZIP archives by their entries.

Images, audio and resource blobs returned by MCP tools are stored the same way. The result text keeps its placeholder and gains one `<oort_attachment>{…}</oort_attachment>` line per file (at most 10).

### Web search

`web_search {query, max_results?, include_images?}` (read-only, `crates/tools/src/builtin/web_search.rs`, #262) returns up to 10 (default 5) results as `title / URL / snippet` lines, to read on with `web_fetch` or `view_image`. With `include_images: true` an `[Images]` section follows with up to 10 real `image_url`s (plus a thumbnail and the page when known), for `media_cards` (`web_search_images.rs`): Tavily's `include_images`, Brave's `/res/v1/images/search`, Serper's `/images`, Google's `searchType=image`, SearXNG's `categories=images`; DuckDuckGo says it has none. A failed image search keeps the web results. Its backend is the application's setting (`web_search_settings`, migrations 0056 and 0058; `GET/PUT /api/settings/web-search`), read at every call so a change applies to running chats:

| Provider | Backend |
|---|---|
| `auto` (default) | SearXNG when `base_url` is set, else `TAVILY_API_KEY`, else `BRAVE_SEARCH_API_KEY` / `BRAVE_API_KEY`, else `SERPER_API_KEY`, else `GOOGLE_SEARCH_API_KEY` with a Search Engine ID from the environment, else DuckDuckGo |
| `duckduckgo` | No key: parses `html.duckduckgo.com`. When it answers with a challenge or an error, the tool says so and names the other backends |
| `tavily` | `POST https://api.tavily.com/search`, bearer key |
| `brave` | `GET https://api.search.brave.com/res/v1/web/search`, `X-Subscription-Token` |
| `searxng` | `GET {base_url}/search?format=json`: only that configured host, which may be private (self-hosted); redirects are not followed |
| `serper` | Google results: `POST https://google.serper.dev/search` `{q, num}`, `X-API-KEY` (`SERPER_API_KEY` when no key is set); `organic`, after an `answerBox` that has a link |
| `google` | Google Custom Search JSON API: `GET https://www.googleapis.com/customsearch/v1?key&cx&q&num` (`num` at most 10); key from the setting or `GOOGLE_SEARCH_API_KEY`, `cx` from `search_engine_id` or `GOOGLE_SEARCH_ENGINE_ID` / `GOOGLE_CSE_ID`. Request errors leave the URL (and its key) out |
| `disabled` | New catalogs leave the tool out |

`api_key` is a literal or `env:NAME`, masked in responses (`secret::mask`); a masked or empty key sent back keeps the stored one, `clear_api_key: true` removes it. A new session gets the tool with the `utilities` group unless the setting is `disabled` or its provider's own server-side `web_search` is on (the session's `enabled_server_tools`, else the provider's `default_server_tools`), so a model never sees two search tools; a frozen catalog keeps whatever it had. `POST /api/settings/web-search/test` runs one search with the saved settings or with unsaved ones in the body.

### Pictures the model looks at

A tool result can carry pictures for the model (`ToolResult.images`, not serialized when empty, so text-only histories and request bytes are unchanged). `view_image {url | path, root?}` takes exactly one source: a URL goes through `web_fetch`'s SSRF checks and redirects, a path through the workspace's confinement (local or SSH). `web_fetch` answers an `image/*` response the same way, and `read_file` does for a `.png`, `.jpg`, `.jpeg`, `.webp` or `.gif` path. The bytes must be a PNG, JPEG, WebP or GIF by signature and at most 5 MB. An MCP tool's PNG/JPEG/WebP/GIF image (at most 5 MB, 4 per result) is shown to the model too, besides being delivered.

The host stores each picture in the attachment store (`DeliveringExecutor`), so the history holds `ImageSource::Attachment`; `AttachmentModel` inlines it as Base64 on each request's copy. Anthropic gets a `tool_result` whose content is `[text, image…]`, the Responses API a `function_call_output` whose output is `[input_text, input_image…]`, Gemini a `functionResponse` with inline `parts`, and Chat Completions (whose `tool` messages are text only) one `user` message of `image_url` parts after the run of tool messages. The context breakdown counts the pictures as tool output, and compaction summaries name them. The tool card shows them as thumbnails.

`GET /api/attachments/:id` always sends `nosniff`, a CSP and `Content-Disposition: attachment`; `?inline=1` shows PNG, JPEG, GIF, WebP, audio, video and PDF in place (never SVG or HTML). Byte ranges are supported. Deleting a session keeps the files a fork still refers to.

The web client picks a preview from `web/src/components/attachments/registry.ts`; anything it does not list gets a download card.

Text and code (including SVG and HTML, shown as source) open in a viewer that fetches the file and renders it as text. Over 512 KiB it is only downloaded; over 100 KiB, or with a line over 5,000 characters, it is not highlighted.

CSV, TSV, Markdown, Mermaid, HTML and SVG deliverables up to 2 MiB also have *Open in Canvas* (#41), which shows them rendered in the Canvas pane.

XLSX and DOCX open in a side pane beside the chat, in the slot the Canvas, Inspector and Changes panes share (L3). Its code and parsers are separate chunks, downloaded the first time a document is previewed; files over 25 MiB are only downloaded.

- A workbook is read in the browser (`web/src/components/attachments/office/xlsx.ts`, with `fflate` for the ZIP): sheet tabs (hidden sheets in italics, chart sheets left out), shared and inline strings, numbers, booleans, and dates, times and percentages by their number format, in the 1900 or 1904 date system. Formulas show their cached values; styles, merged cells and charts are not shown. The first 1,000 rows and 52 columns are shown, and the parts read may unpack to at most 128 MiB. A first row of text is taken as column titles; clicking a title sorts by that column (ascending, descending, off).
- A document is converted to HTML by `mammoth` (its browser build, loaded only for DOCX) with external files disabled. Only `http(s)`, `mailto` and in-document links and embedded raster images are kept. It is shown in an iframe whose `sandbox` allows nothing but opening links in a new tab, under the CSP `default-src 'none'; img-src data:; style-src 'unsafe-inline'`.
- PPTX stays a download card.

## Project knowledge base (#109)

A project can hold reference documents that do not belong in a repository: Markdown, plain text (`.txt`, `.rst`, `.json`, `.yaml`, `.toml`, `.csv`, …), HTML (converted with the `web_fetch` HTML-to-Markdown extractor) and PDF (`pdf-extract`; image-only PDFs end in `error`). Uploads are deduplicated by SHA-256 per project, extracted and chunked in the background: Markdown splits at `#`–`###` headings, PDF by page, plain text by line ranges, and sections larger than ~1,200 characters into overlapping windows (~150 characters) at paragraph, line or sentence boundaries. Chunks keep a `locator` (`Page 12`, `## Auth Flow`, `Lines 1–40`), offset and token estimate, and are indexed in `project_doc_chunks_fts` (FTS5, `trigram` tokenizer, so English, Japanese, Korean and Chinese all match by substring; terms shorter than three characters fall back to a bounded substring scan). A restart fails documents left `indexing`.

A session created in a project that has ready documents freezes a `<documents>` manifest (id, filename, title, kind, chunk count; never contents) inside `<project>`, and two read-only tools: `search_project_docs {query, document_id?, limit?}` (BM25-ranked snippets) and `read_project_doc {document_id, chunk_start?, chunk_count?}` (≤ 8 chunks per call). Both are scoped to the session's project; subagents inherit them; sessions created before the project had documents do not get them. `@doc:<filename>` in the composer adds a `<referenced_project_doc>` block: with the tools, a pointer with the document's outline; without them (external agents, older sessions), the text inlined up to 48 KiB.

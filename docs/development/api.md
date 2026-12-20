# HTTP API

[← Developer guide](../DEVELOPMENT.md)

Every route is under `/api`. Requests and answers are JSON; streams are Server-Sent Events. The
JSON contract is in `crates/server/src/api.rs` and `config_api.rs` and is mirrored by the types in
`web/src/types` and the clients in `web/src/api`. The API has no login of its own: put it behind
a reverse proxy that only forwards `/api/webhooks/` if the server is reachable from the
internet. Feature pages list their own routes too ([plugins](plugins.md),
[automation](automation.md), [notifications](notifications.md), [external agents](external-agents.md)).

## API

| Endpoint | Purpose |
|---|---|
| `GET / POST /api/providers`, `GET / PUT / DELETE /api/providers/:id` | Provider CRUD (`kind`: `openai` = Responses API, `openai_compatible` = Chat Completions with `base_url`, `anthropic`, `gemini`, `mock`) |
| `POST /api/providers/:id/models`, `POST /api/providers/models` | Model ids the provider offers (body may carry unsaved changes) → `{models}`; 502 with the reason when listing fails |
| `POST /api/providers/:id/openrouter/providers`, `POST /api/providers/openrouter/providers` (`?model=author/slug`) | OpenRouter providers only: the routing candidates from `{base_url}/providers` and, with a model, its endpoints from `{base_url}/models/{author}/{slug}/endpoints` → `{providers: [{slug, name}], endpoints: [{provider_name, tag?, quantization?}]}`. Public listings fetched without the key and cached 5 minutes; a model that is not listed gives empty `endpoints`; 400 for other vendors, 502 when the list fails |
| `POST /api/providers/:id/test`, `POST /api/providers/test` | Connectivity test (`list_models`; `{"ping": true}` adds a 1-token chat). Body may carry unsaved changes. → `{ok, latency_ms, model_checked, model_found, models, error}` |
| `GET / POST /api/mcp-servers`, `GET / PUT / DELETE /api/mcp-servers/:id` | MCP server CRUD (`streamable_http` with `url`/`headers`/`auth`, or `stdio` with `command`/`args`/`env`) |
| `POST /api/mcp-servers/:id/test`, `POST /api/mcp-servers/test` | Fresh connection: `initialize` + `tools/list` → `{ok, latency_ms, server_info, tools: [{name, description, read_only, input_schema}], error}`. `?timeout_secs=` (5–180, default 15) is the wait per request, longer for a first `npx` / `uvx` start; a stdio server that exits adds its last stderr lines to `error` |
| `POST /api/mcp-servers/:id/tools/call` | Tool playground, no LLM: `{tool_name, arguments, timeout_ms?}` → `{ok, latency_ms, is_error, content, structured_content, text, error}` |
| `GET / POST /api/presets`, `GET / PUT / DELETE /api/presets/:id` | Agent templates (provider, model, system prompt, MCP servers, skills, built-in tools, approval policy). A preset with `is_bot` is a named Bot (#256): `display_name`, `avatar_kind` (`emoji`\|`icon`\|`image`) / `avatar_ref` (at most 192 KB; an `image` ref must be an http(s) URL, an `/api/` path or a PNG, JPEG, WebP or GIF base64 data URL, never SVG: 400 otherwise), `bio`, `memory_scope` (`global`\|`bot_only`\|`custom`), `allowed_mcp_servers` / `allowed_tools` (server-enforced caps, `null` = no cap), `sort_order`; `pending_review` holds a proposal staged by an external agent and can only be cleared (`null`). `workspace_roots` (`[{path, alias?, is_primary, read_only}]`, absolute paths, no repeats, exactly one primary after normalization) lists the folders a session without a Project mounts as named roots when it has the `workspace` group (several folders, or a read-only one; aliases default to the folder name); `workspace_root` follows the primary one. Sending only `workspace_root` keeps the folders while it is unchanged and goes back to one folder otherwise; presets stored before have `workspace_root` as their only (primary) folder |
| `PUT /api/desktop/ui-mode` | `{ui_mode: "everyday"\|"workbench"}`: saves only the interface mode in `desktop_settings` (#255); `PUT /api/desktop` keeps it when the body leaves it out |
| `POST /api/mcp-servers/:id/oauth/start` | Discovery + client registration + PKCE → `{authorization_url, state}` (open it in a popup) |
| `GET /api/mcp/oauth/callback` | Authorization redirect target: validates `state`, exchanges the code, posts `{type: "oort-oauth", server_id, ok}` to the opener |
| `GET /api/mcp-servers/:id/oauth`, `POST /api/mcp-servers/:id/oauth/disconnect` | Connection status (no secrets) / forget the tokens |
| `GET / POST /api/skills`, `GET / PUT / DELETE /api/skills/:id`, `POST /api/skills/reload` | Skills (file skills `file:<name>` are read-only) and directory rescan; `user_invocable`, `argument_hint`, `execution_mode`, `subagent_profile` |
| `GET /api/mcp-skills?refresh=` | Skills MCP servers offer: `{skills: [{server_id, server, uri, name, description, fingerprint?, status: approved\|pending\|changed\|dynamic\|invalid, skill_name?, error?}], errors?}`; `refresh=true` connects every enabled server first |
| `GET /api/mcp-skills/preview?server_id&uri` | The verified `SKILL.md` to review: `{uri, text, fingerprint}` |
| `POST /api/mcp-skills/approve`, `POST /api/mcp-skills/revoke` | `{server_id, uri, fingerprint}` (the reviewed files; `409` if they changed) / `{server_id, uri}` → the updated list |
| `GET / POST /api/schedules`, `PATCH / DELETE /api/schedules/:id`, `POST /api/schedules/:id/run`, `GET /api/schedules/:id/runs`, `POST /api/schedules/preview` | Schedules (#53), run now, history, next runs of a cron expression; `notify_policy` is `always` (default), `only_on_change` or `silent` (#258) |
| `POST /api/sessions/:id/draft-schedule` | A schedule drafted from the chat (#258): `{name, prompt, cron_expr, notify_policy, session_mode, preset_id?, provider_id?, model?, project_id?, workspace_root?}`; nothing is saved; 400 for an empty chat |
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
| `GET /api/sessions/:id/context-providers`, `POST /api/sessions/:id/context/resolve` | `@prefix:` context providers of active plugins (#252), and resolving one mention `{mention, refresh?}` for a preview or a re-fetch (see [plugins](plugins.md#context-providers-252)) |
| `POST /api/sessions/:id/read` | Clears the unread mark of an unattended run and reads the session's notifications |
| `GET /api/memories?q=&tag=&scope=&category=&enabled=&bot=&limit=`, `POST /api/memories`, `GET / PUT / DELETE /api/memories/:id` | Memory Notebook (#257): full-text search over every memory, unfiltered; `bot` keeps what that bot can read. A memory has `category` (`preferences`\|`routines`\|`people`\|`places`\|`work`\|`general`), `scope_type` (`global`\|`bot_only`\|`selected_bots`) with `allowed_bot_ids`, `enabled`, provenance (`source_session_id`, `source_message_id` = the saving tool call) and `updated_by` (`user`\|`agent`). Editing its title, content, tags, category or scope here sets `updated_by: user`, which locks it against agent overwrites |
| `GET /api/commands`, `POST /api/commands/run` | Slash commands (`{session_id?, name, arguments?}` → `{message, effect: {navigate_session?, download?}}`) |
| `GET /api/projects/:id/documents` | Project knowledge base (#109) → `{documents, usage: {bytes, chunks, documents}, limits: {max_document_bytes, max_project_bytes}}`; `status` is `indexing`, `ready` or `error` |
| `POST /api/projects/:id/documents?allow_secrets=1` | Multipart upload (`files`, ≤ 25 MB each, ≤ 100 MB per project) → 202 `{documents, duplicates}`; deduplicated by SHA-256, indexed in the background. Secret-looking names (`.env`, `*.pem`, `*.key`, …) get 409 unless `allow_secrets` is set |
| `POST /api/projects/:id/documents/notes` | `{title, content}`: a Markdown note → 202 `{documents, duplicates}` |
| `POST /api/projects/:id/documents/search` | Dry-run search `{query, document_id?, limit?}` → `{hits: [{document_id, filename, chunk_index, locator, snippet, highlights, score}]}` |
| `GET /api/projects/:id/documents/:doc_id/chunks?start=&count=` | Preview of the indexed chunks → `{document, chunks}` |
| `DELETE /api/projects/:id/documents/:doc_id` | Remove a document with its chunks and FTS entries (cancels indexing) |
| `GET /api/sessions/:id/children` | Subagent sessions of a session |
| `GET /api/sessions/:id/tool-outputs/:output_id` | Cached full text of a truncated tool result |
| `GET /api/sessions/:id/canvas/file?path=&root=&etag=` | A live canvas file (`render_canvas(path=…)`) resolved in the session's workspace like the tool does → `{root, path, etag, size_bytes, content?}`; `content` is left out when `etag` is unchanged; 400 for paths outside the workspace, secret files, non-UTF-8 or files over 2 MiB |
| `POST /api/sessions` | Create from `acp_agent_id` (an external ACP agent, with optional `acp_config` and `acp_mode`; whatever they leave out starts from the agent's `default_model`, `default_thought_level` and `default_mode`), or from `preset_id` and/or `provider_id`, `model`, `mcp_server_ids`, `skill_ids`, `builtin_groups`, `workspace_root`, `widgets`, `visuals`, `builtin_tools`, `system_prompt`, `approval_policy` (`auto_all` / `auto_readonly` / `always_ask`), `max_context_tokens`, `max_tokens`, `title`, `message` |
| `GET /api/sessions` | List sessions. A session made from a Named Bot carries `bot: {id, name, display_name?, avatar_kind?, avatar_ref?}` (from its frozen `memory.bot_id`; left out once the bot is deleted), here and in the session detail |
| `GET /api/sessions/:id` | Snapshot: raw history, active view, checkpoints, pending approvals, usage with per-call `ttft_ms`, `latency_ms` and a request summary (sizes and prefix hashes) |
| `PATCH /api/sessions/:id` | `{title?, approval_policy?, reasoning_effort?, model?, acp_mode?, acp_config?}` (applies to a running loop immediately; the thinking level and model change the next request only, never the history; `model` switches within the session's provider) |
| `PATCH /api/sessions/:id/mode` | `{mode: "act" \| "plan"}` → session detail; also sent as a `session_mode_changed` event. 409 for subagents and external agents without a plan mode |
| `POST /api/sessions/:id/plan-review/:call_id/resolve` | `{decision: "approve" \| "revise" \| "cancel", steps?, step_notes?, skipped_step_ids?, verification_commands?, overall_note?, approval_policy?, create_worktree?, clear_context?}`: answer a pending `propose_plan` call → session detail |
| `POST /api/sessions/:id/handoff/preview` | `{target_protocol, target_preset_id?, target_provider_id?, target_agent_id?, mode: "distilled" \| "fast", worktree_mode: "takeover" \| "fork_worktree", plan?}` → `{packet_markdown, estimated_tokens, token_budget, workspace_summary, branch, dirty_files_count, mode, fallback_reason?}` |
| `POST /api/sessions/:id/handoff` | The target and `worktree_mode` as above, the edited `packet_text`, and `target_model?, reasoning_effort?, acp_config?, approval_policy?, carry_uncommitted?, start_goal?, stop_source_process?, plan?` → `{session, goal_error?}` |
| `POST /api/sessions/:id/handoff/return/preview`, `POST /api/sessions/:id/handoff/return` | Draft the delivery to the parent; deliver it (`{return_text, delivery_mode: "send_now" \| "prefill_composer", stop_child_process?}`) and give the workspace back |
| `POST /api/sessions/:id/handoff/reclaim` | Take the workspace back without a delivery; 409 while the other session works |
| `POST /api/sessions/:id/title/regenerate` | Generate the title again (a rename made meanwhile wins) |
| `POST /api/sessions/:id/refresh-prefix` | "Refresh tools & prompt": rebuild an idle native session's frozen prefix from its bot, project, MCP servers, builtin tools, skills and stickers as they are now. `{changed, prompt_changed, added_tools, removed_tools, updated_tools, prompt_kept, detail}`; nothing is written when nothing changed. 409 while the session works or is halted, and for ACP / Codex app-server sessions and subagents |
| `POST /api/sessions/:id/side-ask` | `{selection, message_excerpt?, question?}`: explain selected text with the session's model, streamed as SSE (`delta` with `text`, then `done` or `error`). No tools, thinking off; nothing is written to the session, only the call's cost is recorded |
| `DELETE /api/sessions/:id` | Stop the loop and delete the session with its history |
| `GET /api/sessions/:id/export` | Debug JSON: metadata, settings, frozen prompt and tools, raw history, compactions, LLM call metrics (no secrets) |
| `GET /api/sessions/:id/events` | SSE: `hello` (status + in-progress turn), then `agent` (including `title_updated`, `tool_args_delta`, `tool_call_draft` and `tool_output_truncated`) / `widget` / `loop_exited` / `session_updated` / `deleted` / `lagged`. Ids are `{boot}:{seq}`; reconnecting with `Last-Event-ID` replays missed events (`hello.resumed`), otherwise the client refetches the snapshot |
| `POST /api/sessions/:id/elicitations/:request_id` | Answers a running MCP tool's question (`elicitation_requested`): `{"action":"accept","content"?:{…}}`, `{"action":"decline"}` or `{"action":"cancel"}` → `204`; `404` once it is no longer open |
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
| `GET /api/settings/web-search`, `PUT /api/settings/web-search` | The built-in `web_search` backend (#262): `{provider: auto\|duckduckgo\|tavily\|brave\|searxng\|serper\|google\|disabled, api_key (masked), api_key_source, base_url, search_engine_id}` (`search_engine_id` is Google Custom Search's `cx`; empty removes it); a masked or empty `api_key` keeps the stored one, `clear_api_key: true` removes it |
| `POST /api/settings/web-search/test` | One search with the saved settings (or unsaved ones in the body, `query?`) → `{ok, backend, results, error}` |
| `GET /api/apps/preflight?runtime=npx\|uvx&chrome=bool` | Whether a local connector can start here: `{ok, runtime: {found, path, install_url}, chrome?: {…}}` (Chrome / Chromium on `PATH` or in its usual install place) |
| `PUT /api/approval-reviewer` | Update optional `ToolApprovalReviewer` settings (`enabled`, `kind`, `provider_id?`, `model?`, `endpoint_url?`, `max_arg_bytes`) |

# Sessions and the agent loop

[← Developer guide](../DEVELOPMENT.md)

A session is one conversation with its own frozen system prompt, tool catalog and configuration.
This page covers how a session is named and configured, what happens when the model or a tool
fails, how subagents and `/` commands work, Plan and Act mode, and how a tool call goes through
approval. The loop itself is `oort-agent`; the server's side of it is `manager/`.

## Where the code lives

| Path | What it does |
|---|---|
| `crates/agent` | The loop (`Agent::step`, `run_loop`), state, compaction and the traits it runs over |
| `crates/server/src/manager/` | Creating, running, forking and viewing sessions |
| `crates/server/src/title.rs` | Session titles |
| `crates/server/src/subagent.rs` | Subagents |
| `crates/server/src/commands.rs` | `/` commands |
| `crates/server/src/plan_mode/` | Plan and Act mode and plan reviews |
| `crates/server/src/approval.rs, approval_state.rs`, `crates/approval-rules`, `crates/reviewer` | The approval pipeline |

## Session titles

A new chat is named automatically, without touching the conversation's requests (so the prefix cache is unaffected):

1. A `deepseek` provider is asked for a native title (`"title": {"enabled": true}`) with the first request only.
2. Otherwise (or when DeepSeek returns none), one small background request after the first turn: its own system prompt, no tools, thinking off, 64 output tokens, 15 s.
3. If that fails, the start of the first message.

A title the user types (or passes to `POST /api/sessions`) is never replaced (`title_source = 'manual'`), and subagent sessions are not named. The sidebar menu can regenerate a title. The offline mock provider goes straight to step 3.

## Frozen tools and configuration changes

A session's system prompt and tool catalog are frozen (sorted) when it is created, and never derived again, so the provider prefix cache stays valid. Editing, renaming or deleting an MCP server only affects new sessions: an existing session always sends its frozen catalog, served by whatever connection is live; a tool that no longer exists answers with an error result. Deleting a provider makes its sessions read-only (they cannot run again).

"Refresh tools & prompt" (`POST /api/sessions/:id/refresh-prefix`; the chat header's More menu or phone sheet, the Inspector, the command palette and `/refresh`, each behind a confirmation that warns about the cache) derives an idle native session's prefix again on request. `manager/prefix.rs` builds a prefix for creation and refresh alike: new sessions store their creation choices as `config.prefix_source`, read again over the session's bot or preset as it is now; the session's own folders, worktree, provider, model and mode stay. Older sessions use their bot (`memory.bot_id`) if it still exists, else what they already use, and keep their prompt (`prompt_kept`). The rebuild is deterministic (name-sorted, canonical catalog; the sticker palette is seeded by the session id), so when nothing changed nothing is written and the cache stays; otherwise an idle loop is stopped, the prefix stored, and the next turn pays once for a fresh prompt cache. The history is untouched.

## Thinking level and provider defaults

Providers carry generation defaults: `defaults: {reasoning_effort, temperature, max_output_tokens, context_window, timeout_secs}`. `reasoning_effort` is provider-neutral (`default`, `off`, `minimal`, `low`, `medium`, `high`, `xhigh`, `max`) and is resolved session → preset → provider. It is a request parameter outside the cached prefix, so a chat can change it mid-conversation. `context_window` sets the compaction threshold of new sessions; `timeout_secs` is a per-read timeout. Optional, omitted when unset: `top_p` (0–1), `prompt_cache_ttl` (`5m` / `1h` for Anthropic `cache_control`, `24h` for OpenAI `prompt_cache_retention`) and `service_tier` (`auto` / `default` / `flex` / `priority`, sent as a top-level `service_tier` unless `extra_body` sets one). They are stored together in `providers.defaults_tuning_json`. A provider's `extra_body` is merged into the request body object by object, so `{"generationConfig": {"mediaResolution": …}}` or `{"text": {"verbosity": …}}` keeps the adapter's other settings there; the provider editor writes these, and OpenRouter's `provider` / `models` routing, into `extra_body` and reads them back from it.

### What is sent for a level

`crates/llm/src/thinking.rs` decides it, for every adapter:

- **Levels** come from the [model catalog](architecture.md#model-catalog), looked up by vendor, endpoint and model. The nearest level the model takes is sent; between two equally near ones the weaker (Z.ai: the stronger). A model that is not listed gets what was asked for, within what its protocol has.
- **`off`** is the vendor's own switch or the level `none`; a model with neither gets its lowest level.
- **Models without levels**: those with a token budget (Claude before 4.6, Gemini 1 and 2) offer `low`, `medium` and `high`, which stand for fixed budgets. Those that can only turn thinking on or off offer one choice, "On"; any level turns it on.
- **Spelling**: OpenAI `reasoning_effort` (sampling parameters are dropped with it), Anthropic adaptive `thinking` with `output_config.effort` or `budget_tokens` (temperature and top_k dropped, `max_tokens` kept above the budget), Gemini `thinkingLevel` or `thinkingBudget`.
- **Refusals**: when the provider answers 400 or 422 and names the setting, the next candidate is tried, at last none at all. What was refused is remembered per endpoint URL, protocol and model until the server restarts. If another setting got through, the chat keeps a notice of kind `thinking_adjusted` with `meta` `{asked, sent}` (see [Storage](architecture.md#storage)).

The UI offers only the levels a model takes: `GET /api/providers/:id/model-info` answers `thinking: {options, switch, sent}`, where `sent` maps each saved setting to what goes out. A saved level is kept when the model changes, and the picker shows the one that is sent.

## Loop errors and automatic retry

When the loop stops with an error (an HTTP 429 quota error, a 5xx, a dropped connection, …) the session detail carries `last_error` (`message`, `at`, `retry_at`, `attempt`, `max_attempts`) and the session list marks it `failed`. The web UI shows the error in the conversation with a plain explanation, the provider's suggested wait and a retry button. A failed session is not resumed by reconnecting; it waits for `POST /api/sessions/:id/retry` or new input.

Each provider has an `auto_retry` setting (`{ "enabled": false, "max_attempts": 3 }` by default). When it is enabled, transient errors (408, 429, 5xx, network) are retried after the provider's hint (`Please retry in 13s`) plus a second, or after an exponential backoff (5s, 10s, … at most 2 minutes), up to `max_attempts` times. Authentication and other client errors are never retried. The offline mock model fails on purpose for a user message line `!error <status> [once] <message>`.

## Subagents

`spawn_subagent` runs an isolated child session (stored with `parent_session_id`, hidden from the session list, listed by `GET /api/sessions/:id/children`) and returns only its final report. Children are read-only: they get read-only tools, writes are refused with a message asking them to report proposed changes, they cannot ask the user, and they cannot spawn beyond `max_depth` (default 1). Several subagents in one turn run in parallel; interrupting or stopping the parent cancels them. A turn budget makes them summarize instead of failing, and a timeout returns partial findings. Profiles: `explorer`, `researcher`, `reviewer`, or `preset:<name>`. `context_mode: "fork"` copies the parent's history prefix and tool catalog byte for byte so the provider can reuse the parent's cached prefix. Child events are relayed to the parent's stream as `subagent` events.

## Messages between sessions (#230, #320)

The `session_control` tool group (native sessions) and an external agent's `session_control` option (over the [internal MCP bridge](external-agents.md)) let a session list, read, wait for, write to, create and stop other sessions. The code is `crates/server/src/session_control_tools.rs` and `session_control_tools/`; what a bridge token may do is in `external_agent/bridge_auth.rs`.

- **Who wrote.** `send_message` and the first `message` of `create_session` reach the target as an ordinary user message that starts with `[From session "<title>" (id: <session id>) — reply via send_message if a response is needed; avoid ack-only replies]` and a blank line. The title is made safe like the names in channel messages, and the line is left out when the target gets a title. Both tools also return the `caller_session_id`. An external agent is told its own session id in the bridge's `initialize.result.instructions`; native system prompts do not carry it, so their prefix stays the same.
- **Depth.** A session made by `create_session` (`spawn_depth` 1) keeps `send_message` and the read-only tools, so it can answer. `create_session` and `stop_session` are for top-level sessions only.
- **What a native child inherits.** Without `acp_agent_id`, `preset_id` and `provider_id`, it gets its native caller's provider, model, workspace root (with its SSH host or remote node) and tool groups. `workspace` is left out when there is no root or one of the caller's folders is read-only, and `memory` when the caller's bot only reads its own notebook. The child has the default approval policy.
- **Project scope.** Native sessions, and external agents unless `session_control_scope` is `all`, only reach sessions of their own project. The exception is an answer: writing to a session or creating it stores the pair in `session_reply_peers`, and the target may then `send_message` to the sender from any project. This holds for no other tool, and goes when either session is deleted. (A native session's `read_session_messages` is the general history tool and is not bound to the project; the bridge's is.) Private chats are never reached and never stored as peers.

## Private chats (#278)

`POST /api/sessions` with `ephemeral: true` starts a chat that never reaches `oort.db`. Its id starts with `private_` (`oort_agent::is_private_session`), and everything follows from that prefix, so no code has to look up a flag:

- **Storage.** `storage/src/private.rs` holds a second `SqliteSessionStore` on an in-memory database, opened with the first private chat. `Routed<dyn SessionStore>` (and its counterparts for tool outputs and attachments) sends each id to its database; lists, groups and searches only read the one on disk. Branches and subagents of a private chat are private too. One extra connection stays open for the life of the process, because the database disappears with its last connection.
- **Files.** `POST /api/attachments?ephemeral=true` stores files (`att_private_…`) in `<attachments dir>-private`. They are the one thing that touches the disk: they go with the chat, unsent ones after an hour, and the directory is removed on shutdown and at startup.
- **Lifetime** (`server/src/manager/private.rs`). A conversation, meaning all its branches and subagents, is erased 3 minutes after the last event stream closed, even while the model works; after 12 hours without input, an approval or an answer, even with a page open (which gets `deleted`); on `DELETE`; and with the process. A task checks every 15 seconds.
- **Usage** is recorded without the session's id or title (see [Usage and budget](ui.md#usage-and-budget)).
- **Left out.** Memory is read-only. The `session_control` and `self_config` tool groups are dropped, because they would carry the conversation into other chats, bots, schedules or skills. There is no generated title, and the event hub is not tapped, so Mission Control, notifications, channels and plugin turn events never hear of it. External agents, worktrees, forks, handoffs, renaming, pinning and archiving are refused, and other chats, schedules and channels cannot refer to it. Workspace tools work as usual (what they change stays changed), but the folder is not added to the recent ones.

The web app shows it at `#/private`; the id is only in the tab's `sessionStorage` (`lib/privateChat.ts`), so a reload within the 3 minutes finds it again. A `404` starts a new one.

## Commands and explicit skills

`/compact`, `/approval <auto|readonly|ask>`, `/stop`, `/export` and `/new [preset]` run without the model (`POST /api/commands/run`); `GET /api/commands` lists them together with user-invocable skills. Invoking a skill (`/name args` or `invoked_skills` on input) appends `<active_skill name="…">` with `$ARGUMENTS` substituted to that user message only; a skill already loaded in the current epoch is replaced by `<skill_already_loaded name="…" />` (the set is persisted and cleared by compaction). Skills with `execution_mode: subagent` run in a subagent and their report is sent back as a message.

## Plan and Act mode (#201)

A session is in Act (default) or Plan mode (`session_mode`; presets and `POST /api/sessions` can start one in Plan). Plan Mode is read-only, enforced when a tool is dispatched (`plan_mode::barrier`, before every approval policy and rule): only read-only tools and `run_command` calls made of known reading programs (`plan_mode/commands.rs`) go on to the usual approval, everything else is denied with a fixed text. The mode switches at any time, also in a running loop, with the composer's `Mode` menu, `Shift+Tab`, `/plan` and `/act`. The model hears of it through a `<session_mode>` block in the next user message, only when it changed in the current epoch; the system prompt and the frozen tool catalog stay the same, so prefix caches survive. Sessions created before this have no `propose_plan` and the block tells the model to describe its plan instead. External agents are switched through their own mode or Codex's `collaboration_mode`.

`propose_plan` never runs: like `ask_user` it pauses the loop, and the review becomes its result. The card in the chat (`web/src/components/chat/plan/`) lets the user edit, add, reorder, skip and annotate steps, compare with the version they sent back, and then cancel, ask for a revision (stays in Plan Mode) or approve. Approving switches to Act and starts the plan tracker with the approved steps; it can also run the plan in a new worktree, clear the exploration (a compaction that keeps the user's requests and the reviewed plan), or hand the plan off. Reviews are stored only as tool results: versions are counted from the history.

## Tool approval pipeline & state transitions

`crates/server/src/approval.rs` (`DynamicApproval`), `crates/approval-rules`, and `crates/reviewer` implement the multi-tier approval funnel:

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
   A `save_skill` call that cannot be saved (an old `base_version`, edits that do not match) is returned to the model instead, without asking.
2. Explicit Deny always wins (`Global Deny` → `Workspace Deny`), checked against both full commands and every unquoted segment of chained `run_command` strings. Calls on a remote root (SSH or a remote node) always ask (deny rules still apply).
   `run_command` skips the session-policy fast path: after the rules, an offline sandboxed command is approved by the sandbox, and under `auto_all` any other command is approved by the policy (`ApprovalEvaluated` with `source: "policy"`), except one asking to leave the sandbox (`sandbox: false`), which goes to the human. Self-config tools (`ALWAYS_ASK`) always ask, under `auto_all` too.
3. Quote-aware shell lexing bypasses static Allow rules whenever unquoted command substitution (`$(...)`, backticks), process substitution (`<(...)`, `>(...)`), or output redirection (`>`, `>>`) is present.
4. `ToolApprovalReviewer` is disabled by default. When enabled (`ChatModelReviewer`, or future `JudgementApiReviewer` for `/systemone` / `typesafe/jev` / webhooks), it receives zero conversation history, forces extended thinking off, caps output at 64 tokens, skips payloads larger than `max_arg_bytes` (default 4 KiB), caches verdicts per `(tool_name, args)` within the session, meters costs to `usage_ledger` under `purpose = 'approval_review'`, and fails safe to human `Ask` on any error or timeout.

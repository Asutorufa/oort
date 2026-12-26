# Plugins

[← Developer guide](../DEVELOPMENT.md)

A plugin is a folder with an `oort-plugin.toml` that brings skills, MCP servers, presets, sticker
packs, hooks around tool calls and turns, schedules, triggers, UI renderers, chat scenes and IM channel kinds.
An installed plugin is off until the user switches it on, and switching it on means accepting
the digest of the commands it runs. What a plugin declares becomes ordinary records
(`plugin:<id>:<name>`), so the rest of Oort does not need to know where they came from. Working
examples are in [`examples/plugins`](../../examples/plugins).

## Where the code lives

| Path | What it does |
|---|---|
| `crates/plugins` | Manifest parsing and validation, bundles, install and link, confined writes, hook processes, `DuplexProcess` |
| `crates/server/src/plugins/mod.rs` | Installed, enabled and trusted plugins, reloads |
| `crates/server/src/plugins/sync.rs` | Declarations → skills, MCP servers, presets, sticker packs |
| `crates/server/src/plugins/gate.rs` | Hooks and unattended-run limits around an agent's tools |
| `crates/server/src/plugins/events.rs` | `on_turn_complete` and `on_error` hooks |
| `crates/server/src/plugins/tools.rs` | Reading and writing plugins from a chat (`save_plugin`) |
| `crates/server/src/plugins/api.rs` | `/api/plugins*` |

## How it fits together

```text
 ~/.oort/plugins/<id>/            plugins table (SQLite)
 + linked directories             source, enabled, approved_digest
        │                                   │
        ▼  oort_plugins::scan / load        │
   Plugin (manifest + checked files) ───────┤
        │                                   ▼
        └──────────────► Installed { plugin, record, digest = command_digest() }
                                  │ active() = enabled && approved_digest == digest
                                  ▼
             sync_plugins ──► skills (in memory), MCP servers, sticker packs,
                              presets, triggers   (records `plugin:<id>:<name>`)
                                  │
          hooks ◄── gate around every native agent's tools and approval
          channels ◄── channel runtime reconciles its processes
          renderers ◄── /api/plugins/renderers
          chat scenes ◄── /api/plugins/scenes
```

Nothing a plugin brings runs inside the server process. Every command is a child process that
reads JSON on stdin and writes JSON on stdout; everything else (skills, presets, packs) is data
copied into the records Oort already has. The rest of Oort therefore does not need to know that
something came from a plugin, apart from the id prefix.

## Plugins (#43)

A plugin is a directory `~/.oort/plugins/<id>/` with an `oort-plugin.toml`. Unknown keys are errors. [`examples/plugins`](../../examples/plugins) has working ones.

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

[[chat_scenes]]                       # see "Chat scenes"
id = "rain"                           # [a-z0-9-], unique in the plugin
name = "Rainy day"
entry = "scenes/rain.html"
schedule = "06-07..07-20"             # optional: MM-DD..MM-DD, both days included, may run over New Year

[[language_servers]]                  # for the workspace editor, see "Language servers"
id = "rust-analyzer"
name = "rust-analyzer"
extensions = ["rs"]
root_markers = ["Cargo.toml"]         # optional: the nearest directory with one is the server's root
command = "rust-analyzer"             # stdio; also `args` and `env`

[[triggers]]                          # see "Event triggers"

[[context_providers]]                 # see "Context providers"
id = "github-pr"
prefix = "gh"                         # @gh:<query>
label = "GitHub"
command = "./gh-context-provider"
```

`[[channels]]` brings an IM channel kind (#98): see "Plugin channels" below.

**Language servers** back the editor of the workspace pane (#268, `crates/lsp`). The first active plugin that claims a file's extension serves it, in local workspaces only. A server starts when such a file is opened and stops after 10 minutes without use; one that fails to start is not tried again for 30 s and the editor falls back to searching the text. What the editor offers follows the capabilities the server announces: see [Code navigation](ui.md#code-navigation-and-language-servers-268).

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

**Sandboxed UI.** A renderer is one static HTML file, opened next to the chat in `<iframe sandbox="allow-scripts">` (never `allow-same-origin`) and served with a CSP that allows inline scripts and styles but loads nothing. A CSP does not stop a page from navigating itself to another site with what it knows, so the server puts the renderer in a second frame (`srcdoc`) inside the page it serves: the frame inherits the CSP, and `default-src 'none'` keeps it from going anywhere. `#id` links still work. What browsers do not put under a CSP stays open, WebRTC above all, so a renderer is not a place for code you distrust. It gets one message, again after a theme change:

```js
{ type: "oort:render", tool, arguments, result, theme: { "--bg", "--surface", "--text", "--muted", "--border", "--accent", "--ok", "--warn", "--danger" } }
```

`result` is the tool's own result, parsed when it is JSON.

**Chat scenes** (#309) are animated pages over the chat, like the built-in seasons. One HTML file with inline script and no network is served in the same two frames as a renderer; Oort's page around it hands messages on, so a scene talks to its `parent` as the built-in ones do. The messages and what the app allows are under [Chat scenes](ui.md#chat-scenes-309). Once the plugin is on, the scene can be chosen in Settings → General & appearance, and Auto shows it on the days of its `schedule`, before the built-in scenes. When several are in season, the first one by plugin id and order in the manifest wins; one without a `schedule` only shows when it is chosen. A scene is not a command, so a changed one needs no new review. [`oort-rainy-day`](../../examples/plugins/oort-rainy-day) is a commented example to copy.

## Loading and validation

`oort_plugins::scan(root, links)` lists one directory per plugin below the plugin directory, plus
the directories the user linked (`source = 'link'` records). Directories whose names start with a
dot are installs in progress and are skipped. Each candidate goes through `load(dir)`:

1. `oort-plugin.toml` is parsed with unknown keys refused (`Manifest::parse`). Text-only checks
   happen here: ids are `[a-z0-9-]`, hook events and modes exist, `timeout_ms` is 1–120000,
   every command splits as shell words, channel kinds are not `web` or `loopback` and appear
   once, channel capabilities are `send`, `edit`, `inbound`, `stickers` or `stream`.
2. Every path the manifest names goes through `confined(dir, path)`: only plain components (no
   `..`, no absolute paths), and after resolving symlinks the file must still be inside the
   plugin. Skills, presets, renderer and scene entries must be files; sticker packs a directory or a
   `.zip`; a channel's `config_schema` must be an object schema whose `properties` are schemas.
3. Preset files are parsed too (their `name` is an id, unique in the plugin).

A directory that fails becomes a `BrokenPlugin { id, dir, error }`. Settings lists it with the
error; it provides nothing.

## Where plugins come from

| `source` | How it got there | Update | Uninstall |
|---|---|---|---|
| `git` | `POST /api/plugins/install` clones the URL into `<root>/<id>` (180 s limit) | `POST /api/plugins/{id}/update` pulls | deletes the directory |
| `link` | `POST /api/plugins/link` records a directory elsewhere (`source_url`) | edit it in place | forgets it; the directory stays |
| `local` | dropped into the plugin directory, or written by `save_plugin` | edit the files | deletes the directory |

A directory that appears without a record is registered on the next reload as `local`, switched
off. Writes go through a staging directory (`.staging-<uuid>` next to the plugins) that is moved
into place only when the result loads, and removed otherwise.

## Trust: the command digest

`Manifest::commands()` lists every command the plugin can run, with a note of what makes it
behave differently: MCP servers (`command` and quoted `args`, or the `url`; the names of their
`env` and `headers` values), hooks (with their events), triggers (with their kind) and channels
(with their kind). `command_digest()` is SHA-256 over that list, sorted, each part
length-prefixed. Text, skills, presets, renderers or chat scenes do not change it; a new or changed command
does.

`Installed::active()` is `record.enabled && record.approved_digest == digest`. Switching a plugin
on (`POST /api/plugins/{id}/enable` with `{digest}`) first reloads from disk, then refuses with
409 when the plugin needs review and the digest the browser sends is not the one on disk now;
otherwise it stores `enabled = 1` and `approved_digest = digest`. So the user always agrees to
the exact commands they were shown. If an update changes a command later, the stored digest no
longer matches and the plugin stops providing anything until someone reviews it again.

## Reloading and syncing

Everything that changes plugins (install, link, update, enable, disable, uninstall, `save_plugin`,
`POST /api/plugins/reload`) holds one async mutex (`PluginService::changing`) and ends with
`reload_plugins_locked`:

1. Scan and load the directory on a blocking thread.
2. Pair each plugin with its record (registering new ones) and compute its digest.
3. Stop all persistent hook processes (`HookRunner::reset`): the next call starts the files as
   they are now.
4. `sync_plugins` brings the records up to date:
   - **Skills** of active plugins replace the in-memory plugin skills (`<plugin>:<skill>`).
   - **Switched off or gone**: its MCP servers are disabled and their connections dropped, its
     sticker packs hidden, its presets deleted (they come back with the same ids).
   - **MCP servers** become `McpServerRecord`s with id `plugin:<id>:<name>`. Paths among the
     command and args that name files of the plugin are made absolute, because MCP servers do
     not run in the plugin's directory. A name already taken by another server gets the
     plugin id as prefix, with a warning. An existing record keeps its OAuth state, and its
     on/off switch unless the plugin was just switched on. A changed record evicts the pooled
     connection. A server the manifest no longer declares is deleted, or only disabled when a
     user's preset still names it.
   - **Sticker packs** are copied in before the presets, which can name them.
   - **Presets** and **triggers** are created or updated from their files.
5. Publish the new list, then tell the channel runtime (`runtime.changed()`), which starts,
   restarts or stops plugin channel processes.

Running sessions are not changed: their system prompt and frozen tools stay as they were, so the
prompt cache is not broken. Hooks apply to them at once, new skills are found with `load_skill`
and new MCP tools with `search_mcp_tools`.

## Running commands

All commands start the same way (`process::spawn`):

- The command line is split as shell words; no shell runs it. A program with a `/` that is a
  file of the plugin (`./run.sh`, `bin/run`) runs from the plugin, anything else from `PATH`.
- The working directory is the plugin's; `OORT_PLUGIN_ID` and `OORT_PLUGIN_DIR` are set.
- On Unix the child leads its own process group, and dropping it kills the whole group
  (`killpg`, `SIGKILL`), so helpers a hook starts do not outlive it.
- At most 4 MiB of stdout is read; the last 4 KiB of stderr is kept for error messages.

| Mode | Used by | How |
|---|---|---|
| `oneshot` | hooks (default), triggers | One process per call: the input as one JSON line on stdin, then all of stdout is the answer. No output means `null`. A non-zero exit, a timeout or text that is not JSON fails the call |
| `persistent` | hooks with `mode = "persistent"` | One process per plugin and command, started on first use. Requests are JSON lines with a fresh `id`; answers are matched by `id`. After a crash the process starts again after 0.25 s, doubling to at most 30 s while it keeps failing (`RunError::BackingOff` meanwhile) |
| duplex | `[[channels]]` | One supervised process per enabled channel, NDJSON both ways: see [Plugin channels](notifications.md#plugin-channels-98) |

## Hooks inside the agent loop

`plugins::gate::attach` wraps the tool executor and the approval hook of every native agent
(sessions and subagents; `registry/mcp_agent.rs`, `subagent.rs`):

```text
model asks for a tool call
   │
   ▼
GateHook::before_tool ── before_tool_call hooks (plugin order, each sees the args the last left)
   │                       block → the call is denied with the plugin's reason
   │                       modify → new arguments (remembered per call id)
   ▼
approval (rules, reviewer, the user) judges the arguments the hooks left
   │
   ▼
GatedExecutor runs exactly those arguments
   │
   ▼
after_tool_call hooks → `append` texts are added below the result
```

- The tool name hooks match is the real one: a call through the on-demand MCP proxy is resolved
  to its server's tool first, and `srv__tool` also matches `srv:tool` and `mcp:srv:tool`.
- A call that reaches the executor without having passed the gate (approved before a restart)
  goes through the hooks there.
- `on_failure = "block"` makes a crash or timeout of a `before_tool_call` hook deny the call;
  `allow` lets it run.
- `after_tool_call` gets at most 64 KiB of the output.
- `session_start` runs before the first model call of a top-level session (not subagents); each
  `append` text goes in as a `<session_context>` user message after the frozen prefix.
- `on_turn_complete` and `on_error` come from Mission Control's stream of ended turns
  (`plugins/events.rs`), so they cover external agents too; their answers are ignored.
- Every run is stored in `plugin_hook_runs` (plugin, event, mode, tool, session, call, action,
  detail clipped to 2000 characters, duration). Settings, the Inspector and the chat show them.

## Context providers (#252)

`[[context_providers]]` makes a plugin a source of `@prefix:` mentions in the Composer
(`@gh:pr/248`, `@jira:PROJ-42`). Declaration and protocol live in `oort-plugins`
(`context.rs`); prefixes, caching and rendering in `plugins/context.rs` of the server.

```toml
[[context_providers]]
id = "github-pr"           # [a-z0-9-], unique in the plugin
prefix = "gh"              # [a-z0-9_-]{1,32}; doc, mcp, session, file and ctx are Oort's own
label = "GitHub"           # shown in the picker (the prefix when empty)
description = "Issues, PRs and diffs"
icon = "🐙"                # optional, an emoji or short text
command = "./gh-context-provider"
mode = "oneshot"           # or "persistent" (NDJSON, answers matched by `id`)
cache_ttl_secs = 60        # reuse a resolved snapshot this long (0: fetch for every message)
max_tokens_hint = 4000     # budget of one snapshot (~4 bytes a token, at most 64 KiB)
suggest_timeout_ms = 1500  # at most 5000: a slow provider shows no items, typing never waits
resolve_timeout_ms = 10000
```

- **Trust.** Provider commands are part of the command digest like hooks: they run only once
  the user has agreed to them, and only while the plugin is active.
- **Prefixes.** A prefix declared by one active plugin is used as is; when several declare it,
  each is reached as `<plugin>:<prefix>` (`@kit-a:gh:…`), which always works. The longest
  matching prefix wins.
- **Protocol.** Requests are `{"method", "provider", "params"}`; an answer may be
  `{"error": "..."}` instead. Both methods are read-only.

| Method | `params` | Answer |
|---|---|---|
| `suggest` | `query`, `project_id`, `session_id`, `limit` | `{items: [{id, title, subtitle?, icon?, badge?, token_estimate?}]}` (ids without whitespace) |
| `resolve` | `id`, `project_id`, `session_id`, `max_bytes` | `{title, uri?, mime_type?, content, fetched_at?, metadata?}` |

- **Autocomplete.** `GET /sessions/:id/files?q=gh:pr` asks only that provider; its items come
  back with `kind: "context"`, `path: "gh:<id>"` and `context` (label, title, badge, tokens).
- **Injection.** A mention in `mentioned_files` is resolved when the message is sent and goes
  into the *user message* (never the system prompt or the frozen tools), the same for native,
  ACP and Codex sessions, as

  ```text
  <attached_context provider="gh" ref="pr/248" title="…" uri="…" fetched_at="…">
  …
  </attached_context>
  ```

  Attributes come in a fixed order and are escaped; a `</attached_context` inside the content
  is escaped too. Content over the budget is cut and marked `truncated="true"`.
- **Safety.** A snapshot whose `uri` looks like a secrets file (`.env`, keys, `.ssh/…`) is
  refused; private keys and common tokens (GitHub, Slack, AWS, OpenAI-style keys,
  `password=…`) are replaced by `[redacted]` before anything is cached or sent.
- **Cache.** Snapshots are kept per plugin, provider, reference and project for
  `cache_ttl_secs` (256 at most); disabling or reloading plugins drops them.
  `POST /sessions/:id/context/resolve {mention, refresh}` previews one (the Composer's chip
  hover) or fetches it again (the Inspector's *Re-fetch*).
- Every resolve is kept in `plugin_hook_runs` with event `context_resolve`.

## Writing plugins from a chat

`save_plugin` (builtin group `self_config`) takes a plugin id and files. `write_files` stages a
copy of the plugin with the files applied (at most 2 MiB of text per call), loads it, and only
if it loads moves it into place; with a dry run it only checks. The tool runs that check before
asking, so an invalid plugin goes back to the model as an error and nobody is asked to approve
something broken. The call is in `oort_tools::ALWAYS_ASK`: the user approves it under every
policy, `auto_all` included, and sees a diff of the files. Writing never touches the session's
system prompt or frozen tools.

## API

| Endpoint | Purpose |
|---|---|
| `GET /api/plugins` | Installed plugins (with `digest`, `needs_review`, commands, what they provide), broken ones and warnings |
| `POST /api/plugins/install` | Clone a Git URL |
| `POST /api/plugins/link` | Link a directory |
| `POST /api/plugins/reload` | Read the directory again |
| `POST /api/plugins/{id}/enable` `{digest}`, `POST /api/plugins/{id}/disable` | Switch on (agreeing to `digest`) or off |
| `POST /api/plugins/{id}/update` | `git pull` a cloned plugin |
| `DELETE /api/plugins/{id}` | Uninstall, with everything it provided |
| `GET /api/plugins/renderers`, `GET /api/plugins/{id}/renderer` | Which tools have renderers; a renderer's page (its HTML in a frame, with the CSP) |
| `GET /api/plugins/scenes`, `GET /api/plugins/{id}/scene?id=` | Chat scenes of the active plugins; a scene's page (likewise, and with the relay) |
| `GET /api/plugins/{id}/hook-runs`, `GET /api/sessions/{id}/hook-runs` | Recent hook runs |
| `GET /api/sessions/{id}/context-providers` | `@prefix:` context providers of active plugins: `{prefix, label, description, icon?, plugin_id, provider_id}` |
| `POST /api/sessions/{id}/context/resolve` | `{mention, refresh?}` → the resolved snapshot (`title`, `content`, `fetched_at`, `token_estimate`, `truncated`, `redacted`, `cached`, …) |

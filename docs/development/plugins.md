# Plugins

[← Developer guide](../DEVELOPMENT.md)

A plugin is a folder with an `oort-plugin.toml` that brings skills, MCP servers, presets, sticker
packs, hooks around tool calls and turns, schedules, triggers, UI renderers and IM channel kinds.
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

## Plugins (#43)

A plugin is a directory `~/.oort/plugins/<id>/` with an `oort-plugin.toml`. Unknown keys are errors. [`examples/plugins`](../../examples/plugins) has two working ones.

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

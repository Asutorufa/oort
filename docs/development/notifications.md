# Notifications and IM channels

[← Developer guide](../DEVELOPMENT.md)

Lifecycle events (a turn finished, an approval is needed, a session halted, a scheduled run
finished) become notifications in the Web inbox and are delivered to channels. A channel kind is
built in (`web`, `loopback`) or comes from a plugin's `[[channels]]`, which runs as a supervised
process speaking NDJSON. A bidirectional channel also receives: chats can start, bind and steer
sessions and answer approvals. Stickers travel both ways (see "Stickers" under
[Plugin channels](#plugin-channels-98)).

## Where the code lives

| Path | What it does |
|---|---|
| `crates/server/src/channels/mod.rs` | `ChannelHub`: adapters, sent-message references, focus tracking |
| `crates/server/src/channels/dispatch.rs` | Events → inbox and channel deliveries, replies to bound chats |
| `crates/server/src/channels/inbound.rs` | What a channel receives, guarded by its chat policy; chat commands |
| `crates/server/src/channels/rules.rs` | `rules_json` and `chat_policy_json` |
| `crates/server/src/channels/adapter.rs` | The adapter contract, kinds and the loopback channel |
| `crates/server/src/channels/runtime.rs` | One supervised process per plugin channel |
| `crates/server/src/channels/stickers.rs` | Stickers in messages to and from channels |
| `crates/server/src/channels/api.rs` | `/api/notifications*` and `/api/channels*` |

## Notifications & channels (#98)

`crates/server/src/channels/` turns session lifecycle events into notifications. The dispatcher follows every session hub through Mission Control's tap and makes `turn_completed` (not for subagents or unattended runs), `needs_approval` (one per call), `session_halted`, and `scheduled_run_completed` (when a schedule's run ends, ok or not). Each one is stored in the inbox (`notifications`, the newest 500 are kept) when the `web` channel's rules want it, and sent to every enabled channel whose rules match, in a detached task with a 10 s timeout and three attempts. An approval request is settled (`resolved_at`) as soon as its call runs or is refused, whoever answered it; the messages channels got for it are then edited.

Rules (`rules_json`): `events`, `min_turn_duration_secs` (for `turn_completed`), `quiet_hours` (`HH:MM-HH:MM` in the server's local time, may wrap midnight; text after the second time is ignored), `only_when_unattended` (default `true`: nothing about a session that a browser tab shows in the foreground). Each tab says what it shows with `PUT /api/notifications/focus` (`{client_id, session_id, visible}`), again every 30 s; the server forgets it after 75 s without news, and when the tab's event stream (`?client_id=`) ends. Opening a chat, or coming back to its tab or window, calls `POST /api/sessions/:id/read`, which also reads the session's notifications (open approvals stay in the Approval tab) and tells every tab through the stream. Browser popups come from the inbox's SSE stream on each device (`desktopNotify.ts`), no longer from the session list.

Channels (`notification_channels`) have a `kind` from the registry (`GET /api/channels/kinds`): the built-in `web` (the inbox itself, one row that cannot be deleted) and `loopback`, a dev adapter that keeps what it delivers in memory (`GET /api/channels/:id/outbox`) and takes inbound events through `POST /api/channels/:id/inbound`. Every other kind comes from an active plugin's `[[channels]]` (below); a channel whose plugin is off or gone delivers nothing and says so, but can still be paused or deleted. `config_json` values marked `x-secret` in the kind's schema, or named like secrets (`*token*`, `*key*`, `*_ref` …), are always returned as `••••••••`, also `env:NAME` references; sent back unchanged they keep the stored value.

A `bidirectional` channel also receives. Its `chat_policy_json` decides who: `allowed_senders` (empty: nobody), `group_policy` (`mention_only`, `open`, `direct_only`), `default_approval` (`ask_remote`: sessions started from the chat use `auto_readonly` and the chat gets Approve/Deny buttons; `always_ask`; `web_only`: no buttons, approvals are answered in Oort), plus optional `default_preset_id` / `default_project_id` / `default_provider_id` / `default_model` for `/new` (without one, the project's default, then the first enabled non-mock provider), or `default_agent_id`: an external agent (ACP or Codex app-server) that `/new` starts instead, with its own model; only the project still applies. A message goes to the session its chat and thread are bound to (`channel_session_bindings`), or to the session of the notification it replies to (which binds it); the answer of the turn comes back to the thread. Commands: `/new <prompt>`, `/bind <session id>`, `/unbind`, `/model [name]`, `/stop`, `/status`, `/help`. Messages from senders that are not allowed are dropped without an answer.

## Plugin channels (#98)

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

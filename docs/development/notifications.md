# Notifications and IM channels

[← Developer guide](../DEVELOPMENT.md)

Lifecycle events (a turn finished, an approval is needed, a tool asks a question, a session
halted, a scheduled run finished) become notifications in the Web inbox and are delivered to channels. A channel kind is
built in (`web`, `loopback`) or comes from a plugin's `[[channels]]`, which runs as a supervised
process speaking NDJSON. A bidirectional channel also receives: chats can start, bind and steer
sessions and answer approvals. Stickers travel both ways (see "Stickers" under
[Plugin channels](#plugin-channels-98)); files, voice, reactions and more do on channels that
[declare them](#channel-capabilities-282).

## Where the code lives

| Path | What it does |
|---|---|
| `crates/channels/src/adapter.rs`, `process.rs` | Outbound messages, the adapter contract, kinds and the loopback channel; the adapter of plugin processes |
| `crates/channels/src/event.rs`, `files.rs` | What channels report; attachments and the staging folder |
| `crates/channels/src/rules.rs`, `scope.rs` | `rules_json` and `chat_policy_json`; whose sessions a channel hears about |
| `crates/channels/src/chunk.rs`, `recent.rs` | Splits long answers without breaking their Markdown; the messages Oort knows |
| `crates/server/src/channels/mod.rs` | `ChannelHub`: adapters, sent-message references, focus tracking |
| `crates/server/src/channels/dispatch.rs` | Events → inbox and channel deliveries, replies to bound chats |
| `crates/server/src/channels/delivery.rs` | One message to one channel: split, sent with retries, then its files |
| `crates/server/src/channels/inbound.rs` | What a channel receives, guarded by its chat policy |
| `crates/server/src/channels/commands.rs` | Chat commands, and the list for `set_commands` |
| `crates/server/src/channels/pickers.rs` | The commands that list and choose: sessions, models, presets, agents, projects |
| `crates/server/src/channels/events.rs` | Edits, deletions and reactions of messages Oort knows |
| `crates/server/src/channels/questions.rs` | Questions of tools (MCP elicitation) as cards |
| `crates/server/src/channels/media.rs`, `voice.rs` | Files between the staging folder and the attachment store; speech both ways |
| `crates/server/src/channels/presence.rs` | `typing` and status reactions while a turn runs |
| `crates/server/src/channels/proactive.rs`, `turns.rs` | [Messages a bot sends by itself](proactive.md) |
| `crates/server/src/channels/react.rs` | `channel_react`: reactions the model sets itself |
| `crates/server/src/channels/webhook.rs` | `/api/channels/{id}/webhook` |
| `crates/server/src/channels/runtime.rs` | One supervised process per plugin channel |
| `crates/server/src/channels/stickers.rs` | Stickers in messages to and from channels |
| `crates/server/src/channels/api.rs` | `/api/notifications*` and `/api/channels*` |

The protocol is a crate of its own, `oort-channels`; what needs running sessions stays in the
server.

## How it fits together

```text
 session hubs ──► Mission Control tap ──► dispatcher (channels::dispatch::start)
 (every agent kind)    TapNotice              │ notify(Notice)
 scheduled runs ─────────────────────────────►│
                                              ├─► web channel's rules ok? ─► notifications table ─► SSE /api/notifications/events
                                              │
                                              └─► each other enabled channel whose rules match
                                                     outbound(): target, text, actions
                                                     deliver(): detached task, stickers, 3 attempts
                                                        │
                                       ChannelAdapter::send ─┬─ loopback (in-memory outbox)
                                                             └─ PluginChannelAdapter ─► channel process (NDJSON)
                                                        │
                                       remember(notification, channel, SentMessageRef)

 channel process ── {"event":"inbound"} ──► runtime::forward ──► inbound::route ──┬─ action  → answer_approval
 POST /api/channels/{id}/inbound (loopback) ─────────────────────────────────────►└─ message → command, or steer a session
```

Every delivery runs in its own task with a timeout: a slow or broken channel never holds up a
session, the inbox or another channel.

## Notifications & channels (#98)

`crates/server/src/channels/` turns session lifecycle events into notifications. The dispatcher follows every session hub through Mission Control's tap and makes `turn_completed` (not for subagents or unattended runs), `needs_approval` (one per call), `elicitation_required` (a tool asks a question), `session_halted`, `scheduled_run_completed` (when a schedule's run ends, ok or not), and `proactive_message` (a bot wrote to a chat of the web UI [by itself](proactive.md); not sent to two-way channels). Each one is stored in the inbox (`notifications`, the newest 500 are kept) when the `web` channel's rules want it, and sent to every enabled channel whose rules match, in a detached task with a 10 s timeout and three attempts. An approval request is settled (`resolved_at`) as soon as its call runs or is refused, whoever answered it; the messages channels got for it are then edited.

Rules (`rules_json`): `events`, `min_turn_duration_secs` (for `turn_completed`), `quiet_hours` (`HH:MM-HH:MM` in the server's local time, may wrap midnight; text after the second time is ignored), `only_when_unattended` (default `true`: nothing about a session that a browser tab shows in the foreground). `scope` (`auto` | `bound` | `all`, absent = `auto`) says whose sessions a channel hears about: `bound` only sessions bound to this channel, or talking to the Named Bot its `chat_policy.default_preset_id` names (that one needs a configured `chat_id`); `all` every session; `auto` is `bound` for a `bidirectional` channel and `all` for a `notify_only` one, so Bot A's approvals never reach Bot B's chat. A two-way channel with no bound chat and no `chat_id` sends nothing (no `default` chat); one-way sinks keep their placeholder (`crates/channels/src/scope.rs`). Each tab says what it shows with `PUT /api/notifications/focus` (`{client_id, session_id, visible}`), again every 30 s; the server forgets it after 75 s without news, and when the tab's event stream (`?client_id=`) ends. Opening a chat, or coming back to its tab or window, calls `POST /api/sessions/:id/read`, which also reads the session's notifications (open approvals stay in the Approval tab) and tells every tab through the stream. Browser popups come from the inbox's SSE stream on each device (`desktopNotify.ts`), no longer from the session list.

Channels (`notification_channels`) have a `kind` from the registry (`GET /api/channels/kinds`): the built-in `web` (the inbox itself, one row that cannot be deleted) and `loopback`, a dev adapter that keeps what it delivers in memory (`GET /api/channels/:id/outbox`) and takes inbound events through `POST /api/channels/:id/inbound`. Every other kind comes from an active plugin's `[[channels]]` (below); a channel whose plugin is off or gone delivers nothing and says so, but can still be paused or deleted. `config_json` values marked `x-secret` in the kind's schema, or named like secrets (`*token*`, `*key*`, `*_ref` …), are always returned as `••••••••`, also `env:NAME` references; sent back unchanged they keep the stored value.

A `bidirectional` channel also receives. Its `chat_policy_json` decides who: `allowed_senders` (empty: nobody), `group_policy` (`mention_only`, `open`, `direct_only`), `default_approval` (`ask_remote`: sessions started from the chat use `auto_readonly` and the chat gets Approve/Deny buttons; `always_ask`; `web_only`: no buttons, approvals are answered in Oort), plus optional `default_preset_id` / `default_project_id` / `default_provider_id` / `default_model` for `/new` (without one, the project's default, then the first enabled non-mock provider), or `default_agent_id`: an external agent (ACP or Codex app-server) that `/new` starts instead, with its own model; only the project still applies. A message goes to the session its chat and thread are bound to (`channel_session_bindings`), or to the session of the notification it replies to (which binds it); the answer of the turn comes back to the thread. See [Chat commands](#chat-commands). Messages from senders that are not allowed are dropped without an answer.

## Plugin channels (#98)

Oort has no IM platforms of its own: Telegram, Slack, Discord, webhooks and the like are plugins. A plugin declares a channel kind:

```toml
[[channels]]
kind = "telegram"                     # [a-z0-9-]; not web or loopback; once per plugin
name = "Telegram Bot"                 # shown in Settings; the kind when left out
command = "python3 channels/telegram.py"
capabilities = ["edit", "inbound", "stickers"]  # send is always there; inbound allows bidirectional
media_timeout_secs = 60               # optional, 5-600: how long a message with files may take
config_schema = "channels/schema.json"
```

`config_schema` is a JSON Schema file inside the plugin, checked when the plugin loads (an object schema whose `properties` are schemas). Settings draws the channel's form from it: `string` (text), `number` / `integer`, `boolean` (a switch), `enum` (a choice), and `"x-secret": true` (a masked field). `title`, `description`, `default` and `required` are used; `additionalProperties: false` makes unknown keys an error. Without `properties` the form is a JSON editor. Any string value may be `env:NAME`; it is resolved on the server when the process starts and a missing variable stops the channel with a message naming it.

Each enabled channel of a plugin kind runs one process of `command` in the plugin's directory (`crates/server/src/channels/runtime.rs`, through `oort_channels::process` over `oort_plugins::DuplexProcess`). It is started when the server starts and started again, stopped or replaced whenever the channel is created, changed, paused or deleted, or its plugin is switched on or off, reloaded or removed; a process whose plugin, command, mode or configuration changed gets a new `init`. It speaks NDJSON both ways, one JSON object per line:

| Oort → process (stdin) | The process answers (stdout) |
|---|---|
| `{"id", "method": "init", "channel_id", "kind", "mode", "name", "config", "public_url", "staging_dir"?, "webhook_url"?}`, first, with `config` resolved; secrets never appear in arguments or logs | `{"id", "ok": true, "formats"?, "max_message_len"?}` |
| `{"id", "method": "send", "message": {target: {chat_id, thread_id?, reply_to_message_id?}, title, text, severity, url?, actions?: [{id, label, style}], stickers?: [{pack, id, format, mime, emoji, fallback, version, data}], attachments?, format?}}` | `{"id", "ok": true, "ref": {platform_message_id, chat_id, thread_id?}}` |
| `{"id", "method": "edit", "target": <ref>, "message": …}` (approval answered; `edit` capability only) | `{"id", "ok": true}` |
| `{"id", "method": "stream_start", "message": …}` (a streamed reply begins; `stream` capability only) | `{"id", "ok": true, "ref": <ref>}` |
| `{"id", "method": "stream_delta", "target": <ref>, "delta", "message": …}` (`delta`: text added since the last call, empty when it was replaced; `message.text`: all of it) | `{"id", "ok": true}` |
| `{"id", "method": "stream_end", "target": <ref>, "message": …}` (the final text) | `{"id", "ok": true}` |
| `{"id", "method": "delete", "target": <ref>}` (`delete` capability only) | `{"id", "ok": true}` |
| `{"id", "method": "typing", "target": {chat_id, thread_id?}, "action"}` (`typing` only) | `{"id", "ok": true}` |
| `{"id", "method": "react", "target": <ref>, "emoji", "remove", "status"?}` (`reactions` only; `status`: `seen`, `done` or `failed` on [Oort's own marks](#signs-of-life)) | `{"id", "ok": true}` |
| `{"id", "method": "webhook", "request": {method, path, query, raw_query, headers, body \| body_b64}}` (`webhook` only) | `{"id", "ok": true, "status", "headers"?, "body"? \| "body_b64"?}` |
| `{"id", "method": "set_commands", "commands": [{name, args, description}]}` after each `init` (`commands` only) | `{"id", "ok": true}` |
| `{"id", "method": "health_check"}` (Send test, before its message) | `{"id", "ok": true}` |
| `{"id", "method": "shutdown"}`, then the process group is killed after 2 s | `{"id", "ok": true}` |

`{"id", "ok": false, "error": "…"}` fails the request with that message; `retryable` and `retry_after_ms` may say more ([Failures](#failures)). Lines without an `id` are the process's own: `{"event": "inbound", "payload": {"type": "message", sender_id, chat_id, thread_id?, message_id?, reply_to_message_id?, text, sticker?: {id, set?, emoji}, is_direct?, mentioned_bot?}}` or `{"event": "inbound", "payload": {"type": "action", sender_id, chat_id, message_id?, action_id}}` (an `actions[].id` pressed) go to the inbound router, like the loopback's `POST /api/channels/:id/inbound`; so do the [events](#edits-deletions-and-reactions) and extra fields of #282; anything else is ignored. stderr is logged and its last line shown in Settings. A process that ends, or whose `init` fails or times out (20 s), is started again after 0.25 s, then twice as long after each failure in a row, up to 30 s; requests (8 s each; `media_timeout_secs` for messages with files) fail meanwhile. The channel's `health` and `runtime` (`{plugin_id, plugin_name, state: starting | healthy | backing_off | stopped | error, detail, last_stderr}`) say where it stands. What a channel called each message it sent (`channel_sent_messages`, the newest 2,000) outlives restarts, so approval cards are still edited and replies still find their session. `examples/plugins/oort-file-channel` is a working reference that uses a folder instead of an IM service.

**Stickers.** Before a message goes out (`channels/stickers.rs`), a line that is only a known `[sticker:<pack>/<id>]` marker (outside code) is taken out of `text`; a channel with the `stickers` capability (the loopback too) gets up to 3 of them in `stickers`, each with its file base64 in `data`, `version` (the sticker's `updated_at`, a cache key) and `fallback` (its emoji, else `[label]`). Every other marker, and the stickers of other channels, become their `fallback` in the text; edits carry text only. The Telegram example sends `tgs`, `webp` and `webm` with `sendSticker` (`png` as a photo, `gif` as an animation), uploads each once and reuses the `file_id` Telegram gives it, and sends the fallback when one fails. A received `sticker` (Telegram: `file_unique_id`, `set_name`, `emoji`) becomes a line of the message: the marker of the pack imported from that set (a Telegram import keeps `file_unique_id` as the sticker id), else of any pack with that id, else `(a sticker: 😳, from the set …)`; a message with neither text nor sticker is dropped.

## Channel capabilities (#282)

Everything here is opt-in. Oort sends a new request only to a channel whose `capabilities` name
it, and `GET /api/channels/kinds` lists what a kind declared (these flags are left out when
absent). A plugin written before them works as it did. The platform's own problems stay with the
plugin: deduplicating updates, joining albums, pairing users, a queue that outlives a restart.

| Capability | What the channel gets |
|---|---|
| `attachments` | Files both ways, `staging_dir` in `init` |
| `voice` | Speech both ways, `staging_dir` in `init` |
| `typing` | `typing` while a turn runs |
| `delete` | `delete` for messages that mean nothing any more |
| `reactions` | `react` on the messages of bound chats, by Oort and by the model |
| `webhook` | `webhook_url` in `init`, `webhook` requests |
| `commands` | `set_commands` after `init` |

### Text length and format

The answer to `init` may carry `formats` (of `plain`, `markdown`, `html`) and `max_message_len`
(characters, 200 to 100,000; 3,500 when left out). With `formats`, each message says in `format`
how its text is written: `markdown` for the model's answers when the channel lists it, else
`plain`. Oort never writes `html`: a plugin that wants it converts the Markdown itself. A longer
text goes out as several messages, cut at paragraphs, then lines, then words; a code block cut in
two is closed and opened again, and links stay whole. The title and the reply are on the first
message, the buttons on the last.

### Files

An attachment is `{kind: image | file | audio | voice | video, mime, filename?, size?, caption?,
duration_secs?, path | data}`: exactly one of `path` and `data` (base64, at most 1 MiB decoded).

- **Received.** The plugin saves a file into `staging_dir` and names it in the message's
  `attachments` (absolute, or relative to the folder). Oort resolves every link, refuses paths
  outside the folder and anything but a regular file, applies the limits of web uploads (size,
  and files per message), copies the file into the attachment store and deletes it from the
  folder. The sender is told which files were not taken, and why. Captions become part of the
  text; a message may consist of files only.
- **Sent.** What the model delivers during a turn (`present_file`) follows its answer as messages
  with `attachments`, each file copied to a folder of its own in `staging_dir` until the request
  was answered.
- The folder is private to the channel, emptied when its process starts, and removed with the
  channel. Files nobody took go after an hour.

### Voice

A received `voice` or `audio` attachment is transcribed with the saved endpoint of Settings →
Voice Input. The model reads `[Voice message, 12 s] …`; the recording stays attached. Without an
endpoint, or when it fails, the message says so instead. `chat_policy.voice_input: "off"` turns
this off. With `voice_replies` set to `voice` (after voice messages) or `always` (`off` is the
default), the answer is also sent as a `voice` attachment (MP3) after the text, made by the
read-aloud endpoint; code is left out and long answers are cut.

### Signs of life

`typing` is repeated every 4 s in bound chats while a turn runs, paused while a streamed reply
grows or an approval waits. `action` is `typing`, `upload_photo`, `upload_file` or
`record_voice`. With `reactions`, a message that reaches a session gets 👀, replaced by ✅ or ❌
when the turn ends (`chat_policy.ack_reactions: "off"` turns this off). These `react` requests say
in `status` what the emoji means (`seen`, `done`, `failed`; also when it is taken off), so that a
plugin whose platform only allows some emoji can pick its own. Reactions the model chose have no
`status`.

### Reactions by the model (#288)

`channel_react {emoji, message_id?, remove?, channel_id?}` puts an emoji on a message of a chat the
session is bound to, or takes it off. It is in the catalog of every session with tools (private
chats and fresh subagents aside) and on the [internal MCP bridge](external-agents.md): a catalog is
frozen when the session starts, and a chat may be bound later. What it may reach is checked on each
call:

- only enabled two-way channels the session is bound to now, with the `reactions` capability;
- without `message_id`, the latest message the session received from its chats (`channel_id` narrows
  them to one channel); otherwise one of the session's messages among the last 2,000 this server
  has seen, or the binding's last message.

The result is `{status: added | removed, emoji, message_id, channel_id}`; whatever fails is an error
result that says why, and the turn goes on. Many platforms keep one reaction of a bot per message,
so a message the model reacted to loses its 👀 first and gets no ✅ or ❌. `ack_reactions: "off"` only
stops Oort's own marks. It counts as read-only (no approval): like an answer, it reaches nothing but
the session's own chat.

### Edits, deletions and reactions

More inbound payloads, for messages of the last 2,000 this server has seen (kept in memory only)
whose chat is still bound to the same session:

| Payload | What the session gets |
|---|---|
| `{"type": "message_edited", message_id, chat_id, thread_id?, sender_id, text, attachments?}` | A new message with the new text; the history itself is never rewritten. An edited command is not run |
| `{"type": "message_deleted", message_id, chat_id, thread_id?, sender_id?}` | A note, without starting a turn |
| `{"type": "reaction", sender_id, chat_id, thread_id?, message_id, emoji, added}` | A note, without starting a turn; only for `added: true` on one of Oort's messages |

A message may also carry `sender_name`, `sender_username`, `chat_title` and `reply_to_text`; the
model reads them as lines above the text.

### Questions

A tool's question (MCP `elicitation/create`) becomes an `elicitation_required` notification: a
card in bound chats, with buttons when a form asks for one choice or a yes or no, and Decline.
Anything else is answered in text: a reply to the card, or `/answer <text>`. Text that does not
fit the form is refused with what was expected. The first answer, here or in Oort, settles the
card everywhere. `default_approval: "web_only"` keeps questions out of reach of the chat, like
approvals. A channel whose rules already list their `events` has to add this one.

### Failures

A refused request may add `"retryable": false` (not tried again) or `"retry_after_ms"` (waited
for instead of the usual 1 s and 2 s, at most 60 s). There are three attempts in any case.

### Webhooks

`{public base URL}/api/channels/{id}/webhook`, and any path below it, hands a GET or POST request to
the channel's process and answers with what it says (`status` 200 when left out). It is shown in
Settings.

- **Anyone can call it.** Oort does not know the platform's signatures, so the plugin must check
  them (`headers` and the exact body are there for that) before it believes a request.
- A reverse proxy in front of Oort must forward this path only, never the rest of `/api`, which
  has no login.
- Bodies up to 2 MiB, 10 s for an answer, 32 requests waiting at a time. `body` is text;
  `body_b64` is used when it is not UTF-8. Cookies are not passed on.
- A channel that is unknown, paused or without the capability answers 404. A plugin that fails or
  answers nonsense gives 502, and its error goes to the log only.
- Responses are sandboxed (`Content-Security-Policy`), because they come from Oort's own origin.

### Chat commands

| Command | |
|---|---|
| `/new <prompt>` | Start a session here |
| `/sessions [number, name or id]` | List recent sessions, or link the chat to one |
| `/bind <session id>`, `/unbind` | Link and unlink the chat |
| `/status`, `/usage` | The session; its tokens and cost |
| `/model [number or name]` | List the models of the session's provider, or switch to one (one the provider does not list works too, by its full id). In an external agent's session: the models the agent offers |
| `/preset [number or name]`, `/agent [number or name]`, `/project [number or name]` | List presets (bots are marked), enabled external agents or projects, or choose what `/new` uses in this chat (`channel_chat_settings`); `default` goes back to the channel's. A preset and an agent exclude each other: choosing one drops the other |
| `/proactive [on\|off\|cancel <number>]` | Whether bots may write to this chat first and what they plan to come back to, see [Proactive outreach](proactive.md) |
| `/compact`, `/retry`, `/stop` | Summarize, try again after an error, stop the turn |
| `/approve [number]`, `/deny [number] [reason]` | Answer a waiting tool call |
| `/answer <text>` | Answer a question |
| `/help` | The list |

`/sessions`, `/model`, `/preset`, `/agent` and `/project` share one picker
(`channels/pickers.rs`, #292). Without an argument they answer with a numbered list that marks
what is in use, 20 to a page (`/sessions`: 8, over the latest 200); `page <n>` shows another. The
argument is a number, an id, a name (upper or lower case), or a part of a name only one has;
when several match, those are listed. A number means what the chat was last shown (kept in
memory), so it needs the list first, and keeps its meaning on later pages.

They work in every bidirectional channel, also as `/command@bot`. The `commands` capability only
adds `set_commands`, for platforms with a command menu.

## Data model

| Table | What a row is |
|---|---|
| `notifications` | One inbox item: `event_type`, `severity`, `title`, `body`, `payload_json` (call id, tool, durations, costs; never secrets), `is_read`, `resolved_at` (when an approval was answered, from anywhere) |
| `notification_channels` | One channel: `kind`, `mode` (`notify_only` / `bidirectional`), `enabled`, `config_json` (the kind's settings; secret values masked on read), `rules_json`, `chat_policy_json`. The `web` row is the inbox itself and cannot be deleted |
| `channel_session_bindings` | A chat (and thread) bound to a session: `(channel_id, external_chat_id, external_thread_id)` is unique; `last_message_id` is what the next answer replies to; `is_direct` (`NULL`: not known yet) and `last_inbound_at` are for [proactive outreach](proactive.md) |
| `channel_chat_settings` | What `/preset`, `/agent` and `/project` chose in a chat (and thread) for its next `/new` |
| `channel_sent_messages` | What the platform called each message a channel sent for a notification (`notification_id`, `channel_id` → message id, chat, thread). The newest 2,000 are kept. Used to edit approval cards and to find the session a reply belongs to, across restarts |

## From an event to a notice

The dispatcher subscribes to Mission Control's notices, so it sees native sessions and external
agents alike.

| Notice | Notification | Notes |
|---|---|---|
| `TurnStarted` | — | The first model call of a turn: a relay starts streaming the reply to bound chats (below) |
| `ApprovalRequired { calls }` | `needs_approval`, one per call, `warn` | Body: session title, tool and a short form of the arguments (`command`, `path`, `url`… else the JSON, 120 characters). The call is remembered as pending |
| `QuestionAsked { request }` | `elicitation_required`, `warn` | [Questions](#questions). Its id is the request's |
| `QuestionSettled { request_id }` | — | Its notification is resolved and its cards edited |
| `CallSettled { call_id }` | — | A pending approval answered in Oort: its notifications are resolved and every card sent for them edited ("Answered in Oort") |
| `TurnEnded { error: None }` | `turn_completed`, `ok` | Body: the start of the last answer. Not for subagents, and not for unattended runs (they get one `scheduled_run_completed` at the end). The answer itself goes to bound chats first (below) |
| `TurnEnded { error: Some }` | `session_halted`, `danger` | |
| a schedule's run ends | `scheduled_run_completed` | `ok` or `danger`, with duration and cost |
| a bot wrote to a web chat [by itself](proactive.md) | `proactive_message`, `info` | Title: the bot; body: the start of the message. Inbox and one-way channels only |

When a turn ends, any approval still pending for that session is settled ("The turn ended"). At
start-up, approvals left open by an earlier run are loaded again so they settle the same way.

## Rules and attention

A channel gets a notice when it is enabled and `Rules::allows` says yes:

- `events` lists the event types it wants (all by default).
- `min_turn_duration_secs` drops `turn_completed` for short turns.
- `quiet_hours` (`HH:MM-HH:MM`, server local time, may wrap midnight) drops everything inside it.
- `only_when_unattended` (default on) drops notices about a session someone is looking at.

"Looking at" comes from the browser: each tab has a `client_id` and reports the session it shows
while visible with `PUT /api/notifications/focus` (on changes and every 30 s). The server keeps
`client → (session, until)` for 75 s per report, and forgets a tab when its event stream closes.
`ChannelHub::watched(session)` is true while any tab's entry is live. Opening a session marks its
notifications read for every tab (an `updated` event on the stream).

The inbox is the `web` channel: its rules decide what is stored at all.

## Building the outbound message

`OutboundMessage { target, title, text, severity, url, actions, stickers, attachments, format }`:

- **Target.** For a bidirectional channel whose chat is bound to the session: that chat and
  thread, replying to the binding's `last_message_id`. Otherwise the channel's `config.chat_id`,
  or `"default"` (the plugin decides what that means, typically its configured chat).
- **URL.** `{public base URL}/#/chat/{session}`, so the message can link back.
- **Actions.** For `needs_approval` on a bidirectional channel whose `default_approval` allows
  remote answers: `deny:<notification>` and `approve:<notification>` buttons.
- **Replies to bound chats.** When a turn completes, its answer is sent to every chat bound to
  the session, in pieces of at most `max_message_len` characters (3,500 by default), the first replying to the user's last
  message. Those channels are then skipped for the `turn_completed` notice, so nobody gets the
  answer twice.
- **Streamed replies (#219).** `channels/stream.rs`: when a turn starts in a session bound to a
  bidirectional channel whose `chat_policy_json.stream_mode` is not `off`, a relay follows the
  session's hub. `auto` (the default) streams natively when the kind has the `stream` capability
  (`stream_start` / `stream_delta` / `stream_end`), else sends once and edits (`edit`
  capability); `edit` never uses the native stream. The first text waits 300 ms; later updates
  come at most once per `stream_interval_ms` (default 1000, 300–60000). The latest step's text
  is shown, with a status line while a tool runs (`⚙️ tool: summary`) or an approval waits;
  past the channel's message length the reply goes on in another message. When the turn ends the
  dispatcher hands the relay the final answer (stickers included); channels whose streamed
  reply then shows it whole get no second reply. A halted turn ends the streamed message with
  `⚠️ Halted: …`, a cancelled one with `⏹️ Cancelled`. A channel whose updates failed gets the
  usual whole reply.

`deliver()` (`channels/delivery.rs`) then, in a detached task: picks the adapter (skipping channels whose kind is not
running), rewrites stickers (`channels/stickers.rs`, see "Stickers" below), and calls
`adapter.send` up to 3 times with a 10 s limit each, waiting 1 s and then 2 s between attempts
unless the channel [says otherwise](#failures).
A sent notification's reference is stored in `channel_sent_messages`. Settling an approval
calls `adapter.edit` on every message sent for it (when the kind can edit), with the outcome
appended and no buttons.

## Inbound routing

`inbound::route(channel, event)` is the single entry point, for plugin processes and for the
loopback's HTTP endpoint alike:

1. The channel must exist, be enabled and be `bidirectional`.
2. **Action** (a button): the sender must be in `allowed_senders` and `default_approval` must
   allow remote answers. `approve:<id>` / `deny:<id>` answers the approval through the same
   path as the inbox (`answer_approval`): the session gets `InputRequest::Approval`, the
   notifications are resolved and every channel's card is edited ("Approved by <sender>
   (<channel>)").
3. **Message**: `ChatPolicy::admit` checks the sender and the group policy (`mention_only`:
   group messages must mention the bot; `direct_only`: no groups; `open`). A stranger gets no
   answer at all. A `sticker` becomes a line of text (a marker when Oort has the sticker).
4. A message starting with `/` is a [chat command](#chat-commands) (an unknown one gets the help
   text). `/new` creates a session with the policy's
   project and approval, and either its agent or its preset, provider and model, then binds the
   chat and steers the rest of the line in.
5. Anything else goes to the session the chat and thread are bound to; or, if the message
   replies to a message Oort sent for a notification (`channel_sent_messages`), to that
   notification's session, binding the chat on the way. The text is sent as `Steer` input, and
   the message id becomes the binding's `last_message_id`.

`route` answers with `InboundOutcome { accepted, reason, session_id, replies }`; the replies are
sent back to the chat as messages.

## The plugin channel runtime

`channels::runtime` keeps one `DuplexProcess` per enabled channel whose kind an active plugin
declares.

- **Reconcile.** `reconcile` runs at start-up and every time something calls
  `Runtime::changed()` (a channel is created, changed or deleted, plugins reload). For each
  enabled channel it computes what should run: the plugin (first active one declaring the
  kind), the command, and the `init` message with `config_json` resolved (`env:NAME` values
  read from the server's environment; a missing one is a problem shown in Settings and the
  channel does not start). A fingerprint of plugin digest, directory, command and the resolved
  `init` is compared with what runs: a different one is stopped and started again, a missing
  one stopped. Secrets in the resolved configuration live only in memory.
- **Supervision** (`DuplexProcess`, in `oort-plugins`). Start the process, send `init` (20 s to
  answer), then mark it healthy. If it exits, or `init` fails, wait 0.25 s, doubling after each
  failure in a row up to 30 s, and start again. To stop: send `shutdown`, wait up to 2 s, then
  kill the process group.
- **Calls.** `send`, `edit` and `health_check` are requests with a fresh `id`; the answer with
  that `id` resolves them (8 s each). While the process is starting or backing off a call fails
  at once (`NotReady`), which the dispatcher's retries absorb.
- **Inbound.** Lines with `{"event": "inbound"}` go into a queue of 256 (overflow is dropped
  with a warning) that `forward` hands to `inbound::route`.
- **Status.** `RuntimeView { plugin_id, plugin_name, state, detail, last_stderr }` with `state`
  `starting`, `healthy`, `backing_off`, `stopped` or `error`; Settings shows it on the channel.

## Writing a channel plugin

A minimal plugin that answers every request and never receives anything:

```toml
# oort-plugin.toml
[plugin]
id = "echo-channel"
name = "Echo Channel"
version = "0.1.0"

[[channels]]
kind = "echo"
command = "python3 channel.py"
capabilities = []            # add "edit", "inbound", "attachments" … as you implement them
```

```python
# channel.py
import json, sys

def answer(req, **extra):
    print(json.dumps({"id": req["id"], "ok": True, **extra}), flush=True)

for line in sys.stdin:
    req = json.loads(line)
    method = req.get("method")
    if method == "send":
        msg = req["message"]
        print("would send:", msg["title"], msg["text"], file=sys.stderr, flush=True)
        answer(req, ref={"platform_message_id": "1", "chat_id": msg["target"]["chat_id"]})
    elif method == "shutdown":
        answer(req)
        break
    else:  # init, health_check, edit
        answer(req)
```

Things to get right in a real one:

- Answer `init` only once the platform is reachable; fail it with `{"ok": false, "error"}` and
  Oort shows the error and retries with backoff.
- Write one JSON object per line and flush. Log to stderr; its last line is shown in Settings.
- Never echo secrets from `config` into errors or stderr.
- Return the platform's own ids in `ref`: Oort sends them back in `edit` and matches replies with
  them.
- With `inbound`, emit `{"event": "inbound", "payload": {...}}` from a reader thread, set
  `mentioned_bot` and `is_direct` so the group policy works, and pass `reply_to_message_id` so
  replies reach the right session.
- Pass the platform's rate limits on as `retry_after_ms`, and `"retryable": false` when a chat is
  gone, instead of sleeping in the plugin.

[`examples/plugins/oort-file-channel`](../../examples/plugins/oort-file-channel) (a folder as the
"platform") and [`oort-telegram-channel`](../../examples/plugins/oort-telegram-channel) (the Bot
API with long polling, buttons, edits, topics and stickers) are complete references, each with
tests against a mock.

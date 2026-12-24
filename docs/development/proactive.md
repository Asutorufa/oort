# Proactive outreach

[← Developer guide](../DEVELOPMENT.md)

A Named Bot writes to a chat first (#293), in a messaging app or in the web UI: to follow up on
something, not to report like a cron job. What it says is decided in a session of its own; only
what was really sent reaches the chat and its session.

## Where the code lives

| Path | What it does |
|---|---|
| `crates/server/src/channels/proactive.rs` | Sends a message to a direct chat and records it in the bound session; writes it to a chat of the web UI |
| `crates/server/src/channels/dispatch.rs` | `proactive_message`: tells the user about one in the web UI |
| `crates/server/src/channels/turns.rs` | One thing at a time per chat |
| `crates/proactive` | The limits, times and prompts, as plain functions of stored facts |
| `crates/server/src/proactive/mod.rs` | Looks every 20 s at what is due, one thing at a time per bot |
| `crates/server/src/proactive/tools.rs` | The bot's tools |
| `crates/server/src/proactive/followups.rs` | What becomes of a follow-up that is due |
| `crates/server/src/proactive/heartbeat.rs` | Looks a few times a day |
| `crates/server/src/proactive/dream.rs` | Goes over the day at night |
| `crates/server/src/proactive/decide.rs` | Asks the bot whether to write |
| `crates/server/src/proactive/apart.rs` | The sessions a bot has to itself |
| `crates/server/src/proactive/gate.rs` | Collects the facts, asks the limits, sends once per run |
| `crates/server/src/proactive/api.rs` | `/api/bots/{id}/proactive` |
| `crates/server/src/channels/outreach.rs` | `/proactive` in a chat |
| `crates/storage/src/proactive.rs`, `proactive/*.rs` | Tagged messages; settings, chats (`chats.rs`: which ones a bot has), mutes, runs, follow-ups, scratchpad, nights |
| `web/src/views/bots/BotOutreach.tsx` | "Writing first" in the bot editor |
| `web/src/components/chat/OutreachTurn.tsx` | Shows a recorded message as the bot's own |

## Which chats

A chat is known by `(channel_id, chat_id, thread_id)`. A bot has two kinds (`bot_chats`), and the
same limits, mutes and follow-ups are kept for both:

- **Messaging-app chats**: the bindings whose session belongs to it.
- **Chats of the web UI**: its sessions themselves, as `(web, <session id>, '')`. `web` is the
  channel of the notification center, so nothing else had to change in the tables.

A session with the bot (`$.memory.bot_id` of its config) is a web chat unless it is

- archived, private, or a hidden message branch,
- a subagent, was ever run by a schedule or trigger, or is one the bot decides in,
- bound to a messaging-app chat: it is that chat then, and not listed twice,
- or was ever bound to a group (`group_sessions`): others spoke there.

After `/new` or `/unbind` a session that was bound to a direct chat is a web chat. `/proactive off`
was about the messaging-app chat, so it does not carry over.

Editing a message or switching branches goes on in another session. What is kept about the chat, its
follow-ups and the choice of it [for looks](#heartbeats) go along (`move_web_chat`); deleting the
session drops them.

## Direct chats only

`channel_session_bindings.is_direct` is what the chat's own messages say (`is_direct` of an
[inbound message](notifications.md#plugin-channels-98)). Nothing is ever sent to a group, nor to a
chat bound before the column existed: there it is `NULL`, which counts as "do not send", until the
next message (a command is enough) fills it in. Settings → Notifications marks such bindings.
`last_inbound_at` is when the chat last wrote something other than a command.

## Sending and recording

`channels::proactive::send` puts the text through the ordinary delivery (Markdown, stickers,
splitting, retries, voice replies), as a new message rather than a reply. Then it appends a note to
the session the chat is bound to, without running it:

```text
[You sent this proactively at 08:12 JST on 2026-12-23. It is your own message, not a request of mine.]
<proactive_message>
How did the talk go?
</proactive_message>
```

The note has the **user** role, because an external agent that resumes its own session is only given
the user messages after the last answer. What it really is stands in `message_tags` (`source =
proactive_outreach` and the words as sent), beside the append-only `messages`, so nothing about it
reaches a request. The API gives it as `tag` on the message; the web UI shows it as the bot's own
turn, the Markdown export as the assistant's words, and it cannot be edited. Forks and message
branches keep the tags of the messages they take over.

**No crossing messages.** A chat is held (`channels/turns.rs`) while one of its messages is handed to
its session, and from the last check before sending until the note is written. So a message that
arrives while the bot is deciding is seen by the check, and one that arrives while it is sending
comes after the note. If the session gets busy in between (someone wrote in the web UI), the note is
retried and then steered into the running turn, without a tag.

**In the web UI** there is no channel to go through: the note in the session *is* the message
(`append_tagged`), and the web UI shows it as the bot's turn. What the user types there does not wait
for the chat's lock, so the note is only written as the message right after those the check saw; if
anything came first, nothing is sent and the right to send is given back. Nor is it ever steered into
a running turn.

Then the notification `proactive_message` calls the user: into the inbox (unread count, browser
popup, a click opens the session) and to every enabled one-way channel whose
[rules](notifications.md) want it, which is where a push service (FCM, Web Push) would come in.
Two-way channels do not get it, since whether a bot may write first there is decided for each chat.
The inbox's own rules apply as well: nothing about a session open in a foreground tab. The message is
in the session either way, also with the inbox switched off.

## When a bot may write

Off until switched on per bot (`proactive_settings`; bot editor → *Writing first*). A message has to
pass all of these (`oort_proactive::check`), asked before a token is spent and again under the
chat's lock right before sending:

| Limit | Default | When it stops a message |
|---|---|---|
| `enabled` | off | until switched on |
| `/proactive off` | – | until `/proactive on`; per chat, for every bot, and it outlives `/unbind` |
| `max_unanswered` | 3 | until the user writes; commands do not count |
| `daily_budget_usd` | none | until the bot's local midnight |
| `daily_limit` | 2 | until the bot's local midnight; all chats together |
| `quiet_hours` | 22:00-08:00 | until they end, in the bot's `timezone` |
| the conversation | 10 minutes | after the user last wrote |
| `cooldown_secs` | 4 hours | since the last message; doubled for each unanswered one |

The user's last words are those in the chat or in its session, whichever is later. Notes of outreach
are not the user's words. A web chat is muted in the bot editor.

Every decision and every night is a row of `proactive_runs` (the newest 200 per bot stay, and all of
the last 48 hours, from which the day's limits are counted): `running`, then `sent`, `silent`,
`error`, `cancelled` or, for a night, `done`. `claim_outreach` takes the right to send in one
transaction with the count of the day, so two runs cannot both take the last message and a run never
sends twice, nor after it has ended; a failed delivery gives it back and the run ends as `error`.
The chat must also still be as it was when the run began (`gate::Seen`: same session, no new
message), or what the bot was about to say is dropped.

`GET /api/bots/{id}/proactive` gives settings, chats and the latest runs. A chat has `is_web`, the
`title` of its session, and `open`: a direct chat, neither muted nor archived, whose channel is on.
`PUT` changes any part of the settings; `POST …/mute` does what `/proactive on` and `off` do for one of the bot's chats,
`DELETE …/followups/{id}` cancels one, `PUT …/scratchpad` writes the scratchpad.

## Follow-ups

A session with a bot that may write first gets three more tools: `schedule_followup {intent, at |
in_minutes, topic_key?}`, `list_followups` and `cancel_followup {id | topic_key}`. Like
`channel_react` they need no approval. They are part of the catalog frozen when the session is made,
so after switching outreach on, an existing chat gets them with `/new` or *Refresh tools & prompt*.
Schedules, triggers, subagents, private chats and external agents do not have them, and a call fails
unless the session is bound to a direct chat or is a web chat. The follow-up belongs to that chat.

A follow-up is a note to the bot itself, not a message: whether there still is something to say is
decided when it is due. A pending one with the same `topic_key` is replaced, a bot has at most 10,
and the time gets a jitter of up to a tenth of the wait (15 minutes at most). The user sees them with
`/proactive`, drops one with `/proactive cancel <number>` (or `all`), or uses the bot editor.

When one is due (`proactive_followups.next_at`):

| Then | What happens |
|---|---|
| Found more than 2 hours late (the server was down) | dropped |
| Outreach off, muted, too many unanswered, or the preset is no bot any more | dropped |
| The chat talks to another bot, or is no direct chat | dropped |
| `/new` in the meantime | goes on with the chat's new session |
| A web chat was archived or bound to a messaging app | dropped |
| Quiet hours, limits, cooldown, the user is writing, the session is busy | postponed until that is over, at most 24 hours |
| Otherwise | the bot decides |
| The conversation went on while it was deciding, or it failed | once more after 15 minutes, then dropped |

## Heartbeats

With `heartbeats_per_day` (1–3, default 0: none) a bot also looks by itself whether there is something
to say. The hours outside the quiet ones are cut into that many
equal parts and each gets one random time, so it is never the same twice. Only the next time is
stored (`proactive_state.next_heartbeat_at`); changing the settings it depends on plans it anew.

A look that a limit stands against, or found more than 30 minutes late, is left out without asking a
model: there is always another one. So is one in a chat whose user never wrote anything.

**Where it looks** (`gate::heartbeat_chat`): in one chat, which a person can choose in the bot editor
(`heartbeat_channel_id`, `heartbeat_chat_id` and `heartbeat_thread_id` of the settings, all `null` by
default). Without a choice, or while the chosen chat is not `open` (muted, archived, bound elsewhere,
its channel off, gone), it is the open chat the user last wrote in, of both kinds. The choice stays
and counts again once the chat is open. Limits are no reason to look elsewhere: a look the chosen
chat's cooldown stands against is left out. `PUT` refuses to choose a chat that is not open.

The **scratchpad** (`proactive_state.scratchpad`, at most 4,000 characters, one per bot) is what the
bot keeps in mind for this. It writes it with `outreach_scratchpad`, in its chats and while
deciding, sees it each time it decides, and the person reads and changes it in the bot editor. It is
the bot's, not a chat's: what one person told it can show in what it writes to another. The tool
refuses in a session that is or was bound to a group chat, or to a chat not known to be a direct
one, so nobody else there reads it or puts words into later decisions.

## Deciding

`proactive::decide` makes a new, archived session with the bot's persona, its `memory` and
`utilities` groups and those of its MCP servers that can be reached (one that is down is left out
with a warning), but without the provider's own server tools, which the tool policy does not reach.
It runs one prompt in it unattended: tool policy `none` (read-only tools outside the workspace), at
most 8 model calls and what is left of the day's budget. The prompt (`oort_proactive::prompt`) is
small and complete: why it is asked, the local time, when the user last wrote, the last 16 messages
of the chat's session (6,000 characters at most) and the bot's last five messages by itself, its
pending follow-ups in the chat and its scratchpad. All of that, its own note included, is marked as
data.

The session has two tools more, `send_proactive_message` and the scratchpad, and neither follow-up tools (a follow-up that
plans the next one would never end) nor `channel_react`. Only what is passed to that tool reaches the
chat, once, through the check above; an answer, an error or a limit stays in the session. The newest
30 of these sessions are kept per bot; the bot editor links them from *Recent decisions*.

## Night notes

With `dreaming` (off by default, and independent of `enabled`) a bot goes over what was said since the
last time, at a random moment between 03:00 and 05:00 of its time zone. A night missed while the
server was down is made up for. Without anything new nothing is asked, so it costs nothing.

It reads the new messages of up to 10 conversations with the bot (16,000 characters in all, tool
calls and results left out). Not read: private and archived chats, subagents, schedules and triggers,
and sessions that a group chat is or ever was bound to (`group_sessions`).

It runs like a decision, in an archived session of its own, but with a prompt instead of the bot's
persona and only one tool, `save_notes`. That keeps three notes in the
[Memory Notebook](tools.md), each at most 1,500 characters:

| Note | About |
|---|---|
| `dream-{bot}-preferences` | What the user likes and does not want |
| `dream-{bot}-open_threads` | What is unfinished or coming up |
| `dream-{bot}-own_messages` | Which messages it sent first were welcome |

They are always `bot_only`, whatever the bot's memory access is, and the bot finds them with
`memory_search` like any other. The person can read, change, switch off or delete them: a changed
one is what the next night starts from, one that is switched off is neither shown nor written. A
night that failed or found the day's budget used up leaves its messages for the next one. Switched
off while a night is going on, that night saves nothing more. Its cost counts towards
`daily_budget_usd`.

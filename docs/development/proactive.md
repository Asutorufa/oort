# Proactive outreach

[← Developer guide](../DEVELOPMENT.md)

A Named Bot writes to a messaging-app chat first (#293): to follow up on something, not to report
like a cron job. What it says is decided in a session of its own; only what was really sent
reaches the chat and its session.

## Where the code lives

| Path | What it does |
|---|---|
| `crates/server/src/channels/proactive.rs` | Sends a message to a direct chat and records it in the bound session |
| `crates/server/src/channels/turns.rs` | One thing at a time per chat |
| `crates/proactive` | The limits, as plain functions of stored facts |
| `crates/server/src/proactive/gate.rs` | Collects the facts, asks the limits, sends once per run |
| `crates/server/src/proactive/api.rs` | `/api/bots/{id}/proactive` |
| `crates/server/src/channels/outreach.rs` | `/proactive` in a chat |
| `crates/storage/src/proactive.rs`, `proactive/gate.rs` | Tagged messages; settings, chats, mutes and runs |
| `web/src/views/bots/BotOutreach.tsx` | "Writing first" in the bot editor |
| `web/src/components/chat/OutreachTurn.tsx` | Shows a recorded message as the bot's own |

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

Which chats a bot has is the bindings whose session belongs to it; the user's last words are those in
the chat or in its session, whichever is later. Notes of outreach are not the user's words.

Every decision is a row of `proactive_runs` (the newest 200 per bot stay): `sent`, `silent`,
`error` or `cancelled`. `claim_outreach` takes the right to send in one transaction with the count
of the day, so two runs cannot both take the last message and a run never sends twice; a failed
delivery gives it back. The chat must also still be as it was when the run began (`gate::Seen`: same
session, no new message), or what the bot was about to say is dropped.

`GET /api/bots/{id}/proactive` gives settings, chats and the latest runs; `PUT` changes any part of the
settings; `POST …/mute` does what `/proactive` does from the web UI.

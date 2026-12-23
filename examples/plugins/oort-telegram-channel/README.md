# oort-telegram-channel

A zero-dependency (Python 3.8+ standard library) Telegram Bot channel plugin for Oort.

## Features

- **Notifications & Rich Markdown replies**: Sends Oort lifecycle events (`turn_completed`, `needs_approval`, `elicitation_required`, `session_halted`, `scheduled_run_completed`) to a Telegram chat or forum topic (`message_thread_id`). Reports `formats: ["markdown", "plain"]` (or `["plain"]` when `parse_mode` is `plain`) and `max_message_len: 4096`. Markdown replies use Telegram's Bot API 10.1+ **Rich Messages** (`sendRichMessage` with `rich_message: {"markdown": ...}`) for native tables, headings, lists, collapsible blocks, and math, automatically falling back to `sendMessage` with Telegram HTML conversion when unavailable.
- **Remote approvals & questions**: Renders inline keyboard buttons (`Approve` / `Deny`, and single-choice / yes-no question cards) — single row for compact sets, one button per row for larger lists — and edits or deletes the message once answered in Telegram or Oort.
- **Files & voice (`attachments`, `voice`)**: Downloads inbound photos, voice notes, audio, video, animations, and documents into Oort's `staging_dir` via `getFile`. Sends outbound files and voice replies (`sendVoice` for OGG/OPUS, `sendAudio` for MP3/M4A, `sendPhoto`/`sendAnimation`/`sendVideo`/`sendDocument` as appropriate) from `staging_dir` or inline base64.
- **Typing & reactions (`typing`, `reactions`)**: Forwards `typing`, `upload_photo`, `upload_file` (`upload_document`), and `record_voice` via `sendChatAction`. Applies reactions via `setMessageReaction` and maps Oort's ack `status` hints (`seen` → `👀`, `done` → `👍`, `failed` → `👎`) to Telegram's supported reaction allowlist; model-chosen emojis from `channel_react` are passed through directly.
- **Delete (`delete`)**: Removes obsolete messages via `deleteMessage`, treating already-deleted messages as success.
- **Native streaming (`stream`)**: Private chats prefer `sendRichMessageDraft` → `sendMessageDraft` (animated draft previews) and finalize with `sendRichMessage` → `sendMessage`. Group chats — or chats/servers where drafts are unavailable — use `sendRichMessage` + `editMessageText(rich_message)`, falling back to classic `sendMessage` + `editMessageText(HTML)`. Set Oort's chat policy `stream_mode` to `"edit"` or `"off"` to override.
- **Commands menu (`commands`)**: Registers Oort's slash commands with `setMyCommands` after `init`.
- **Stickers (`stickers`)**: A sticker you send reaches the session as the matching sticker of a pack imported into Oort from that Telegram set (or as its emoji). Oort stickers in a reply arrive as Telegram stickers (`sendSticker`; PNG as a photo, GIF as an animation). Each is uploaded once, then sent by the `file_id` Telegram returns; one that cannot be sent becomes its emoji.
- **Bidirectional chat (`inbound`, `webhook`)**: Supports `getUpdates` long polling (default) or Telegram webhooks (`transport: "webhook"`, verified with `X-Telegram-Bot-Api-Secret-Token` and deduplicated by `update_id`). Forwards `message_edited`, `message_reaction`, and sender/chat/reply metadata (`sender_name`, `sender_username`, `chat_title`, `reply_to_text`). Group slash commands like `/new@your_bot` are normalized automatically.
  - Note: Telegram's Bot API does not send update events when users delete messages, so inbound `message_deleted` events are not available.
- **Retry hints**: Maps Telegram `429` responses to `retryable: true` with `retry_after_ms`, `5xx`/network errors to `retryable: true`, and `4xx` errors (such as blocked bot or bad request) to `retryable: false`.

## Setup

1. Create a bot with `@BotFather` and copy its token.
2. Copy or link this directory into `~/.oort/plugins/`:
   ```bash
   cp -r examples/plugins/oort-telegram-channel ~/.oort/plugins/
   ```
3. In Oort **Settings → Plugins**, click **Reload** and enable **Telegram Channel**.
4. In **Settings → Notifications & Channels**, add a **Telegram Bot** channel:
   - **Bot token**: paste the token or use `env:TELEGRAM_BOT_TOKEN`.
   - **Default chat ID**: your Telegram user ID (for DMs) or group/channel ID (e.g. `-100...`).
   - For **bidirectional** mode, add your numeric Telegram user ID to **Allowed senders** (Oort drops messages from unlisted senders).
   - For **webhook** mode, set **Inbound transport** to `webhook` (requires Oort to be reachable at a public HTTPS URL). Optionally set **Webhook secret token** (`env:TELEGRAM_WEBHOOK_SECRET`); otherwise a random token is generated on start.
5. Click **Send test** to verify `getMe` and test message delivery.

## Running tests

```bash
python3 -m unittest discover -s examples/plugins/oort-telegram-channel -v
```

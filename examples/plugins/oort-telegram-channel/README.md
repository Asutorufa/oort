# oort-telegram-channel

A zero-dependency (Python 3.8+ standard library) Telegram Bot channel plugin for Oort.

## Features

- **Notifications**: Sends Oort lifecycle events (`turn_completed`, `needs_approval`, `session_halted`, `scheduled_run_completed`) to a Telegram chat or forum topic (`message_thread_id`), with HTML or plain text formatting.
- **Remote approvals**: Renders `Approve` / `Deny` inline keyboard buttons and edits the message in place (removing the buttons) once answered in Telegram or Oort.
- **Stickers**: A sticker you send reaches the session as the matching sticker of a pack imported into Oort from that Telegram set (or as its emoji). Oort stickers in a reply arrive as Telegram stickers (`sendSticker`; PNG as a photo, GIF as an animation). Each is uploaded once, then sent by the `file_id` Telegram returns; one that cannot be sent becomes its emoji.
- **Bidirectional chat**: Uses `getUpdates` long polling so you can start or steer sessions directly from Telegram (`/new <prompt>`, `/bind <session id>`, `/unbind`, `/stop`, `/status`, `/help`, or replying to a notification). Group slash commands like `/new@your_bot` are normalized automatically.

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
5. Click **Send test** to verify `getMe` and test message delivery.

## Running tests

```bash
python3 -m unittest discover -s examples/plugins/oort-telegram-channel -v
```

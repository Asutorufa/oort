# Reference plugins

| Plugin | What it does |
| --- | --- |
| [`oort-github-plugin`](oort-github-plugin) | Webhook for issues (label `oort-auto`), pull requests, `@oort` comments and failed workflow runs; posts the result as a comment |
| [`oort-jira-plugin`](oort-jira-plugin) | JQL polling for tickets behind a firewall, or a webhook; posts a comment and can move the ticket on |
| [`oort-file-channel`](oort-file-channel) | A `[[channels]]` reference: delivers notifications into a folder and reads chat messages from it (duplex NDJSON, schema-driven config) |
| [`oort-telegram-channel`](oort-telegram-channel) | Connects Oort to a Telegram bot via the Bot API (Rich Messages with native Markdown tables, streaming drafts with edit fallback, inline buttons, edits/deletes, files & voice, typing, reactions, bot commands, stickers, polling or webhooks, bidirectional chat) |
| [`oort-rainy-day`](oort-rainy-day) | A `[[chat_scenes]]` reference: rain on the composer and a frog who stops it, in one HTML file without commands |

They need only Python 3.8+ (`oort-rainy-day` nothing). The trigger plugins' settings are environment variables of the Oort server, listed at
the top of each script.

1. Copy the directory to `~/.oort/plugins/` (or link it: `POST /api/plugins/link`).
2. Settings → Plugins → Reload, review the commands, switch it on.
   A chat scene is then in Settings → General & appearance → Chat scene; the next steps are for triggers.
3. Settings → Triggers: choose the target project and switch the trigger on.
4. Webhooks: point GitHub or Jira at the endpoint shown there. Oort has no login of its own, so
   let the reverse proxy forward nothing but `/api/webhooks/`.

`oort-plugin.toml` and the JSON each command gets and answers are described in
[docs/development/plugins.md](../../docs/development/plugins.md) (channel processes: [notifications.md](../../docs/development/notifications.md)).

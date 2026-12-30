# Developing Oort

The guide for working on Oort itself: how it is built, how to run it while developing, and how
each feature works inside. For what Oort is and how to start using it, see the
[README](../README.md).

## Requirements

- Rust 1.88 or newer (edition 2024)
- Node.js 20.19+ or 22.12+ for `web/` (the web unit tests need 22.18+)
- Python 3.8+ only to run the example plugins and their tests

## Quick start

```bash
cargo run -p oort-server
```

```bash
cd web && npm install && npm run dev
```

Open the URL Vite prints (default http://localhost:5173). The built-in `Mock (offline)` provider
needs no key, so the app works without any account. See [Running the app](development/app.md)
for the other ways to run it and every server flag.

## Guide

| Page | What it covers |
|---|---|
| [Architecture](development/architecture.md) | The crates and how they depend on each other, the server's modules, how a message reaches the screen, the database tables, the web app's layout, the LLM provider library |
| [Running the app](development/app.md) | The UI at a glance, development and release builds, server flags, HTTP and HTTPS on one port, secrets as `env:NAME` |
| [Sessions and the agent loop](development/sessions.md) | Titles, frozen tools, thinking levels, loop errors and retries, subagents, `/` commands, Plan and Act, the approval pipeline |
| [Tools, MCP and skills](development/tools.md) | Built-in tools, MCP OAuth, on-demand and live-discovered MCP servers, skills, tool output limits, file delivery |
| [Chat UI features](development/ui.md) | Intelligent UI widgets, sharing, stickers, UI languages, usage and budget, Mission Control |
| [External agents and handoff](development/external-agents.md) | ACP agents, Codex app-server, forwarded MCP servers, the stdio MCP relay, handoff between agents |
| [Remote nodes](development/remote-nodes.md) | `oort-node`: working on machines behind NAT or without SSH, its options, what it exposes, the protocol |
| [Plugins](development/plugins.md) | `oort-plugin.toml`, trust and digests, hooks, what plugins can bring |
| [Schedules and triggers](development/automation.md) | Cron schedules, webhooks and pollers, unattended runs |
| [Proactive outreach](development/proactive.md) | Messages a bot sends by itself: to which chats of messaging apps and the web UI, how they are recorded |
| [Notifications and IM channels](development/notifications.md) | The inbox, rules, channels, plugin channel processes and their protocol, chat commands, stickers in channels |
| [HTTP API](development/api.md) | Every route |
| [Testing and releasing](development/testing.md) | Checks to run, where the tests are, how a release is made |

## Words used in this guide

- **Session**: one conversation. Its system prompt, tool catalog and configuration are frozen
  when it is created, so the provider's prompt cache stays valid.
- **Turn**: everything from one user message to the agent's final answer. **Step**: one model
  call and the tool calls it makes; each step is saved in one transaction.
- **Preset**: a saved provider, model, prompt, MCP servers, skills and approval policy that new
  sessions start from. **Project**: named workspace folders with a default preset.
- **External agent**: an agent Oort drives but does not implement (ACP or Codex app-server).
- **Unattended run**: a session started by a schedule or trigger, where nobody can answer an
  approval.

## Rules of the codebase

- Library crates use `thiserror` for errors and `tokio` for async work.
- Request bodies, tool arguments and frozen tool catalogs are canonical, key-sorted JSON
  (`oort_llm::canonical`), so their bytes never change between runs.
- `messages` and `compactions` are append-only; schema changes are new migrations in
  `crates/storage/migrations/`, never edits of old ones.
- Every source file stays under 1,000 lines.
- User-facing strings are translated in English, Japanese and Korean (`web/src/i18n/`).
- When you change flags, routes or the architecture, update the page of this guide that
  describes them.

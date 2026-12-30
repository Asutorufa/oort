<div align="center">

<img src="web/public/favicon.svg" alt="Oort logo" width="88" height="88">

# Oort

**Your own AI agent workspace.** Chat with the model you like, let it search, read, write and run things, and stay in control of every step, on your own machine.

[![Website](https://img.shields.io/badge/website-oort--ai.github.io-C83E2B)](https://oort-ai.github.io/)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue)](Cargo.toml)
[![Built with Rust](https://img.shields.io/badge/built%20with-Rust-orange)](Cargo.toml)
![Self-hosted](https://img.shields.io/badge/self--hosted-yes-2ea44f)

<img src="docs/assets/demo-everyday.png" alt="Oort Everyday mode with interactive cards" width="860">

[Website](https://oort-ai.github.io/) · [Features](#features) · [Showcase](#showcase) · [Quick start](#quick-start) · [Providers](#supported-providers) · [Configuration](#configuration)

</div>

## Features

- 🔀 **Bring any model.** OpenAI, Anthropic, Gemini, DeepSeek, Qwen, GLM, xAI, MiniMax, Kimi, OpenCode, Azure, Cloudflare, Ollama, the many other providers listed on [models.dev](https://models.dev) and any compatible endpoint. Switch models, and how hard they think, in the middle of a chat.
- 🌿 **Everyday & Workbench modes.** Switch between a calm **Everyday** workspace (with **My Bots**, **Memory Notebook**, **Routines & Goals**) and a full **Workbench** developer view, with Light/Dark themes and Forest Sage, Terracotta, or Monochrome accents.
- 🤝 **Bring your coding agents.** Run Claude Code, Codex, Antigravity or any ACP agent as a chat—locally, over SSH/HTTP or on a connected machine—with the same approvals, plans, cards and history.
- ✅ **Plans, approvals & OS sandbox.** Review structured multi-step plans before execution, inspect inline diffs for file changes, auto-approve safe commands with static allow/deny rules, and confine shell commands in an OS-level sandbox.
- 🎛️ **Interactive cards & canvas.** Live charts, clickable diagrams, tables, forms, calculators, quizzes and multi-column layouts stream in as the model writes. Larger apps open in a side canvas.
- 🗂️ **Projects, SSH & Git worktrees.** Group chats into multi-folder projects, work on remote hosts over SSH or on [any machine that dials in](docs/development/remote-nodes.md), isolate chats in Git worktrees, and use an editor, Git diff viewer and terminal right beside the chat.
- 🧩 **Extensible by design.** Connect MCP servers, reusable `SKILL.md` workflows, plugin bundles, pluggable live `@` context providers, an editable **Personal Memory Notebook**, schedules, webhooks and subagents.
- 💰 **Prompt caching & cost tracking.** Canonical JSON serialization keeps prefix caches deterministic, paired with a monthly spend and budget tracker.

The interface supports English, Japanese and Korean, installs as a mobile/desktop PWA, takes voice input, and includes animated stickers and conversation branching.

## Showcase

**A quick tour: Everyday mode, interactive cards, Memory Notebook, My Bots, Workbench mode & Plan review**

<img src="docs/assets/demo-tour.gif" alt="Oort tour: Everyday mode with live metrics and clickable diagram, Memory Notebook, My Bots, switching to Workbench mode and reviewing an interactive Plan" width="860">

| Interactive Plan & Approval (Workbench) | Everyday / Workbench & Accent Themes |
|---|---|
| <img src="docs/assets/demo-plan.png" alt="Workbench mode showing Plan v1 with editable steps, risks and approval controls" width="420"> | <img src="docs/assets/demo-settings.png" alt="General and appearance settings with Everyday and Workbench modes and accent themes" width="420"> |

## Quick start

Oort runs from source. You need [Rust](https://rustup.rs) 1.88+ and [Node.js](https://nodejs.org) 20.19+ or 22.12+.

```bash
git clone https://github.com/Asutorufa/oort.git
cd oort && (cd web && npm install && npm run build) && cargo run --release -p oort-server --features embed-web
```

The web UI is embedded into `target/release/oort-server`, so the binary runs standalone from any folder (`make build-release` rebuilds it later). On macOS, `make macos-app` packages a native menu bar `target/release/Oort.app` storing data in `~/.oort`.

1. Open <http://127.0.0.1:3000> (HTTP and HTTPS share the same port with an auto-generated self-signed certificate).
2. Open **Settings** (`⌘,` / `Ctrl+,`) → **Models** and add a provider key (or use `env:NAME` to keep keys out of SQLite).
3. No key yet? Pick the built-in **Mock (offline)** provider to explore immediately.

> [!IMPORTANT]
> Oort has no sign-in by design. Keep it bound to `127.0.0.1` (the default); anyone who can reach it can use your keys and tools.

## Supported providers

| Provider | Example model | Web search | Read URLs | Run code | Notes |
|---|---|:-:|:-:|:-:|---|
| OpenAI | `gpt-5.1` | ✅ | | ✅ | Responses or Chat Completions |
| Anthropic | `claude-sonnet-4-5` | ✅ | ✅ | ✅ | Extended thinking & prompt caching |
| Google Gemini | `gemini-2.5-flash` | ✅ | ✅ | ✅ | Google AI Studio keys |
| DeepSeek | `deepseek-flash` | ✅ | ✅ | | Auto chat naming |
| OpenRouter | `openai/gpt-4o` | ✅ | ✅ | | Many models, one key |
| Qwen | `qwen-max` | ✅ | ✅ | ✅ | DashScope (Responses API for URL/code) |
| GLM (Z.ai) | `glm-5.3` | ✅ | | | Standard & Coding Plan endpoint |
| xAI | `grok-4` | ✅ | | ✅ | Grok on Responses API |
| MiniMax | `MiniMax-M3` | ✅ | | | Anthropic-style API recommended |
| Kimi | `kimi-k3` | | | | Moonshot AI and Kimi Coding |
| OpenCode / Command Code | `claude-sonnet-4-5` | | | | Picks the right API per model |
| Azure OpenAI | your deployment | ✅ | | ✅ | Custom resource base URL |
| Cloudflare Workers AI | `@cf/meta/llama-4-scout-17b-16e-instruct` | | | | Account base URL |
| Ollama | `llama3.1:8b` | | | | Local models, no key |
| More from models.dev | depends on the provider | | | | Groq, Mistral, Cerebras, Fireworks AI, Hugging Face and many others; the base URL is filled in |
| Custom | any | | | | Any OpenAI, Anthropic or Gemini compatible endpoint |

**Thinking levels.** The model picker offers only the levels the chosen model takes, from *Minimal* to *Max*. A model that can only turn thinking on or off shows just that, and one whose thinking cannot be changed shows no control. If a provider refuses a level, Oort tries the next closest one and says so in the chat.

**Model catalog.** Providers, thinking levels, context windows and default prices come from models.dev. A copy is built in, so it works offline; a newer one is fetched once a day (`--catalog-url ""` turns that off). See [Model catalog](docs/development/architecture.md#model-catalog).

## Configuration

Everything day to day is in **Settings**: **Models**, **External agents**, **Presets**, **Schedules**, **Triggers**, **Plugins**, **Tools & MCP**, **Approval Rules**, **Sandbox**, **Skills**, and **Memory**.

<details>
<summary><b>Server CLI flags</b></summary>

| Flag | Default | Meaning |
|---|---|---|
| `--addr <SOCKET_ADDR>` | `127.0.0.1:3000` | Listen address (HTTP and HTTPS) |
| `--tls-mode <MODE>` | `auto` | `auto` (both), `required` (HTTPS) or `off` (HTTP only) |
| `--tls-cert <PATH>` / `--tls-key <PATH>` | — | Custom certificate (otherwise self-signed in `~/.oort/tls`) |
| `--db <URL>` | `sqlite://~/.oort/oort.db` | SQLite database path |
| `--web-dist <PATH>` | — | Override embedded web UI directory |
| `--catalog-url <URL>` | `https://models.dev/api.json` | Where the model catalog is updated from, once a day (empty: never) |
| `--workspace <PATH>` | `.` | Default folder for built-in file tools |
| `--no-tray` | — | Disable desktop tray / menu bar icon |

Run `oort-server --help` or see the [development guide](docs/development/app.md#server-configuration-command-line-flags) for the full list.

</details>

<details>
<summary><b>Base URLs for Azure, Cloudflare Workers AI & AI Gateway</b></summary>

| Setup | Base URL |
|---|---|
| Azure (v1 API) | `https://{resource}.openai.azure.com/openai/v1` |
| Azure (deployment API) | `https://{resource}.openai.azure.com/openai/deployments/{deployment}?api-version={version}` |
| Cloudflare Workers AI | `https://api.cloudflare.com/client/v4/accounts/{account_id}/ai/v1` |
| Cloudflare AI Gateway (OpenAI / Anthropic) | `https://gateway.ai.cloudflare.com/v1/{account_id}/{gateway_id}/openai` (or `/anthropic`) |

</details>

## Development and license

- [Official website](https://oort-ai.github.io/)
- [Development guide](docs/DEVELOPMENT.md): architecture, approval engine internals, API and tests (under [`docs/development/`](docs/development))
- [Issues](https://github.com/Asutorufa/oort/issues): bugs and ideas
- License: MIT ([Cargo.toml](Cargo.toml))

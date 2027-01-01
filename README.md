<div align="center">

<img src="web/public/favicon.svg" alt="Oort logo" width="88" height="88">

# Oort

**Your own AI agent workspace.** Chat with any model, run local or remote tools and coding agents, and stay in control of every step—all on your own machine.

[![Website](https://img.shields.io/badge/website-oort--ai.github.io-C83E2B)](https://oort-ai.github.io/)
[![Releases](https://img.shields.io/github/v/release/Asutorufa/oort?label=releases)](https://github.com/Asutorufa/oort/releases)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue)](Cargo.toml)
[![Built with Rust](https://img.shields.io/badge/built%20with-Rust-orange)](Cargo.toml)
![Self-hosted](https://img.shields.io/badge/self--hosted-yes-2ea44f)

[Website](https://oort-ai.github.io/) · [Releases](https://github.com/Asutorufa/oort/releases) · [Features](#features) · [Quick start](#quick-start) · [Providers](#supported-providers) · [Configuration](#configuration)

</div>

https://github.com/user-attachments/assets/d9118215-b5a4-4930-a6b5-8411df4f0ef0

## Features

- 🔀 **Bring any model.** OpenAI, Anthropic, Gemini, DeepSeek, Qwen, GLM, xAI, MiniMax, Kimi, OpenCode, Azure, Cloudflare, Ollama, the providers listed on [models.dev](https://models.dev), and any compatible endpoint. Switch models and thinking levels mid-chat.
- ✨ **Named Bots, animated avatars & chat scenes.** Build personal bots with scoped tools, folders and memory, local multi-state animated avatar packs (`idle`, `thinking`, `working`, `done`), proactive outreach (schedules, heartbeats, follow-ups, quiet hours), and seasonal or custom chat scenes.
- 🌿 **Everyday & Workbench modes.** Move between a calm **Everyday** view and a full **Workbench** split-pane with file browser, code editor, Git diff viewer, LSP diagnostics, and integrated PTY terminal—across five themes (**Forest Sage**, **Observatory**, **Terracotta**, **Lunar**, **Native**) in Light or Dark mode.
- 🎛️ **Interactive widgets & live Canvas.** Charts, calculators, diagrams, tables, forms and quizzes stream inline as the model writes, while full apps and rich documents open in a side Canvas with selection-based quoting and editing.
- 📚 **Library, Memory & local-first sharing.** Keep persistent hierarchical notes and artifacts in the **Library**, maintain an editable **Personal Memory Notebook**, and share conversations, canvases, bots or templates as standalone sanitized HTML, PNG cards, or portable files.
- 🤝 **Bring your coding agents.** Run Claude Code, Codex, Antigravity or any ACP agent as a chat—locally, over SSH/HTTP, or on a remote machine—with the same approvals, plans, cards and history.
- ✅ **Plans, approvals & OS sandbox.** Review multi-step plans before execution, inspect inline diffs, auto-approve safe calls with static rules or a local reviewer, and confine commands in an OS-level sandbox.
- 🗂️ **Projects, Git worktrees & remote nodes.** Group chats into multi-folder projects, isolate parallel work in Git worktrees, and connect to remote hosts over SSH or reverse-connected [`oort-node`](docs/development/remote-nodes.md) agents behind NAT.
- 🧩 **Extensible by design.** Connect MCP servers, `SKILL.md` workflows, plugin bundles, `@` context providers, triggers, webhooks and subagents.
- 💰 **Prompt caching, compaction & cost tracking.** Canonical JSON serialization keeps prefix caches deterministic, with live compaction summaries and a monthly spend/budget tracker.

Also included: English, Japanese and Korean UI, installable desktop/mobile PWA, voice input, streaming TTS, animated sticker packs, and conversation branching.

## Quick start

Download a prebuilt binary from [GitHub Releases](https://github.com/Asutorufa/oort/releases), or build from source with [Rust](https://rustup.rs) 1.88+ and [Node.js](https://nodejs.org) 20.19+ or 22.12+:

```bash
git clone https://github.com/Asutorufa/oort.git
cd oort && (cd web && npm install && npm run build) && cargo run --release -p oort-server --features embed-web
```

The web UI is embedded pre-compressed into `target/release/oort-server`, so the binary runs standalone from any folder (`make build-release` rebuilds it later). On macOS, `make macos-app` packages a native menu bar `target/release/Oort.app` storing data in `~/.oort`.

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
| More from models.dev | depends on the provider | | | | Groq, Mistral, Cerebras, Fireworks AI, Hugging Face and more; base URL filled in |
| Custom | any | | | | Any OpenAI, Anthropic or Gemini compatible endpoint |

**Thinking levels & model catalog.** The model picker exposes only the thinking levels each model supports (from *Minimal* to *Max*, falling back to the nearest supported level if refused). Providers, thinking levels, context windows and default prices come from a built-in models.dev catalog refreshed once a day (`--catalog-url ""` disables updates; see [Model catalog](docs/development/architecture.md#model-catalog)).

## Configuration

Day-to-day settings live in **Settings**: **Models**, **External agents**, **Presets**, **Schedules**, **Triggers**, **Plugins**, **Tools & MCP**, **Approval Rules**, **Sandbox**, **Skills**, and **Memory**.

<details>
<summary><b>Server CLI flags</b></summary>

| Flag | Default | Meaning |
|---|---|---|
| `--addr <SOCKET_ADDR>` | `127.0.0.1:3000` | Listen address (HTTP and HTTPS) |
| `--tls-mode <MODE>` | `auto` | `auto` (both), `required` (HTTPS) or `off` (HTTP only) |
| `--tls-cert <PATH>` / `--tls-key <PATH>` | — | Custom certificate (otherwise self-signed in `~/.oort/tls`) |
| `--db <URL>` | `sqlite://~/.oort/oort.db` | SQLite database path |
| `--web-dist <PATH>` | — | Override embedded web UI directory |
| `--catalog-url <URL>` | `https://models.dev/api.json` | Daily model catalog update URL (empty: never) |
| `--share-browser <PATH>` / `--no-share-browser` | auto-detected | Chromium-based browser that draws Mermaid diagrams for API exports (env: `OORT_BROWSER_PATH`) |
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
- [GitHub Releases](https://github.com/Asutorufa/oort/releases): prebuilt binaries and release notes
- [Development guide](docs/DEVELOPMENT.md): architecture, approval engine internals, API and tests (under [`docs/development/`](docs/development))
- [Issues](https://github.com/Asutorufa/oort/issues): bugs and ideas
- License: MIT ([Cargo.toml](Cargo.toml))

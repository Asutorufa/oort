<div align="center">

<img src="web/public/favicon.svg" alt="Oort logo" width="88" height="88">

# Oort

**Your own AI agent workspace.** Chat with the model you like, let it search, read, write and run things, and stay in control of every step, on your own machine.

[![License: MIT](https://img.shields.io/badge/license-MIT-blue)](Cargo.toml)
![Built with Rust](https://img.shields.io/badge/built%20with-Rust-orange)
![Self-hosted](https://img.shields.io/badge/self--hosted-yes-2ea44f)

<img src="docs/assets/demo-chat.png" alt="Oort chat" width="860">

[Features](#features) · [Quick start](#quick-start) · [Supported providers](#supported-providers) · [Configuration](#configuration)

</div>

## Features

- 🔀 **Bring any model.** OpenAI, Anthropic, Gemini, DeepSeek, GLM, xAI, MiniMax, Kimi, OpenCode, Azure, Cloudflare, Ollama and any compatible endpoint. Switch the model in the middle of a chat.
- 🌐 **Provider-powered tools.** Turn on web search, URL reading or code execution where your provider offers them, with source links shown under the answer when the provider returns them.
- 🧠 **See the thinking.** Answers stream live, reasoning folds away until you want it, and you choose how hard the model thinks.
- 🤝 **Bring your coding agents.** Run Claude Code, Codex, Antigravity or any other ACP agent as a chat, on this machine or over SSH or HTTP, with the same approvals, plans, cards and history as Oort's own agent.
- ✅ **You approve what it does.** Reading and writing files in a folder you pick, running commands and calling your tools can all ask first, with a diff for file changes. Approval rules let safe commands through, and commands can run in an OS-level sandbox. Interrupt or steer it while it works.
- 🗂️ **Projects and workspaces.** Group chats into projects with one or more folders, work on remote machines over SSH, or give a chat its own Git worktree. Browse files, edit code, review Git changes and use an interactive terminal right next to the chat.
- 🧩 **Make it yours.** Connect MCP servers, write reusable skills, save presets, keep long-term memories and let it hand work to subagents.
- 🖼️ **Images, files and rich answers.** Attach pictures and documents (with Excel and Word previews), and get Markdown, code, math and Mermaid diagrams back. Edit any message to branch the conversation.
- 🎛️ **Interactive cards.** Charts, tables, forms and live calculators that recalculate in your browser, clickable diagrams, quizzes, step-by-step walkthroughs, columns, tabs and accordions. Cards appear while the model is still writing them. Choose **Auto**, **Minimal** or **Off** per chat or preset. Larger pages open in a side canvas.
- 🎉 **Stickers.** Send animated stickers, import your own packs or Telegram sets, and let the assistant reply with them if you like.
- 💰 **Keep an eye on cost.** Prompt caching is used where available, and a usage page estimates spend against a monthly budget.

The interface comes in English, Japanese and Korean, with light, dark and system themes. It also works on phones and tablets, installs as an app (PWA), and takes voice input.

## Showcase

**A quick tour: a live calculator, a canvas app, stickers, an approved file edit and the workspace panel**

<img src="docs/assets/demo-tour.gif" alt="A savings planner card streams in and recalculates as sliders move; a focus timer app opens in the side canvas and starts counting down; a sticker gets a sticker reply; a settings file edit is approved from a diff card; the workspace panel shows the file in the editor and the change in Git" width="860">

| Clickable diagrams | Quizzes checked on the spot |
|---|---|
| <img src="docs/assets/demo-diagram.png" alt="A request flow diagram with one part selected and its details" width="420"> | <img src="docs/assets/demo-quiz.png" alt="A quiz question with the chosen and correct answers marked" width="420"> |

**Side-by-side panels, steps and amounts that follow your input**

<img src="docs/assets/demo-layouts.png" alt="A recipe card with ingredients and cooking steps side by side, scaled by a servings control" width="860">

| Web search with sources | Model providers |
|---|---|
| <img src="docs/assets/demo-web-search.png" alt="Web search with citations" width="420"> | <img src="docs/assets/demo-providers.png" alt="Provider settings" width="420"> |

## Quick start

Oort runs from source. You need [Rust](https://rustup.rs) 1.88 or newer and [Node.js](https://nodejs.org) 20.19+ or 22.12+.

**1. Build and start**

```bash
git clone https://github.com/Asutorufa/oort.git
```

```bash
cd oort && (cd web && npm install && npm run build) && cargo run --release -p oort-server --features embed-web
```

The web UI is built into the binary, so `target/release/oort-server` also runs on its own from any folder. To rebuild it later, run this in the `oort` folder (needs `make`):

```bash
make build-release
```

On a desktop the server also shows a system tray icon (the menu bar on macOS) with running sessions and approvals; `--no-tray` (or `--tray=off`) turns it off, and it stays off by itself over SSH, in containers and without a display. On macOS, `make macos-app` wraps the binary as `target/release/Oort.app`, a menu bar app that keeps its data in `~/.oort`.

**2. Add your API key.** Open <http://127.0.0.1:3000> (HTTPS works on the same port, with a self-signed certificate), open Settings (`⌘,` / `Ctrl+,`), go to **Models** and add a provider.

**3. Start chatting.** No key yet? Pick the built-in **Mock (offline)** provider to look around.

> [!IMPORTANT]
> Oort has no sign-in. Keep it on `127.0.0.1` (the default); anyone who can reach it can use your keys and tools.

## Supported providers

✅ means Oort has a switch for it with this provider. Whether a particular model can think or read images depends on the model.

| Provider | Example model | Web search | Read URLs | Run code | Good to know |
|---|---|:-:|:-:|:-:|---|
| OpenAI | `gpt-5.1` | ✅ | | ✅ | Responses or Chat Completions |
| Anthropic | `claude-sonnet-4-5` | ✅ | ✅ | ✅ | Claude with extended thinking |
| Google Gemini | `gemini-2.5-flash` | ✅ | ✅ | ✅ | Google AI Studio keys |
| DeepSeek | `deepseek-flash` | ✅ | ✅ | | Names your chats itself |
| OpenRouter | `openai/gpt-4o` | ✅ | ✅ | | Many models, one key |
| Qwen | `qwen-max` | ✅ | ✅ | ✅ | DashScope; URL reading and code need the Responses API |
| GLM (Z.ai) | `glm-5.3` | ✅ | | | Also the Coding Plan endpoint |
| xAI | `grok-4` | ✅ | | ✅ | Grok on the Responses API |
| MiniMax | `MiniMax-M3` | ✅ | | | Anthropic-style API recommended |
| Kimi | `kimi-k3` | | | | Moonshot AI and Kimi Coding |
| OpenCode Zen / Go | `claude-sonnet-4-5`, `glm-5.3` | | | | Picks the right API for each model |
| Command Code | `claude-sonnet-4-5` | | | | Picks the right API for each model |
| Azure OpenAI | your deployment | ✅ | | ✅ | Enter your resource's base URL |
| Cloudflare Workers AI | `@cf/meta/llama-4-scout-17b-16e-instruct` | | | | Enter your account's base URL |
| Ollama | `llama3.1:8b` | | | | Local models, no key |
| Custom | any | | | | Any OpenAI, Anthropic or Gemini compatible endpoint |

Switches for web search, URL reading and code execution depend on the API you choose for a provider. Model names are examples; use **Models** to list what your account offers.

## Configuration

Everything day to day is in **Settings**:

- **Models**: providers, API keys, default model, thinking level, provider tools. **Test connection** checks a setup before you save it.
- **Presets**: a model, system prompt, tools, skills, approval policy and widget preference you can start chats from.
- **Schedules**, **Triggers**: runs at set times, or when GitHub, Jira or any webhook reports something.
- **Plugins**: bundles of skills, MCP servers, hooks and triggers.
- **Tools & MCP**, **Skills**, **Memory**: what the agent can use.

To keep a key out of the database, enter `env:NAME` (for example `env:OPENAI_API_KEY`) and set that variable before starting Oort.

<details>
<summary><b>Base URLs for Azure and Cloudflare Workers AI</b></summary>

| Setup | Base URL |
|---|---|
| Azure (v1 API) | `https://{resource}.openai.azure.com/openai/v1` |
| Azure (deployment API, use Chat Completions) | `https://{resource}.openai.azure.com/openai/deployments/{deployment}?api-version={version}` |
| Cloudflare Workers AI | `https://api.cloudflare.com/client/v4/accounts/{account_id}/ai/v1` |

</details>

<details>
<summary><b>Going through Cloudflare AI Gateway</b></summary>

Set the provider's base URL to your gateway, for example:

- OpenAI: `https://gateway.ai.cloudflare.com/v1/{account_id}/{gateway_id}/openai`
- Anthropic: `https://gateway.ai.cloudflare.com/v1/{account_id}/{gateway_id}/anthropic`

For an Authenticated Gateway, add the extra header `cf-aig-authorization` with the value `Bearer <token>`.

</details>

<details>
<summary><b>Server settings (command-line flags)</b></summary>

| Flag | Default | Meaning |
|---|---|---|
| `--addr <SOCKET_ADDR>` | `127.0.0.1:3000` | Listen address (HTTP and HTTPS) |
| `--tls-mode <MODE>` | `auto` | `auto` (both), `required` (HTTPS) or `off` (HTTP only) |
| `--tls-cert <PATH>` / `--tls-key <PATH>` | — | Your own certificate; without them a self-signed one is made in `~/.oort/tls` |
| `--db <URL>` | `sqlite://~/.oort/oort.db` | Where chats, settings, attachments and stickers are stored |
| `--web-dist <PATH>` | — | Folder with the built web app; overrides the embedded one |
| `--workspace <PATH>` | `.` | Folder the built-in file tools work in |

`oort-server --help` lists every flag; the full list is also in the [development guide](docs/development/app.md#server-configuration-command-line-flags).

</details>

<details>
<summary><b>Remote access: sign-in and API tokens</b></summary>

On `127.0.0.1` Oort needs no login. Before listening on another address (`--addr 0.0.0.0:3000`), turn on inbound authentication; otherwise the server warns at startup that anyone reaching the port has full access.

```bash
oort-server hash-password > ~/.oort/password.hash   # type the password twice
oort-server --addr 0.0.0.0:3000 --auth-password-hash-file ~/.oort/password.hash
```

| Flag | Meaning |
|---|---|
| `--auth-mode <MODE>` | `none`, `password`, `token` or `proxy` (picked from the other flags when omitted) |
| `--auth-password-hash-file <PATH>` / `--auth-password-hash <HASH>` | Argon2id hash of the instance password: browsers sign in once and keep an HttpOnly cookie |
| `--api-token-file <PATH>` / `--api-token <TOKEN>` | Fixed `Authorization: Bearer` tokens for scripts |
| `--auth-proxy-header <HEADER>` + `--trusted-proxies <IP_OR_CIDR>` | `proxy` mode: trust the user header (default `Remote-User`) set by Authelia, Authentik, Cloudflare Access or Tailscale Serve, only from these addresses (default `127.0.0.1,::1`) |
| `--auth-session-ttl-days <DAYS>` | How long a browser stays signed in after its last use (default 30) |

**Settings → Security** lists signed-in browsers (revoke one or sign out everywhere) and creates personal API tokens, shown once. Failed sign-ins are rate-limited per address, and cookie-authenticated changes must come from Oort's own pages.

</details>

## Tool approval rules & optional reviewer

Oort evaluates tool calls through a layered funnel so common safe operations cost **0 tokens and 0 ms**, while risky or ambiguous calls still pause for human review:

```mermaid
flowchart TD
    Start(["Tool Call Requested"]) --> Invariant{"Hard-coded Invariant?<br/>(ask_user, self_config, approval_diff)"}
    Invariant -- Yes --> HumanAsk(["Pause & Prompt User: Ask"])
    Invariant -- No --> Policy{"Session Approval Policy?"}
    Policy -- "auto_all (non-ALWAYS_ASK)" --> Exec(["Execute Tool"])
    Policy -- "auto_readonly & read_only" --> Exec
    Policy -- "always_ask / write / run_command" --> DenyRule{"Matches Global or<br/>Workspace Deny Rule?"}
    DenyRule -- Yes --> Reject(["Auto-Deny & Return Error"])
    DenyRule -- No --> ShellCheck{"Is run_command with<br/>subshell / redirection?"}
    ShellCheck -- "Yes ($(...), backticks, >, >>)" --> ReviewerEnabled
    ShellCheck -- No --> AllowRule{"Matches Session / Workspace<br/>/ Global Allow Rule?"}
    AllowRule -- Yes --> Exec
    AllowRule -- No --> ReviewerEnabled{"Optional ToolApprovalReviewer<br/>Enabled?"}
    ReviewerEnabled -- No --> HumanAsk
    ReviewerEnabled -- Yes --> SizeGuard{"Args <= max_arg_bytes &<br/>Not Cached?"}
    SizeGuard -- "Too Large (> 4 KiB)" --> HumanAsk
    SizeGuard -- "Cache Hit" --> CachedDecision{"Cached Verdict"}
    CachedDecision -- allow --> Exec
    CachedDecision -- deny --> Reject
    CachedDecision -- ask --> HumanAsk
    SizeGuard -- "Cache Miss" --> CallReviewer["Call ToolApprovalReviewer<br/>Stateless / No History / max_tokens=64"]
    CallReviewer -- "allow" --> Exec
    CallReviewer -- "deny" --> Reject
    CallReviewer -- "ask / timeout / error" --> HumanAsk
```

- **When to use each tier**:
  - `auto_readonly` (default): automatically runs built-in read-only tools while gating writes and `run_command`.
  - **Static Global / Workspace rules** (*Settings → Approval Rules*, or directly from an inline approval card): best for recurring safe commands (`cargo test`, `git status`, `rg`) and explicit denylists (`rm -rf`, `**/.env*`). Explicit Deny always wins, and chained shell commands (`&&`, `|`, `;`) are only auto-approved when every segment matches an Allow rule.
  - **Optional `ToolApprovalReviewer`** (off by default): stateless fallback for one-off calls that miss static rules—supports any lightweight `ChatModelReviewer` (and reserves `JudgementApiReviewer` for `/systemone` / `typesafe/jev` and custom webhooks). Never sends chat history, caps output at 64 tokens with thinking off, deduplicates identical calls per session, and fails safe to human `Ask` on any error or timeout.
  - `always_ask`: requires explicit approval (or a matching static rule) for every tool call.

## Development and license

- [Development guide](docs/DEVELOPMENT.md): architecture, every feature's internals, API and tests (split by topic under [`docs/development/`](docs/development))
- [Issues](https://github.com/Asutorufa/oort/issues): bugs and ideas
- License: MIT (as declared in [Cargo.toml](Cargo.toml))

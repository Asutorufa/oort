# AGENTS.md

Guidelines for AI coding agents working in the **Oort** repository.
For architecture, CLI flags, and API details, see [docs/DEVELOPMENT.md](docs/DEVELOPMENT.md) and the topic pages under `docs/development/`.

## Repository Overview

Oort is a Rust workspace (Edition 2024, Rust 1.88+) with a React/TypeScript frontend in `web/`:

- `crates/catalog` (`oort-catalog`): models.dev catalog (vendors, models, thinking levels, prices) with a thin overlay.
- `crates/llm` (`oort-llm`): Pure-HTTP LLM API clients (OpenAI Chat/Responses, Anthropic, Gemini, etc.), SSE streaming, and canonical JSON serialization.
- `crates/agent` (`oort-agent`): Provider- and UI-agnostic agent loop, tool execution, approval flow, and epoch-based compaction.
- `crates/storage` (`oort-storage`): SQLite (`sqlx`) persistence with append-only message triggers and migrations (`crates/storage/migrations`).
- `crates/mcp` (`oort-mcp`): MCP client (stdio, Streamable HTTP, OAuth 2.0), shared connections and on-demand tools.
- `crates/skills` (`oort-skills`): `SKILL.md` parser and `SkillRegistry`.
- `crates/plugins` (`oort-plugins`): `oort-plugin.toml` bundles, hook processes and confined installs.
- `crates/channels` (`oort-channels`): IM channel protocol: messages and events, adapters, rules (routing to sessions is in `crates/server/src/channels`).
- `crates/reviewer` (`oort-reviewer`): Model and local ONNX reviewers of tool calls.
- `crates/approval-rules` (`oort-approval-rules`): Deterministic approval rules.
- `crates/widgets` (`oort-widgets`): `render_widget` contracts and validation.
- `crates/terminal` (`oort-terminal`): PTY terminals.
- `crates/workbench` (`oort-workbench`): Workspace pane: files, search, git, language servers.
- `crates/share` (`oort-share`): What leaves with a share: sanitizing, standalone HTML, share files and PNG cards.
- `crates/stickers` (`oort-stickers`): Sticker packs, markers, tagging and tools.
- `crates/proactive` (`oort-proactive`): When a bot may write to a chat first: limits, quiet hours, backing off.
- `crates/project-docs` (`oort-project-docs`): Project knowledge base: extraction, chunking, tools.
- `crates/node-proto` (`oort-node-proto`): Protocol between the server and a remote node, and the server's side of it.
- `crates/node` (`oort-node`): The program on a remote node that dials the server.
- `crates/workspace-fs` (`oort-workspace-fs`): File operations, glob and grep shared by the tools and `oort-node`.
- `crates/tools` (`oort-tools`): Built-in tool groups (workspace, memory, utilities, etc.).
- `crates/sandbox` (`oort-sandbox`): Process/command sandboxing.
- `crates/acp` (`oort-acp`): Agent Client Protocol v1 client.
- `crates/codex-app-server` (`oort-codex-app-server`): OpenAI Codex `codex app-server` JSON-RPC client.
- `crates/lsp` (`oort-lsp`): Language Server Protocol client for the workspace editor.
- `crates/tray` (`oort-tray`): Native system tray integration.
- `crates/server` (`oort-server`): Axum HTTP/HTTPS + SSE backend server.
- `web/`: React 19 + TypeScript + Vite frontend (Node.js 20.19+ / 22.12+).

## Required Checks (Format, Lint, Clippy, Tests)

Before finishing any change, run the relevant checks matching CI (`.github/workflows/lint.yml`).

### Rust

```bash
# Format code (check with --check in CI)
cargo fmt --all
cargo fmt --all --check

# Clippy (ensure web/dist exists because `embed-web` is included in --all-features)
mkdir -p web/dist
cargo clippy --workspace --all-targets --all-features --locked -- -D warnings

# Run tests
cargo test --workspace
```

> **Fast iteration:** During development, prefer targeted commands for the crate/test you changed (e.g. `cargo test -p <crate> --lib`, `cargo test -p oort-server --test <name>`, `cargo clippy -p <crate> --all-targets -- -D warnings`) rather than repeatedly running full `--workspace` and `--all-features` builds, which rebuild across feature sets and relink all integration test binaries. Run the full workspace clippy/test suite once before finishing (skip Rust checks for `web/`-only changes).
>
> **Note:** Only run canonical JSON determinism tests when you touch `crates/llm` serialization or `serde_json` features:
> `cargo test -p oort-llm --features serde_json/preserve_order`

### Web (`web/`)

```bash
cd web
npm run lint       # oxlint --deny-warnings
npm run typecheck  # tsc -b
npm test           # node --test "src/**/*.test.ts"
```

## Code Organization & File Size Limit

- **1,000-line limit:** Keep every source file **under 1,000 lines** (`.rs`, `.ts`, `.tsx`, `.py`, etc.).
- **Split proactively:** When a file approaches or exceeds 1,000 lines—or when adding a substantial new feature to an already large file—split it into cohesive submodules, separate files, or sub-crates (e.g., `foo/mod.rs` + `foo/bar.rs`, or focused React components/hooks) rather than letting it grow monotonically.
- **Avoid duplication:** Extract shared helpers rather than duplicating logic across crates, handlers, or components.
- **Integration test binaries:** Each top-level `.rs` file in `crates/*/tests/` compiles and links as a separate executable, which noticeably slows `cargo test --workspace`. Prefer adding tests to an existing test module/suite (or `#[cfg(test)]` unit tests) rather than creating a new top-level integration test file unless truly separate.
- **Match existing patterns:** Follow the workspace's error handling (`thiserror` in library crates), async patterns (`tokio`), and UI/i18n conventions in `web/src/i18n/`.

## Project Invariants & Pitfalls

1. **Prompt prefix cache determinism (`oort-llm`):** Request bodies, tool call arguments, and frozen tool catalogs must remain canonically key-sorted (`oort_llm::canonical`) so bytes do not shift across runs or `serde_json` feature combinations.
2. **Append-only storage (`oort-storage`):** `messages` and `compactions` use SQLite triggers enforcing append-only logs and immutable prefixes. Never mutate historical messages; add new SQLx migrations in `crates/storage/migrations/` when changing the schema.
3. **Frontend embedding (`embed-web`):** `embed-web` is off by default for fast backend builds. `cargo clippy --all-features` only needs `web/dist/` to exist; full release builds (`make build-release`) require `cd web && npm run build` first.
4. **Secrets & local state:** Never commit API keys, tokens, `oort.db*`, or temporary artifacts. Secrets in config support `env:NAME` references and are masked when returned by the API.
5. **Documentation & comments:** Preserve existing comments/docstrings unrelated to your change, and update the matching page of `docs/development/` (indexed by `docs/DEVELOPMENT.md`) if you change CLI flags, API routes, or crate architecture.

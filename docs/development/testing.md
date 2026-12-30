# Testing and releasing

[← Developer guide](../DEVELOPMENT.md)

What to run before a change is finished, where the tests are, and how a release is made.

## Releasing

1. Tag the commit and push the tag: `git tag v0.1.0 && git push origin v0.1.0`.
2. The [release workflow](../../.github/workflows/release.yml) builds the web UI and `oort-server` for macOS, Linux (arm64 and x86_64) and Windows (x86_64), and `oort-node` for the same platforms (static on Linux).
3. Check the GitHub Release: five archives of `oort-server`, five of `oort-node` and `SHA256SUMS`.

Every push to `main` also rebuilds the rolling [`main` prerelease](https://github.com/Asutorufa/oort/releases/tag/main): the `main` tag moves to that commit and the archives (`oort-server-main-<target>`) are replaced. It is never marked as the latest release. Because a tag and a branch then share the name, use `refs/heads/main` or `refs/tags/main` where Git reports `main` as ambiguous.

To try the build without publishing, run the workflow by hand (*Actions → Release → Run workflow*) with `dry_run` on, the default. The archives are then only attached to the run as artifacts.

## Testing

Web unit tests (the expression evaluator and the partial JSON reader) run with `npm test` in `web/`; they need Node 22.18 or newer.

```bash
cargo test --workspace
cargo fmt --all --check
cargo clippy --workspace --all-targets --all-features -- -D warnings  # needs web/dist to exist
(cd web && npm run lint && npm run typecheck)
```

The [lint workflow](../../.github/workflows/lint.yml) runs the format, lint and type checks on every pull request and push to `main`. The web UI is linted with oxlint ([`web/.oxlintrc.json`](../../web/.oxlintrc.json)); its React Compiler rules (`refs`, `purity`, `set-state-in-effect`, …) are turned off.

The [catalog workflow](../../.github/workflows/update-catalog.yml) runs every Monday, or by hand, and opens a pull request when models.dev has changed (branch `bot/models-dev`, updated in place until it is merged; left alone once someone else has committed to it). It runs the tests that read the snapshot itself, because a pull request opened with the workflow's token starts no other workflow; when they fail, the pull request says so. It needs *Settings → Actions → General → Allow GitHub Actions to create and approve pull requests*.

## Where the tests are

| Location | What it covers |
|---|---|
| `crates/server/tests/*.rs` | End-to-end tests through the HTTP API: one file per feature (`plugins.rs`, `notifications.rs`, `automation.rs`, `plan_mode.rs`, …) |
| `crates/server/tests/common/` | `Server::start` / `start_with`: an in-memory store, a temp workspace and the offline mock provider |
| `crates/server/tests/remote/` | SSH hosts, and remote nodes against the real `oort-node` library in the same process |
| `crates/server/tests/acp/`, `codex_app_server/` | External agents against `oort-acp-mock` and `oort-codex-app-server-mock` |
| `crates/*/tests/` | Crate-level tests: MCP over stdio (`oort-mcp-mock`), plugins and channels, the sandbox, the codex wire |
| `#[cfg(test)]` modules | Unit tests next to the code |
| `web/src/**/*.test.ts` | Pure helpers of the web app (`node --test`) |
| `examples/plugins/*/test_*.py` | Example plugins against mock services (`python3 -m unittest`) |

The offline `Mock (offline)` provider answers deterministically (it echoes, and calls tools when
a line starts with `@tool_name {json}`), so server tests need no network or key.

## Before finishing a change

- `cargo fmt --all --check`, `cargo clippy --workspace --all-targets --all-features --locked -- -D warnings`
  (with `web/dist` present) and `cargo test --workspace`.
- If `crates/llm` serialization changed: `cargo test -p oort-llm --features serde_json/preserve_order`.
- In `web/`: `npm run lint`, `npm run typecheck`, `npm test`.
- Update these docs when flags, routes or the architecture change.

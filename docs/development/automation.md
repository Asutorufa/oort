# Schedules and triggers

[← Developer guide](../DEVELOPMENT.md)

Sessions that run with nobody watching. A schedule starts one on a cron expression; a trigger
starts or resumes one when a webhook arrives or a poller sees a change. Because nobody can answer
an approval, an unattended run refuses whatever would ask (`automation/guard.rs`). Its sessions
get the MCP servers of every active plugin besides their preset's.

## Where the code lives

| Path | What it does |
|---|---|
| `crates/server/src/automation/mod.rs` | Shared pieces and marking runs read |
| `crates/server/src/automation/cron.rs` | Five-field cron in a time zone |
| `crates/server/src/automation/schedules.rs` | Scheduled sessions and their API |
| `crates/server/src/automation/draft.rs` | "Turn into routine": a schedule drafted from a chat (#258) |
| `crates/server/src/automation/run.rs` | One unattended run: prompt in, wait for the end |
| `crates/server/src/automation/guard.rs` | What an unattended run may do |
| `crates/server/src/automation/model.rs` | The model a schedule or trigger names |
| `crates/server/src/automation/triggers/` | Webhooks and pollers: verification, filters (`expr.rs`), queueing, dispatch, storing without a run (`deferred.rs`) |

## Schedules (#53)

A schedule (`crates/server/src/automation/`) is a 5-field cron expression in an IANA time zone with a prompt, and optionally a preset and a Project, whose folders, instructions and defaults it uses. Each run opens a new chat or continues one; a schedule moved to another project starts a new one. If its project was deleted, runs fail with an error until another is chosen. Runs missed while the server was down are not made up for. A run that comes due while the last one is still going, or while the chat it continues is in use, is recorded as skipped. A time skipped by the change to daylight saving runs at the next valid time; a repeated one runs once.

Unattended runs (schedules and triggers) have nobody to ask, so whatever would need an approval is denied. The tool policy narrows that further: `none`, `read_only`, or `approval_rules` (what the rules and mode allow). At the turn or cost limit the run ends with an error and the chat stays usable. Costs come from the usage records, so models without a price do not count towards the budget, and the limits cannot be enforced inside external agents.

Both can name a model with `provider_id` and `model`, which win over the preset's and the project's; a provider alone means its default model. Instead, both can run on an external agent: `driver` is an `acp_agents` id (ACP or Codex app-server; `native` or empty means Oort's own agent). The agent then brings its model and tools, the preset, provider and model are not used (a schedule stores them as empty), and only the project or folder still applies. Settings offers agents beside providers in the schedule dialog and in a trigger's "Model, secret & limits" dialog. A chat that a later run continues switches to the model set by then. A session cannot change its provider, so a run with another one starts a new chat. Triggers that run an external agent ignore both.

**Notify policy (#258).** `notify_policy` decides when a finished run sends `scheduled_run_completed` (inbox and chat channels): `always` (the default, and what older schedules read as), `silent` (never; the run is still recorded and its chat marked unread), or `only_on_change`. An `only_on_change` run's prompt ends with an instruction to start the answer with `[NO_CHANGE]` when nothing material changed since the last report; a successful run whose last answer starts so (case and surrounding spaces ignored) notifies nobody, while errors still do. No second model call compares runs: with `session_mode: reuse_session` the model sees its previous report, which is why the new-schedule dialog picks it with this policy.

**Turn into routine (#258).** `POST /api/sessions/:id/draft-schedule` reads a chat's latest requests (6, clipped) and last answer and asks the session's model once, like a title request (no retries; nothing for the offline mock), for `{name, prompt, cron_expr, notify_policy, session_mode}`. Unusable fields fall back: the chat's title, the last request, `0 9 * * *`, `always`, and `reuse_session` only with `only_on_change`. The reply adds the chat's bot (`preset_id`), or its provider and model, and its project or folder. Nothing is stored: the chat header's "Turn into routine" opens the ordinary new-schedule dialog with the draft, and it is saved as an ordinary schedule.

## Event triggers (#205)

A trigger turns an event into a session, usually in its own Git worktree (`crates/server/src/automation/triggers/`): verification → normalization → deduplication → cooldown → queue → session → write-back. All deliveries are kept in `trigger_deliveries` and shown in Settings, except refused requests (401).

- **Generic webhook**: `POST /api/webhooks/<id>` with a bearer token, a token header such as `X-Gitlab-Token`, or an HMAC-SHA256 signature. `filter_expr` is a condition over the JSON body (`$.action == "opened" && $.labels[*].name contains "bug"`; operators `==`, `!=`, `contains`, `&&`, `||`), `entity_key` and `dedup_key` are a JSONPath or text with placeholders, and the prompt template takes `{{payload.a.b}}`, `{{headers.x}}` and `{{query.x}}`.
- **Plugin** (`[[triggers]]`): `kind = "webhook"` with `verify = "bearer" | "hmac-sha256" | "plugin"`, or `kind = "poll"` with `interval_secs` and `query`. Other keys: `id`, `name`, `command`, `secret_ref`, `signature_header`, `signature_prefix`, `events`, `prompt`, `timeout_ms`, `write_back`.

The command of a plugin trigger gets one of these on stdin, plus `trigger_id` and `query_text`:

| `event` | Fields | Answer |
|---|---|---|
| `webhook` | `headers`, `query`, `body` | `{"action": "dispatch", "title", "prompt", "entity_key", "dedup_key", "project_id", "preset", "driver", "session_mode", "reuse_session_for_entity", "metadata"}`, `{"action": "ignore"}` or `{"action": "reject", "reason"}`; no output means `ignore` |
| `poll` | `cursor` (what the last answer gave) | `{"cursor", "events": [<dispatch answers>]}`, or no output for nothing new; the cursor moves only when all events were accepted |
| `on_result` (`write_back = true`) | `delivery_id`, `session_id`, `session_url`, `entity_key`, `metadata`, `status`, `error`, `summary`, `cost_usd`, `branch` | `{"target": "Jira", "detail", "url", "ok"}`, or `{}` when nothing was posted |

**Untrusted data.** Text from outside never mixes with the instructions: placeholders become references (`[payload.title]`) and the values, like everything a plugin says about the event, go into one `<untrusted_trigger_payload>` block that the text cannot close. This lowers the risk of prompt injection but does not remove it; keep the tool policy as narrow as the job allows.

**Project routing (#218).** `project_routing = "fixed"` (the default) takes the project the plugin names with the event, else the trigger's `project_id`. With `"auto"`, an event that needs a new session (no reused entity session, no `project_id` from the plugin) first goes through one small tool-free request (`triggers/routing.rs`, booked as `trigger_routing` usage) to the trigger's provider and model, else the first enabled provider: it sees each candidate project's id, name, description and root folder names (`routing_project_ids`, empty: all projects), the trigger's instructions, `routing_instructions`, and the event inside `<untrusted_trigger_payload>`, and answers `{"project_id": "<id>" | null, "reason"}`. A trigger whose sessions run on a `codex app-server` agent asks that agent first, the way its thread titles are made (`codex_app_server/oneshot.rs`): its own app-server process, an ephemeral read-only thread with `approval_policy: never`, one low-effort turn on the account's small model whose `outputSchema` only allows the candidates' ids or null (90 s); if that fails, the Oort provider is asked instead and the reason notes why. ACP agents have no such turn and always use the provider. Only an id among the candidates is taken; `null`, an unknown id, no model, a timeout (30 s) or an unreadable answer leave the session unassigned. A `worktree` session without a project or a preset workspace then becomes a plain new session. The choice and its reason are stored on the delivery (`routed_project_id`, `routing_reason`) and shown in its row.

**Storing without running (#280).** `auto_run` (default `true`) is a trigger setting. With `false` an event creates its session, or is appended to the entity's, and waits there: nothing calls a model until the user writes in the chat (or `POST /api/sessions/{id}/retry` runs it). Verification, filters, deduplication, cooldown, the queue and worktrees work as usual, but `project_routing = "auto"` does not ask the classifier: the session stays unassigned and `routing_reason` says so. The framed payload is stored as a user message (`triggers/deferred.rs`), the session is `idle` and unread with `turns = 0`, the delivery is `dispatched` with `run_status = "created"`, and there is no write-back. No agent loop or external agent process starts; creating a native session still reads its MCP servers' tool lists, because they are frozen into its prefix. An entity session that is in use is waited for, as for a run, and keeps its own model. The trigger's tool policy and limits only apply to unattended runs, not to what the user then does in the chat.

One run per entity at a time; later events of the same issue wait and then continue its session. `max_concurrent` and `cooldown_secs` are per trigger.

**Exposure.** Only `/api/webhooks/` verifies its callers. The rest of Oort's API has no login of its own, so a reverse proxy on the internet must forward that path and nothing else, except `/api/channels/<id>/webhook` of a [channel whose plugin takes webhooks](notifications.md#webhooks), where the plugin does the verifying.

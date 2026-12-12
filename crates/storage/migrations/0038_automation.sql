-- Autonomous runs: scheduled sessions (#53) and event-driven triggers (#205).

CREATE TABLE schedules (
    id                TEXT PRIMARY KEY,
    name              TEXT NOT NULL,
    enabled           INTEGER NOT NULL DEFAULT 1,
    -- Five-field cron, read in `timezone` (an IANA name).
    cron_expr         TEXT NOT NULL,
    timezone          TEXT NOT NULL DEFAULT 'UTC',
    prompt            TEXT NOT NULL,
    preset_id         TEXT,
    provider_id       TEXT,
    model             TEXT,
    workspace_root    TEXT,
    session_mode      TEXT NOT NULL DEFAULT 'new_session'
                      CHECK (session_mode IN ('new_session', 'reuse_session')),
    target_session_id TEXT,
    tool_policy       TEXT NOT NULL DEFAULT 'read_only'
                      CHECK (tool_policy IN ('none', 'read_only', 'approval_rules')),
    max_turns         INTEGER NOT NULL DEFAULT 10 CHECK (max_turns > 0),
    max_budget_usd    REAL,
    last_run_at       TEXT,
    next_run_at       TEXT,
    last_status       TEXT CHECK (last_status IN ('ok', 'error', 'skipped', 'cancelled')),
    created_at        TEXT NOT NULL,
    updated_at        TEXT NOT NULL
);

CREATE INDEX idx_schedules_due ON schedules(enabled, next_run_at);

CREATE TABLE schedule_runs (
    id            TEXT PRIMARY KEY,
    schedule_id   TEXT NOT NULL REFERENCES schedules(id) ON DELETE CASCADE,
    session_id    TEXT,
    -- `skipped`: the previous run was still going when the next one was due.
    status        TEXT NOT NULL
                  CHECK (status IN ('running', 'ok', 'error', 'cancelled', 'skipped')),
    started_at    TEXT NOT NULL,
    finished_at   TEXT,
    cost_usd      REAL,
    error_message TEXT
);

CREATE INDEX idx_schedule_runs ON schedule_runs(schedule_id, started_at DESC);

CREATE TABLE triggers (
    -- Also the last part of `POST /api/webhooks/<id>`.
    id                       TEXT PRIMARY KEY,
    name                     TEXT NOT NULL,
    enabled                  INTEGER NOT NULL DEFAULT 1,
    source                   TEXT NOT NULL DEFAULT 'generic' CHECK (source IN ('generic', 'plugin')),
    plugin_id                TEXT,
    plugin_trigger_id        TEXT,
    kind                     TEXT NOT NULL DEFAULT 'webhook' CHECK (kind IN ('webhook', 'poll')),
    -- `plugin`: the plugin's own command verifies the request.
    auth_kind                TEXT NOT NULL DEFAULT 'bearer'
                             CHECK (auth_kind IN ('bearer', 'hmac-sha256', 'plugin')),
    auth_header              TEXT,
    auth_prefix              TEXT,
    -- `env:NAME`, or the secret itself (masked by the API).
    secret_ref               TEXT,
    filter_expr              TEXT,
    entity_key_expr          TEXT,
    dedup_key_expr           TEXT,
    prompt_template          TEXT NOT NULL DEFAULT '',
    -- Passed to a polling plugin (e.g. a JQL query).
    query                    TEXT,
    interval_secs            INTEGER CHECK (interval_secs IS NULL OR interval_secs >= 10),
    cursor                   TEXT,
    project_id               TEXT,
    session_mode             TEXT NOT NULL DEFAULT 'worktree'
                             CHECK (session_mode IN ('worktree', 'new_session')),
    reuse_session_for_entity INTEGER NOT NULL DEFAULT 1,
    preset_id                TEXT,
    -- An external agent (#118) instead of Oort's own loop.
    driver                   TEXT,
    tool_policy              TEXT NOT NULL DEFAULT 'approval_rules'
                             CHECK (tool_policy IN ('none', 'read_only', 'approval_rules')),
    max_turns                INTEGER NOT NULL DEFAULT 50 CHECK (max_turns > 0),
    max_budget_usd           REAL,
    max_concurrent           INTEGER NOT NULL DEFAULT 2 CHECK (max_concurrent > 0),
    cooldown_secs            INTEGER NOT NULL DEFAULT 0,
    last_polled_at           TEXT,
    last_error               TEXT,
    created_at               TEXT NOT NULL,
    updated_at               TEXT NOT NULL
);

CREATE TABLE trigger_deliveries (
    id               TEXT PRIMARY KEY,
    trigger_id       TEXT NOT NULL REFERENCES triggers(id) ON DELETE CASCADE,
    dedup_key        TEXT,
    entity_key       TEXT,
    status           TEXT NOT NULL CHECK (status IN
                     ('queued', 'dispatched', 'deduplicated', 'ignored', 'throttled', 'error')),
    session_id       TEXT,
    summary          TEXT,
    error_message    TEXT,
    -- How the session's run ended: ok | error | cancelled.
    run_status       TEXT,
    write_back       TEXT,
    received_at      TEXT NOT NULL,
    finished_at      TEXT
);

CREATE INDEX idx_trigger_deliveries ON trigger_deliveries(trigger_id, received_at DESC);
-- Only one delivery per key is ever acted on, however many arrive at once. One that failed or
-- was throttled does not count, so the sender's retry gets its chance.
CREATE UNIQUE INDEX idx_trigger_deliveries_dedup ON trigger_deliveries(trigger_id, dedup_key)
    WHERE dedup_key IS NOT NULL AND status IN ('queued', 'dispatched');

CREATE TABLE trigger_entity_sessions (
    trigger_id TEXT NOT NULL REFERENCES triggers(id) ON DELETE CASCADE,
    entity_key TEXT NOT NULL,
    session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
    updated_at TEXT NOT NULL,
    PRIMARY KEY (trigger_id, entity_key)
);

-- The latest autonomous run of a session: its sidebar badge, unread dot and chat banner.
CREATE TABLE session_automation (
    session_id     TEXT PRIMARY KEY REFERENCES sessions(id) ON DELETE CASCADE,
    source         TEXT NOT NULL CHECK (source IN ('schedule', 'trigger')),
    source_id      TEXT NOT NULL,
    source_name    TEXT NOT NULL,
    -- A schedule's local time (`08:30 JST`), or a trigger's plugin.
    label          TEXT NOT NULL DEFAULT '',
    run_id         TEXT NOT NULL,
    entity_key     TEXT,
    tool_policy    TEXT NOT NULL,
    max_turns      INTEGER NOT NULL,
    turns          INTEGER NOT NULL DEFAULT 0,
    cost_usd       REAL,
    status         TEXT NOT NULL CHECK (status IN ('running', 'ok', 'error', 'cancelled')),
    error_message  TEXT,
    -- JSON `{target, detail, ok}` a trigger plugin reported after posting the result back.
    write_back     TEXT,
    unread         INTEGER NOT NULL DEFAULT 0,
    started_at     TEXT NOT NULL,
    finished_at    TEXT
);

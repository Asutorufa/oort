-- Tool approval rules, optional reviewer settings, and expanded usage_ledger purposes.

CREATE TABLE approval_rules (
    id             TEXT PRIMARY KEY NOT NULL,
    scope          TEXT NOT NULL CHECK (scope IN ('global', 'workspace')),
    workspace_root TEXT NULL,
    tool_name      TEXT NOT NULL,
    match_type     TEXT NOT NULL CHECK (match_type IN ('prefix', 'glob', 'regex', 'exact')),
    pattern        TEXT NOT NULL,
    action         TEXT NOT NULL CHECK (action IN ('allow', 'deny')),
    note           TEXT NULL,
    hit_count      INTEGER NOT NULL DEFAULT 0,
    last_used_at   TEXT NULL,
    created_at     TEXT NOT NULL
);

CREATE INDEX idx_approval_rules_scope_workspace ON approval_rules (scope, workspace_root);

-- Single-row settings for the optional ToolApprovalReviewer (id = 1).
CREATE TABLE approval_reviewer_settings (
    id            INTEGER PRIMARY KEY CHECK (id = 1),
    enabled       INTEGER NOT NULL DEFAULT 0,
    kind          TEXT NOT NULL DEFAULT 'disabled' CHECK (kind IN ('disabled', 'chat_model', 'systemone', 'webhook')),
    provider_id   TEXT NULL,
    model         TEXT NULL,
    endpoint_url  TEXT NULL,
    max_arg_bytes INTEGER NOT NULL DEFAULT 4096,
    updated_at    TEXT NULL
);

INSERT INTO approval_reviewer_settings (id) VALUES (1);

-- Expand usage_ledger.purpose CHECK constraint to allow side_ask and approval_review.
-- SQLite cannot alter a column CHECK constraint in place, so rebuild the table.
CREATE TABLE usage_ledger_new (
    id                     TEXT PRIMARY KEY NOT NULL,
    session_id             TEXT NULL REFERENCES sessions (id) ON DELETE SET NULL,
    origin_session_id      TEXT NULL,
    session_title_snapshot TEXT NULL,
    provider_id            TEXT NULL,
    vendor                 TEXT NOT NULL,
    model                  TEXT NOT NULL,
    purpose                TEXT NOT NULL DEFAULT 'turn' CHECK (purpose IN ('turn', 'compaction', 'title', 'side_ask', 'approval_review')),
    is_subagent            INTEGER NOT NULL DEFAULT 0,
    input_tokens           INTEGER NOT NULL DEFAULT 0,
    cached_input_tokens    INTEGER NOT NULL DEFAULT 0,
    cache_write_tokens     INTEGER NOT NULL DEFAULT 0,
    output_tokens          INTEGER NOT NULL DEFAULT 0,
    thinking_tokens        INTEGER NOT NULL DEFAULT 0,
    ttft_ms                INTEGER NULL,
    duration_ms            INTEGER NULL,
    estimated_cost_usd     REAL NOT NULL DEFAULT 0.0,
    cache_saved_usd        REAL NOT NULL DEFAULT 0.0,
    created_at             TEXT NOT NULL
);

INSERT INTO usage_ledger_new (
    id, session_id, origin_session_id, session_title_snapshot, provider_id, vendor, model,
    purpose, is_subagent, input_tokens, cached_input_tokens, cache_write_tokens,
    output_tokens, thinking_tokens, ttft_ms, duration_ms, estimated_cost_usd,
    cache_saved_usd, created_at
)
SELECT
    id, session_id, origin_session_id, session_title_snapshot, provider_id, vendor, model,
    purpose, is_subagent, input_tokens, cached_input_tokens, cache_write_tokens,
    output_tokens, thinking_tokens, ttft_ms, duration_ms, estimated_cost_usd,
    cache_saved_usd, created_at
FROM usage_ledger;

DROP TABLE usage_ledger;
ALTER TABLE usage_ledger_new RENAME TO usage_ledger;

CREATE INDEX idx_usage_ledger_created_at ON usage_ledger (created_at);
CREATE INDEX idx_usage_ledger_session_id ON usage_ledger (session_id);
CREATE INDEX idx_usage_ledger_model ON usage_ledger (model);

-- LLM-driven project routing for triggers (#218).
-- `fixed`: the trigger's (or the event's) project, as before. `auto`: a tool-free classifier picks
-- one of the candidate projects, or none (an unassigned top-level session), before the session
-- is created.
ALTER TABLE triggers ADD COLUMN project_routing TEXT NOT NULL DEFAULT 'fixed'
    CHECK (project_routing IN ('fixed', 'auto'));
-- JSON array of project ids the classifier may choose from. NULL or `[]`: every project.
ALTER TABLE triggers ADD COLUMN routing_project_ids TEXT;
-- Extra hints for the classifier's prompt.
ALTER TABLE triggers ADD COLUMN routing_instructions TEXT;

-- Where an auto-routed delivery went, and why.
ALTER TABLE trigger_deliveries ADD COLUMN routed_project_id TEXT;
ALTER TABLE trigger_deliveries ADD COLUMN routing_reason TEXT;

-- Allow trigger_routing in usage_ledger.purpose. SQLite cannot alter a column CHECK constraint
-- in place, so rebuild the table (as in 0037).
CREATE TABLE usage_ledger_new (
    id                     TEXT PRIMARY KEY NOT NULL,
    session_id             TEXT NULL REFERENCES sessions (id) ON DELETE SET NULL,
    origin_session_id      TEXT NULL,
    session_title_snapshot TEXT NULL,
    provider_id            TEXT NULL,
    vendor                 TEXT NOT NULL,
    model                  TEXT NOT NULL,
    purpose                TEXT NOT NULL DEFAULT 'turn' CHECK (purpose IN ('turn', 'compaction', 'title', 'side_ask', 'approval_review', 'sticker_tagging', 'trigger_routing')),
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

-- Declarative plugins (#43). The files live in `~/.oort/plugins/<id>/`; this keeps what the
-- user decided about them.

CREATE TABLE plugins (
    id              TEXT PRIMARY KEY,
    -- `git`: cloned from `source_url`; `link`: a linked directory; `local`: dropped in or written
    -- by `save_plugin`.
    source          TEXT NOT NULL DEFAULT 'local' CHECK (source IN ('git', 'link', 'local')),
    source_url      TEXT,
    enabled         INTEGER NOT NULL DEFAULT 0,
    -- Digest of the commands the user agreed to run. Other commands need a new decision.
    approved_digest TEXT,
    created_at      TEXT NOT NULL,
    updated_at      TEXT NOT NULL
);

CREATE TABLE plugin_hook_runs (
    id          INTEGER PRIMARY KEY AUTOINCREMENT,
    plugin_id   TEXT NOT NULL,
    event       TEXT NOT NULL,
    mode        TEXT NOT NULL,
    tool        TEXT,
    session_id  TEXT,
    call_id     TEXT,
    -- allow | block | modify | append | error
    action      TEXT NOT NULL,
    detail      TEXT,
    duration_ms INTEGER NOT NULL,
    created_at  TEXT NOT NULL
);

CREATE INDEX idx_plugin_hook_runs_plugin ON plugin_hook_runs(plugin_id, id DESC);
CREATE INDEX idx_plugin_hook_runs_session ON plugin_hook_runs(session_id, id DESC);

-- What a chat shows between its messages and the model never sees: an external agent's warning,
-- a failed MCP server or hook, a model reroute (`kind` notice), or a thinking level the provider
-- refused (thinking_adjusted). Kept apart from `messages` and `compactions`, so nothing here can
-- change a request.
CREATE TABLE session_notices (
    id         TEXT PRIMARY KEY,
    session_id TEXT NOT NULL REFERENCES sessions (id) ON DELETE CASCADE,
    -- The `seq` of the message it is shown after (-1: before the first); several may share one.
    after_seq  INTEGER NOT NULL CHECK (after_seq >= -1),
    kind       TEXT NOT NULL,
    level      TEXT NOT NULL CHECK (level IN ('info', 'warning')),
    message    TEXT NOT NULL,
    meta_json  TEXT,
    created_at INTEGER NOT NULL
);
CREATE INDEX session_notices_by_session ON session_notices (session_id, after_seq, created_at);

-- What was shared by link (#305): a frozen, cleaned copy of a conversation, a canvas or a share
-- file, shown read-only at `/s/{token}`. It refers to nothing else in the database, so later
-- changes to the session, the workspace or the bot never show up in it.
CREATE TABLE shared_snapshots (
    id           TEXT PRIMARY KEY,
    -- 256 random bits; whoever knows it can read the snapshot.
    token        TEXT NOT NULL UNIQUE,
    kind         TEXT NOT NULL
        CHECK (kind IN ('conversation', 'canvas', 'bot', 'preset', 'prompt_template')),
    title        TEXT NOT NULL,
    payload_json TEXT NOT NULL,
    created_at   INTEGER NOT NULL,
    -- NULL: until it is revoked.
    expires_at   INTEGER,
    revoked_at   INTEGER
);
CREATE INDEX shared_snapshots_by_time ON shared_snapshots (created_at DESC);

CREATE TRIGGER shared_snapshots_immutable
BEFORE UPDATE OF id, token, kind, title, payload_json, created_at ON shared_snapshots
BEGIN
    SELECT RAISE(ABORT, 'oort: a shared snapshot cannot be changed');
END;
-- A link that was withdrawn stays withdrawn.
CREATE TRIGGER shared_snapshots_revoked
BEFORE UPDATE ON shared_snapshots
WHEN OLD.revoked_at IS NOT NULL
BEGIN
    SELECT RAISE(ABORT, 'oort: a revoked link cannot be changed');
END;

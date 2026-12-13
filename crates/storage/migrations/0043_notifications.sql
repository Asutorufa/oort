-- Web Notification Center and IM channels (#98).

-- The in-app inbox. A session that is deleted leaves its notifications without a link.
CREATE TABLE notifications (
    id           TEXT PRIMARY KEY,
    session_id   TEXT REFERENCES sessions (id) ON DELETE SET NULL,
    -- turn_completed | needs_approval | session_halted | scheduled_run_completed | test
    event_type   TEXT NOT NULL,
    severity     TEXT NOT NULL CHECK (severity IN ('info', 'ok', 'warn', 'danger')),
    title        TEXT NOT NULL,
    body         TEXT NOT NULL DEFAULT '',
    -- `call_id`, `tool`, durations, costs … (never secrets).
    payload_json TEXT NOT NULL DEFAULT '{}',
    is_read      INTEGER NOT NULL DEFAULT 0,
    -- When a `needs_approval` item was answered, from any client or channel (Unix ms).
    resolved_at  INTEGER,
    created_at   INTEGER NOT NULL
);
CREATE INDEX notifications_by_time ON notifications (created_at DESC);
CREATE INDEX notifications_by_session ON notifications (session_id);

-- Where notifications go besides the inbox, and how bidirectional channels may talk back.
-- The row `web` holds the inbox's own rules and cannot be deleted.
CREATE TABLE notification_channels (
    id               TEXT PRIMARY KEY,
    name             TEXT NOT NULL,
    -- A kind of the channel registry (`web`, `loopback`, or one a plugin declares).
    kind             TEXT NOT NULL,
    mode             TEXT NOT NULL DEFAULT 'notify_only'
                     CHECK (mode IN ('notify_only', 'bidirectional')),
    enabled          INTEGER NOT NULL DEFAULT 1,
    config_json      TEXT NOT NULL DEFAULT '{}',
    rules_json       TEXT NOT NULL DEFAULT '{}',
    chat_policy_json TEXT NOT NULL DEFAULT '{}',
    created_at       INTEGER NOT NULL,
    updated_at       INTEGER NOT NULL
);
INSERT INTO notification_channels (id, name, kind, created_at, updated_at)
VALUES ('web', 'Web Notification Center', 'web', 0, 0);

-- An external chat (and thread) talking to one session.
CREATE TABLE channel_session_bindings (
    id                 TEXT PRIMARY KEY,
    channel_id         TEXT NOT NULL REFERENCES notification_channels (id) ON DELETE CASCADE,
    external_chat_id   TEXT NOT NULL,
    external_thread_id TEXT NOT NULL DEFAULT '',
    session_id         TEXT NOT NULL REFERENCES sessions (id) ON DELETE CASCADE,
    last_message_id    TEXT,
    created_at         INTEGER NOT NULL,
    updated_at         INTEGER NOT NULL,
    UNIQUE (channel_id, external_chat_id, external_thread_id)
);
CREATE INDEX channel_bindings_by_session ON channel_session_bindings (session_id);

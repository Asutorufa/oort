-- When a bot may write to a chat first (#293), and what is known about how that went.

-- Per bot. No row: off, with the defaults.
CREATE TABLE proactive_settings (
    bot_id           TEXT PRIMARY KEY NOT NULL REFERENCES presets(id) ON DELETE CASCADE,
    enabled          INTEGER NOT NULL,
    timezone         TEXT NOT NULL,
    quiet_hours      TEXT,
    daily_limit      INTEGER NOT NULL,
    cooldown_secs    INTEGER NOT NULL,
    max_unanswered   INTEGER NOT NULL,
    daily_budget_usd REAL,
    updated_at       INTEGER NOT NULL
);

-- Per bot and chat. The chat's own ids rather than its binding, which `/unbind` deletes.
CREATE TABLE proactive_chats (
    bot_id       TEXT NOT NULL REFERENCES presets(id) ON DELETE CASCADE,
    channel_id   TEXT NOT NULL REFERENCES notification_channels(id) ON DELETE CASCADE,
    chat_id      TEXT NOT NULL,
    thread_id    TEXT NOT NULL DEFAULT '',
    unanswered   INTEGER NOT NULL,
    last_sent_at INTEGER,
    PRIMARY KEY (bot_id, channel_id, chat_id, thread_id)
);

-- Chats where `/proactive off` was sent: no bot writes there first.
CREATE TABLE proactive_mutes (
    channel_id TEXT NOT NULL REFERENCES notification_channels(id) ON DELETE CASCADE,
    chat_id    TEXT NOT NULL,
    thread_id  TEXT NOT NULL DEFAULT '',
    created_at INTEGER NOT NULL,
    PRIMARY KEY (channel_id, chat_id, thread_id)
);

-- Each time a bot considered writing, whether it did or not.
CREATE TABLE proactive_runs (
    id          TEXT PRIMARY KEY NOT NULL,
    bot_id      TEXT NOT NULL REFERENCES presets(id) ON DELETE CASCADE,
    kind        TEXT NOT NULL,
    channel_id  TEXT NOT NULL,
    chat_id     TEXT NOT NULL,
    thread_id   TEXT NOT NULL DEFAULT '',
    -- The isolated session it was decided in.
    session_id  TEXT REFERENCES sessions(id) ON DELETE SET NULL,
    -- running, sent, silent, error or cancelled
    status      TEXT NOT NULL,
    detail      TEXT,
    text        TEXT,
    sent_at     INTEGER,
    cost_usd    REAL,
    started_at  INTEGER NOT NULL,
    finished_at INTEGER
);
CREATE INDEX proactive_runs_by_bot ON proactive_runs (bot_id, started_at);

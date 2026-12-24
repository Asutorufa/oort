-- What a bot means to come back to by itself (#293).
CREATE TABLE proactive_followups (
    id         TEXT PRIMARY KEY NOT NULL,
    bot_id     TEXT NOT NULL REFERENCES presets(id) ON DELETE CASCADE,
    -- The chat rather than its session: `/new` binds it to another one.
    channel_id TEXT NOT NULL REFERENCES notification_channels(id) ON DELETE CASCADE,
    chat_id    TEXT NOT NULL,
    thread_id  TEXT NOT NULL DEFAULT '',
    -- Where it was scheduled.
    session_id TEXT REFERENCES sessions(id) ON DELETE SET NULL,
    intent     TEXT NOT NULL,
    topic_key  TEXT,
    -- When the bot wanted to; `next_at` is when it is looked at next.
    due_at     INTEGER NOT NULL,
    next_at    INTEGER NOT NULL,
    -- pending, running, sent, silent, cancelled or error
    status     TEXT NOT NULL DEFAULT 'pending',
    reason     TEXT,
    attempts   INTEGER NOT NULL DEFAULT 0,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);
CREATE INDEX proactive_followups_due ON proactive_followups (status, next_at);
CREATE UNIQUE INDEX proactive_followups_topic
    ON proactive_followups (bot_id, channel_id, chat_id, thread_id, topic_key)
    WHERE status = 'pending' AND topic_key IS NOT NULL;

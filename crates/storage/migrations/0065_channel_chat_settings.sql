-- What `/preset` and `/project` chose in a channel's chat: used by its next `/new` instead of
-- the channel's own defaults (#282). NULL: the channel's default.
CREATE TABLE channel_chat_settings (
    channel_id TEXT NOT NULL REFERENCES notification_channels(id) ON DELETE CASCADE,
    chat_id    TEXT NOT NULL,
    thread_id  TEXT NOT NULL DEFAULT '',
    preset_id  TEXT,
    project_id TEXT,
    updated_at INTEGER NOT NULL,
    PRIMARY KEY (channel_id, chat_id, thread_id)
);

-- Messages channels sent for notifications (#98), so that approval cards can still be edited and
-- replies still find their notification after a restart. Not tied to `notifications`: a channel
-- may get a notification the inbox does not keep. Pruned to the newest rows by the server.
CREATE TABLE channel_sent_messages (
    notification_id     TEXT NOT NULL,
    channel_id          TEXT NOT NULL REFERENCES notification_channels(id) ON DELETE CASCADE,
    platform_message_id TEXT NOT NULL,
    chat_id             TEXT NOT NULL,
    thread_id           TEXT,
    created_at          INTEGER NOT NULL,
    PRIMARY KEY (notification_id, channel_id)
);

CREATE INDEX channel_sent_messages_by_message
    ON channel_sent_messages(channel_id, platform_message_id);
CREATE INDEX channel_sent_messages_by_age ON channel_sent_messages(created_at);

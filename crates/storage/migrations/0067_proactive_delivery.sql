-- Proactive outreach (#293): a bot writes to a chat first.
--
-- Whether the chat is a direct (one-to-one) one, as its messages say. NULL: not known yet, which
-- counts as "do not send"; the next message from the chat fills it in.
ALTER TABLE channel_session_bindings ADD COLUMN is_direct INTEGER;
-- When the chat last sent something other than a command (Unix milliseconds).
ALTER TABLE channel_session_bindings ADD COLUMN last_inbound_at INTEGER;

-- What a stored message is besides its role: `proactive_outreach` marks the user-role note of
-- something the bot sent by itself, with the words as they were sent. Kept beside `messages`, so
-- that nothing about it ever reaches a request.
CREATE TABLE message_tags (
    session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
    seq        INTEGER NOT NULL,
    source     TEXT NOT NULL,
    text       TEXT NOT NULL,
    PRIMARY KEY (session_id, seq)
) WITHOUT ROWID;

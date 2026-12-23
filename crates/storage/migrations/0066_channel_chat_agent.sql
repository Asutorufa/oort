-- What `/agent` chose in a channel's chat (#292): the external agent its next `/new` starts
-- instead of a preset. NULL: the channel's default.
ALTER TABLE channel_chat_settings ADD COLUMN agent_id TEXT;

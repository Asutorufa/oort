-- Bots write first in chats of the web UI too (#293): those are `(web, session id, '')`.

-- The chat a bot's looks go to, while it can be written to. NULL: the one last heard from.
ALTER TABLE proactive_settings ADD COLUMN heartbeat_channel_id TEXT;
ALTER TABLE proactive_settings ADD COLUMN heartbeat_chat_id TEXT;
ALTER TABLE proactive_settings ADD COLUMN heartbeat_thread_id TEXT;

-- The inbox tells about such messages (`proactive_message`), also where its events were chosen
-- before there were any; not where all of them are off.
UPDATE notification_channels
SET rules_json = json_insert(rules_json, '$.events[#]', 'proactive_message')
WHERE id = 'web'
  AND CASE WHEN json_valid(rules_json) THEN json_array_length(rules_json, '$.events') > 0 END;

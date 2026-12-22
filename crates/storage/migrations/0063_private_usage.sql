-- Private chats (#278) keep no history, but what they cost still counts. Their rows carry
-- neither a session id nor a title, only this mark.
ALTER TABLE usage_ledger ADD COLUMN is_private INTEGER NOT NULL DEFAULT 0;
ALTER TABLE tool_usage_ledger ADD COLUMN is_private INTEGER NOT NULL DEFAULT 0;

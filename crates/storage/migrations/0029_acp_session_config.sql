-- The session config options the user chose (`{"model": "gpt-5", "fast": true}`), applied again
-- after a reconnect.
ALTER TABLE sessions ADD COLUMN acp_config TEXT;

-- A preset / Named Bot can mount several workspace folders, one of them the primary root.
-- NULL keeps the single `workspace_root` behaviour, so existing presets are unchanged.
ALTER TABLE presets ADD COLUMN workspace_roots_json TEXT;
-- The folders a standalone session mounted from its preset (NULL: one root at most).
ALTER TABLE sessions ADD COLUMN workspace_roots_json TEXT;

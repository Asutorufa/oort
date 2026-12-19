-- Editable Personal Memory Notebook (#257): categories, an on/off switch, per-bot visibility,
-- provenance and who last wrote the entry. Every column is defaulted, so old rows keep working.
ALTER TABLE memories ADD COLUMN category TEXT NOT NULL DEFAULT 'general'
    CHECK (category IN ('preferences', 'routines', 'people', 'places', 'work', 'general'));
ALTER TABLE memories ADD COLUMN scope_type TEXT NOT NULL DEFAULT 'global'
    CHECK (scope_type IN ('global', 'bot_only', 'selected_bots'));
-- JSON array of bot (preset) ids that may read a `bot_only` / `selected_bots` memory.
ALTER TABLE memories ADD COLUMN allowed_bot_ids_json TEXT NOT NULL DEFAULT '[]';
ALTER TABLE memories ADD COLUMN enabled INTEGER NOT NULL DEFAULT 1;
-- The conversation (and tool call) that created or last updated the entry.
ALTER TABLE memories ADD COLUMN source_session_id TEXT;
ALTER TABLE memories ADD COLUMN source_message_id TEXT;
ALTER TABLE memories ADD COLUMN updated_by TEXT NOT NULL DEFAULT 'agent'
    CHECK (updated_by IN ('user', 'agent'));

-- #256 kept a bot's private notebook as `scope = 'bot:<preset id>'`: move it to the new columns.
UPDATE memories
   SET scope_type = 'bot_only',
       allowed_bot_ids_json = json_array(substr(scope, 5)),
       scope = 'global'
 WHERE scope LIKE 'bot:%';

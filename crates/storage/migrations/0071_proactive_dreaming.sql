-- At night a bot goes over the day's conversations and keeps three notes in the notebook (#293).
ALTER TABLE proactive_settings ADD COLUMN dreaming INTEGER NOT NULL DEFAULT 0;
ALTER TABLE proactive_state ADD COLUMN next_dream_at INTEGER;
-- Messages up to here were gone over.
ALTER TABLE proactive_state ADD COLUMN dreamt_until INTEGER;

-- Sessions a group chat was ever bound to: what others said there is not about the user. The
-- binding itself forgets them with `/new`.
CREATE TABLE group_sessions (
    session_id TEXT PRIMARY KEY NOT NULL REFERENCES sessions(id) ON DELETE CASCADE
) WITHOUT ROWID;
INSERT INTO group_sessions
    SELECT DISTINCT session_id FROM channel_session_bindings WHERE is_direct = 0;
CREATE TRIGGER group_sessions_bound AFTER INSERT ON channel_session_bindings
WHEN NEW.is_direct = 0
BEGIN
    INSERT OR IGNORE INTO group_sessions (session_id) VALUES (NEW.session_id);
END;
CREATE TRIGGER group_sessions_rebound AFTER UPDATE ON channel_session_bindings
WHEN NEW.is_direct = 0
BEGIN
    INSERT OR IGNORE INTO group_sessions (session_id) VALUES (NEW.session_id);
END;

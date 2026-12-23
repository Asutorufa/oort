-- A few looks a day at whether there is something to say (#293). 0: none.
ALTER TABLE proactive_settings ADD COLUMN heartbeats_per_day INTEGER NOT NULL DEFAULT 0;

-- What a bot keeps between those looks. Apart from its settings: a person sets those.
CREATE TABLE proactive_state (
    bot_id            TEXT PRIMARY KEY NOT NULL REFERENCES presets(id) ON DELETE CASCADE,
    -- NULL: not planned yet, or planned for settings that changed.
    next_heartbeat_at INTEGER,
    scratchpad        TEXT NOT NULL DEFAULT ''
);

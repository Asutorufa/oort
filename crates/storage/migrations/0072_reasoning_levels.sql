-- Three more thinking levels: 'minimal', 'xhigh' and 'max'. SQLite cannot change a CHECK, but one that belongs to
-- a column goes with it: each column is replaced by one with the longer list.
ALTER TABLE providers ADD COLUMN new_effort TEXT NOT NULL DEFAULT 'default'
    CHECK (new_effort IN ('default', 'off', 'minimal', 'low', 'medium', 'high', 'xhigh', 'max'));
UPDATE providers SET new_effort = default_reasoning_effort WHERE default_reasoning_effort <> 'default';
ALTER TABLE providers DROP COLUMN default_reasoning_effort;
ALTER TABLE providers RENAME COLUMN new_effort TO default_reasoning_effort;
ALTER TABLE presets ADD COLUMN new_effort TEXT NOT NULL DEFAULT 'default'
    CHECK (new_effort IN ('default', 'off', 'minimal', 'low', 'medium', 'high', 'xhigh', 'max'));
UPDATE presets SET new_effort = reasoning_effort WHERE reasoning_effort <> 'default';
ALTER TABLE presets DROP COLUMN reasoning_effort;
ALTER TABLE presets RENAME COLUMN new_effort TO reasoning_effort;
ALTER TABLE sessions ADD COLUMN new_effort TEXT NOT NULL DEFAULT 'default'
    CHECK (new_effort IN ('default', 'off', 'minimal', 'low', 'medium', 'high', 'xhigh', 'max'));
UPDATE sessions SET new_effort = reasoning_effort WHERE reasoning_effort <> 'default';
ALTER TABLE sessions DROP COLUMN reasoning_effort;
ALTER TABLE sessions RENAME COLUMN new_effort TO reasoning_effort;

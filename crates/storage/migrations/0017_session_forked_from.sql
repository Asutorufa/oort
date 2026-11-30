-- The session a fork was copied from: its history names tool outputs cached there, so the fork
-- may read them. Not a foreign key; deleting a source moves its forks to the source's source.
ALTER TABLE sessions ADD COLUMN forked_from TEXT;
CREATE INDEX sessions_by_fork_source ON sessions (forked_from);

-- Logical branch tree metadata built on top of existing session forking (`forked_from`).
-- Keeps `messages` strictly append-only while collapsing sibling branches under one sidebar entry.

ALTER TABLE sessions ADD COLUMN branch_root_id TEXT;
ALTER TABLE sessions ADD COLUMN fork_point_seq INTEGER;
ALTER TABLE sessions ADD COLUMN is_branch_hidden INTEGER NOT NULL DEFAULT 0 CHECK (is_branch_hidden IN (0, 1));

CREATE INDEX sessions_by_branch_root
    ON sessions (branch_root_id, is_branch_hidden, updated_at DESC);

CREATE INDEX sessions_sidebar_active
    ON sessions (pinned DESC, updated_at DESC, id DESC)
    WHERE parent_session_id IS NULL AND is_branch_hidden = 0;

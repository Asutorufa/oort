-- Git worktree isolated sessions (#106).
--
-- A row outlives its session: a deleted session leaves its worktree behind as `orphaned` until
-- it is cleaned up, so that uncommitted work is never removed silently.

CREATE TABLE session_worktrees (
    id               TEXT PRIMARY KEY,
    -- The session that created the worktree (no foreign key: the row outlives it).
    session_id       TEXT NOT NULL,
    -- Alias of the isolated Project root ('' for a standalone session's workspace_root).
    root_alias       TEXT NOT NULL DEFAULT '',
    project_id       TEXT,
    source_repo_path TEXT NOT NULL,
    worktree_path    TEXT NOT NULL UNIQUE,
    branch_name      TEXT NOT NULL,
    base_ref         TEXT NOT NULL,
    base_commit_sha  TEXT NOT NULL,
    ssh_host_id      TEXT,
    status           TEXT NOT NULL DEFAULT 'active'
                     CHECK (status IN ('active', 'merged', 'removed', 'orphaned')),
    created_at       TEXT NOT NULL,
    cleaned_at       TEXT
);

CREATE INDEX idx_session_worktrees_session ON session_worktrees(session_id);

-- Every session working in the worktree (the creator, its forks and its subagents).
ALTER TABLE sessions ADD COLUMN worktree_id TEXT REFERENCES session_worktrees(id) ON DELETE SET NULL;

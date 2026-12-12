-- Plan / Act mode (#201) and cross-protocol agent handoff (#200).

-- `plan`: the session may only explore; writing tools are refused until a plan is approved.
ALTER TABLE sessions ADD COLUMN session_mode TEXT NOT NULL DEFAULT 'act'
    CHECK (session_mode IN ('act', 'plan'));

-- The mode new sessions of a preset start in.
ALTER TABLE presets ADD COLUMN session_mode TEXT NOT NULL DEFAULT 'act'
    CHECK (session_mode IN ('act', 'plan'));

-- The session that handed its task to this one. `parent_session_id` stays NULL, so the session
-- is a normal, visible conversation (unlike a subagent).
ALTER TABLE sessions ADD COLUMN handoff_from_session_id TEXT
    REFERENCES sessions(id) ON DELETE SET NULL;
-- `active`: owns the workspace; `handed_off`: another session owns it; `returned`: gave it back.
ALTER TABLE sessions ADD COLUMN handoff_status TEXT
    CHECK (handoff_status IN ('active', 'handed_off', 'returned'));
ALTER TABLE sessions ADD COLUMN handoff_worktree_mode TEXT
    CHECK (handoff_worktree_mode IN ('takeover', 'fork_worktree'));
-- HEAD of the workspace when the task was handed over: what a return is diffed against.
ALTER TABLE sessions ADD COLUMN handoff_base_commit TEXT;

CREATE INDEX sessions_by_handoff_source
    ON sessions (handoff_from_session_id, created_at)
    WHERE handoff_from_session_id IS NOT NULL;

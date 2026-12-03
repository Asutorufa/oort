-- First-class Projects with named multi-root workspaces (#62) and SSH root alignment (#100).

CREATE TABLE projects (
    id                  TEXT PRIMARY KEY,
    name                TEXT NOT NULL,
    description         TEXT,
    default_preset_id   TEXT,
    default_provider_id TEXT,
    default_model       TEXT,
    instructions        TEXT,
    created_at          TEXT NOT NULL,
    updated_at          TEXT NOT NULL
);

CREATE TABLE project_roots (
    id          TEXT PRIMARY KEY,
    project_id  TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    alias       TEXT NOT NULL,
    path        TEXT NOT NULL,
    is_primary  INTEGER NOT NULL DEFAULT 0,
    read_only   INTEGER NOT NULL DEFAULT 0,
    sort_order  INTEGER NOT NULL DEFAULT 0,
    ssh_host_id TEXT,
    UNIQUE(project_id, alias)
);

CREATE INDEX idx_project_roots_project ON project_roots(project_id, sort_order);

-- Future-proof hooks on sessions (nullable project_id keeps standalone chats zero-friction).
ALTER TABLE sessions ADD COLUMN project_id TEXT REFERENCES projects(id) ON DELETE SET NULL;
ALTER TABLE sessions ADD COLUMN kind TEXT NOT NULL DEFAULT 'chat';
ALTER TABLE sessions ADD COLUMN trigger_mode TEXT NOT NULL DEFAULT 'always';

CREATE INDEX idx_sessions_project ON sessions(project_id);

-- Project-level and per-root AGENTS.md / CLAUDE.md discovery settings (#207).

ALTER TABLE projects ADD COLUMN auto_load_instructions INTEGER NOT NULL DEFAULT 1;
ALTER TABLE projects ADD COLUMN instruction_files TEXT NOT NULL DEFAULT '["AGENTS.md","AGENTS.override.md","CLAUDE.md"]';
ALTER TABLE projects ADD COLUMN load_from_read_only_roots INTEGER NOT NULL DEFAULT 0;

-- Optional per-root override: NULL inherits (!read_only || project.load_from_read_only_roots).
ALTER TABLE project_roots ADD COLUMN instructions_enabled INTEGER;

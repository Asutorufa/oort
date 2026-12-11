-- User-defined ordering of Projects in the sidebar / pickers (#197).

ALTER TABLE projects ADD COLUMN sort_order INTEGER NOT NULL DEFAULT 0;

-- Backfill sequentially from the previous implicit order (updated_at DESC, name ASC)
-- so existing layouts do not jump on upgrade.
UPDATE projects SET sort_order = (
    SELECT COUNT(*) FROM projects AS p2
    WHERE p2.updated_at > projects.updated_at
       OR (p2.updated_at = projects.updated_at AND p2.name < projects.name)
       OR (p2.updated_at = projects.updated_at AND p2.name = projects.name AND p2.id < projects.id)
);

-- The model a trigger's sessions use (#205), like a schedule's. NULL: that of the preset or the
-- project.
ALTER TABLE triggers ADD COLUMN provider_id TEXT;
ALTER TABLE triggers ADD COLUMN model TEXT;

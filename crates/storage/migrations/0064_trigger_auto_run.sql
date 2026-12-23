-- Triggers that only store their events (#280): with `auto_run = 0` a delivery creates (or appends
-- to) a session without calling the model, and ends with `run_status = 'created'`.
ALTER TABLE triggers ADD COLUMN auto_run INTEGER NOT NULL DEFAULT 1;

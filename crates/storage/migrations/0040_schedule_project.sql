-- A schedule runs in a Project, like a trigger (#53). `workspace_root` stays for schedules made
-- before this. No foreign key: a run whose project is gone fails visibly instead of going on
-- without its files.
ALTER TABLE schedules ADD COLUMN project_id TEXT;

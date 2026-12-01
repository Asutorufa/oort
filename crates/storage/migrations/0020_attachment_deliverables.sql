-- Files the assistant delivers into the chat share this table with user uploads.
-- `source_path` is the workspace-relative path a delivery was copied from (reference only);
-- `meta_json` holds format-specific metadata.
ALTER TABLE attachments ADD COLUMN direction TEXT NOT NULL DEFAULT 'user'
    CHECK (direction IN ('user', 'assistant'));
ALTER TABLE attachments ADD COLUMN source_path TEXT NULL;
ALTER TABLE attachments ADD COLUMN meta_json TEXT NULL;

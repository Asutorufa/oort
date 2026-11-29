-- Allow non-image uploads (PDF and UTF-8 text/code files) in `attachments`.
-- SQLite cannot alter a column CHECK constraint in place, so rebuild the table.

CREATE TABLE attachments_new (
    id           TEXT PRIMARY KEY,
    session_id   TEXT NULL REFERENCES sessions(id) ON DELETE CASCADE,
    sha256       TEXT NOT NULL,
    mime_type    TEXT NOT NULL,
    filename     TEXT NULL,
    size_bytes   INTEGER NOT NULL,
    width        INTEGER NULL,
    height       INTEGER NULL,
    storage_path TEXT NOT NULL,
    created_at   TEXT NOT NULL
);

INSERT INTO attachments_new (id, session_id, sha256, mime_type, filename, size_bytes, width, height, storage_path, created_at)
SELECT id, session_id, sha256, mime_type, filename, size_bytes, width, height, storage_path, created_at
FROM attachments;

DROP TABLE attachments;
ALTER TABLE attachments_new RENAME TO attachments;

CREATE INDEX idx_attachments_session_id ON attachments(session_id);
CREATE INDEX idx_attachments_sha256 ON attachments(sha256);

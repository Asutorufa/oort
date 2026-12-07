-- Allow `local_onnx` as an ApprovalReviewerKind in `approval_reviewer_settings`.
-- SQLite cannot alter a column CHECK constraint in place, so rebuild the table.

CREATE TABLE approval_reviewer_settings_new (
    id            INTEGER PRIMARY KEY CHECK (id = 1),
    enabled       INTEGER NOT NULL DEFAULT 0,
    kind          TEXT NOT NULL DEFAULT 'disabled' CHECK (kind IN ('disabled', 'chat_model', 'systemone', 'webhook', 'local_onnx')),
    provider_id   TEXT NULL,
    model         TEXT NULL,
    endpoint_url  TEXT NULL,
    max_arg_bytes INTEGER NOT NULL DEFAULT 4096,
    updated_at    TEXT NULL
);

INSERT INTO approval_reviewer_settings_new (
    id, enabled, kind, provider_id, model, endpoint_url, max_arg_bytes, updated_at
)
SELECT
    id, enabled, kind, provider_id, model, endpoint_url, max_arg_bytes, updated_at
FROM approval_reviewer_settings;

DROP TABLE approval_reviewer_settings;
ALTER TABLE approval_reviewer_settings_new RENAME TO approval_reviewer_settings;

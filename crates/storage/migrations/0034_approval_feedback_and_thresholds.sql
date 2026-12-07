-- Add tunable confidence thresholds for OnnxLocalReviewer and active-learning feedback table.

ALTER TABLE approval_reviewer_settings ADD COLUMN allow_threshold REAL NULL;
ALTER TABLE approval_reviewer_settings ADD COLUMN deny_threshold REAL NULL;

CREATE TABLE approval_feedback (
    id                 TEXT PRIMARY KEY NOT NULL,
    normalized_input   TEXT NOT NULL,
    skeleton_hash      TEXT NOT NULL,
    local_pred         TEXT NOT NULL,
    local_prob_allow   REAL NOT NULL,
    local_prob_deny    REAL NOT NULL,
    source             TEXT NOT NULL CHECK (source IN ('human', 'cloud_reviewer', 'rule_promotion')),
    final_label        TEXT NOT NULL CHECK (final_label IN ('allow', 'ask', 'deny')),
    sample_weight      REAL NOT NULL DEFAULT 1.0,
    trained_in_version TEXT NULL,
    created_at         TEXT NOT NULL
);

CREATE INDEX idx_approval_feedback_untrained
    ON approval_feedback (trained_in_version, created_at);

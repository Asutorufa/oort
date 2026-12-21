-- Persist a session's last fatal loop error so the UI keeps showing the error card and Retry
-- button across server restarts without automatically re-running the failed turn.
ALTER TABLE sessions ADD COLUMN last_error_json TEXT;

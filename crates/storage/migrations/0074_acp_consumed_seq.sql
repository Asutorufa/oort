-- The `seq` of the last message an external agent has taken in a turn that completed. A turn may
-- leave no answer behind (`/compact`), so the history alone does not tell which of the user's
-- messages are still to be sent. NULL: no turn has completed since this column exists.
ALTER TABLE sessions ADD COLUMN acp_consumed_seq INTEGER;

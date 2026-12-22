-- Paged sidebar listing (#275). Covers the grouping, counting and paging queries, so they never
-- read the session rows themselves (each holds a whole system prompt and tool catalog).
CREATE INDEX sessions_listing
    ON sessions (archived, project_id, pinned DESC, updated_at DESC, id DESC, status,
        parent_session_id, is_branch_hidden)
    WHERE parent_session_id IS NULL AND is_branch_hidden = 0;

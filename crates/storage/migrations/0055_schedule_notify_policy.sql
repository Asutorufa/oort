-- When a schedule's finished run notifies (#258): every time, only when the answer reports a
-- change, or never. Existing schedules keep notifying every time.
ALTER TABLE schedules ADD COLUMN notify_policy TEXT NOT NULL DEFAULT 'always'
    CHECK (notify_policy IN ('always', 'only_on_change', 'silent'));

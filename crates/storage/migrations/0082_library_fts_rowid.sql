-- `library_items_fts.item_id` is UNINDEXED, so finding a page's row by it scans the whole index on
-- every save. Remember the row instead, and let triggers clean up after deletes (cascades included).
ALTER TABLE library_items ADD COLUMN fts_rowid INTEGER;

UPDATE library_items
SET fts_rowid = (SELECT f.rowid FROM library_items_fts f WHERE f.item_id = library_items.id);

CREATE TRIGGER library_items_fts_delete AFTER DELETE ON library_items
WHEN OLD.fts_rowid IS NOT NULL
BEGIN
    DELETE FROM library_items_fts WHERE rowid = OLD.fts_rowid;
END;

-- Recent Canvases never outlive their session.
DELETE FROM session_canvas_index WHERE session_id NOT IN (SELECT id FROM sessions);

CREATE TRIGGER session_canvas_index_session_delete AFTER DELETE ON sessions
BEGIN
    DELETE FROM session_canvas_index WHERE session_id = OLD.id;
END;

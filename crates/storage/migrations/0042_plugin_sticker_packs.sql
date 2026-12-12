-- Sticker packs that plugins bring along (#45, #43). NULL `plugin_id`: imported by the user.
ALTER TABLE sticker_packs ADD COLUMN plugin_id TEXT;
-- The manifest's entry for the pack, and the state of its files when they were copied.
ALTER TABLE sticker_packs ADD COLUMN plugin_path TEXT;
ALTER TABLE sticker_packs ADD COLUMN plugin_fingerprint TEXT;
-- 0 while the plugin is off: the user's own switches stay as they are for when it returns.
ALTER TABLE sticker_packs ADD COLUMN available INTEGER NOT NULL DEFAULT 1;

-- Chat stickers and sticker packs (#45). Media files live in `<data_dir>/stickers/<pack>/`
-- (the built-in pack is compiled into the server); this is their index. Packs are kept apart
-- from `attachments`, which go with the sessions that own them.
CREATE TABLE sticker_packs (
    id          TEXT    PRIMARY KEY,
    name        TEXT    NOT NULL,
    version     TEXT    NOT NULL DEFAULT '1',
    builtin     INTEGER NOT NULL DEFAULT 0,
    -- Shown in the composer's picker.
    enabled     INTEGER NOT NULL DEFAULT 1,
    -- Offered to the model in new sessions (presets may choose packs of their own).
    ai_enabled  INTEGER NOT NULL DEFAULT 0,
    position    INTEGER NOT NULL DEFAULT 0,
    created_at  INTEGER NOT NULL,
    updated_at  INTEGER NOT NULL
);

CREATE TABLE stickers (
    pack_id      TEXT    NOT NULL REFERENCES sticker_packs (id) ON DELETE CASCADE,
    id           TEXT    NOT NULL,
    file         TEXT    NOT NULL,
    format       TEXT    NOT NULL CHECK (format IN ('png', 'webp', 'gif', 'webm', 'tgs')),
    label        TEXT    NOT NULL DEFAULT '',
    emoji        TEXT    NOT NULL DEFAULT '',
    text         TEXT    NOT NULL DEFAULT '',
    mood_json    TEXT    NOT NULL DEFAULT '[]',
    when_hint    TEXT    NOT NULL DEFAULT '',
    -- Metadata written by a person or the tagging model (untagged ones are queued for it).
    tagged       INTEGER NOT NULL DEFAULT 0,
    starred      INTEGER NOT NULL DEFAULT 0,
    position     INTEGER NOT NULL DEFAULT 0,
    use_count    INTEGER NOT NULL DEFAULT 0,
    last_used_at INTEGER,
    updated_at   INTEGER NOT NULL,
    PRIMARY KEY (pack_id, id)
);
CREATE INDEX stickers_by_use ON stickers (last_used_at DESC);

-- Trigram tokens match substrings in any language; shorter terms fall back to LIKE.
CREATE VIRTUAL TABLE stickers_fts USING fts5 (
    emoji, label, text, mood, when_hint, pack_name,
    tokenize = 'trigram'
);

CREATE TRIGGER stickers_fts_insert AFTER INSERT ON stickers BEGIN
    INSERT INTO stickers_fts (rowid, emoji, label, text, mood, when_hint, pack_name)
    VALUES (NEW.rowid, NEW.emoji, NEW.label, NEW.text, NEW.mood_json, NEW.when_hint,
            (SELECT name FROM sticker_packs WHERE id = NEW.pack_id));
END;
CREATE TRIGGER stickers_fts_delete AFTER DELETE ON stickers BEGIN
    DELETE FROM stickers_fts WHERE rowid = OLD.rowid;
END;
CREATE TRIGGER stickers_fts_update AFTER UPDATE ON stickers BEGIN
    DELETE FROM stickers_fts WHERE rowid = OLD.rowid;
    INSERT INTO stickers_fts (rowid, emoji, label, text, mood, when_hint, pack_name)
    VALUES (NEW.rowid, NEW.emoji, NEW.label, NEW.text, NEW.mood_json, NEW.when_hint,
            (SELECT name FROM sticker_packs WHERE id = NEW.pack_id));
END;

-- Which packs a preset lets the model use: NULL follows each pack's own switch, `[]` is off.
ALTER TABLE presets ADD COLUMN sticker_packs_json TEXT;

-- Singleton row: sticker import settings (the Telegram Bot API token for `getStickerSet`).
CREATE TABLE sticker_settings (
    id                 INTEGER PRIMARY KEY CHECK (id = 1),
    telegram_bot_token TEXT,
    updated_at         INTEGER NOT NULL DEFAULT 0
);
INSERT INTO sticker_settings (id) VALUES (1);

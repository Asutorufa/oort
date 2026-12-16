-- Scoped FTS5 indexing + Zstd compression for tool message payloads (#231).
--
-- `content_encoding`:
--   0 = uncompressed UTF-8 JSON stored in `content_json` (legacy & user/assistant default)
--   1 = Zstd-compressed UTF-8 JSON stored in `content_blob` (`content_json` holds '')
--
-- `storage_settings` stores FTS indexing scope and one-time maintenance markers so
-- startup backfill and VACUUM run idempotently once on existing databases.

ALTER TABLE messages ADD COLUMN content_encoding INTEGER NOT NULL DEFAULT 0;
ALTER TABLE messages ADD COLUMN content_blob BLOB;

CREATE TABLE storage_settings (
    id                  INTEGER PRIMARY KEY CHECK (id = 1),
    fts_include_tools   INTEGER NOT NULL DEFAULT 0,
    fts_rebuilt_v1      INTEGER NOT NULL DEFAULT 0,
    tools_compressed_v1 INTEGER NOT NULL DEFAULT 0,
    updated_at          INTEGER NOT NULL DEFAULT 0
);

INSERT OR IGNORE INTO storage_settings (id, fts_include_tools, fts_rebuilt_v1, tools_compressed_v1, updated_at)
VALUES (1, 0, 0, 0, 0);

-- Full-text search index over stored conversation messages.
-- Uses FTS5 trigram tokenizer so substring queries work across English, Chinese and Japanese.

CREATE VIRTUAL TABLE messages_fts USING fts5 (
    session_id UNINDEXED,
    seq UNINDEXED,
    text,
    tokenize = 'trigram'
);

-- Backfill existing messages so searches work immediately after upgrading.
INSERT INTO messages_fts (session_id, seq, text)
SELECT session_id, seq, content_json FROM messages;

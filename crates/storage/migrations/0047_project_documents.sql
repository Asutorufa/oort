-- Project-level persistent document store and FTS5 knowledge base (#109).

CREATE TABLE project_documents (
    id            TEXT PRIMARY KEY,
    project_id    TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    filename      TEXT NOT NULL,
    title         TEXT NOT NULL,
    mime_type     TEXT NOT NULL,
    -- `markdown` | `text` | `html` | `pdf` | `note`
    kind          TEXT NOT NULL,
    sha256        TEXT NOT NULL,
    size_bytes    INTEGER NOT NULL,
    -- `indexing` | `ready` | `error`
    status        TEXT NOT NULL DEFAULT 'indexing',
    error_message TEXT,
    chunk_count   INTEGER NOT NULL DEFAULT 0,
    char_count    INTEGER NOT NULL DEFAULT 0,
    created_at    TEXT NOT NULL,
    updated_at    TEXT NOT NULL,
    UNIQUE (project_id, sha256)
);

CREATE INDEX idx_project_documents_project ON project_documents(project_id, created_at);

CREATE TABLE project_doc_chunks (
    id             INTEGER PRIMARY KEY,
    document_id    TEXT NOT NULL REFERENCES project_documents(id) ON DELETE CASCADE,
    project_id     TEXT NOT NULL,
    chunk_index    INTEGER NOT NULL,
    -- Provenance shown to people and the model, e.g. `Page 12` or `## Auth Flow`.
    locator        TEXT NOT NULL,
    content        TEXT NOT NULL,
    char_offset    INTEGER NOT NULL,
    token_estimate INTEGER NOT NULL,
    UNIQUE (document_id, chunk_index)
);

CREATE INDEX idx_project_doc_chunks_project ON project_doc_chunks(project_id);

-- Trigram tokenizer: substring matching that works for English, Japanese, Korean and Chinese
-- alike (no word segmentation needed). Kept in sync with `project_doc_chunks` by triggers.
CREATE VIRTUAL TABLE project_doc_chunks_fts USING fts5 (
    content,
    locator,
    content = 'project_doc_chunks',
    content_rowid = 'id',
    tokenize = 'trigram'
);

CREATE TRIGGER project_doc_chunks_ai AFTER INSERT ON project_doc_chunks BEGIN
    INSERT INTO project_doc_chunks_fts (rowid, content, locator)
    VALUES (new.id, new.content, new.locator);
END;

CREATE TRIGGER project_doc_chunks_ad AFTER DELETE ON project_doc_chunks BEGIN
    INSERT INTO project_doc_chunks_fts (project_doc_chunks_fts, rowid, content, locator)
    VALUES ('delete', old.id, old.content, old.locator);
END;

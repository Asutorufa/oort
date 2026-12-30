-- Persistent Notes & Artifacts Library (#318): OneNote-style Notebook -> Section -> Page
-- hierarchy, hot/cold separation (metadata in library_items, content in library_versions),
-- FTS5 trigram search, and a lightweight session_canvas_index for Recent Canvases.

CREATE TABLE library_notebooks (
    id         TEXT PRIMARY KEY,
    name       TEXT NOT NULL,
    icon       TEXT NOT NULL DEFAULT '',
    color      TEXT NOT NULL DEFAULT '',
    project_id TEXT REFERENCES projects(id) ON DELETE SET NULL,
    is_inbox   INTEGER NOT NULL DEFAULT 0,
    sort_order INTEGER NOT NULL DEFAULT 0,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);
CREATE INDEX idx_library_notebooks_order ON library_notebooks (is_inbox DESC, sort_order ASC, created_at ASC);
CREATE INDEX idx_library_notebooks_project ON library_notebooks (project_id) WHERE project_id IS NOT NULL;

CREATE TABLE library_sections (
    id          TEXT PRIMARY KEY,
    notebook_id TEXT NOT NULL REFERENCES library_notebooks(id) ON DELETE CASCADE,
    name        TEXT NOT NULL,
    color       TEXT NOT NULL DEFAULT '',
    is_default  INTEGER NOT NULL DEFAULT 0,
    sort_order  INTEGER NOT NULL DEFAULT 0,
    created_at  INTEGER NOT NULL,
    updated_at  INTEGER NOT NULL
);
CREATE INDEX idx_library_sections_notebook ON library_sections (notebook_id, sort_order ASC, created_at ASC);

-- Hot metadata table: never stores full body content so list scans stay compact in page cache.
CREATE TABLE library_items (
    id                TEXT PRIMARY KEY,
    section_id        TEXT NOT NULL REFERENCES library_sections(id) ON DELETE CASCADE,
    parent_id         TEXT REFERENCES library_items(id) ON DELETE SET NULL,
    title             TEXT NOT NULL,
    kind              TEXT NOT NULL CHECK (kind IN ('markdown', 'html', 'svg', 'mermaid')),
    excerpt           TEXT NOT NULL DEFAULT '',
    current_version   INTEGER NOT NULL DEFAULT 1,
    pinned            INTEGER NOT NULL DEFAULT 0,
    tags_json         TEXT NOT NULL DEFAULT '[]',
    source_session_id TEXT,
    source_canvas_id  TEXT,
    source_bot_id     TEXT,
    updated_by        TEXT NOT NULL DEFAULT 'user' CHECK (updated_by IN ('user', 'agent')),
    state_json        TEXT,
    sort_order        INTEGER NOT NULL DEFAULT 0,
    created_at        INTEGER NOT NULL,
    updated_at        INTEGER NOT NULL
);
CREATE INDEX idx_library_items_section ON library_items (section_id, pinned DESC, updated_at DESC, id);
CREATE INDEX idx_library_items_all ON library_items (pinned DESC, updated_at DESC, id);
CREATE INDEX idx_library_items_parent ON library_items (parent_id) WHERE parent_id IS NOT NULL;
CREATE INDEX idx_library_items_source_canvas ON library_items (source_session_id, source_canvas_id)
    WHERE source_session_id IS NOT NULL AND source_canvas_id IS NOT NULL;
CREATE INDEX idx_library_items_bot ON library_items (source_bot_id) WHERE source_bot_id IS NOT NULL;

-- Cold versioned bodies: every content change appends a new version (manual edits within a short
-- window coalesce into the current user version).
CREATE TABLE library_versions (
    item_id     TEXT NOT NULL REFERENCES library_items(id) ON DELETE CASCADE,
    version     INTEGER NOT NULL,
    content     TEXT NOT NULL,
    summary     TEXT NOT NULL DEFAULT '',
    author_kind TEXT NOT NULL DEFAULT 'user' CHECK (author_kind IN ('user', 'agent')),
    session_id  TEXT,
    created_at  INTEGER NOT NULL,
    PRIMARY KEY (item_id, version)
);

-- Trigram FTS5 for CJK-friendly substring search across title, tags, and latest body content.
CREATE VIRTUAL TABLE library_items_fts USING fts5 (
    item_id UNINDEXED,
    title,
    tags,
    content,
    tokenize = 'trigram'
);

-- Lightweight index updated on render_canvas commit so "Recent Canvases" never scans messages.
CREATE TABLE session_canvas_index (
    session_id     TEXT NOT NULL,
    canvas_id      TEXT NOT NULL,
    title          TEXT NOT NULL,
    kind           TEXT NOT NULL CHECK (kind IN ('markdown', 'html', 'svg', 'mermaid')),
    latest_version INTEGER NOT NULL DEFAULT 1,
    bot_id         TEXT,
    updated_at     INTEGER NOT NULL,
    PRIMARY KEY (session_id, canvas_id)
);
CREATE INDEX idx_session_canvas_updated ON session_canvas_index (updated_at DESC);

-- Default Inbox notebook and section so one-click saving works with zero setup.
INSERT OR IGNORE INTO library_notebooks (id, name, icon, color, is_inbox, sort_order, created_at, updated_at)
VALUES ('inbox', 'Inbox', 'inbox', '#6366f1', 1, 0, strftime('%s', 'now'), strftime('%s', 'now'));

INSERT OR IGNORE INTO library_sections (id, notebook_id, name, color, is_default, sort_order, created_at, updated_at)
VALUES ('inbox-general', 'inbox', 'General', '#6366f1', 1, 0, strftime('%s', 'now'), strftime('%s', 'now'));

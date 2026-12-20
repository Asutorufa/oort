-- Google results for web_search: Serper.dev (`serper`) and the Custom Search JSON API (`google`,
-- which also needs a Search Engine ID, `cx`). SQLite cannot widen a CHECK in place, so the
-- one-row table is rebuilt with its row kept.
CREATE TABLE web_search_settings_new (
    id               INTEGER PRIMARY KEY CHECK (id = 1),
    provider         TEXT NOT NULL DEFAULT 'auto'
                     CHECK (provider IN ('auto', 'duckduckgo', 'tavily', 'brave', 'searxng',
                                         'serper', 'google', 'disabled')),
    -- A literal key or `env:NAME`.
    api_key          TEXT,
    base_url         TEXT,
    search_engine_id TEXT,
    updated_at       TEXT NOT NULL DEFAULT ''
);

INSERT INTO web_search_settings_new (id, provider, api_key, base_url, updated_at)
SELECT id, provider, api_key, base_url, updated_at FROM web_search_settings;

DROP TABLE web_search_settings;
ALTER TABLE web_search_settings_new RENAME TO web_search_settings;

INSERT OR IGNORE INTO web_search_settings (id) VALUES (1);

-- The built-in web_search tool's backend (#262). One row; `auto` picks SearXNG when its URL
-- is set, else a Tavily or Brave key from the environment, else DuckDuckGo.
CREATE TABLE web_search_settings (
    id         INTEGER PRIMARY KEY CHECK (id = 1),
    provider   TEXT NOT NULL DEFAULT 'auto'
               CHECK (provider IN ('auto', 'duckduckgo', 'tavily', 'brave', 'searxng', 'disabled')),
    -- A literal key or `env:NAME`.
    api_key    TEXT,
    base_url   TEXT,
    updated_at TEXT NOT NULL DEFAULT ''
);

INSERT INTO web_search_settings (id) VALUES (1);

-- Singleton row for Desktop & system tray settings (Settings -> Desktop & tray, #115).
CREATE TABLE desktop_settings (
    id            INTEGER PRIMARY KEY CHECK (id = 1),
    settings_json TEXT    NOT NULL DEFAULT '{}',
    updated_at    TEXT    NOT NULL DEFAULT (datetime('now'))
);

INSERT INTO desktop_settings (id) VALUES (1);

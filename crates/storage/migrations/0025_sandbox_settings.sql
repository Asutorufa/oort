-- Singleton OS command sandbox settings (#103), stored as the serialized `SandboxSettings`.
CREATE TABLE sandbox_settings (
    id            INTEGER PRIMARY KEY CHECK (id = 1),
    settings_json TEXT NOT NULL DEFAULT '{}',
    updated_at    TEXT NOT NULL DEFAULT ''
);

INSERT INTO sandbox_settings (id) VALUES (1);

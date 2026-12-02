-- Singleton user preferences for speech-to-text (voice input) and text-to-speech (voice output).
CREATE TABLE audio_settings (
    id         INTEGER PRIMARY KEY CHECK (id = 1),
    voice_json TEXT NOT NULL DEFAULT '{}',
    tts_json   TEXT NOT NULL DEFAULT '{}',
    updated_at TEXT NOT NULL DEFAULT ''
);

INSERT INTO audio_settings (id) VALUES (1);

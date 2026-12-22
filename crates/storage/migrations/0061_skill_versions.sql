-- Version history of database skills (#265): every change of a skill's content keeps the text it
-- replaces, whoever makes it (the Skills page, `save_skill` or a configuration import).
ALTER TABLE skills ADD COLUMN version INTEGER NOT NULL DEFAULT 1;
ALTER TABLE skills ADD COLUMN author TEXT NOT NULL DEFAULT 'user'
    CHECK (author IN ('user', 'agent'));
-- The session whose agent wrote this version. Not a foreign key: the history outlives the chat.
ALTER TABLE skills ADD COLUMN session_id TEXT;

CREATE TABLE skill_versions (
    skill_id           TEXT NOT NULL REFERENCES skills (id) ON DELETE CASCADE,
    version            INTEGER NOT NULL,
    name               TEXT NOT NULL,
    description        TEXT NOT NULL,
    body               TEXT NOT NULL,
    allowed_tools_json TEXT NOT NULL,
    tags_json          TEXT NOT NULL,
    user_invocable     INTEGER NOT NULL,
    argument_hint      TEXT,
    execution_mode     TEXT NOT NULL,
    subagent_profile   TEXT,
    author             TEXT NOT NULL,
    session_id         TEXT,
    created_at         INTEGER NOT NULL,
    updated_at         INTEGER NOT NULL,
    PRIMARY KEY (skill_id, version)
);

-- A save that changes nothing makes no version.
CREATE TRIGGER skills_keep_version
AFTER UPDATE OF name, description, body, allowed_tools_json, tags_json, user_invocable,
    argument_hint, execution_mode, subagent_profile ON skills
WHEN (OLD.name, OLD.description, OLD.body, OLD.allowed_tools_json, OLD.tags_json,
      OLD.user_invocable, OLD.argument_hint, OLD.execution_mode, OLD.subagent_profile)
    IS NOT
     (NEW.name, NEW.description, NEW.body, NEW.allowed_tools_json, NEW.tags_json,
      NEW.user_invocable, NEW.argument_hint, NEW.execution_mode, NEW.subagent_profile)
BEGIN
    INSERT INTO skill_versions (skill_id, version, name, description, body, allowed_tools_json,
        tags_json, user_invocable, argument_hint, execution_mode, subagent_profile, author,
        session_id, created_at, updated_at)
    VALUES (OLD.id, OLD.version, OLD.name, OLD.description, OLD.body, OLD.allowed_tools_json,
        OLD.tags_json, OLD.user_invocable, OLD.argument_hint, OLD.execution_mode,
        OLD.subagent_profile, OLD.author, OLD.session_id, OLD.created_at, OLD.updated_at);
    UPDATE skills SET version = OLD.version + 1 WHERE id = OLD.id;
END;

CREATE TABLE skill_settings (
    id              INTEGER PRIMARY KEY CHECK (id = 1),
    suggest_updates INTEGER NOT NULL DEFAULT 1
);
INSERT INTO skill_settings (id) VALUES (1);

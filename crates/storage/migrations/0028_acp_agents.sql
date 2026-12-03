-- External ACP coding agents (#118): Codex, Claude Code, Antigravity, … driven over the Agent
-- Client Protocol.
--
-- Authentication stays with each agent's own CLI. Environment values and headers may reference
-- the server's environment (`${NAME}` or `env:NAME`) so that secrets need not be stored here.

CREATE TABLE acp_agents (
    id             TEXT PRIMARY KEY,
    name           TEXT NOT NULL UNIQUE,
    enabled        INTEGER NOT NULL DEFAULT 1,
    transport_type TEXT NOT NULL CHECK (transport_type IN ('stdio', 'ssh', 'http', 'ws')),
    -- command / args / env / inherit_env / env_remove / cwd_override, ssh_host_id, url / headers / …
    transport_json TEXT NOT NULL DEFAULT '{}',
    -- default_mode / default_model / permission_policy / forward_mcp / timeouts / …
    options_json   TEXT NOT NULL DEFAULT '{}',
    -- Capabilities reported by the last successful `initialize` (`Test`).
    probe_json     TEXT,
    created_at     TEXT NOT NULL,
    updated_at     TEXT NOT NULL
);

-- Which runtime drives a session: Oort's own loop (`native`) or an ACP agent (`acp`).
ALTER TABLE sessions ADD COLUMN backend TEXT NOT NULL DEFAULT 'native' CHECK (backend IN ('native', 'acp'));
ALTER TABLE sessions ADD COLUMN acp_agent_id TEXT REFERENCES acp_agents(id) ON DELETE SET NULL;
-- The agent's own session id (for `session/load` after a restart or idle eviction).
ALTER TABLE sessions ADD COLUMN acp_session_id TEXT;
ALTER TABLE sessions ADD COLUMN acp_mode TEXT;
-- The session config options the user chose (`{"model": "gpt-5", "fast": true}`), applied again
-- after a reconnect.
ALTER TABLE sessions ADD COLUMN acp_config TEXT;

-- Remote SSH workspaces (#100): saved SSH hosts and standalone sessions bound to one.
--
-- Credentials are never stored: keys come from ssh-agent, FIDO2 tokens or an `IdentityFile`
-- path, all resolved by the system OpenSSH client.

CREATE TABLE ssh_hosts (
    id              TEXT PRIMARY KEY,
    name            TEXT NOT NULL UNIQUE,
    host            TEXT NOT NULL,
    port            INTEGER,
    username        TEXT,
    identity_file   TEXT,
    proxy_jump      TEXT,
    default_path    TEXT,
    strict_host_key TEXT NOT NULL DEFAULT 'yes' CHECK (strict_host_key IN ('yes', 'accept-new')),
    created_at      TEXT NOT NULL,
    updated_at      TEXT NOT NULL
);

-- A standalone (non-Project) session whose `workspace_root` lives on this host.
ALTER TABLE sessions ADD COLUMN workspace_ssh_host_id TEXT REFERENCES ssh_hosts(id) ON DELETE SET NULL;

-- Project roots may not outlive the host they point at.
CREATE TRIGGER ssh_hosts_in_use BEFORE DELETE ON ssh_hosts
WHEN EXISTS (SELECT 1 FROM project_roots WHERE ssh_host_id = OLD.id)
BEGIN
    SELECT RAISE(ABORT, 'oort: SSH host is used by a project root');
END;

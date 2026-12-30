-- Reverse-connected remote nodes (#322): machines where `oort-node` runs and dials in, and the
-- sessions and project roots that live on one.

CREATE TABLE remote_nodes (
    id                  TEXT PRIMARY KEY,
    name                TEXT NOT NULL UNIQUE,
    -- SHA-256 of the node's token; NULL once revoked, until the machine is paired again.
    token_hash          TEXT,
    -- What the node said about itself when it last connected.
    os                  TEXT NOT NULL DEFAULT '',
    arch                TEXT NOT NULL DEFAULT '',
    version             TEXT NOT NULL DEFAULT '',
    capabilities_json   TEXT NOT NULL DEFAULT '[]',
    declared_roots_json TEXT NOT NULL DEFAULT '[]',
    default_path        TEXT,
    read_only           INTEGER NOT NULL DEFAULT 0,
    last_seen_at        TEXT,
    created_at          TEXT NOT NULL,
    updated_at          TEXT NOT NULL
);

-- One-time tokens of "Connect new machine". A row is deleted when it is used.
CREATE TABLE node_enrollments (
    token_hash TEXT PRIMARY KEY,
    -- Name for the new node; NULL takes the one it suggests.
    name       TEXT,
    -- Pairs this existing node again instead of adding one.
    node_id    TEXT REFERENCES remote_nodes(id) ON DELETE CASCADE,
    created_at TEXT NOT NULL,
    expires_at TEXT NOT NULL
);

-- A standalone session whose `workspace_root` lives on this node.
ALTER TABLE sessions ADD COLUMN remote_node_id TEXT REFERENCES remote_nodes(id) ON DELETE SET NULL
    CHECK (remote_node_id IS NULL OR workspace_ssh_host_id IS NULL);

ALTER TABLE project_roots ADD COLUMN remote_node_id TEXT REFERENCES remote_nodes(id)
    CHECK (remote_node_id IS NULL OR ssh_host_id IS NULL);

-- Project roots may not outlive the node they point at.
CREATE TRIGGER remote_nodes_in_use BEFORE DELETE ON remote_nodes
WHEN EXISTS (SELECT 1 FROM project_roots WHERE remote_node_id = OLD.id)
BEGIN
    SELECT RAISE(ABORT, 'oort: remote node is used by a project root');
END;

-- Without its node a session's path would mean a directory of the server, so it goes with the
-- node: the one change of `workspace_root` that is allowed.
DROP TRIGGER sessions_lineage_immutable;
CREATE TRIGGER sessions_lineage_immutable
BEFORE UPDATE OF parent_session_id, parent_tool_call_id, depth, workspace_root, enabled_builtin_groups_json ON sessions
WHEN NEW.parent_session_id IS NOT OLD.parent_session_id
  OR NEW.parent_tool_call_id IS NOT OLD.parent_tool_call_id
  OR NEW.depth IS NOT OLD.depth
  OR (NEW.workspace_root IS NOT OLD.workspace_root
      AND NOT (NEW.workspace_root IS NULL
               AND OLD.remote_node_id IS NOT NULL AND NEW.remote_node_id IS NULL))
  OR (NEW.enabled_builtin_groups_json IS NOT OLD.enabled_builtin_groups_json
      AND NEW.prefix_version IS OLD.prefix_version)
BEGIN
    SELECT RAISE(ABORT, 'oort: session lineage and tool environment are immutable');
END;

CREATE TRIGGER remote_nodes_forget_sessions BEFORE DELETE ON remote_nodes
BEGIN
    UPDATE sessions SET workspace_root = NULL, remote_node_id = NULL WHERE remote_node_id = OLD.id;
END;

-- External agents can run on a node: `transport_type` gets one more value. A CHECK cannot be
-- changed in place, and rebuilding the table would touch every session that refers to it.
ALTER TABLE acp_agents ADD COLUMN transport_kind TEXT NOT NULL DEFAULT 'stdio'
    CHECK (transport_kind IN ('stdio', 'ssh', 'http', 'ws', 'node'));
UPDATE acp_agents SET transport_kind = transport_type;
ALTER TABLE acp_agents DROP COLUMN transport_type;
ALTER TABLE acp_agents RENAME COLUMN transport_kind TO transport_type;

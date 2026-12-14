-- Skills offered by MCP servers (the `io.modelcontextprotocol/skills` extension) that the user
-- approved. An approval is bound to the skill's files (`fingerprint`: their URIs, digests and
-- sizes): when the server serves different files the skill needs approving again.
CREATE TABLE mcp_skill_approvals (
    server_id   TEXT NOT NULL REFERENCES mcp_servers (id) ON DELETE CASCADE,
    uri         TEXT NOT NULL,
    fingerprint TEXT NOT NULL,
    approved_at INTEGER NOT NULL,
    PRIMARY KEY (server_id, uri)
);

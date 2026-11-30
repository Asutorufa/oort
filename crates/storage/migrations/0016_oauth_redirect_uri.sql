-- The redirect URI a client was registered with: it now follows the address and scheme the
-- browser uses, and a dynamically registered client is only reused for the same one.
-- Empty for rows written before this column, which used the server's configured URL.
ALTER TABLE mcp_oauth_tokens ADD COLUMN redirect_uri TEXT NOT NULL DEFAULT '';

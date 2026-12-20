-- Named Bots / Personas (#256): a preset can be shown as a named assistant with an avatar,
-- a role line, a memory scope and a hard cap on the tools its sessions may use.
-- Every column is nullable or defaulted, so existing presets keep working unchanged.
ALTER TABLE presets ADD COLUMN is_bot INTEGER NOT NULL DEFAULT 0;
ALTER TABLE presets ADD COLUMN display_name TEXT;
ALTER TABLE presets ADD COLUMN avatar_kind TEXT CHECK (avatar_kind IN ('emoji', 'icon', 'image'));
ALTER TABLE presets ADD COLUMN avatar_ref TEXT;
ALTER TABLE presets ADD COLUMN bio TEXT NOT NULL DEFAULT '';
ALTER TABLE presets ADD COLUMN memory_scope TEXT NOT NULL DEFAULT 'global'
    CHECK (memory_scope IN ('global', 'bot_only', 'custom'));
-- JSON arrays; NULL means "no cap".
ALTER TABLE presets ADD COLUMN allowed_mcp_servers_json TEXT;
ALTER TABLE presets ADD COLUMN allowed_tools_json TEXT;
ALTER TABLE presets ADD COLUMN sort_order INTEGER NOT NULL DEFAULT 0;
-- A change proposed by `save_bot` through the internal MCP bridge (#256): staged as JSON until
-- the person reviews it in the Bot editor; the live columns above stay as they were.
ALTER TABLE presets ADD COLUMN pending_review_json TEXT;

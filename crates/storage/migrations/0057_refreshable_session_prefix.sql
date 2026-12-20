-- "Refresh tools & prompt": a session's frozen prefix (system prompt, tool catalog, config and
-- builtin tool groups) may be rebuilt on request. Only a refresh may change it, and a refresh
-- always bumps `prefix_version` by one in the same UPDATE, so raw or accidental writes still
-- abort. `messages` and `compactions` stay append-only: their triggers are untouched.

ALTER TABLE sessions ADD COLUMN prefix_version INTEGER NOT NULL DEFAULT 0;

DROP TRIGGER sessions_prefix_immutable;
DROP TRIGGER sessions_config_immutable;
DROP TRIGGER sessions_lineage_immutable;

CREATE TRIGGER sessions_prefix_immutable
BEFORE UPDATE OF system_prompt, frozen_tools, config_json, prefix_version ON sessions
WHEN (NEW.prefix_version IS OLD.prefix_version
      AND (NEW.system_prompt IS NOT OLD.system_prompt
           OR NEW.frozen_tools IS NOT OLD.frozen_tools
           OR NEW.config_json IS NOT OLD.config_json))
  OR (NEW.prefix_version IS NOT OLD.prefix_version
      AND NEW.prefix_version IS NOT OLD.prefix_version + 1)
BEGIN
    SELECT RAISE(ABORT, 'oort: system_prompt, frozen_tools and config_json are immutable outside a prefix refresh');
END;

-- The tree position and workspace root are never rewritten; the builtin tool groups change
-- only with a prefix refresh.
CREATE TRIGGER sessions_lineage_immutable
BEFORE UPDATE OF parent_session_id, parent_tool_call_id, depth, workspace_root, enabled_builtin_groups_json ON sessions
WHEN NEW.parent_session_id IS NOT OLD.parent_session_id
  OR NEW.parent_tool_call_id IS NOT OLD.parent_tool_call_id
  OR NEW.depth IS NOT OLD.depth
  OR NEW.workspace_root IS NOT OLD.workspace_root
  OR (NEW.enabled_builtin_groups_json IS NOT OLD.enabled_builtin_groups_json
      AND NEW.prefix_version IS OLD.prefix_version)
BEGIN
    SELECT RAISE(ABORT, 'oort: session lineage and tool environment are immutable');
END;

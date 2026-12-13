-- An external agent (ACP or Codex app-server, an `acp_agents` id) that runs the schedule's
-- sessions instead of a preset, provider and model. NULL: Oort's own agent.
ALTER TABLE schedules ADD COLUMN driver TEXT;

import assert from "node:assert/strict";
import { test } from "node:test";
import type { AcpProbe, AcpSessionView } from "../api/acp.ts";
import { capabilityBadges } from "../api/acp.ts";
import { canShowGoalUi, computePlanDeltaIds, goalSupportsAction, protocolBadgeLabel } from "./sessionGoal.ts";

function baseView(overrides: Partial<AcpSessionView> = {}): AcpSessionView {
  return {
    agent_id: "agent-1",
    agent_name: "Test Agent",
    transport: "stdio",
    protocol: "acp",
    acp_session_id: "sess-1",
    mode: null,
    modes: [],
    commands: [],
    capabilities: null,
    connected: true,
    ...overrides,
  };
}

test("canShowGoalUi is strictly capability-driven (never hardcoded to protocol)", () => {
  assert.equal(canShowGoalUi(null), false);
  assert.equal(canShowGoalUi(baseView({ protocol: "codex_app_server" })), false);
  assert.equal(
    canShowGoalUi(
      baseView({
        protocol: "acp",
        goal_capability: { version: 1, actions: ["set", "clear"] },
      }),
    ),
    true,
  );
  assert.equal(
    canShowGoalUi(
      baseView({
        protocol: "acp",
        goal: { objective: "Ship #176", status: "active" },
      }),
    ),
    true,
  );
});

test("goalSupportsAction checks goal_capability.actions", () => {
  const view = baseView({
    goal_capability: { version: 1, actions: ["set", "pause"] },
  });
  assert.equal(goalSupportsAction(view, "set"), true);
  assert.equal(goalSupportsAction(view, "pause"), true);
  assert.equal(goalSupportsAction(view, "resume"), false);
  assert.equal(goalSupportsAction(view, "clear"), false);
});

test("protocolBadgeLabel formats acp vs codex-app-server", () => {
  assert.equal(protocolBadgeLabel(undefined), "acp");
  assert.equal(protocolBadgeLabel("acp"), "acp");
  assert.equal(protocolBadgeLabel("codex_app_server"), "codex-app-server");
});

test("capabilityBadges formats codex app-server capabilities", () => {
  const probe: AcpProbe = {
    ok: true,
    protocol_version: 1,
    latency_ms: 42,
    transport: "stdio",
    tested_at: "2026-12-09T00:00:00Z",
    modes: [],
    auth_methods: [],
    capabilities: {
      protocol: "codex_app_server",
      goal: true,
      fork: true,
      mcp_http: true,
      load_session: true,
    },
  };
  const badges = capabilityBadges(probe);
  assert.ok(badges.includes("goal (set · pause · resume · clear)"));
  assert.ok(badges.includes("thread/fork"));
  assert.ok(badges.includes("planDelta"));
  assert.ok(badges.includes("subagents"));
  assert.ok(badges.includes("mcpServers"));
});

test("computePlanDeltaIds detects newly appended and updated steps", () => {
  const prev = [
    { id: "1", title: "Inspect repo", status: "done" as const },
    { id: "2", title: "Implement UI", status: "pending" as const },
  ];
  const next = [
    { id: "1", title: "Inspect repo", status: "done" as const },
    { id: "2", title: "Implement UI", status: "in_progress" as const },
    { id: "3", title: "Run tests", status: "pending" as const },
  ];
  const delta = computePlanDeltaIds(prev, next);
  assert.deepEqual([...delta].sort(), ["2", "3"]);
});

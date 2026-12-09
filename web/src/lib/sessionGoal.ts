import type { AcpProbe, AcpSessionView, ExternalAgentProtocol, GoalActionKind } from "../api/acp";
import type { PlanStep } from "../api/types";

/**
 * Capability-driven visibility gate for Session Goal UI (#176).
 * Never hardcode `protocol === "codex_app_server"` — any backend advertising
 * `goal_capability` or carrying a `goal` snapshot gets the same UI.
 */
export function canShowGoalUi(acp: AcpSessionView | null | undefined): boolean {
  return Boolean(acp && (acp.goal_capability || acp.goal));
}

/** Whether the session's external agent supports a given goal lifecycle action. */
export function goalSupportsAction(
  acp: AcpSessionView | null | undefined,
  action: GoalActionKind,
): boolean {
  return Boolean(acp?.goal_capability?.actions.includes(action));
}

/** Subtle protocol pill label displayed in Settings → ACP agents. */
export function protocolBadgeLabel(protocol: ExternalAgentProtocol | null | undefined): string {
  return protocol === "codex_app_server" ? "codex-app-server" : "acp";
}

/** Capability badges from the last `Test` probe. */
export function capabilityBadges(p: AcpProbe | null | undefined): string[] {
  if (!p?.ok) return [];
  const caps = p.capabilities;
  const isCodexAppServer = caps.protocol === "codex_app_server";
  const out: string[] = [];

  if (caps.goal) {
    const actions =
      typeof caps.goal === "object" && Array.isArray(caps.goal.actions) && caps.goal.actions.length > 0
        ? caps.goal.actions
        : (["set", "pause", "resume", "clear"] as const);
    out.push(`goal (${actions.join(" · ")})`);
  }
  if (caps.fork) out.push(isCodexAppServer ? "thread/fork" : "session/fork");
  if (caps.plan_delta || isCodexAppServer) out.push("planDelta");
  if (caps.subagents || isCodexAppServer) out.push("subagents");
  if (caps.mcp_http || caps.mcp_sse) out.push("mcpServers");
  if (caps.load_session) out.push("loadSession");
  if (p.modes.length) out.push(`modes (${p.modes.length})`);
  if (caps.image) out.push("image");
  if (caps.audio) out.push("audio");
  if (caps.embedded_context) out.push("embeddedContext");
  if (caps.list) out.push("session/list");
  return out;
}

/**
 * Returns the IDs of plan steps that were newly appended or changed (title/status)
 * relative to the previous plan snapshot, for `turn_plan_delta` highlighting.
 */
export function computePlanDeltaIds(
  prev: readonly PlanStep[] | null | undefined,
  next: readonly PlanStep[] | null | undefined,
): Set<string> {
  const changed = new Set<string>();
  if (!next || next.length === 0) return changed;
  const prevById = new Map((prev ?? []).map((step) => [step.id, step]));
  for (const step of next) {
    const old = prevById.get(step.id);
    if (!old || old.title !== step.title || old.status !== step.status) {
      changed.add(step.id);
    }
  }
  return changed;
}

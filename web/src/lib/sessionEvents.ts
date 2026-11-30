import type { SessionStatus } from "../api/types";

export type SessionEventKind = "needs_approval" | "completed" | "failed";

export interface SessionSnapshot {
  status: SessionStatus;
  failed: boolean;
}

export interface SessionEvent<S> {
  kind: SessionEventKind;
  session: S;
}

function kindOf(prev: SessionSnapshot, next: SessionSnapshot): SessionEventKind | null {
  if (next.failed) return prev.failed ? null : "failed";
  // From idle too: a turn can start and stop for approval between two polls.
  if (next.status === "needs_approval") return prev.status === "needs_approval" ? null : "needs_approval";
  return prev.status === "running" && next.status === "idle" ? "completed" : null;
}

/**
 * What changed between two polls of the session list. `prev` is `null` for the first load, which
 * reports nothing; so does a session seen for the first time.
 */
export function diffSessions<S extends { id: string; status: SessionStatus; failed?: boolean }>(
  prev: Map<string, SessionSnapshot> | null,
  items: S[],
): { next: Map<string, SessionSnapshot>; events: SessionEvent<S>[] } {
  const next = new Map<string, SessionSnapshot>();
  const events: SessionEvent<S>[] = [];
  for (const session of items) {
    const snapshot = { status: session.status, failed: !!session.failed };
    next.set(session.id, snapshot);
    const before = prev?.get(session.id);
    const kind = before && kindOf(before, snapshot);
    if (kind) events.push({ kind, session });
  }
  return { next, events };
}

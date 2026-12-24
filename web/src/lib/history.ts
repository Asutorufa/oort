/** Merging the windowed history: a latest window from snapshots, older pages in front of it. */
import type { MessagePage, RawMessage, SessionDetail, SessionNotice, ToolResult } from "../api/types";

/** Messages asked for on opening a session, and per older page. */
export const PAGE_SIZE = 50;

/** Adds the notices `list` does not have yet; they are never changed or removed. */
export function mergeNotices(list: SessionNotice[], more: readonly SessionNotice[]): SessionNotice[] {
  const known = new Set(list.map((n) => n.id));
  const added = more.filter((n) => !known.has(n.id));
  if (added.length === 0) return list;
  return [...list, ...added].sort((a, b) => a.after_seq - b.after_seq || a.created_at - b.created_at);
}

/** A new snapshot, keeping the older messages already loaded. */
export function mergeSnapshot(prev: SessionDetail | null, latest: SessionDetail): SessionDetail {
  if (!prev || prev.id !== latest.id) return latest;
  // The snapshot may have been taken just before a notice that has arrived since.
  const next = { ...latest, notices: mergeNotices(latest.notices, prev.notices) };
  const from = next.history.oldest_seq;
  const older = prev.raw.filter((m) => m.seq < from);
  // A gap cannot be shown; the older part is loaded again by scrolling.
  if (older.length === 0 || older[older.length - 1].seq + 1 !== from) return next;
  const oldest = older[0].seq;
  // The calls of the older messages stay with them; the totals are the newest ones.
  const olderCalls = prev.usage.per_turn.filter((c) => c.seq < from);
  return {
    ...next,
    raw: [...older, ...next.raw],
    history: { ...next.history, oldest_seq: oldest, has_more: oldest > 0 },
    usage: { ...next.usage, per_turn: [...olderCalls, ...next.usage.per_turn] },
  };
}

/** Puts an older page in front; a page that no longer fits (loaded twice) changes nothing. */
export function prependPage(detail: SessionDetail, page: MessagePage): SessionDetail {
  const last = page.messages[page.messages.length - 1];
  if (!last || last.seq + 1 !== detail.history.oldest_seq) return detail;
  return {
    ...detail,
    raw: [...page.messages, ...detail.raw],
    history: { ...detail.history, oldest_seq: page.oldest_seq, has_more: page.has_more },
    usage: { ...detail.usage, per_turn: [...page.per_turn, ...detail.usage.per_turn] },
  };
}

/** Drops live `tool_finished` results once the committed snapshot includes them. */
export function pruneFinishedTools(
  finished: Record<string, ToolResult>,
  raw: readonly RawMessage[],
): Record<string, ToolResult> {
  const keys = Object.keys(finished);
  if (keys.length === 0) return finished;
  const committed = new Set<string>();
  for (const msg of raw) {
    for (const part of msg.content) {
      if (part.kind === "tool_result") committed.add(part.tool_call_id);
    }
  }
  if (!keys.some((k) => committed.has(k))) return finished;
  const next: Record<string, ToolResult> = {};
  for (const k of keys) {
    if (!committed.has(k)) next[k] = finished[k];
  }
  return next;
}

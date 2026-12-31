/** Live view of a compaction summary while it is written (a preview: never part of the history). */
import type { LiveCompactionWire } from "../api/types";

/** Characters kept of the reasoning, and of the text; the server keeps as much for a late client. */
export const MAX_COMPACTION_TEXT = 64 * 1024;

export type CompactionPhase = "waiting" | "thinking" | "writing";
/** `ended`: it was over when the connection came back, and nothing says how. */
export type CompactionOutcome = "done" | "stopped" | "ended";

export interface LiveCompaction {
  startedAt: number;
  /** `null` before the first output (an external agent never sends any). */
  lastDeltaAt: number | null;
  phase: CompactionPhase;
  /** The end of the reasoning and of the draft, at most `MAX_COMPACTION_TEXT` each. */
  thinking: string;
  text: string;
  /** Characters received, also those no longer kept. */
  totalChars: number;
  /** The reasoning part of `totalChars`. */
  thinkingChars: number;
  truncated: boolean;
  endedAt: number | null;
  /** `null` while running. It stays after the end, for a dialog that is still open. */
  outcome: CompactionOutcome | null;
}

export const startCompaction = (now: number): LiveCompaction => ({
  startedAt: now,
  lastDeltaAt: null,
  phase: "waiting",
  thinking: "",
  text: "",
  totalChars: 0,
  thinkingChars: 0,
  truncated: false,
  endedAt: null,
  outcome: null,
});

/** The last `MAX_COMPACTION_TEXT` characters, without half a surrogate pair at the cut. */
function tail(s: string): string {
  if (s.length <= MAX_COMPACTION_TEXT) return s;
  const cut = s.slice(-MAX_COMPACTION_TEXT);
  const first = cut.charCodeAt(0);
  return first >= 0xdc00 && first <= 0xdfff ? cut.slice(1) : cut;
}

/** Code points, as the server counts. */
function countChars(s: string): number {
  let n = 0;
  for (const _ of s) n++;
  return n;
}

export function pushCompactionDelta(c: LiveCompaction | null, kind: "thinking" | "text", delta: string, now: number): LiveCompaction | null {
  // A batch flushed after the end belongs to nothing.
  if (!c || c.outcome) return c;
  const all = (kind === "thinking" ? c.thinking : c.text) + delta;
  const kept = tail(all);
  const chars = countChars(delta);
  return {
    ...c,
    lastDeltaAt: now,
    phase: kind === "thinking" ? "thinking" : "writing",
    [kind]: kept,
    totalChars: c.totalChars + chars,
    thinkingChars: c.thinkingChars + (kind === "thinking" ? chars : 0),
    truncated: c.truncated || kept.length < all.length,
  };
}

export function endCompaction(c: LiveCompaction | null, outcome: CompactionOutcome, now: number): LiveCompaction | null {
  return !c || c.outcome ? c : { ...c, outcome, endedAt: now };
}

/** What a fresh connection says, over what was held before it. */
export function adoptCompaction(held: LiveCompaction | null, wire: LiveCompactionWire | undefined, now: number): LiveCompaction | null {
  if (!wire) return endCompaction(held, "ended", now);
  return {
    ...startCompaction(now - wire.elapsed_ms),
    lastDeltaAt: wire.last_delta_age_ms == null ? null : now - wire.last_delta_age_ms,
    phase: wire.text ? "writing" : wire.thinking ? "thinking" : "waiting",
    thinking: wire.thinking,
    text: wire.text,
    totalChars: wire.total_chars,
    thinkingChars: wire.thinking_chars,
    truncated: wire.truncated,
  };
}

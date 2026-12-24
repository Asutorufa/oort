/** Where the notices of a session (`SessionDetail.notices`) appear between its messages. */
import type { SessionNotice } from "../../api/types";

/** One row of the thread: a user message or an assistant turn, with the seqs of its messages. */
export interface PlacedRow {
  kind: "user" | "assistant";
  /** Empty for the turn whose first message is still to come. */
  seqs: number[];
}

export interface Placement {
  /** Shown inside an assistant turn, by the index of its row. */
  inside: Map<number, SessionNotice[]>;
  /** Shown on their own after a row; -1: before the first one. */
  after: Map<number, SessionNotice[]>;
}

/**
 * A notice goes after message `after_seq`: inside the assistant turn that has this message or
 * starts right after it, else on its own. One of messages before `oldest`, which are not loaded
 * yet, is left out until they are.
 */
export function placeNotices(rows: readonly PlacedRow[], notices: readonly SessionNotice[], oldest: number): Placement {
  const out: Placement = { inside: new Map(), after: new Map() };
  const add = (to: Map<number, SessionNotice[]>, row: number, n: SessionNotice) => {
    const list = to.get(row);
    if (list) list.push(n);
    else to.set(row, [n]);
  };
  for (const n of notices) {
    if (oldest > 0 && n.after_seq < oldest) continue;
    let at = -1;
    rows.forEach((r, i) => {
      if (r.seqs.length > 0 && r.seqs[0] <= n.after_seq) at = i;
    });
    const row = rows[at];
    const next = rows[at + 1];
    const past = !row || n.after_seq > row.seqs[row.seqs.length - 1];
    if (row?.kind === "assistant" && (!past || !next)) add(out.inside, at, n);
    else if (next?.kind === "assistant") add(out.inside, at + 1, n);
    else add(out.after, at, n);
  }
  return out;
}

/** Longer ones are folded: an MCP server that did not start may bring its whole error output. */
export const isLongNotice = (text: string) => text.length > 200 || text.trimEnd().split("\n").length > 2;

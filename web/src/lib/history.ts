/** Merging the windowed history: a latest window from snapshots, older pages in front of it. */
import type { MessagePage, SessionDetail } from "../api/types";

/** Messages asked for on opening a session, and per older page. */
export const PAGE_SIZE = 50;

/** A new snapshot, keeping the older messages already loaded. */
export function mergeSnapshot(prev: SessionDetail | null, next: SessionDetail): SessionDetail {
  if (!prev || prev.id !== next.id) return next;
  const from = next.history.oldest_seq;
  const older = prev.raw.filter((m) => m.seq < from);
  // A gap cannot be shown; the older part is loaded again by scrolling.
  if (older.length === 0 || older[older.length - 1].seq + 1 !== from) return next;
  const oldest = older[0].seq;
  return { ...next, raw: [...older, ...next.raw], history: { ...next.history, oldest_seq: oldest, has_more: oldest > 0 } };
}

/** Puts an older page in front; a page that no longer fits (loaded twice) changes nothing. */
export function prependPage(detail: SessionDetail, page: MessagePage): SessionDetail {
  const last = page.messages[page.messages.length - 1];
  if (!last || last.seq + 1 !== detail.history.oldest_seq) return detail;
  return {
    ...detail,
    raw: [...page.messages, ...detail.raw],
    history: { ...detail.history, oldest_seq: page.oldest_seq, has_more: page.has_more },
  };
}

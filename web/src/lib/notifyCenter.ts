/** Pure helpers of the Notification Center (#98). */
import type { NotificationFilter, NotificationItem } from "../api/notifications";

/** Whether a notification belongs to a tab. */
export const matches = (n: Pick<NotificationItem, "is_read" | "event_type" | "resolved_at">, filter: NotificationFilter) =>
  filter === "all" || (filter === "unread" ? !n.is_read : n.event_type === "needs_approval" && n.resolved_at === null);

/** `15s`, `2m`, `1h` or a number of seconds. */
export function parseDuration(s: string): number | null {
  const m = /^\s*(\d+)\s*(s|m|h)?\s*$/i.exec(s);
  if (!m) return null;
  const n = Number(m[1]);
  const unit = m[2]?.toLowerCase();
  return unit === "h" ? n * 3600 : unit === "m" ? n * 60 : n;
}

export const showDuration = (secs: number) =>
  secs > 0 && secs % 3600 === 0 ? `${secs / 3600}h` : secs > 0 && secs % 60 === 0 ? `${secs / 60}m` : `${secs}s`;

/** How long ago, in the largest whole unit. */
export function agoUnit(at: number, now: number): { unit: "now" | "m" | "h" | "d"; n: number } {
  const m = Math.floor((now - at) / 60_000);
  if (m < 1) return { unit: "now", n: 0 };
  if (m < 60) return { unit: "m", n: m };
  const h = Math.floor(m / 60);
  return h < 24 ? { unit: "h", n: h } : { unit: "d", n: Math.floor(h / 24) };
}

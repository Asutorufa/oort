/** A user-chosen order of tabs: ids listed first in that order, the rest after them by creation. */
export function orderTabs<T extends { term_id: string; created_at_ms: number }>(tabs: T[], order: string[]): T[] {
  const rank = new Map(order.map((id, i) => [id, i]));
  return [...tabs].sort((a, b) => {
    const ra = rank.get(a.term_id) ?? Infinity;
    const rb = rank.get(b.term_id) ?? Infinity;
    return ra !== rb ? ra - rb : a.created_at_ms - b.created_at_ms;
  });
}

/** `ids` with `id` moved to `to` (clamped), or the same array when nothing moves. */
export function moveId(ids: string[], id: string, to: number): string[] {
  const from = ids.indexOf(id);
  const rest = ids.filter((x) => x !== id);
  const at = Math.max(0, Math.min(to, rest.length));
  if (from < 0 || from === at) return ids;
  return [...rest.slice(0, at), id, ...rest.slice(at)];
}

/** Searching and walking the items of a `PickList`. Kept apart so that it can be tested without a DOM. */

export interface Searchable {
  value: string;
  label: string;
  description?: string;
  tag?: string;
  state?: string;
  group?: string;
  keywords?: string;
}

/** The items that hold every word of `query`, in their order. */
export function matchItems<T extends Searchable>(items: T[], query: string): T[] {
  const words = query.trim().toLowerCase().split(/\s+/).filter(Boolean);
  if (!words.length) return items;
  return items.filter((m) => {
    const text = [m.label, m.description, m.tag, m.state, m.group, m.keywords].filter(Boolean).join(" ").toLowerCase();
    return words.every((w) => text.includes(w));
  });
}

/** The next of `count` rows, around the ends; the first or last one when none is active (-1). */
export function stepRow(at: number, dir: 1 | -1, count: number): number {
  if (count <= 0) return -1;
  if (at < 0) return dir === 1 ? 0 : count - 1;
  return (at + dir + count) % count;
}

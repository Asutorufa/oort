/** Pages of the shell from top to bottom, like the navigation; settings stand below all of them. */
export const SHELL_PAGES = ["chat", "mission", "library", "bots", "apps"] as const;
export type ShellPage = (typeof SHELL_PAGES)[number];

/** How a column of pages is moving; positions count from the top. */
export interface Slide {
  current: number;
  /** The page that was current before: a new page comes in from its side. */
  from: number;
  /** Something covered the column while it changed, so there is nothing to show: swap at once. */
  instant: boolean;
  covered: boolean;
}

export const restingSlide = (current: number, covered: boolean): Slide => ({ current, from: current, instant: false, covered });

/** The slide after a route change; the same object when nothing changed. */
export function nextSlide(s: Slide, current: number, covered: boolean): Slide {
  if (s.current === current && s.covered === covered) return s;
  // Coming out from under a cover: the page is simply there already.
  if (s.covered) return { current, from: current, instant: true, covered };
  return { current, from: s.current === current ? s.from : s.current, instant: false, covered };
}

/** Where the page at `at` stands while `current` fills the frame. */
export const offset = (at: number, current: number) => (at === current ? "0%" : at < current ? "-100%" : "100%");

/** Where new content comes in from. */
export type Side = "above" | "below" | "left" | "right";

/** `distance` pixels to that side. */
export const towards = (side: Side, distance: number): [x: number, y: number] =>
  side === "left" ? [-distance, 0] : side === "right" ? [distance, 0] : side === "above" ? [0, -distance] : [0, distance];

/**
 * The side on which a newly picked entry lies: the way the highlight goes, down a list or along a
 * row of pills. `null` when it does not move.
 */
export function sideOf(was: { x: number; y: number }, now: { x: number; y: number }): Side | null {
  const dx = now.x - was.x;
  const dy = now.y - was.y;
  if (!dx && !dy) return null;
  if (Math.abs(dx) > Math.abs(dy)) return dx > 0 ? "right" : "left";
  return dy > 0 ? "below" : "above";
}

/** A chat, `"new"`, or nothing picked (which is a new chat as well). */
export interface Chat {
  id: string | null;
  isPrivate: boolean;
}

/**
 * The side a chat comes from when another one is open: "below" when its row is further down. A new chat stands
 * above the whole list, like its button. Rows that are drawn decide, else the order of the list;
 * `null` when neither knows both (a chat that was just made, or is gone).
 */
export function chatSide(
  from: Chat,
  to: Chat,
  order: readonly string[],
  rowTop: (id: string) => number | null,
): Side | null {
  const listed = (c: Chat) => (c.id && c.id !== "new" && !c.isPrivate ? c.id : null);
  const a = listed(from);
  const b = listed(to);
  const known = (id: string) => rowTop(id) !== null || order.includes(id);
  if (!a || !b) return a && known(a) ? "above" : b && known(b) ? "below" : null;
  const tops = [rowTop(a), rowTop(b)];
  const [x, y] = tops[0] !== null && tops[1] !== null ? (tops as number[]) : [order.indexOf(a), order.indexOf(b)];
  if (x === y || (tops.includes(null) && (x < 0 || y < 0))) return null;
  return y > x ? "below" : "above";
}

/** Pages of the shell from top to bottom, like the navigation; settings stand below all of them. */
export const SHELL_PAGES = ["chat", "mission", "bots", "apps"] as const;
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

/**
 * Where the details of a newly picked list item come in from: the way the highlight went, down a
 * list or along a row of pills. `null` when it did not move.
 */
export function comesFrom(was: { x: number; y: number }, now: { x: number; y: number }, distance: number): { x: number; y: number } | null {
  const dx = now.x - was.x;
  const dy = now.y - was.y;
  if (!dx && !dy) return null;
  return Math.abs(dx) > Math.abs(dy) ? { x: Math.sign(dx) * distance, y: 0 } : { x: 0, y: Math.sign(dy) * distance };
}

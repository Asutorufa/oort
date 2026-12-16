/** Pure viewport virtualization math for `CodeEditor` (#240, #243). */

export interface LineWindow {
  /** 0-based inclusive start line index. */
  start: number;
  /** 0-based exclusive end line index. */
  end: number;
}

export const DEFAULT_OVERSCAN = 120;
export const WINDOW_HYSTERESIS = 40;
/** Files at or below this line count stay mounted as a single slice to avoid DOM churn on scroll. */
export const VIRTUALIZE_THRESHOLD = 400;

/** Computes the 0-based `[start, end)` line slice covering the viewport plus overscan. */
export function computeVisibleWindow(
  scrollTop: number,
  viewportHeight: number,
  lineHeight: number,
  totalLines: number,
  overscan = DEFAULT_OVERSCAN,
): LineWindow {
  if (totalLines <= 0) return { start: 0, end: 0 };
  if (totalLines <= VIRTUALIZE_THRESHOLD) return { start: 0, end: totalLines };
  const lh = Math.max(8, lineHeight);
  const vh = Math.max(lh, viewportHeight);
  const firstVisible = Math.max(0, Math.floor(scrollTop / lh));
  const visibleCount = Math.ceil(vh / lh) + 1;
  const start = Math.max(0, firstVisible - overscan);
  const end = Math.min(totalLines, firstVisible + visibleCount + overscan);
  return { start, end };
}

/**
 * Returns true only when the current visible viewport approaches the edge of `rendered`
 * (within `margin` lines), preventing unnecessary React re-renders on small scrolls.
 */
export function shouldUpdateWindow(
  rendered: LineWindow,
  scrollTop: number,
  viewportHeight: number,
  lineHeight: number,
  totalLines: number,
  margin = WINDOW_HYSTERESIS,
): boolean {
  if (totalLines <= 0) return rendered.start !== 0 || rendered.end !== 0;
  if (rendered.end > totalLines) return true;
  const lh = Math.max(8, lineHeight);
  const vh = Math.max(lh, viewportHeight);
  const firstVisible = Math.max(0, Math.floor(scrollTop / lh));
  const lastVisible = Math.min(totalLines, firstVisible + Math.ceil(vh / lh) + 1);
  if (rendered.start > 0 && firstVisible < rendered.start + margin) return true;
  if (rendered.end < totalLines && lastVisible > rendered.end - margin) return true;
  return false;
}

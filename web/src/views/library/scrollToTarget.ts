import { headingMatcher, markdownHeadings } from "../../lib/libraryLinks";
import type { LibraryScrollTarget } from "./LibraryLinkContext";

function findHeading(container: HTMLElement, wanted: string): HTMLElement | null {
  const matches = headingMatcher(wanted);
  for (const h of container.querySelectorAll<HTMLElement>("h1, h2, h3, h4, h5, h6")) {
    if (matches(h.textContent ?? "")) return h;
  }
  return null;
}

/**
 * Scrolls a rendered Markdown preview container to the heading or line-range target referenced by
 * a `library:<id>#...` link and applies a brief highlight pulse.
 */
export function scrollPreviewToTarget(
  container: HTMLElement | null,
  markdownSource: string,
  target: LibraryScrollTarget,
): () => void {
  if (!container) return () => {};
  let el = target.heading ? findHeading(container, target.heading) : null;

  if (!el && target.lineStart != null) {
    const lines = markdownSource.replace(/\r\n/g, "\n").split("\n");
    const targetLine = (lines[Math.max(0, target.lineStart - 1)] ?? "")
      .replace(/^#{1,6}\s+/, "")
      .replace(/[*_`~]/g, "")
      .trim()
      .toLowerCase();

    if (targetLine.length >= 3) {
      const blocks = container.querySelectorAll<HTMLElement>("h1, h2, h3, h4, h5, h6, p, li, blockquote, pre, tr");
      for (const b of blocks) {
        const txt = (b.textContent ?? "").trim().toLowerCase();
        if (txt && (txt.includes(targetLine) || targetLine.includes(txt))) {
          el = b;
          break;
        }
      }
    }

    // Fallback: locate the nearest preceding heading above `lineStart`.
    if (!el) {
      let nearest = "";
      for (const heading of markdownHeadings(lines)) {
        if (heading.index >= target.lineStart) break;
        nearest = heading.text;
      }
      if (nearest) el = findHeading(container, nearest);
    }
  }

  if (!el) return () => {};
  el.scrollIntoView({ behavior: window.matchMedia("(prefers-reduced-motion: reduce)").matches ? "auto" : "smooth", block: "start" });
  el.classList.remove("lib-ref-flash");
  // Force reflow so repeated jumps to the same heading replay the pulse.
  void el.offsetWidth;
  el.classList.add("lib-ref-flash");
  const targetEl = el;
  const timer = window.setTimeout(() => targetEl.classList.remove("lib-ref-flash"), 1800);
  return () => {
    window.clearTimeout(timer);
    targetEl.classList.remove("lib-ref-flash");
  };
}

import { slugifyHeading } from "../../lib/libraryLinks";
import type { LibraryScrollTarget } from "./LibraryLinkContext";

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
  let el: HTMLElement | null = null;

  if (target.heading) {
    const rawNeedle = target.heading.trim().toLowerCase();
    const slugNeedle = slugifyHeading(target.heading);
    const headings = container.querySelectorAll<HTMLElement>("h1, h2, h3, h4, h5, h6");
    for (const h of headings) {
      const text = (h.textContent ?? "").trim();
      if (text.toLowerCase() === rawNeedle || (slugNeedle && slugifyHeading(text) === slugNeedle)) {
        el = h;
        break;
      }
    }
  }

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
      let nearestHeading = "";
      for (let i = Math.min(lines.length - 1, target.lineStart - 1); i >= 0; i--) {
        const m = /^(#{1,6})\s+(.+?)\s*#*$/.exec(lines[i].trim());
        if (m) {
          nearestHeading = m[2].trim();
          break;
        }
      }
      if (nearestHeading) {
        const slugNeedle = slugifyHeading(nearestHeading);
        const headings = container.querySelectorAll<HTMLElement>("h1, h2, h3, h4, h5, h6");
        for (const h of headings) {
          const text = (h.textContent ?? "").trim();
          if (text.toLowerCase() === nearestHeading.toLowerCase() || (slugNeedle && slugifyHeading(text) === slugNeedle)) {
            el = h;
            break;
          }
        }
      }
    }
  }

  if (!el) return () => {};
  el.scrollIntoView({ behavior: "smooth", block: "start" });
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

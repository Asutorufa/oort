import { useCallback, useEffect, useRef, useState } from "react";
import { Markdown } from "../chat/LazyMarkdown";

export interface PickedMarkdownElement {
  selector: string;
  snippet: string;
}

interface OverlayBox {
  left: number;
  top: number;
  width: number;
  height: number;
  label: string;
  badgeTop: number;
  badgeLeft: number;
}

const TOUCH_DRAG_THRESHOLD = 10;

function buildSelector(el: Element): string {
  let sel = el.tagName.toLowerCase();
  if (el.id) sel += `#${el.id}`;
  const cls = typeof el.className === "string" ? el.className : (el.className as SVGAnimatedString)?.baseVal || "";
  const classes = cls.trim().split(/\s+/).filter(Boolean).slice(0, 3);
  if (classes.length) sel += `.${classes.join(".")}`;
  return sel;
}

/**
 * Renders a Markdown Canvas using the same `Markdown` pipeline as chat messages
 * (GFM, KaTeX math, syntax highlighting, and interactive Mermaid diagrams),
 * while preserving Canvas's Point-to-Edit element picker.
 */
export function CanvasMarkdownView({
  content,
  pickMode,
  hasPicked,
  onPick,
}: {
  content: string;
  pickMode: boolean;
  hasPicked: boolean;
  onPick: (picked: PickedMarkdownElement) => void;
}) {
  const containerRef = useRef<HTMLDivElement | null>(null);
  const articleRef = useRef<HTMLElement | null>(null);
  const lockedRef = useRef<Element | null>(null);
  const [overlay, setOverlay] = useState<OverlayBox | null>(null);

  const isPickable = useCallback((el: Element | null): el is Element => {
    const article = articleRef.current;
    if (!el || !article) return false;
    if (el === article || el === containerRef.current) return false;
    if (el.getAttribute("data-oort-overlay") === "1") return false;
    return article.contains(el);
  }, []);

  const computeOverlay = useCallback((el: Element | null): OverlayBox | null => {
    const container = containerRef.current;
    if (!el || !container || !isPickable(el)) return null;
    const cr = container.getBoundingClientRect();
    const r = el.getBoundingClientRect();
    const left = r.left - cr.left + container.scrollLeft;
    const top = r.top - cr.top + container.scrollTop;
    const badgeTop = r.top - cr.top > 24 ? top - 22 : top + r.height + 4;
    const badgeLeft = Math.max(4, Math.min(container.scrollWidth - 180, left));
    return {
      left,
      top,
      width: r.width,
      height: r.height,
      label: buildSelector(el),
      badgeTop,
      badgeLeft,
    };
  }, [isPickable]);

  // Clear locked selection whenever pick mode is disabled or parent clears picked element.
  useEffect(() => {
    if (!pickMode || !hasPicked) {
      lockedRef.current = null;
      if (!pickMode) setOverlay(null);
    }
  }, [pickMode, hasPicked]);

  // Point-to-Edit capture listeners on the markdown container.
  useEffect(() => {
    if (!pickMode) return;
    const container = containerRef.current;
    if (!container) return;

    let touchStartX = 0;
    let touchStartY = 0;
    let touchTracking = false;
    let touchMoved = false;
    let lastTouchPickTs = 0;

    const selectEl = (el: Element) => {
      lockedRef.current = el;
      setOverlay(computeOverlay(el));
      const snippet = (el.outerHTML || "").replace(/\s+/g, " ").trim().slice(0, 180);
      onPick({ selector: buildSelector(el), snippet });
    };

    const onMouseMove = (e: MouseEvent) => {
      if (lockedRef.current) return;
      const el = document.elementFromPoint(e.clientX, e.clientY);
      setOverlay(computeOverlay(el));
    };

    const onMouseLeave = () => {
      if (!lockedRef.current) setOverlay(null);
    };

    const onTouchStart = (e: TouchEvent) => {
      if (!e.touches || e.touches.length !== 1) {
        touchTracking = false;
        touchMoved = true;
        return;
      }
      touchTracking = true;
      touchMoved = false;
      touchStartX = e.touches[0].clientX;
      touchStartY = e.touches[0].clientY;
    };

    const onTouchMove = (e: TouchEvent) => {
      if (!touchTracking) return;
      if (!e.touches || e.touches.length !== 1) {
        touchMoved = true;
        return;
      }
      const dx = e.touches[0].clientX - touchStartX;
      const dy = e.touches[0].clientY - touchStartY;
      if (dx * dx + dy * dy > TOUCH_DRAG_THRESHOLD * TOUCH_DRAG_THRESHOLD) {
        touchMoved = true;
      }
    };

    const onTouchCancel = () => {
      touchTracking = false;
      touchMoved = false;
    };

    const onTouchEnd = (e: TouchEvent) => {
      if (!touchTracking) return;
      const wasDrag = touchMoved;
      touchTracking = false;
      touchMoved = false;
      if (wasDrag) return;
      const t = e.changedTouches?.[0];
      if (!t) return;
      const el = document.elementFromPoint(t.clientX, t.clientY);
      if (!isPickable(el)) return;
      e.preventDefault();
      e.stopPropagation();
      lastTouchPickTs = Date.now();
      selectEl(el);
    };

    const onClick = (e: MouseEvent) => {
      if (Date.now() - lastTouchPickTs < 450) {
        e.preventDefault();
        e.stopPropagation();
        return;
      }
      const el = document.elementFromPoint(e.clientX, e.clientY);
      if (!isPickable(el)) return;
      e.preventDefault();
      e.stopPropagation();
      selectEl(el);
    };

    const refreshLocked = () => {
      if (lockedRef.current && document.contains(lockedRef.current)) {
        setOverlay(computeOverlay(lockedRef.current));
      }
    };

    container.addEventListener("mousemove", onMouseMove, true);
    container.addEventListener("mouseleave", onMouseLeave, true);
    container.addEventListener("touchstart", onTouchStart, { capture: true, passive: true });
    container.addEventListener("touchmove", onTouchMove, { capture: true, passive: true });
    container.addEventListener("touchcancel", onTouchCancel, { capture: true, passive: true });
    container.addEventListener("touchend", onTouchEnd, { capture: true, passive: false });
    container.addEventListener("click", onClick, true);
    window.addEventListener("resize", refreshLocked, { passive: true });

    return () => {
      container.removeEventListener("mousemove", onMouseMove, true);
      container.removeEventListener("mouseleave", onMouseLeave, true);
      container.removeEventListener("touchstart", onTouchStart, true);
      container.removeEventListener("touchmove", onTouchMove, true);
      container.removeEventListener("touchcancel", onTouchCancel, true);
      container.removeEventListener("touchend", onTouchEnd, true);
      container.removeEventListener("click", onClick, true);
      window.removeEventListener("resize", refreshLocked);
    };
  }, [pickMode, computeOverlay, isPickable, onPick]);

  return (
    <div
      ref={containerRef}
      className={`canvas-markdown-view${pickMode ? " pick-mode" : ""}`}
    >
      <article ref={articleRef} className="canvas-markdown-article">
        <Markdown text={content} />
      </article>
      {pickMode && overlay && (
        <>
          <div
            data-oort-overlay="1"
            className="canvas-pick-overlay"
            style={{
              left: `${overlay.left}px`,
              top: `${overlay.top}px`,
              width: `${overlay.width}px`,
              height: `${overlay.height}px`,
            }}
          />
          <div
            data-oort-overlay="1"
            className="canvas-pick-badge"
            style={{
              left: `${overlay.badgeLeft}px`,
              top: `${overlay.badgeTop}px`,
            }}
          >
            {overlay.label}
          </div>
        </>
      )}
    </div>
  );
}

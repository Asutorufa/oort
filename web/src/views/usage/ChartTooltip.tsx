import { useCallback, useEffect, useLayoutEffect, useRef, useState, type PointerEvent, type ReactNode } from "react";
import { createPortal } from "react-dom";

const GAP = 8;
const MARGIN = 8;

/**
 * Which mark of a chart the tooltip belongs to. A mouse shows it while over the chart; a tap keeps
 * it until the next press elsewhere. Scrolling or resizing drops it, as the anchor moves.
 */
export function useChartTip() {
  const [tip, setTip] = useState<{ id: string; anchor: Element } | null>(null);
  const hide = useCallback(() => setTip(null), []);

  useEffect(() => {
    if (!tip) return;
    const outside = (e: Event) => !tip.anchor.contains(e.target as Node) && hide();
    window.addEventListener("pointerdown", outside);
    window.addEventListener("scroll", hide, true);
    window.addEventListener("resize", hide);
    return () => {
      window.removeEventListener("pointerdown", outside);
      window.removeEventListener("scroll", hide, true);
      window.removeEventListener("resize", hide);
    };
  }, [tip, hide]);

  return {
    tip,
    hide,
    /** Props of one mark. */
    mark: (id: string) => {
      const show = (e: PointerEvent) => setTip({ id, anchor: e.currentTarget });
      return { onPointerEnter: show, onPointerDown: show };
    },
    /** Props of the element around the marks. A finger "leaves" as soon as it lifts, so only a mouse hides. */
    area: { onPointerLeave: (e: PointerEvent) => e.pointerType !== "touch" && hide() },
  };
}

/** Floats above its anchor (below when there is no room), kept inside the viewport. */
export function ChartTooltip({ anchor, children }: { anchor: Element; children: ReactNode }) {
  const box = useRef<HTMLDivElement>(null);

  // Placed before paint and without state, so it never shows at a stale position.
  useLayoutEffect(() => {
    const el = box.current;
    if (!el) return;
    const a = anchor.getBoundingClientRect();
    const { offsetWidth: w, offsetHeight: h } = el;
    const vw = document.documentElement.clientWidth;
    el.style.left = `${Math.max(MARGIN, Math.min(a.left + a.width / 2 - w / 2, vw - w - MARGIN))}px`;
    el.style.top = `${a.top - h - GAP >= MARGIN ? a.top - h - GAP : a.bottom + GAP}px`;
  });

  // Hidden from assistive tech: every mark already carries the same text as its label.
  return createPortal(
    <div ref={box} className="u-tip" aria-hidden="true">
      {children}
    </div>,
    document.body,
  );
}

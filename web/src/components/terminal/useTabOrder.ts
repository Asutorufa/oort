import { useEffect, useLayoutEffect, useMemo, useRef, useState, type PointerEvent } from "react";
import { moveId, orderTabs } from "../../lib/tabOrder";

const ORDER_KEY = (sessionId: string) => `oort.terminal.order.${sessionId}`;
/** How far a mouse moves before a press on a tab becomes a drag. */
const DRAG_SLOP = 5;
const SLIDE = "transform 0.16s cubic-bezier(0.2, 0, 0, 1)";

function readOrder(sessionId: string): string[] {
  try {
    const v: unknown = JSON.parse(localStorage.getItem(ORDER_KEY(sessionId)) ?? "[]");
    return Array.isArray(v) ? v.filter((x): x is string => typeof x === "string") : [];
  } catch {
    return [];
  }
}

/**
 * The order the user put a chat's tabs in, by dragging them with a mouse or pen (a finger keeps
 * scrolling the strip) or by `moveTab`. Tabs it does not name follow by creation. Kept per chat.
 */
export function useTabOrder<T extends { term_id: string; created_at_ms: number }>(sessionId: string, tabs: T[]) {
  const [order, setOrder] = useState<string[]>(() => readOrder(sessionId));
  const [dragging, setDragging] = useState<string | null>(null);
  // The tab pressed and not yet released; a drag only once it moves past the slop.
  const [pressed, setPressed] = useState<string | null>(null);
  // `x`/`left`: pointer and tab position at the press; `lastX`: the pointer now.
  const drag = useRef<{ id: string; x: number; left: number; lastX: number; moved: boolean } | null>(null);
  const els = useRef(new Map<string, HTMLElement>());
  // Where each tab sat at the last layout, to slide the ones a reorder moves.
  const lefts = useRef(new Map<string, number>());
  // Set by `moveTab`, so only a reorder slides tabs, never another change of layout.
  const reordered = useRef(false);

  useEffect(() => setOrder(readOrder(sessionId)), [sessionId]);
  const shown = useMemo(() => orderTabs(tabs, order), [tabs, order]);

  const moveTab = (id: string, to: number) => {
    const ids = shown.map((x) => x.term_id);
    const next = moveId(ids, id, to);
    if (next === ids) return;
    reordered.current = true;
    setOrder(next);
    try {
      localStorage.setItem(ORDER_KEY(sessionId), JSON.stringify(next));
    } catch {
      // Unsaved, the order still holds until the drawer closes.
    }
  };

  /** Keeps the dragged tab under the pointer wherever the order has put it. */
  const follow = () => {
    const d = drag.current;
    const el = d?.moved ? els.current.get(d.id) : undefined;
    if (!d || !el) return;
    // Within the strip: a tab dragged past either end stops there.
    const strip = el.parentElement;
    const max = strip ? strip.scrollWidth - el.offsetWidth : Infinity;
    const left = Math.max(0, Math.min(d.left + d.lastX - d.x, max));
    el.style.transform = `translateX(${left - el.offsetLeft}px)`;
  };
  // After a reorder, before paint: the dragged tab goes back under the pointer and the others
  // start from where they were and slide into their new slots.
  useLayoutEffect(() => {
    const held = drag.current?.moved ? drag.current.id : null;
    const slide = reordered.current;
    reordered.current = false;
    for (const [id, el] of els.current) {
      const was = lefts.current.get(id);
      const now = el.offsetLeft;
      lefts.current.set(id, now);
      if (!slide || id === held || was === undefined || was === now) continue;
      el.style.transition = "none";
      el.style.transform = `translateX(${was - now}px)`;
      void el.offsetWidth; // commit the start position before the transition
      el.style.transition = SLIDE;
      el.style.transform = "";
    }
    follow();
  }, [shown]);

  const end = () => {
    if (!drag.current) return;
    // The dropped tab slides from under the pointer into its slot; no tab keeps an offset.
    for (const el of els.current.values()) {
      el.style.transition = SLIDE;
      el.style.transform = "";
    }
    drag.current = null;
    setPressed(null);
    setDragging(null);
  };

  const move = (e: globalThis.PointerEvent) => {
    const d = drag.current;
    if (!d) return;
    // Released where we did not hear of it (outside the window).
    if (e.buttons === 0) return end();
    d.lastX = e.clientX;
    if (!d.moved && Math.abs(e.clientX - d.x) < DRAG_SLOP) return;
    if (!d.moved) {
      d.moved = true;
      setDragging(d.id);
    }
    const el = els.current.get(d.id);
    if (!el) return;
    el.style.transition = "none";
    // A neighbour gives way once the dragged tab covers half of it: its leading edge passes the
    // neighbour's middle. Positions come from layout (`offsetLeft`), which slides do not change.
    const left = d.left + (e.clientX - d.x);
    const right = left + el.offsetWidth;
    const self = shown.findIndex((x) => x.term_id === d.id);
    const to = shown.filter((x, i) => {
      const o = x.term_id !== d.id && els.current.get(x.term_id);
      if (!o) return false;
      const mid = o.offsetLeft + o.offsetWidth / 2;
      return i < self ? left > mid : right > mid;
    }).length;
    moveTab(d.id, to);
    follow();
  };

  // The window follows a press: a reorder moves tabs in the document, which drops pointer
  // capture, so the tab itself cannot be relied on to hear the moves and the release.
  useEffect(() => {
    if (!pressed) return;
    window.addEventListener("pointermove", move);
    window.addEventListener("pointerup", end);
    window.addEventListener("pointercancel", end);
    window.addEventListener("blur", end);
    return () => {
      window.removeEventListener("pointermove", move);
      window.removeEventListener("pointerup", end);
      window.removeEventListener("pointercancel", end);
      window.removeEventListener("blur", end);
    };
  });

  /** Props for one tab. */
  const tabProps = (id: string) => ({
    ref: (el: HTMLElement | null) => {
      if (el) els.current.set(id, el);
      else els.current.delete(id);
    },
    onPointerDown: (e: PointerEvent<HTMLElement>) => {
      if (e.button !== 0 || e.pointerType === "touch" || (e.target as Element).closest("button")) return;
      // Without this, WebKit selects the label and starts its own drag of it.
      e.preventDefault();
      drag.current = { id, x: e.clientX, left: e.currentTarget.offsetLeft, lastX: e.clientX, moved: false };
      setPressed(id);
    },
  });

  return { shown, dragging, moveTab, tabProps };
}

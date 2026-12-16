import { useEffect, useLayoutEffect, useRef, useState, type PointerEvent } from "react";

/** How far a mouse moves before a press on a tab becomes a drag. */
const DRAG_SLOP = 5;
const SLIDE = "transform 0.16s cubic-bezier(0.2, 0, 0, 1)";

/**
 * Smooth FLIP pointer-drag reordering for a horizontal tab strip (mouse / pen; touch keeps scrolling).
 * Mirrors the terminal tab strip interaction (#107) for reusable strips like the file editor tabs.
 */
export function useTabDrag(
  ids: string[],
  onMove: (id: string, toIndex: number) => void,
  ignoreSelector = "button",
) {
  const [dragging, setDragging] = useState<string | null>(null);
  const [pressed, setPressed] = useState<string | null>(null);
  const drag = useRef<{ id: string; x: number; left: number; lastX: number; moved: boolean } | null>(null);
  const els = useRef(new Map<string, HTMLElement>());
  const lefts = useRef(new Map<string, number>());
  const reordered = useRef(false);

  const follow = () => {
    const d = drag.current;
    const el = d?.moved ? els.current.get(d.id) : undefined;
    if (!d || !el) return;
    const strip = el.parentElement;
    const max = strip ? strip.scrollWidth - el.offsetWidth : Infinity;
    const left = Math.max(0, Math.min(d.left + d.lastX - d.x, max));
    el.style.transform = `translateX(${left - el.offsetLeft}px)`;
  };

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
      void el.offsetWidth;
      el.style.transition = SLIDE;
      el.style.transform = "";
    }
    follow();
  }, [ids]);

  const end = () => {
    if (!drag.current) return;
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
    const left = d.left + (e.clientX - d.x);
    const right = left + el.offsetWidth;
    const self = ids.indexOf(d.id);
    const to = ids.filter((id, i) => {
      const o = id !== d.id && els.current.get(id);
      if (!o) return false;
      const mid = o.offsetLeft + o.offsetWidth / 2;
      return i < self ? left > mid : right > mid;
    }).length;
    if (to !== self) {
      reordered.current = true;
      onMove(d.id, to);
    }
    follow();
  };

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

  const tabProps = (id: string) => ({
    ref: (el: HTMLElement | null) => {
      if (el) els.current.set(id, el);
      else els.current.delete(id);
    },
    onPointerDown: (e: PointerEvent<HTMLElement>) => {
      if (e.button !== 0 || e.pointerType === "touch") return;
      if (ignoreSelector && (e.target as Element).closest(ignoreSelector)) return;
      e.preventDefault();
      drag.current = { id, x: e.clientX, left: e.currentTarget.offsetLeft, lastX: e.clientX, moved: false };
      setPressed(id);
    },
  });

  return { dragging, tabProps };
}

import { animate, type Transition } from "motion/react";
import { useLayoutEffect, useRef, type RefObject } from "react";

export interface BoxSize {
  width: number;
  height: number;
}

/** How a box takes on another size. A constant of its component: a new one starts over. */
export interface BoxResize {
  transition: Transition;
  /** Its width as well, not only its height. */
  width?: boolean;
  /** Just before it moves; what it returns undoes that once the box rests. */
  prepare?: (el: HTMLElement, from: BoxSize, to: BoxSize) => void | (() => void);
}

/**
 * The box of content that is swapped: when `id` changes it goes from the size it had on screen, also
 * in the middle of another change, to that of the new content. At rest it has no size of its own.
 */
export function useBoxResize(id: string, reduced: boolean, how: BoxResize): RefObject<HTMLDivElement | null> {
  const box = useRef<HTMLDivElement>(null);
  const size = useRef<BoxSize | null>(null);
  const shown = useRef(id);

  useLayoutEffect(() => {
    const el = box.current;
    if (!el) return;
    const watch = new ResizeObserver(() => {
      size.current = { width: el.offsetWidth, height: el.offsetHeight };
    });
    watch.observe(el);
    return () => watch.disconnect();
  }, []);

  useLayoutEffect(() => {
    const el = box.current;
    if (!el || shown.current === id) return;
    shown.current = id;
    const from = size.current;
    if (reduced || !from) return;
    const to = { width: el.offsetWidth, height: el.offsetHeight };
    const undo = how.prepare?.(el, from, to);
    const sides = (how.width ? (["width", "height"] as const) : (["height"] as const)).filter((side) => from[side] !== to[side]);
    // Now, not with the first frame of the animation: the new size would show until then.
    for (const side of sides) el.style[side] = `${from[side]}px`;
    let resting = false;
    const rest = () => {
      // Told twice when another change cuts this one short; the box is no longer its own then.
      if (resting) return;
      resting = true;
      for (const side of sides) el.style[side] = "";
      undo?.();
    };
    if (sides.length === 0) return rest();
    const move = animate(el, Object.fromEntries(sides.map((side) => [side, [from[side], to[side]]])), how.transition);
    void move.then(rest);
    return () => {
      move.stop();
      rest();
    };
  }, [id, reduced, how]);

  return box;
}

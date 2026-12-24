import { animate, useReducedMotion, type AnimationPlaybackControls } from "motion/react";
import { useLayoutEffect, useRef } from "react";
import { fadeSlow, glide } from "../lib/motion";
import { comesFrom } from "../lib/pager";

/** Enough to see the direction; the list is there to be clicked through quickly. */
const DISTANCE = 24;

const center = (el: Element) => {
  const r = el.getBoundingClientRect();
  return { x: r.left + r.width / 2, y: r.top + r.height / 2 };
};

/** The selected entry of the list beside `details` (of several lists, the one that is shown). */
function selectedEntry(details: HTMLElement): Element | null {
  const all = details.parentElement?.querySelectorAll('[aria-current], [role="tab"][aria-selected="true"]') ?? [];
  return [...all].find((el) => !details.contains(el) && el.getClientRects().length > 0) ?? null;
}

/**
 * For the details beside a list: when another item is `selected` they slide in a little from the side
 * its entry lies on, together with the list's highlight. The list and the details share a parent, and
 * the entry carries `aria-current`. Nothing remounts, so drafts, focus and scroll state are left alone.
 */
export function useSlideOnSelect<T extends HTMLElement>(selected: string | null) {
  const ref = useRef<T>(null);
  const last = useRef<{ selected: string | null; entry: Element | null }>({ selected, entry: null });
  const running = useRef<AnimationPlaybackControls | null>(null);
  const reduced = useReducedMotion() ?? false;

  // Every render: the list may load, or be filtered, without another item being picked.
  useLayoutEffect(() => {
    const el = ref.current;
    const was = last.current;
    const entry = el && selectedEntry(el);
    last.current = { selected, entry };
    if (!el || was.selected === selected) return;
    // Without both entries ("new", a deleted item) there is no direction: only fade.
    const from = !reduced && entry && was.entry?.isConnected && was.entry.getClientRects().length > 0 ? comesFrom(center(was.entry), center(entry), DISTANCE) : null;

    running.current?.stop();
    const frame = el.parentElement!;
    // What sticks out while it slides must not bring up a scrollbar. Not for a frame that already
    // overflows: containing that would take its own scrolling away.
    if (from && frame.scrollHeight <= frame.clientHeight + 1 && frame.scrollWidth <= frame.clientWidth + 1) frame.style.contain = "layout";
    const { x, y } = from ?? { x: 0, y: 0 };
    const controls = animate(el, { opacity: [0, 1], x: [x, 0], y: [y, 0] }, { default: glide, opacity: fadeSlow });
    running.current = controls;
    void controls.finished.then(() => {
      if (running.current !== controls) return;
      running.current = null;
      frame.style.contain = "";
    });
  });
  return ref;
}

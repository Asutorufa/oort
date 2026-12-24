import { flushSync } from "react-dom";
import { sideOf, towards, type Side } from "./pager";

/**
 * One pane whose content is swapped (a chat, a settings item, a file), drawn like a change of page:
 * the old content leaves on one side while the new one follows from the other. Keeping both mounted
 * would mean two streams, forms and editors, so the old one is only a picture, which the browser's
 * view transition takes (styles/pane-slide.css); the new content is live from the start.
 */
export interface PaneSlide {
  /** The pane; asked again after the change, which may have replaced the element. */
  pane: () => HTMLElement | null;
  /** The side the new content comes from, asked once it is there; `null` swaps in place. */
  side: () => Side | null;
  /** Sets the state that swaps the content. */
  change: () => void;
}

const SPRING =
  "linear(0, 0.0399, 0.1326, 0.2489, 0.3701, 0.4852, 0.5885, 0.6776, 0.7519, 0.8125, 0.8608, 0.8985, 0.9274, 0.9493, 0.9654, 0.9772, 0.9856, 0.9914, 0.9954, 0.998, 1)";

/** What may lie over a pane and closes with the pick (styles/pane-slide.css). */
const OVERLAYS = ".sb-mobile-backdrop, .cmdk-backdrop";
const NAME = "pane";
let current: object | null = null;
let named: HTMLElement | null = null;

/** Content that mounts while a pane slides has its entrance already. */
export const paneSliding = () => current !== null;

const reduced = () => window.matchMedia("(prefers-reduced-motion: reduce)").matches;

function setName(el: HTMLElement | null) {
  if (named && named !== el) named.style.removeProperty("view-transition-name");
  named = el;
  el?.style.setProperty("view-transition-name", NAME);
}

/** The part of the page the pane may be seen in: it can be longer than what scrolls it. */
function frameOf(el: HTMLElement) {
  const r = el.getBoundingClientRect();
  const frame = { top: 0, bottom: window.innerHeight, left: r.left, right: r.right };
  for (let p: HTMLElement | null = el; p; p = p.parentElement) {
    if (getComputedStyle(p).overflowY === "visible") continue;
    const q = p.getBoundingClientRect();
    frame.top = Math.max(frame.top, q.top);
    frame.bottom = Math.min(frame.bottom, q.bottom);
  }
  frame.top = Math.max(frame.top, Math.min(r.top, frame.bottom));
  return { r, frame };
}

/** Tells the style sheet how far to go and where to cut off. */
function aim(root: HTMLElement, el: HTMLElement, side: Side) {
  const { r, frame } = frameOf(el);
  const sign = side === "below" || side === "right" ? 1 : -1;
  const across = side === "left" || side === "right";
  root.style.setProperty("--pane-x", across ? `${sign * (frame.right - frame.left)}px` : "0px");
  root.style.setProperty("--pane-y", across ? "0px" : `${sign * (frame.bottom - frame.top)}px`);
  root.style.setProperty("--pane-clip", `inset(${frame.top - r.top}px 0px ${r.bottom - frame.bottom}px 0px)`);
}

export function slidePane({ pane, side, change }: PaneSlide) {
  const el = pane();
  if (!el || reduced() || document.hidden) return change();
  const root = document.documentElement;
  const token = {};
  if (typeof document.startViewTransition !== "function") {
    // Only the new content can move then, so it does not go as far.
    flushSync(change);
    const now = pane();
    const from = side();
    if (!now || !from) return;
    const [x, y] = towards(from, 48);
    now.animate([{ opacity: 0, transform: `translate(${x}px, ${y}px)` }, { opacity: 1, transform: "none" }], { duration: 480, easing: CSS.supports("transition-timing-function", SPRING) ? SPRING : "ease-out" });
    return;
  }
  current = token;
  setName(el);
  // A pane inside the drawer or the palette: that one is not closing, and needs no picture.
  root.dataset.paneSlide = el.closest(OVERLAYS) ? "still" : "before";
  root.style.setProperty("--pane-spring", SPRING);
  const transition = document.startViewTransition(() => {
    // A change right after this one skipped it, but both still have to happen.
    flushSync(change);
    if (current !== token) return;
    root.dataset.paneSlide = "still";
    const now = pane();
    const from = now && side();
    setName(now);
    if (!now || !from) return;
    aim(root, now, from);
    root.dataset.paneSlide = "moving";
  });
  // Rejected when it was skipped, which is fine: the content is swapped either way.
  transition.ready.catch(() => undefined);
  void transition.finished
    .catch(() => undefined)
    .then(() => {
      if (current !== token) return;
      current = null;
      setName(null);
      delete root.dataset.paneSlide;
      for (const v of ["--pane-x", "--pane-y", "--pane-clip", "--pane-spring"]) root.style.removeProperty(v);
    });
}

const SELECTED = '[aria-current]:not([aria-current="false"]), [aria-selected="true"]';

/** The selected entry of the first list that shows one. */
export function selectedIn(lists: readonly (Element | null | undefined)[], outside?: Element | null): Element | null {
  for (const list of lists)
    for (const el of list?.querySelectorAll(SELECTED) ?? []) if (!outside?.contains(el) && el.getClientRects().length > 0) return el;
  return null;
}

const center = (el: Element) => {
  const r = el.getBoundingClientRect();
  return { x: r.left + r.width / 2, y: r.top + r.height / 2 };
};

/**
 * The side on which the next selected entry lies, seen from the one selected now. `entries` finds
 * them, one per list; the first list whose entry changed decides.
 */
export function sideOfNext(...entries: (() => Element | null)[]): () => Side | null {
  const before = entries.map((find) => {
    const el = find();
    return el && { el, at: center(el) };
  });
  return () => {
    for (const [i, find] of entries.entries()) {
      const was = before[i];
      const now = find();
      if (!was || !now || was.el === now) continue;
      // Where it is by now: the change may have moved the whole list.
      return sideOf(was.el.getClientRects().length > 0 ? center(was.el) : was.at, center(now));
    }
    return null;
  };
}

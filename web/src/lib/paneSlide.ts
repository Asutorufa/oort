import type { RefObject } from "react";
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
  /** Sets the state that swaps the content; called later, never within `slidePane`, when it slides. */
  change: () => void;
  /** What shows between the old and the new content: a custom property with a color. */
  back?: string;
}

const SPRING =
  "linear(0, 0.0399, 0.1326, 0.2489, 0.3701, 0.4852, 0.5885, 0.6776, 0.7519, 0.8125, 0.8608, 0.8985, 0.9274, 0.9493, 0.9654, 0.9772, 0.9856, 0.9914, 0.9954, 0.998, 1)";

/** What may lie over a pane and closes with the pick (styles/pane-slide.css). */
const OVERLAYS = ".sb-mobile-backdrop, .cmdk-backdrop";
const NAME = "pane";
/** Between the old and the new content, so they do not touch on the way. */
const GAP = 24;
let current: object | null = null;
let named: HTMLElement | null = null;
/** The new content on its way in where there are no view transitions. */
let arriving: Animation | null = null;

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
  // The window already bounds what stands above.
  for (let p: HTMLElement | null = el; p && p !== document.body; p = p.parentElement) {
    if (getComputedStyle(p).overflowY === "visible") continue;
    const q = p.getBoundingClientRect();
    frame.top = Math.max(frame.top, q.top);
    frame.bottom = Math.min(frame.bottom, q.bottom);
  }
  frame.top = Math.max(frame.top, Math.min(r.top, frame.bottom));
  return { r, frame };
}

type Seen = ReturnType<typeof frameOf>;

/** Cuts a picture of the pane down to what is seen of it; it moves as that sheet. */
const cut = ({ r, frame }: Seen) => `inset(${frame.top - r.top}px 0px ${r.bottom - frame.bottom}px 0px)`;

const VARS = ["--pane-x", "--pane-y", "--pane-clip", "--pane-old-x", "--pane-old-y", "--pane-old-clip", "--pane-spring", "--pane-back"];

/**
 * Tells the style sheet how far to go and where to cut off. A pane can be longer than what is seen
 * of it: uncut, the rest of the old one would lie under the new one. The two may also be scrolled
 * differently, so the sheets need not start at the same height.
 */
function aim(root: HTMLElement, was: Seen, now: Seen, side: Side) {
  // Only where the new pane is seen: what stands above it is live, and has moved there already.
  const { top, bottom } = now.frame;
  const width = now.frame.right - now.frame.left + GAP;
  const [x, y] = side === "left" || side === "right" ? towards(side, width) : towards(side, Math.max(bottom - top, side === "below" ? was.frame.bottom - top : bottom - was.frame.top) + GAP);
  const px = (name: string, n: number) => root.style.setProperty(name, `${n}px`);
  px("--pane-x", x);
  px("--pane-y", y);
  // Both pictures are drawn where the new pane is.
  px("--pane-old-x", was.r.left - now.r.left);
  px("--pane-old-y", was.r.top - now.r.top);
  root.style.setProperty("--pane-old-clip", cut(was));
  root.style.setProperty("--pane-clip", cut(now));
}

/** Without view transitions only the new content can move, so it does not go as far. */
function slideIn({ pane, side, change }: PaneSlide) {
  arriving?.cancel();
  arriving = null;
  flushSync(change);
  const now = pane();
  const from = side();
  if (!now || !from) return;
  const [x, y] = towards(from, 48);
  arriving = now.animate([{ opacity: 0, transform: `translate(${x}px, ${y}px)` }, { opacity: 1, transform: "none" }], {
    duration: 480,
    easing: CSS.supports("transition-timing-function", SPRING) ? SPRING : "ease-out",
  });
}

export function slidePane(slide: PaneSlide) {
  const { pane, side, change, back } = slide;
  const el = pane();
  if (!el || reduced() || document.hidden) return change();
  // Not at once: React may be in the middle of a commit (`usePaneSlide`), where `flushSync` is not
  // allowed. A microtask still comes before the next paint.
  if (typeof document.startViewTransition !== "function") return queueMicrotask(() => slideIn(slide));
  const root = document.documentElement;
  const token = {};
  current = token;
  const was = frameOf(el);
  setName(el);
  // A pane inside the drawer or the palette: that one is not closing, and needs no picture.
  root.dataset.paneSlide = el.closest(OVERLAYS) ? "still" : "before";
  root.style.setProperty("--pane-spring", SPRING);
  root.style.setProperty("--pane-back", back ? `var(${back})` : "transparent");
  const transition = document.startViewTransition(() => {
    // A change right after this one skipped it, but both still have to happen.
    flushSync(change);
    if (current !== token) return;
    root.dataset.paneSlide = "still";
    const now = pane();
    const from = now && side();
    setName(now);
    if (!now || !from) return;
    aim(root, was, frameOf(now), from);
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
      for (const v of VARS) root.style.removeProperty(v);
    });
}

const SELECTED = '[aria-current]:not([aria-current="false"]), [aria-selected="true"]';

/** The selected entry of `list` that is drawn, `outside` of a part of it. */
export function selectedIn(list: Element | null | undefined, outside?: Element | null): Element | null {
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

/** `sideOfNext` for the selected entries of these lists. */
export const sideOfSelected = (...lists: (RefObject<Element | null> | (() => Element | null))[]) =>
  sideOfNext(...lists.map((list) => () => selectedIn(typeof list === "function" ? list() : list.current)));

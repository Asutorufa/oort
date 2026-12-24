import type { TargetAndTransition, Transition, Variants } from "motion/react";
import { MEDIA_PHONE } from "./viewport";

/**
 * Shared motion vocabulary: quick, light, never in the way. Nothing here lasts longer than
 * ~240ms, but for whole pages (`glide`); springs are stiff and well damped so they settle without
 * wobble.
 */
export const spring: Transition = { type: "spring", stiffness: 450, damping: 34, mass: 0.8 };
/** For small knobs and pills that should feel snappy. */
export const snappy: Transition = { type: "spring", stiffness: 600, damping: 38, mass: 0.6 };
/**
 * Whole pages sliding one after the other, and the navigation highlight that travels with them: both use
 * this one, so they move together. About 300ms to the eye. The rest limits are in percent of a page;
 * the default ones would let a tall page jump its last few pixels.
 */
export const glide: Transition = { type: "spring", stiffness: 240, damping: 28, mass: 1, restDelta: 0.05, restSpeed: 1 };
export const fade: Transition = { duration: 0.16, ease: [0.2, 0, 0, 1] };
export const fadeSlow: Transition = { duration: 0.22, ease: [0.2, 0, 0, 1] };

/** What slides over the page from an edge: sheets, drawers. Starts at once and comes to rest softly. */
export const sheetMove: Transition = { duration: 0.36, ease: [0.32, 0.72, 0, 1] };
const sheetLeave: Transition = { duration: 0.28, ease: [0.32, 0.72, 0, 1] };

/**
 * Menus and panels that a button opens: they grow out of it and shrink back into it. Whoever uses
 * this sets the `transform-origin` (`Popover` does; `fromPress` for what has no anchor).
 */
export const grow: Variants = {
  hidden: { opacity: 0, scale: 0.86 },
  shown: { opacity: 1, scale: 1, transition: { scale: spring, opacity: { duration: 0.12 } } },
  // Clicks go through while it leaves.
  exit: { opacity: 0, scale: 0.9, pointerEvents: "none", transition: { scale: { duration: 0.18, ease: [0.4, 0, 0.6, 1] }, opacity: { duration: 0.16, delay: 0.02, ease: "linear" } } },
};

/** As wide as what they belong to (the slash palette, a field's suggestions): fade and a few pixels of travel. */
export const popover = (from: "top" | "bottom" = "top"): Variants => ({
  hidden: { opacity: 0, scale: 0.97, y: from === "top" ? -4 : 4 },
  shown: { opacity: 1, scale: 1, y: 0, transition: fade },
  exit: { opacity: 0, scale: 0.98, y: from === "top" ? -2 : 2, transition: { duration: 0.12 } },
});

/** Opening and closing things that take up space: the sidebar, drawers, accordions. */
export const unfold: Transition = { duration: 0.24, ease: [0.22, 1, 0.36, 1] };

/**
 * Lines folding out of a list, a dozen at once: every frame lays the list out again, so it is over
 * sooner than `glide`, and it starts gently, where `unfold` would let the whole list jump.
 */
export const foldLine: Transition = { duration: 0.34, ease: [0.45, 0, 0.35, 1] };

/**
 * Docked panels under the chat (the terminal drawer): the slot folds open from the bottom while the
 * panel fades and rises a few pixels. The panel keeps its own height, so what is inside never reflows.
 */
export const dock = (reduced: boolean): Variants => ({
  closed: { height: 0, opacity: 0, y: 12, transition: reduced ? { duration: 0 } : { height: unfold, y: unfold, opacity: { duration: 0.14 } } },
  open: { height: "auto", opacity: 1, y: 0, transition: reduced ? { duration: 0 } : { height: unfold, y: unfold, opacity: { duration: 0.2, delay: 0.04 } } },
});

/**
 * A control folding into and out of a toolbar: its width opens, so the row slides aside instead of
 * jumping. Overflow is only hidden while it moves, to keep focus rings and shadows whole.
 */
export const foldWidth = (reduced: boolean) => ({
  initial: reduced ? (false as const) : { opacity: 0, width: 0, overflow: "hidden" },
  animate: { opacity: 1, width: "auto", transitionEnd: { overflow: "visible" } },
  exit: reduced ? undefined : { opacity: 0, width: 0, overflow: "hidden", transition: { width: unfold, opacity: { duration: 0.12 } } },
  transition: { width: unfold, opacity: { duration: 0.18, delay: 0.04 } },
});

/** Accordion bodies: height and opacity together. */
export const collapse: Variants = {
  closed: { height: 0, opacity: 0, transition: { height: unfold, opacity: { duration: 0.14 } } },
  open: { height: "auto", opacity: 1, transition: { height: unfold, opacity: { duration: 0.2, delay: 0.04 } } },
};

/** `collapse` for readers who asked for less motion. */
export const instantCollapse: Variants = {
  closed: { height: 0, opacity: 0, transition: { duration: 0 } },
  open: { height: "auto", opacity: 1, transition: { duration: 0 } },
};

/**
 * A card that comes and goes in a column with a `gap`: its height and that gap fold together, so
 * the page never jumps. Overflow is only hidden while it moves (focus rings stay whole).
 * `open` has to give back what `closed` takes away, or a card that animated in stays that way.
 */
export const foldingCard = (gap: number, reduced: boolean): Variants => ({
  closed: { height: 0, opacity: 0, marginTop: -gap, overflow: "hidden", pointerEvents: "none", transition: reduced ? { duration: 0 } : { default: unfold, opacity: { duration: 0.14 } } },
  open: { height: "auto", opacity: 1, marginTop: 0, pointerEvents: "auto", transition: reduced ? { duration: 0 } : { default: unfold, opacity: { duration: 0.2, delay: 0.04 } }, transitionEnd: { overflow: "visible" } },
});

/** Messages, cards and toasts entering the page. */
export const enter: Variants = {
  hidden: { opacity: 0, y: 6 },
  shown: { opacity: 1, y: 0, transition: fadeSlow },
};

/** Pages that swap in place (My Bots ↔ the bot editor): fade and a few pixels of travel. */
export const page: Variants = {
  hidden: { opacity: 0, y: 6 },
  shown: { opacity: 1, y: 0, transition: fadeSlow },
  exit: { opacity: 0, y: -4, pointerEvents: "none", transition: { duration: 0.12 } },
};

/** Cards that come in one after another (only when their page first shows them). */
export const stagger: Variants = { hidden: {}, shown: { transition: { staggerChildren: 0.03 } } };

/** Dimmed backdrops of dialogs. */
export const backdrop: Variants = {
  hidden: { opacity: 0 },
  shown: { opacity: 1, transition: fade },
  // Clicks go through while it fades out.
  exit: { opacity: 0, pointerEvents: "none", transition: { duration: 0.18, ease: "linear" } },
};

/** The dialog card on top of a `backdrop`; with `ref={fromPress}` it comes from what was pressed. */
export const dialog: Variants = {
  hidden: { scale: 0.92 },
  shown: { scale: 1, transition: spring },
  exit: { scale: 0.95, transition: { duration: 0.18, ease: [0.4, 0, 0.6, 1] } },
};

/**
 * Behind a sheet or a drawer: only the dimming comes and goes (`--dim` in the CSS). The sheet stands on
 * its backdrop, and would be seen through on its way if that faded as a whole.
 */
export const sheetBackdrop: Variants = {
  hidden: { "--dim": 0 },
  shown: { "--dim": 1, transition: fadeSlow },
  exit: { "--dim": 0, pointerEvents: "none", transition: { duration: 0.26, ease: "linear" } },
};

/** A sheet that comes up from the bottom edge and goes back down. */
export const sheet: Variants = {
  hidden: { y: "100%" },
  shown: { y: 0, transition: sheetMove },
  exit: { y: "100%", transition: sheetLeave },
};

const byWidth = (key: "hidden" | "shown" | "exit", wide: Variants, phone: Variants) => () =>
  (window.matchMedia(MEDIA_PHONE).matches ? phone : wide)[key] as TargetAndTransition;
const both = (wide: Variants, phone: Variants): Variants => ({
  hidden: byWidth("hidden", wide, phone),
  shown: byWidth("shown", wide, phone),
  exit: byWidth("exit", wide, phone),
});

/** `.modal`: a card in the middle of the screen, on a phone a sheet at its bottom edge. */
export const modalBackdrop: Variants = both(backdrop, sheetBackdrop);
export const modalCard: Variants = both(dialog, sheet);

/** Press feedback for primary buttons and chips. */
export const tap = { scale: 0.98 } as const;

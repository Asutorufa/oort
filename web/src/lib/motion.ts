import type { Transition, Variants } from "motion/react";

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

/** Popovers, menus, the slash palette: fade + slight scale + a few pixels of travel. */
export const popover = (from: "top" | "bottom" = "top"): Variants => ({
  hidden: { opacity: 0, scale: 0.97, y: from === "top" ? -4 : 4 },
  shown: { opacity: 1, scale: 1, y: 0, transition: fade },
  exit: { opacity: 0, scale: 0.98, y: from === "top" ? -2 : 2, transition: { duration: 0.12 } },
});

/** Opening and closing things that take up space: the sidebar, drawers, accordions. */
export const unfold: Transition = { duration: 0.24, ease: [0.22, 1, 0.36, 1] };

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

/** Dimmed backdrops of dialogs and drawers. */
export const backdrop: Variants = {
  hidden: { opacity: 0 },
  shown: { opacity: 1, transition: fade },
  // Clicks go through while it fades out.
  exit: { opacity: 0, pointerEvents: "none", transition: { duration: 0.14 } },
};

/** The dialog card on top of a `backdrop`. */
export const dialog: Variants = {
  hidden: { scale: 0.96, y: 10 },
  shown: { scale: 1, y: 0, transition: spring },
  exit: { scale: 0.97, y: 6, transition: { duration: 0.14 } },
};

/** Press feedback for primary buttons and chips. */
export const tap = { scale: 0.98 } as const;

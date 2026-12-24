import { motion, useIsPresent, type AnimationDefinition, type Variants } from "motion/react";
import { useMemo, useState, type ReactNode } from "react";
import { glide } from "../lib/motion";
import { nextSlide, offset, restingSlide, type Slide } from "../lib/pager";

/** Follows the current page of a column. `covered`: something else fills the screen in front of it. */
export function useSlide(current: number, covered = false): Slide {
  const [slide, setSlide] = useState(() => restingSlide(current, covered));
  const next = nextSlide(slide, current, covered);
  if (next !== slide) setSlide(next);
  return next;
}

/**
 * For what stays mounted while it is out of the frame (the chat, the shell): props that slide it out
 * to the top, and `gone` once it got there. `gone` ends in the very render that brings it back.
 */
export function useAway(away: boolean, instant = false) {
  const [arrived, setArrived] = useState(away);
  if (arrived && !away) setArrived(false);
  return {
    gone: away && arrived,
    slide: {
      initial: false as const,
      animate: { y: away ? "-100%" : "0%" },
      transition: instant ? { duration: 0 } : glide,
      // A slide that was cut short by the opposite one also reports here: only the end counts.
      onAnimationComplete: (to: AnimationDefinition) => setArrived(away && typeof to === "object" && "y" in to && to.y === "-100%"),
    },
  };
}

// Labels of their own: variants reach down to children that have none.
const paneVariants = (at: number): Variants => ({
  paneFrom: (s: Slide) => ({ y: offset(at, s.from) }),
  paneHere: { y: "0%", transition: glide },
  paneGone: (s: Slide) => ({ y: offset(at, s.current), transition: s.instant ? { duration: 0 } : glide }),
});

/**
 * One page of a column; the old and the new page move together, as if they were one strip. Goes
 * directly into an `AnimatePresence` with the same `slide` as `custom`: a page on its way out is no
 * longer rendered and only learns there where to go.
 */
export function PagerPane({ at, slide, className, children }: { at: number; slide: Slide; className: string; children: ReactNode }) {
  const present = useIsPresent();
  const variants = useMemo(() => paneVariants(at), [at]);
  return (
    <motion.div className={className} inert={!present} variants={variants} custom={slide} initial="paneFrom" animate="paneHere" exit="paneGone">
      {children}
    </motion.div>
  );
}

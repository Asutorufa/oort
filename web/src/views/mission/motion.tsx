import { motion, useIsPresent, useReducedMotion, type Transition, type Variants } from "motion/react";
import type { ReactNode } from "react";
import { useMinute, useNow } from "../../hooks/useNow";
import { formatElapsed } from "../../lib/missionBoard";
import { formatAge } from "../../lib/missionFocus";
import { fade, fadeSlow, glide, spring } from "../../lib/motion";

/**
 * Motion for Mission Control. A card keeps one `layoutId` everywhere on the board, so when its
 * status changes it travels to its new place in the zone instead of vanishing and reappearing.
 * Only position animates (heights differ per status, and scaling would smear the text).
 */
export const cardMotion = (reduced: boolean | null): Variants => ({
  hidden: { opacity: 0, y: reduced ? 0 : 8, scale: reduced ? 1 : 0.98 },
  shown: { opacity: 1, y: 0, scale: 1, transition: reduced ? { duration: 0 } : spring },
  exit: { opacity: 0, scale: reduced ? 1 : 0.97, transition: { duration: reduced ? 0 : 0.14 } },
});

export const layoutTransition = (reduced: boolean | null): Transition => (reduced ? { duration: 0 } : spring);

/**
 * One line of the list, directly inside an `AnimatePresence`: when a filter leaves it out it folds
 * away and the others close up; it unfolds when it is back. It is the same list, only shorter, so
 * nothing slides past.
 */
export function Fold({ children }: { children: ReactNode }) {
  const reduced = useReducedMotion();
  // Folding away it is only a picture: no clicks, no focus, nothing to read out.
  const present = useIsPresent();
  const away = { height: 0, opacity: 0 };
  return (
    <motion.div
      className="mc-fold"
      role="presentation"
      inert={!present}
      initial={reduced ? false : away}
      animate={{ height: "auto", opacity: 1 }}
      exit={away}
      transition={reduced ? { duration: 0 } : { height: glide, opacity: fadeSlow }}
    >
      {children}
    </motion.div>
  );
}

/** A progress bar whose fill eases to its new width. */
export function Progress({ pct }: { pct: number }) {
  const reduced = useReducedMotion();
  return (
    <div className="mc-progress" role="progressbar" aria-valuenow={pct} aria-valuemin={0} aria-valuemax={100}>
      <motion.span initial={false} animate={{ width: `${pct}%` }} transition={reduced ? { duration: 0 } : spring} />
    </div>
  );
}

/** A count that rolls in when it changes. */
export function Count({ n, className = "mc-count mono" }: { n: number | string; className?: string }) {
  const reduced = useReducedMotion();
  return (
    <span className={className}>
      <motion.span
        key={n}
        style={{ display: "inline-block" }}
        initial={reduced ? false : { opacity: 0, y: -6 }}
        animate={{ opacity: 1, y: 0 }}
        transition={fade}
      >
        {n}
      </motion.span>
    </span>
  );
}

/** A live timer (`04:12`) from a fixed start, ticking on the client so the server stays quiet. */
export function Elapsed({ startedAt }: { startedAt: number }) {
  const now = useNow();
  return <>{formatElapsed((now - startedAt) / 1000)}</>;
}

/** How long ago something happened (`18m`, `5h`, `2d`); redrawn at most once a minute. */
export function Age({ at }: { at: number }) {
  return <>{formatAge(useMinute() - at)}</>;
}

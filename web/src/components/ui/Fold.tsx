import { motion, useIsPresent, useReducedMotion } from "motion/react";
import type { ReactNode } from "react";
import { fadeSlow, glide } from "../../lib/motion";

/**
 * One line of a list, directly inside an `AnimatePresence`: when a filter leaves it out it folds
 * away and the others close up; it unfolds when it is back. It is the same list, only shorter, so
 * nothing slides past. `across` for a list that runs sideways. Keep the space between lines inside
 * them (a margin of the child), or it goes at once when the line is gone. In a long list `far` marks
 * the lines below what is seen: hundreds folding together would race past, so they go at once and
 * come when the ones above are open.
 */
export function Fold({ across, far, role = "presentation", children }: { across?: boolean; far?: boolean; role?: "presentation" | "listitem"; children: ReactNode }) {
  const reduced = useReducedMotion();
  // Folding away it is only a picture: no clicks, no focus, nothing to read out.
  const present = useIsPresent();
  const size = across ? "width" : "height";
  const away = { [size]: 0, opacity: 0 };
  const move = reduced ? { duration: 0 } : far ? { duration: 0, delay: present ? 0.3 : 0 } : { [size]: glide, opacity: fadeSlow };
  return (
    <motion.div
      key={size}
      className="fold"
      role={role}
      inert={!present}
      initial={reduced ? false : away}
      animate={{ [size]: "auto", opacity: 1 }}
      exit={away}
      transition={move}
    >
      {children}
    </motion.div>
  );
}

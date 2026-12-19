import { AnimatePresence, motion, useReducedMotion } from "motion/react";
import type { ReactNode } from "react";
import { unfold } from "../../lib/motion";

/**
 * A composer control that Everyday shows only under Advanced (#255): model, thinking, approval
 * and plan. It folds its width open and fades in, so the toolbar slides aside instead of
 * jumping; Workbench always shows it. Overflow is only hidden while it moves (focus rings and
 * pill shadows stay whole); menus open in portals and are never clipped.
 */
export function AdvCtl({ show, children }: { show: boolean; children: ReactNode }) {
  const reduced = useReducedMotion() ?? false;
  return (
    <AnimatePresence initial={false}>
      {show && (
        <motion.span
          className="adv-ctl"
          initial={reduced ? false : { opacity: 0, width: 0, overflow: "hidden" }}
          animate={{ opacity: 1, width: "auto", transitionEnd: { overflow: "visible" } }}
          exit={reduced ? undefined : { opacity: 0, width: 0, overflow: "hidden", transition: { width: unfold, opacity: { duration: 0.12 } } }}
          transition={{ width: unfold, opacity: { duration: 0.18, delay: 0.04 } }}
        >
          {children}
        </motion.span>
      )}
    </AnimatePresence>
  );
}

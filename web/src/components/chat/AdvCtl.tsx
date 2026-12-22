import { AnimatePresence, motion, useReducedMotion } from "motion/react";
import type { ReactNode } from "react";
import { foldWidth } from "../../lib/motion";

/**
 * A composer control that Everyday shows only under Advanced (#255). It folds in and out
 * (`foldWidth`); Workbench always shows it. Menus open in portals and are never clipped.
 */
export function AdvCtl({ show, children }: { show: boolean; children: ReactNode }) {
  const reduced = useReducedMotion() ?? false;
  return (
    <AnimatePresence initial={false}>
      {show && (
        <motion.span className="adv-ctl" {...foldWidth(reduced)}>
          {children}
        </motion.span>
      )}
    </AnimatePresence>
  );
}

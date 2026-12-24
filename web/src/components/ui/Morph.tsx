import { AnimatePresence, motion, useIsPresent, useReducedMotion } from "motion/react";
import type { ReactNode, Ref } from "react";
import { fade, sheetMove } from "../../lib/motion";
import { useBoxResize, type BoxResize } from "./useBoxResize";

const RESIZE: BoxResize = {
  transition: sheetMove,
  width: true,
  // The new page is as large as it will be from the start; the frame uncovers it.
  prepare: (el, _from, to) => {
    el.style.setProperty("--morph-height", `${to.height}px`);
    return () => el.style.removeProperty("--morph-height");
  },
};

function Page({ ref, children }: { ref?: Ref<HTMLDivElement>; children: ReactNode }) {
  const present = useIsPresent();
  return (
    <motion.div
      ref={ref}
      className="morph-page"
      initial={{ opacity: 0 }}
      animate={{ opacity: 1, transition: { ...fade, delay: 0.06 } }}
      exit={{ opacity: 0, transition: { duration: 0.1 } }}
      inert={!present}
    >
      {children}
    </motion.div>
  );
}

/**
 * One panel that turns into another: the frame grows from the size of the old page to that of the
 * new one while the two fade over. Each page has a width of its own.
 */
export function Morph({ id, children }: { id: string; children: ReactNode }) {
  const reduced = useReducedMotion() ?? false;
  const box = useBoxResize(id, reduced, RESIZE);
  return (
    <div ref={box} className="morph">
      {reduced ? (
        <div className="morph-page">{children}</div>
      ) : (
        <AnimatePresence mode="popLayout" initial={false}>
          <Page key={id}>{children}</Page>
        </AnimatePresence>
      )}
    </div>
  );
}

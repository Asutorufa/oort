import { motion, useReducedMotion } from "motion/react";
import { useLayoutEffect, useRef, useState, type ReactNode } from "react";
import { unfold } from "../../lib/motion";

/** A frame that glides to the height of its content whenever that changes. */
export function AutoHeight({ children }: { children: ReactNode }) {
  const reduced = useReducedMotion() ?? false;
  const inner = useRef<HTMLDivElement>(null);
  const [height, setHeight] = useState<number | "auto">("auto");

  useLayoutEffect(() => {
    const el = inner.current;
    if (!el) return;
    // offsetHeight: the popover scales while it opens, which must not count.
    const measure = () => setHeight(el.offsetHeight);
    measure();
    const seen = new ResizeObserver(measure);
    seen.observe(el);
    return () => seen.disconnect();
  }, []);

  return (
    <motion.div className="auto-height" initial={false} animate={{ height }} transition={reduced ? { duration: 0 } : unfold}>
      <div ref={inner}>{children}</div>
    </motion.div>
  );
}

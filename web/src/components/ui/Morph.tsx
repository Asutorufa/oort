import { AnimatePresence, animate, motion, useIsPresent, useReducedMotion } from "motion/react";
import { useLayoutEffect, useRef, type ReactNode, type Ref } from "react";
import { fade, sheetMove } from "../../lib/motion";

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
  const reduced = useReducedMotion();
  const box = useRef<HTMLDivElement>(null);
  /** The size on screen, also in the middle of a change. */
  const size = useRef({ width: 0, height: 0 });
  const shown = useRef(id);

  useLayoutEffect(() => {
    const el = box.current;
    if (!el) return;
    const watch = new ResizeObserver(() => {
      size.current = { width: el.offsetWidth, height: el.offsetHeight };
    });
    watch.observe(el);
    return () => watch.disconnect();
  }, []);

  useLayoutEffect(() => {
    const el = box.current;
    if (!el || shown.current === id) return;
    shown.current = id;
    const from = size.current;
    const to = { width: el.offsetWidth, height: el.offsetHeight };
    if (reduced || !from.width) return;
    // The new page is as large as it will be from the start; the frame uncovers it.
    el.style.setProperty("--morph-height", `${to.height}px`);
    el.style.width = `${from.width}px`;
    el.style.height = `${from.height}px`;
    const move = animate(el, { width: [from.width, to.width], height: [from.height, to.height] }, sheetMove);
    const rest = () => {
      el.style.width = "";
      el.style.height = "";
      el.style.removeProperty("--morph-height");
    };
    void move.then(rest);
    return () => {
      move.stop();
      rest();
    };
  }, [id, reduced]);

  return (
    <div ref={box} className="morph">
      <AnimatePresence mode="popLayout" initial={false}>
        <Page key={id}>{children}</Page>
      </AnimatePresence>
    </div>
  );
}

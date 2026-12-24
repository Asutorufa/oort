import { AnimatePresence, animate, motion, useIsPresent, useReducedMotion, type Variants } from "motion/react";
import { useLayoutEffect, useRef, useState, type ReactNode, type Ref } from "react";
import { glide } from "../../lib/motion";

/** 1: the next one comes from the right (or from below), -1 from the other side. */
type Way = 1 | -1;

/** The way from the last `at` to this one; it only turns when `id` changes. */
function useWay(id: string, at: number): Way {
  const [last, setLast] = useState<{ id: string; at: number; way: Way }>({ id, at, way: 1 });
  if (last.id === id) {
    if (last.at !== at) setLast({ ...last, at });
    return last.way;
  }
  const next = { id, at, way: at < last.at ? (-1 as const) : (1 as const) };
  setLast(next);
  return next.way;
}

// A little more than the full width, so the two do not touch in the middle.
const across: Variants = {
  next: (way: Way) => ({ x: `${way * 112}%` }),
  here: { x: "0%" },
  gone: (way: Way) => ({ x: `${way * -112}%` }),
};

const roll: Variants = {
  next: (way: Way) => ({ y: `${way * 100}%`, opacity: 0 }),
  here: { y: "0%", opacity: 1 },
  gone: (way: Way) => ({ y: `${way * -100}%`, opacity: 0 }),
};

/** On its way out it is only a picture: no clicks, no focus, nothing to read out. */
function Sheet({ ref, way, children }: { ref?: Ref<HTMLDivElement>; way: Way; children: ReactNode }) {
  const present = useIsPresent();
  return (
    <motion.div ref={ref} custom={way} variants={across} initial="next" animate="here" exit="gone" transition={glide} inert={!present}>
      {children}
    </motion.div>
  );
}

/**
 * Content picked by a row of pills: the old one leaves on one side while the new one follows from
 * the other, the way the pill goes, and the box takes the new height with them. For plain content
 * that may be drawn twice for a moment; use `slidePane` for chats, forms and editors. Whatever
 * holds it has to clip (`overflow: clip`).
 */
export function SlideSwap({ id, at, className = "", children }: { id: string; at: number; className?: string; children: ReactNode }) {
  const reduced = useReducedMotion();
  const way = useWay(id, at);
  const box = useRef<HTMLDivElement>(null);
  /** The height on screen, also in the middle of a change. */
  const height = useRef(0);
  const shown = useRef(id);

  useLayoutEffect(() => {
    const el = box.current;
    if (!el) return;
    const watch = new ResizeObserver(() => {
      height.current = el.offsetHeight;
    });
    watch.observe(el);
    return () => watch.disconnect();
  }, []);

  useLayoutEffect(() => {
    const el = box.current;
    if (!el || shown.current === id) return;
    shown.current = id;
    const from = height.current;
    const to = el.offsetHeight;
    if (reduced || from === to) return;
    // Now, not with the first frame of the animation: the new height would show until then.
    el.style.height = `${from}px`;
    el.style.overflowY = "clip";
    const move = animate(el, { height: [from, to] }, glide);
    const rest = () => {
      el.style.height = "";
      el.style.overflowY = "";
    };
    void move.then(rest);
    return () => {
      move.stop();
      rest();
    };
  }, [id, reduced]);

  return (
    <div ref={box} className={`slide-swap ${className}`}>
      {reduced ? (
        children
      ) : (
        <AnimatePresence mode="popLayout" initial={false} custom={way}>
          <Sheet key={id} way={way}>
            {children}
          </Sheet>
        </AnimatePresence>
      )}
    </div>
  );
}

/** A figure that rolls over when its text changes: up when `at` grew, down when it fell. */
export function Rolling({ text, at, className = "" }: { text: string; at: number; className?: string }) {
  const reduced = useReducedMotion();
  const way = useWay(text, at);
  if (reduced) return <span className={`rolling ${className}`}>{text}</span>;
  return (
    <span className={`rolling ${className}`}>
      <AnimatePresence mode="popLayout" initial={false} custom={way}>
        <motion.span key={text} custom={way} variants={roll} initial="next" animate="here" exit="gone" transition={glide}>
          {text}
        </motion.span>
      </AnimatePresence>
    </span>
  );
}

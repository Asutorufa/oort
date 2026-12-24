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

/** Where a sheet stands, in hundredths of the way it goes. */
const passing: Variants = {
  next: (way: Way) => ({ x: way * 100 }),
  here: { x: 0 },
  gone: (way: Way) => ({ x: way * -100 }),
};
// A little more than the full width, so the two do not touch in the middle. Heights differ between
// the two, so the box says how far that is (`--swap-go`).
const across = (at: number) => `translateX(${at * 1.12}%)`;
const down = (at: number) => `translateY(calc(${at / 100} * var(--swap-go, 100%)))`;
const GAP = 12;

const roll: Variants = {
  next: (way: Way) => ({ y: `${way * 100}%`, opacity: 0 }),
  here: { y: "0%", opacity: 1 },
  gone: (way: Way) => ({ y: `${way * -100}%`, opacity: 0 }),
};

/** On its way out it is only a picture: no clicks, no focus, nothing to read out. */
function Sheet({ ref, way, vertical, children }: { ref?: Ref<HTMLDivElement>; way: Way; vertical: boolean; children: ReactNode }) {
  const present = useIsPresent();
  return (
    <motion.div
      ref={ref}
      custom={way}
      variants={passing}
      initial="next"
      animate="here"
      exit="gone"
      transition={glide}
      transformTemplate={({ x }) => {
        const at = parseFloat(String(x ?? 0));
        return at === 0 ? "none" : (vertical ? down : across)(at);
      }}
      inert={!present}
    >
      {children}
    </motion.div>
  );
}

/**
 * Content picked by a row of pills, or `vertical` from a menu: the old one leaves on one side while
 * the new one follows from the other, the way the pick goes, and the box takes the new height with
 * them. For plain content that may be drawn twice for a moment; use `slidePane` for chats, whole
 * forms and editors. Whatever holds it has to clip (`overflow: clip`) when it goes sideways.
 */
export function SlideSwap({ id, at, vertical = false, className = "", children }: { id: string; at: number; vertical?: boolean; className?: string; children: ReactNode }) {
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
    if (reduced) return;
    el.style.setProperty("--swap-go", `${Math.max(from, to) + GAP}px`);
    // Until the old one is gone (onExitComplete).
    el.style.overflowY = "clip";
    if (from === to) return;
    // Now, not with the first frame of the animation: the new height would show until then.
    el.style.height = `${from}px`;
    const move = animate(el, { height: [from, to] }, glide);
    const rest = () => {
      el.style.height = "";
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
        <AnimatePresence mode="popLayout" initial={false} custom={way} onExitComplete={() => box.current?.style.removeProperty("overflow-y")}>
          <Sheet key={id} way={way} vertical={vertical}>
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

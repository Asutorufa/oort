import { PresenceContext, usePresence, usePresenceData } from "motion/react";
import { createContext, useCallback, useContext, useLayoutEffect, useRef, useState, type ComponentProps, type RefObject } from "react";
import { Glider } from "../lib/glide";
import { nextSlide, offset, restingSlide, type Slide } from "../lib/pager";

/** Follows the current page of a column. `covered`: something else fills the screen in front of it. */
export function useSlide(current: number, covered = false): Slide {
  const [slide, setSlide] = useState(() => restingSlide(current, covered));
  const next = nextSlide(slide, current, covered);
  if (next !== slide) setSlide(next);
  return next;
}

const reduced = () => window.matchMedia("(prefers-reduced-motion: reduce)").matches;

/** How long a page that stands still takes to fade over another. */
const FADE_MS = 130;
/** What is under it stays a little longer: the first frames of a new page can be late. */
const UNDER_MS = 260;

/** Slides an element to `to` (percent of its height) whenever that changes; it is mounted at `from`. */
function useGlide(ref: RefObject<HTMLElement | null>, from: number, to: number, instant: boolean, onRest?: () => void, after = 0) {
  const glider = useRef<Glider | null>(null);
  // Layout effect: pages that move together start in the same commit, so in the same frame.
  useLayoutEffect(() => {
    if (!ref.current) return;
    const own = (glider.current ??= new Glider(ref.current, from));
    const still = document.hidden || reduced();
    if (after === 0 || still) return own.go(to, instant || still, onRest);
    const wait = window.setTimeout(() => own.go(to, instant, onRest), after);
    return () => window.clearTimeout(wait);
  }, [to, instant, onRest]); // eslint-disable-line react-hooks/exhaustive-deps
  useLayoutEffect(
    () => () => {
      glider.current?.stop();
      glider.current = null;
    },
    [],
  );
}

/**
 * For what stays mounted while it is out of the frame (the chat, the shell): slides it out to the
 * top. Returns whether it got there; that ends in the very render that brings it back. `under`: what
 * covers it fades in over it (`SlidingPage` with `fade`), so it stays until that is done.
 */
export function useAway(ref: RefObject<HTMLElement | null>, away: boolean, instant = false, under = false): boolean {
  const [arrived, setArrived] = useState(away);
  if (arrived && !away) setArrived(false);
  const to = away ? -100 : 0;
  const onRest = useCallback(() => setArrived(away), [away]);
  useGlide(ref, to, to, instant || under, onRest, under && away ? UNDER_MS : 0);
  return away && arrived;
}

/** Fades an element in, or out before `leave`, if `on`. */
function useFade(ref: RefObject<HTMLElement | null>, on: boolean, present: boolean, atRest: boolean, leave?: () => void) {
  const first = useRef(atRest);
  useLayoutEffect(() => {
    const skip = first.current;
    first.current = false;
    if (!on || !ref.current || skip) return;
    const time = document.hidden || reduced() ? 0 : FADE_MS;
    const run = ref.current.animate({ opacity: present ? [0, 1] : [1, 0] }, { duration: time, easing: "ease-out", fill: present ? "none" : "forwards" });
    // By the clock, since the end of an animation is not told in a tab that is put away; and never at
    // once, since `AnimatePresence` does not listen yet.
    const done = present ? 0 : window.setTimeout(() => leave?.(), time);
    return () => {
      window.clearTimeout(done);
      run.cancel();
    };
  }, [present]); // eslint-disable-line react-hooks/exhaustive-deps
}

const PagePresent = createContext(true);
/** Whether the page this is in is the current one. False while it slides out, still mounted. */
export const usePagePresent = () => useContext(PagePresent);

/**
 * A page directly in an `AnimatePresence`: comes in from `from` and leaves to `to` (percent of its
 * height). What is in it does not hear of that from `motion`, which would render and measure every
 * `layout` element of the page just when it starts to leave; who needs to know asks `usePagePresent`.
 * With `fade` it does not move, but appears and goes in its place.
 */
export function SlidingPage({ from, to, instant = false, fade = false, ref: given, children, ...props }: { from: number; to: number; instant?: boolean; fade?: boolean; ref?: RefObject<HTMLDivElement | null> } & Omit<ComponentProps<"div">, "ref">) {
  const own = useRef<HTMLDivElement>(null);
  const ref = given ?? own;
  const outer = useContext(PresenceContext);
  const [present, leave] = usePresence();
  // Only whether this was there from the start: then nothing in it animates in.
  const [inner] = useState(() => ({ id: "page", isPresent: true, initial: outer?.initial, register: () => () => undefined }));
  const atRest = outer?.initial === false;
  useGlide(ref, atRest || fade ? 0 : from, present || fade ? 0 : to, instant, fade ? undefined : (leave ?? undefined));
  useFade(ref, fade, present, atRest, leave ?? undefined);
  return (
    <div ref={ref} inert={!present} {...props}>
      <PresenceContext.Provider value={inner}>
        <PagePresent.Provider value={present}>{children}</PagePresent.Provider>
      </PresenceContext.Provider>
    </div>
  );
}

/**
 * One page of a column; the old and the new page move together, as if they were one strip. Goes
 * directly into an `AnimatePresence` with the same `slide` as `custom`: a page on its way out is no
 * longer rendered and only learns there where to go.
 */
export function PagerPane({ at, slide: rendered, ...props }: { at: number; slide: Slide } & Pick<ComponentProps<"div">, "className" | "children">) {
  const slide = (usePresenceData() as Slide | undefined) ?? rendered;
  return <SlidingPage from={parseFloat(offset(at, slide.from))} to={parseFloat(offset(at, slide.current))} instant={slide.instant} {...props} />;
}

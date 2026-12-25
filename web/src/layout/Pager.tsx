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

/** Slides an element to `to` (percent of its height) whenever that changes; it is mounted at `from`. */
function useGlide(ref: RefObject<HTMLElement | null>, from: number, to: number, instant: boolean, onRest?: () => void) {
  const glider = useRef<Glider | null>(null);
  // Layout effect: pages that move together start in the same commit, so in the same frame.
  useLayoutEffect(() => {
    if (!ref.current) return;
    glider.current ??= new Glider(ref.current, from);
    glider.current.go(to, instant || document.hidden || reduced(), onRest);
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
 * top. Returns whether it got there; that ends in the very render that brings it back.
 */
export function useAway(ref: RefObject<HTMLElement | null>, away: boolean, instant = false): boolean {
  const [arrived, setArrived] = useState(away);
  if (arrived && !away) setArrived(false);
  const to = away ? -100 : 0;
  const onRest = useCallback(() => setArrived(away), [away]);
  useGlide(ref, to, to, instant, onRest);
  return away && arrived;
}

const PagePresent = createContext(true);
/** Whether the page this is in is the current one. False while it slides out, still mounted. */
export const usePagePresent = () => useContext(PagePresent);

/**
 * A page directly in an `AnimatePresence`: comes in from `from` and leaves to `to` (percent of its
 * height). What is in it does not hear of that from `motion`, which would render and measure every
 * `layout` element of the page just when it starts to leave; who needs to know asks `usePagePresent`.
 */
export function SlidingPage({ from, to, instant = false, ref: given, children, ...props }: { from: number; to: number; instant?: boolean; ref?: RefObject<HTMLDivElement | null> } & Omit<ComponentProps<"div">, "ref">) {
  const own = useRef<HTMLDivElement>(null);
  const ref = given ?? own;
  const outer = useContext(PresenceContext);
  const [present, leave] = usePresence();
  // Only whether this was there from the start: then nothing in it animates in.
  const [inner] = useState(() => ({ id: "page", isPresent: true, initial: outer?.initial, register: () => () => undefined }));
  useGlide(ref, outer?.initial === false ? 0 : from, present ? 0 : to, instant, leave ?? undefined);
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

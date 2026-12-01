import { useCallback, useEffect, useState, type RefObject } from "react";
import { readSelection, type Selected } from "../lib/selectionMarkdown";

export function useMediaQuery(query: string): boolean {
  const [matches, setMatches] = useState(() => window.matchMedia(query).matches);
  useEffect(() => {
    const list = window.matchMedia(query);
    const update = () => setMatches(list.matches);
    update();
    list.addEventListener("change", update);
    return () => list.removeEventListener("change", update);
  }, [query]);
  return matches;
}

/** Controls that act on the selection; pressing them must not count as leaving it. */
const ownControl = (target: EventTarget | null) => target instanceof Element && !!target.closest("[data-selection-ui]");

/**
 * Follows the selection inside the thread of `root`. With a mouse it is reported once the
 * button is released; on touch screens, once the selection handles come to rest.
 */
export function useQuoteSelection(root: RefObject<HTMLElement | null>, enabled: boolean, touch: boolean) {
  const [selected, setSelected] = useState<Selected | null>(null);

  const clear = useCallback(() => {
    window.getSelection()?.removeAllRanges();
    setSelected(null);
  }, []);

  useEffect(() => {
    if (!enabled) {
      setSelected(null);
      return;
    }
    let down = false;
    let timer: number | undefined;
    let shown = false;
    const onMove = () => shown && schedule(0);
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== "Escape" || !shown) return;
      e.preventDefault();
      e.stopPropagation();
      setShown(false);
      clear();
    };
    // Only listen to scroll/resize/Escape while the selection popover is actually shown.
    const setShown = (next: boolean) => {
      if (next === shown) return;
      shown = next;
      if (shown) {
        document.addEventListener("scroll", onMove, { capture: true, passive: true });
        window.addEventListener("resize", onMove);
        window.addEventListener("keydown", onKey, true);
      } else {
        document.removeEventListener("scroll", onMove, true);
        window.removeEventListener("resize", onMove);
        window.removeEventListener("keydown", onKey, true);
      }
    };
    const read = () => {
      const thread = root.current?.querySelector(".thread");
      let next = thread ? readSelection(thread) : null;
      if (next && thread && !touch) {
        // Scrolled out of view: nothing to anchor to.
        const view = thread.getBoundingClientRect();
        if (next.rect.bottom < view.top || next.rect.top > view.bottom) next = null;
      }
      setShown(next !== null);
      setSelected(next);
    };
    const schedule = (ms: number) => {
      window.clearTimeout(timer);
      timer = window.setTimeout(read, ms);
    };
    const onChange = () => {
      if (touch) schedule(200);
      else if (!down) schedule(80);
    };
    const onDown = (e: PointerEvent) => {
      if (touch || e.button !== 0 || ownControl(e.target)) return;
      down = true;
      window.clearTimeout(timer);
      setShown(false);
      setSelected(null);
    };
    const onUp = (e: PointerEvent) => {
      if (touch || ownControl(e.target)) return;
      down = false;
      schedule(0);
    };
    document.addEventListener("selectionchange", onChange);
    document.addEventListener("pointerdown", onDown, true);
    document.addEventListener("pointerup", onUp, true);
    document.addEventListener("pointercancel", onUp, true);
    return () => {
      window.clearTimeout(timer);
      setShown(false);
      document.removeEventListener("selectionchange", onChange);
      document.removeEventListener("pointerdown", onDown, true);
      document.removeEventListener("pointerup", onUp, true);
      document.removeEventListener("pointercancel", onUp, true);
    };
  }, [root, enabled, touch, clear]);

  return { selected, clear };
}

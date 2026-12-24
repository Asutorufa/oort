import { useLayoutEffect, useRef, useState } from "react";
import { slidePane, type PaneSlide } from "../lib/paneSlide";

/**
 * What to draw while `wanted` is what is picked: it follows as soon as the browser holds a picture
 * of the old content (`slidePane`). `keyOf` tells two picks apart; `slide` says how to get from one
 * to the other, or `null` to swap at once.
 */
export function usePaneSlide<T>(wanted: T, keyOf: (pick: T) => string, slide: (from: T, to: T) => Omit<PaneSlide, "change"> | null): T {
  const [shown, setShown] = useState(wanted);
  const latest = useRef(wanted);
  const key = keyOf(wanted);

  useLayoutEffect(() => {
    latest.current = wanted;
    if (keyOf(shown) === key) return;
    const how = slide(shown, wanted);
    if (how) slidePane({ ...how, change: () => setShown(latest.current) });
    else setShown(wanted);
  }, [key]); // eslint-disable-line react-hooks/exhaustive-deps

  return shown;
}

import { useEffect, useRef } from "react";
import { pagesStill } from "../lib/glide";

/** Runs `reload` each time a view that stayed mounted becomes visible again, once it has slid in. */
export function useOnReturn(visible: boolean, reload: () => void) {
  const was = useRef(visible);
  const latest = useRef(reload);
  useEffect(() => void (latest.current = reload));
  useEffect(() => {
    const back = visible && !was.current;
    was.current = visible;
    if (!back) return;
    let left = false;
    void pagesStill().then(() => !left && latest.current());
    return () => void (left = true);
  }, [visible]);
}

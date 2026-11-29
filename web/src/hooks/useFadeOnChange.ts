import { animate } from "motion/react";
import { useLayoutEffect, useRef } from "react";
import { fadeSlow } from "../lib/motion";

/**
 * Fades the element in again whenever `key` changes (not on first render). Unlike keying the
 * element itself, nothing remounts, so drafts, focus and scroll state are left alone.
 */
export function useFadeOnChange<T extends HTMLElement>(key: unknown) {
  const ref = useRef<T>(null);
  const shown = useRef(key);
  useLayoutEffect(() => {
    if (shown.current === key) return;
    shown.current = key;
    if (ref.current) animate(ref.current, { opacity: [0, 1] }, fadeSlow);
  }, [key]);
  return ref;
}

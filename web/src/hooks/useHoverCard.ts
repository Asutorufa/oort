import { useCallback, useEffect, useRef, useState } from "react";

/** Long enough to move the pointer across the gap between a control and its card. */
const HIDE_MS = 120;

/** Open state of a card shown while its control, or the card itself, is hovered or focused. */
export function useHoverCard() {
  const [open, setOpen] = useState(false);
  const timer = useRef<number | undefined>(undefined);
  useEffect(() => () => window.clearTimeout(timer.current), []);

  const show = useCallback(() => {
    window.clearTimeout(timer.current);
    setOpen(true);
  }, []);
  const hide = useCallback(() => {
    window.clearTimeout(timer.current);
    timer.current = window.setTimeout(() => setOpen(false), HIDE_MS);
  }, []);
  /** Without the delay. */
  const close = useCallback(() => {
    window.clearTimeout(timer.current);
    setOpen(false);
  }, []);
  return { open, show, hide, close };
}

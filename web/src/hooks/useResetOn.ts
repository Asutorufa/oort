import { useState } from "react";

/**
 * Runs `reset` when one of `deps` changes, and before the first drawing. Unlike an effect it runs
 * while rendering, so what was held for the last item is never drawn on the page of the next one.
 * `reset` may only set state of the same component; it is given the deps it last ran for.
 */
export function useResetOn<const D extends readonly unknown[]>(deps: D, reset: (last: D | null) => void) {
  const [last, setLast] = useState<D | null>(null);
  if (last && deps.every((d, i) => Object.is(d, last[i]))) return;
  setLast(deps);
  reset(last);
}

import { useEffect, useRef, useState } from "react";

/** Long enough for a refresh that was overtaken by another one. */
const SETTLE_MS = 600;

/** Saved sooner than this, a spinner would only flicker. */
const QUICK_MS = 100;

/** What a change handler may return: when it is saved, and `false` if that failed. */
export type Saving = void | Promise<unknown>;

/**
 * A pick that is saved elsewhere before `value` follows: it shows at once as `shown`, `busy` while
 * saving it takes a moment, and goes back when that fails.
 */
export function usePendingPick<T>(value: T, onPick: (v: T) => Saving) {
  const [pending, setPending] = useState<{ value: T; busy: boolean } | null>(null);
  const turn = useRef(0);
  const reached = pending !== null && Object.is(pending.value, value);

  // The value arrived, or, once saved, turned out to be another one after all.
  const settled = pending !== null && !pending.busy;
  useEffect(() => {
    if (!settled) return;
    const timer = window.setTimeout(() => setPending(null), reached ? 0 : SETTLE_MS);
    return () => window.clearTimeout(timer);
  }, [settled, reached]);

  const saving = pending?.busy ?? false;
  const [slow, setSlow] = useState(false);
  useEffect(() => {
    if (!saving) return;
    const timer = window.setTimeout(() => setSlow(true), QUICK_MS);
    return () => {
      window.clearTimeout(timer);
      setSlow(false);
    };
  }, [saving]);

  return {
    shown: pending ? pending.value : value,
    busy: saving && slow,
    pick: (next: T) => {
      const result = onPick(next);
      const mine = ++turn.current;
      if (!(result instanceof Promise)) {
        setPending(null);
        return;
      }
      setPending({ value: next, busy: true });
      const done = (ok: boolean) => {
        if (mine === turn.current) setPending(ok ? { value: next, busy: false } : null);
      };
      result.then(
        (ok) => done(ok !== false),
        () => done(false),
      );
    },
  };
}

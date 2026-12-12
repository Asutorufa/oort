import { useSyncExternalStore } from "react";

/**
 * One shared wall clock for live timers. The interval only runs while something subscribes,
 * so a board with no running timers does no work at all.
 */
const listeners = new Set<() => void>();
let now = Date.now();
let timer: number | undefined;

function subscribe(cb: () => void) {
  listeners.add(cb);
  if (timer === undefined) {
    now = Date.now();
    timer = window.setInterval(() => {
      now = Date.now();
      listeners.forEach((l) => l());
    }, 1000);
  }
  return () => {
    listeners.delete(cb);
    if (listeners.size === 0 && timer !== undefined) {
      window.clearInterval(timer);
      timer = undefined;
    }
  };
}

/** The current time in Unix ms, updated every second. */
export function useNow(): number {
  return useSyncExternalStore(subscribe, () => now, () => now);
}

/** The current time in Unix ms rounded down to the minute, so subscribers redraw once a minute. */
export function useMinute(): number {
  const minute = () => Math.floor(now / 60_000) * 60_000;
  return useSyncExternalStore(subscribe, minute, minute);
}

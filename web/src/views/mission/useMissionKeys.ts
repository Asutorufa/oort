import { useEffect, useRef } from "react";
import { isEditableTarget } from "../../lib/shortcuts";

export interface MissionKeys {
  move: (step: 1 | -1) => void;
  /** Opens the current row. */
  open: () => void;
  approveFirst: () => void;
  clear: () => void;
}

/**
 * `J`/`K` move, `Enter` inspects, `A` approves the first pending call, `Esc` clears. Silent while
 * typing, with a modifier held, or under any dialog (the drawer closes itself on `Esc`).
 */
export function useMissionKeys(enabled: boolean, keys: MissionKeys) {
  const latest = useRef(keys);
  useEffect(() => {
    latest.current = keys;
  });
  useEffect(() => {
    if (!enabled) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.defaultPrevented || e.isComposing || e.ctrlKey || e.metaKey || e.altKey || isEditableTarget(e.target)) return;
      if (document.querySelector('[aria-modal="true"]')) return;
      const k = latest.current;
      const key = e.key.toLowerCase();
      if (key === "j" || key === "k") k.move(key === "j" ? 1 : -1);
      else if (key === "enter") {
        // A focused button or card keeps its own Enter.
        const el = e.target as HTMLElement;
        if (el !== document.body && !el.matches?.("[data-mc-row]")) return;
        k.open();
      }
      // Holding the key must not run through the whole queue.
      else if (key === "a" && !e.repeat) k.approveFirst();
      else if (key === "escape") k.clear();
      else return;
      e.preventDefault();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [enabled]);
}

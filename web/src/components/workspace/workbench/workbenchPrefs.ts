import { useCallback, useSyncExternalStore } from "react";

/** Workspace workbench UI state remembered across reloads (localStorage). */

export type DiffViewMode = "unified" | "split";

const DIFF_MODE_KEY = "oort.wb.diffViewMode";
const EXPANDED_KEY = (sessionId: string) => `oort.wb.expanded.${sessionId}`;
/** Folders remembered per session; the oldest entries are dropped beyond this. */
const MAX_EXPANDED = 300;

const diffModeListeners = new Set<() => void>();

function readDiffMode(): DiffViewMode {
  try {
    return localStorage.getItem(DIFF_MODE_KEY) === "split" ? "split" : "unified";
  } catch {
    return "unified";
  }
}

/** Unified / Split choice shared by every diff view (working tree and commit history). */
export function useDiffViewMode(): [DiffViewMode, (mode: DiffViewMode) => void] {
  const mode = useSyncExternalStore(
    (cb) => {
      diffModeListeners.add(cb);
      const onStorage = (e: StorageEvent) => {
        if (e.key === DIFF_MODE_KEY) cb();
      };
      window.addEventListener("storage", onStorage);
      return () => {
        diffModeListeners.delete(cb);
        window.removeEventListener("storage", onStorage);
      };
    },
    readDiffMode,
    () => "unified" as DiffViewMode,
  );
  const setMode = useCallback((next: DiffViewMode) => {
    try {
      localStorage.setItem(DIFF_MODE_KEY, next);
    } catch {
      // Private mode / quota: the choice just isn't remembered.
    }
    diffModeListeners.forEach((cb) => cb());
  }, []);
  return [mode, setMode];
}

/** Expanded / collapsed folders of a session's file tree, keyed `root::path`. */
export function loadExpandedDirs(sessionId: string): Record<string, boolean> {
  try {
    const v: unknown = JSON.parse(localStorage.getItem(EXPANDED_KEY(sessionId)) ?? "{}");
    if (!v || typeof v !== "object" || Array.isArray(v)) return {};
    const out: Record<string, boolean> = {};
    for (const [k, b] of Object.entries(v)) if (typeof b === "boolean") out[k] = b;
    return out;
  } catch {
    return {};
  }
}

export function saveExpandedDirs(sessionId: string, expanded: Record<string, boolean>) {
  // Collapsed sub-folders are the default, so only open folders and collapsed roots are kept.
  const entries = Object.entries(expanded).filter(([k, open]) => open || k.endsWith("::"));
  try {
    localStorage.setItem(EXPANDED_KEY(sessionId), JSON.stringify(Object.fromEntries(entries.slice(-MAX_EXPANDED))));
  } catch {
    // Not remembered.
  }
}

const SHOW_HIDDEN_KEY = "oort.wb.showHidden";

/** Whether the file tree shows `.git` / ignored entries (one choice for every session). */
export function loadShowHidden(): boolean {
  try {
    return localStorage.getItem(SHOW_HIDDEN_KEY) === "1";
  } catch {
    return false;
  }
}

export function saveShowHidden(show: boolean) {
  try {
    localStorage.setItem(SHOW_HIDDEN_KEY, show ? "1" : "0");
  } catch {
    // Not remembered.
  }
}

/** Remembered sizes (px or %); a stored value outside `[min, max]` falls back to `fallback`. */
export const SIZE_KEYS = {
  sidePanePct: "oort.sidePane.widthPct",
  explorerPx: "oort.wb.explorerWidth",
  gitSidebarPx: "oort.wb.gitSidebarWidth",
} as const;

export function loadSize(key: string, fallback: number, min: number, max: number): number {
  try {
    const v = Number(localStorage.getItem(key));
    return Number.isFinite(v) && v >= min && v <= max ? v : fallback;
  } catch {
    return fallback;
  }
}

export function saveSize(key: string, value: number) {
  try {
    localStorage.setItem(key, String(Math.round(value * 10) / 10));
  } catch {
    // Not remembered.
  }
}

import { useSyncExternalStore } from "react";
import { desktop } from "../api/desktop";
import { slidePane } from "./paneSlide";
import { parseUiMode, reconcileUiMode, type UiMode, type UiModeState } from "./uiModeModel";

export type { UiMode } from "./uiModeModel";

/**
 * The Everyday / Workbench view mode (#255): saved on the server (`desktop_settings`) so every
 * browser agrees, cached in `localStorage` for an instant first paint, and synced live across
 * tabs. Purely presentational: switching never changes what the server allows.
 */
const STORAGE_KEY = "oort.uiMode";
const CHANNEL = "oort-ui-mode";

interface Snapshot extends UiModeState {
  /** The server's value has been read (first-run decisions wait for it). */
  loaded: boolean;
  /** Advanced controls revealed in Everyday mode (this tab only, until the mode changes). */
  advanced: boolean;
}

function readLocal(): UiMode | null {
  try {
    return parseUiMode(localStorage.getItem(STORAGE_KEY));
  } catch {
    return null;
  }
}

const initial = reconcileUiMode(null, readLocal());
let state: Snapshot = { mode: initial.mode, chosen: initial.chosen, loaded: false, advanced: false };
const listeners = new Set<() => void>();
const channel = typeof BroadcastChannel === "undefined" ? null : new BroadcastChannel(CHANNEL);

function emit(next: Partial<Snapshot>) {
  const merged = { ...state, ...next };
  if (merged.mode !== state.mode) merged.advanced = false;
  state = merged;
  document.documentElement.dataset.uiMode = state.mode;
  if (state.advanced) document.documentElement.dataset.uiAdvanced = "";
  else delete document.documentElement.dataset.uiAdvanced;
  listeners.forEach((l) => l());
}

function writeLocal(mode: UiMode) {
  try {
    localStorage.setItem(STORAGE_KEY, mode);
  } catch {
    // Blocked storage: the server still keeps it.
  }
}

/** Another tab switched modes. */
function adopt(mode: UiMode | null) {
  if (mode && (mode !== state.mode || !state.chosen)) emit({ mode, chosen: true });
}

if (typeof window !== "undefined") {
  document.documentElement.dataset.uiMode = state.mode;
  window.addEventListener("storage", (e) => e.key === STORAGE_KEY && adopt(parseUiMode(e.newValue)));
  channel?.addEventListener("message", (e: MessageEvent) => adopt(parseUiMode(e.data)));
}

let hydrating: Promise<void> | null = null;
/** Reads the server's saved mode once (and saves a choice only this browser had). */
export function hydrateUiMode(): Promise<void> {
  hydrating ??= desktop
    .status()
    .then((s) => {
      const r = reconcileUiMode(parseUiMode(s.settings.ui_mode), readLocal());
      if (r.chosen) writeLocal(r.mode);
      emit({ mode: r.mode, chosen: r.chosen, loaded: true });
      if (r.push) void desktop.setUiMode(r.push).catch(() => undefined);
    })
    .catch(() => emit({ loaded: true }));
  return hydrating;
}

/** Switches the view mode here, in every other tab, and on the server. */
export function setUiMode(mode: UiMode) {
  writeLocal(mode);
  emit({ mode, chosen: true });
  channel?.postMessage(mode);
  void desktop.setUiMode(mode).catch(() => undefined);
}

/**
 * `setUiMode` for a switch the user sees: the two modes stand side by side, Everyday on the left, and
 * the whole shell slides from one to the other. In the phone's drawer only its content does. Behind
 * the settings nothing slides; their own list folds.
 */
export function switchUiMode(mode: UiMode) {
  if (mode === state.mode) return setUiMode(mode);
  slidePane({
    pane: () => (document.querySelector(".settings") ? null : document.querySelector<HTMLElement>(".sidebar.mobile-drawer .sb-panel, .app:not(:has(.sidebar.mobile-drawer))")),
    side: () => (mode === "workbench" ? "right" : "left"),
    change: () => setUiMode(mode),
    back: "--bg-shell",
  });
}

export function setAdvanced(advanced: boolean) {
  emit({ advanced });
}

const subscribe = (l: () => void) => {
  listeners.add(l);
  return () => void listeners.delete(l);
};

export const useUiMode = () => useSyncExternalStore(subscribe, () => state);
/**
 * Everyday mode: the simplified chrome (Everyday sidebar, bot picker, no workspace) applies.
 * Advanced does not lift it; it only reveals the composer's `.adv-ctl` controls (components/chat/AdvCtl).
 */
export const useSimplified = () => useUiMode().mode === "everyday";

import type { Provider, SessionSummary } from "../api/types";
import type { Key, T } from "../i18n";
import { formatShortcut, SHORTCUTS } from "../lib/shortcuts";

/** Command results arrive in English from the server; shown in the UI language. */
export const COMMAND_MESSAGES: Record<string, Key> = {
  "Compaction requested": "cmd.compacted",
  "Approval: run every tool automatically": "cmd.policyAll",
  "Approval: read-only tools run automatically": "cmd.policyReadonly",
  "Approval: ask every time": "cmd.policyAsk",
  Stopped: "cmd.stopped",
  "Nothing was running": "cmd.nothingRunning",
  "Export ready": "cmd.exportReady",
  "Choose an export format": "cmd.exportDialog",
  "New chat started": "cmd.newChat",
};
export const commandMessage = (t: T, m: string) => {
  const k = COMMAND_MESSAGES[m.replace(/^✓\s*/, "")];
  return k ? t(k) : m;
};
export const commandError = (t: T, m: string) =>
  m.startsWith("/approval takes") ? t("cmd.approvalArgs") : /needs an open conversation/.test(m) ? t("cmd.needsChat") : m;

export const TERMINAL_SHORTCUT = formatShortcut(SHORTCUTS.toggleTerminal.combos[0]);
export const CHANGES_SHORTCUT = formatShortcut(SHORTCUTS.toggleChanges.combos[0]);
export const INSPECTOR_SHORTCUT = formatShortcut(SHORTCUTS.toggleInspector.combos[0]);

/** `/home/me/x` → `~/x` is not knowable here; keep the last two path segments. */
export const shortRoot = (p: string) => {
  const parts = p.replace(/\/+$/, "").split("/");
  return parts.length > 2 ? `…/${parts.slice(-2).join("/")}` : p;
};

export const NO_SESSIONS: SessionSummary[] = [];
export const NO_PROVIDERS: Provider[] = [];

import { clampCanvasWidthPct } from "../hooks/useViewport";

export function beginCanvasResize(
  e: React.PointerEvent<HTMLDivElement>,
  root: HTMLDivElement | null,
  setResizing: (v: boolean) => void,
  setWidthPct: (v: number) => void,
  onAutoMaximize?: () => void,
) {
  if (e.button !== 0 || !root) return;
  e.preventDefault();
  setResizing(true);
  const cleanup = () => {
    setResizing(false);
    window.removeEventListener("pointermove", onMove);
    window.removeEventListener("pointerup", onUp);
  };
  const onMove = (ev: PointerEvent) => {
    const rect = root.getBoundingClientRect();
    if (rect.width <= 0) return;
    // Dragging the chat column well below the minimum split width snaps into maximized Workspace.
    if (onAutoMaximize && ev.clientX - rect.left < 220) {
      cleanup();
      onAutoMaximize();
      return;
    }
    setWidthPct(clampCanvasWidthPct(rect.width, ((rect.right - ev.clientX) / rect.width) * 100));
  };
  const onUp = () => cleanup();
  window.addEventListener("pointermove", onMove);
  window.addEventListener("pointerup", onUp);
}

export const STATUS: Record<string, Key | null> = { running: null, needs_approval: "status.needsApproval", halted: "status.halted", idle: null };


import { motion } from "motion/react";
import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, type SetStateAction } from "react";
import { unfold } from "../../lib/motion";
import type { WorkbenchMode } from "../workspace/workbench/WorkspaceWorkbenchPane";

export type TerminalDock = "bottom" | "side";

const DOCK_KEY = "oort.terminal.dock";
const HEIGHT_KEY = "oort.terminal.height";
export const TERM_MIN_HEIGHT = 140;
export const TERM_DEFAULT_HEIGHT = 280;
export const TERM_RESIZE_HANDLE_PX = 8;
/** Minimum height reserved for `.chat-main` above a non-maximized bottom terminal (matches `terminal.css`). */
export const CHAT_MIN_HEIGHT_WITH_TERMINAL = 260;

export function loadTerminalHeight(): number {
  try {
    const saved = Number(localStorage.getItem(HEIGHT_KEY));
    return Number.isFinite(saved) && saved >= TERM_MIN_HEIGHT ? saved : TERM_DEFAULT_HEIGHT;
  } catch {
    return TERM_DEFAULT_HEIGHT;
  }
}

export function saveTerminalHeight(height: number): void {
  try {
    localStorage.setItem(HEIGHT_KEY, String(Math.round(height)));
  } catch {
    // Private mode / quota.
  }
}

export function loadTerminalDock(): TerminalDock {
  try {
    return localStorage.getItem(DOCK_KEY) === "side" ? "side" : "bottom";
  } catch {
    return "bottom";
  }
}

export function saveTerminalDock(dock: TerminalDock): void {
  try {
    localStorage.setItem(DOCK_KEY, dock);
  } catch {
    // Private mode / quota: preference just isn't persisted.
  }
}

/**
 * Creates one stable DOM container per chat session so `createPortal(<TerminalDrawer />, host)`
 * never unmounts xterm instances or drops live PTY WebSockets when moving between bottom and side slots.
 */
export function useTerminalPortalHost(sessionId: string): HTMLDivElement {
  return useMemo(() => {
    const el = document.createElement("div");
    el.className = "term-portal-host";
    el.dataset.sessionId = sessionId;
    return el;
  }, [sessionId]);
}

/** Mounts the shared terminal portal host inside whichever slot is currently active. */
export function TerminalPortalSlot({
  host,
  className,
  animateHeight,
  instant,
  reduced,
}: {
  host: HTMLDivElement;
  className?: string;
  animateHeight?: number | "100%" | "auto";
  instant?: boolean;
  reduced?: boolean | null;
}) {
  const slotRef = useRef<HTMLDivElement>(null);

  useLayoutEffect(() => {
    const slot = slotRef.current;
    if (!slot) return;
    if (host.parentElement !== slot) {
      slot.appendChild(host);
    }
    return () => {
      if (host.parentElement === slot) {
        slot.removeChild(host);
      }
    };
  }, [host]);

  if (animateHeight !== undefined) {
    return (
      <motion.div
        ref={slotRef}
        className={className}
        initial={{ height: 0 }}
        animate={{ height: animateHeight }}
        transition={reduced || instant ? { duration: 0 } : unfold}
      />
    );
  }

  return <div ref={slotRef} className={className} />;
}

/** Coordinates terminal visibility, bottom/side docking, bottom fullscreen, and persistent portal host. */
export function useTerminalLayout({
  sessionId,
  isPhone,
  hasWorkbench,
  workbenchMode,
  openWorkbench,
  canvasOpen,
  isWorkbenchMaximized,
}: {
  sessionId: string;
  isPhone: boolean;
  hasWorkbench: boolean;
  workbenchMode: WorkbenchMode | null;
  openWorkbench: (mode: WorkbenchMode | null) => void;
  canvasOpen: boolean;
  isWorkbenchMaximized: boolean;
}) {
  const portalHost = useTerminalPortalHost(sessionId);
  const [rawDock, setRawDock] = useState<TerminalDock>(loadTerminalDock);
  const [height, setHeight] = useState<number>(loadTerminalHeight);
  const [resizing, setResizing] = useState(false);
  const [bottomOpen, setBottomOpen] = useState(false);
  const [bottomMaximized, setBottomMaximized] = useState(false);
  const [mounted, setMounted] = useState(false);
  const [focusTermId, setFocusTermId] = useState<string | null>(null);

  const dock: TerminalDock = !isPhone && hasWorkbench ? rawDock : "bottom";
  const sideActive = dock === "side" && workbenchMode === "terminal" && !canvasOpen;
  const active = dock === "side" ? sideActive : bottomOpen;
  const visible = dock === "side" ? sideActive : bottomOpen && !isWorkbenchMaximized;
  const maximized = dock === "bottom" && bottomOpen && bottomMaximized && !isPhone && !isWorkbenchMaximized;

  useEffect(() => {
    if (active) setMounted(true);
  }, [active]);

  useEffect(() => {
    setMounted(false);
    setBottomOpen(false);
    setBottomMaximized(false);
  }, [sessionId]);

  const dockToSide = useCallback(() => {
    if (isPhone || !hasWorkbench) {
      setBottomOpen(true);
      return;
    }
    setRawDock("side");
    saveTerminalDock("side");
    setBottomOpen(false);
    setBottomMaximized(false);
    openWorkbench("terminal");
  }, [isPhone, hasWorkbench, openWorkbench]);

  const dockToBottom = useCallback(() => {
    setRawDock("bottom");
    saveTerminalDock("bottom");
    if (workbenchMode === "terminal") openWorkbench(null);
    setBottomOpen(true);
  }, [workbenchMode, openWorkbench]);

  const toggleDock = useCallback(() => {
    if (dock === "side") dockToBottom();
    else dockToSide();
  }, [dock, dockToBottom, dockToSide]);

  const setTerminalOpen = useCallback(
    (value: SetStateAction<boolean>) => {
      const next = typeof value === "function" ? value(active) : value;
      if (dock === "side") {
        if (next) openWorkbench("terminal");
        else if (workbenchMode === "terminal") openWorkbench(null);
      } else {
        setBottomOpen(next);
        if (!next) setBottomMaximized(false);
      }
    },
    [active, dock, openWorkbench, workbenchMode],
  );

  const toggleTerminal = useCallback(() => {
    setTerminalOpen((v) => !v);
  }, [setTerminalOpen]);

  const openTerminalTab = useCallback(
    (termId: string) => {
      setFocusTermId(termId);
      if (dock === "side") openWorkbench("terminal");
      else setBottomOpen(true);
    },
    [dock, openWorkbench],
  );

  const closeBottomTerminal = useCallback(() => {
    setBottomOpen(false);
    setBottomMaximized(false);
  }, []);

  const toggleMaximize = useCallback(() => {
    setBottomMaximized((m) => !m);
  }, []);

  const unmaximize = useCallback(() => {
    setBottomMaximized(false);
  }, []);

  const clearFocusTermId = useCallback(() => setFocusTermId(null), []);

  return {
    portalHost,
    dock,
    height,
    setHeight,
    resizing,
    setResizing,
    mounted,
    active,
    visible,
    maximized,
    focusTermId,
    clearFocusTermId,
    setTerminalOpen,
    toggleTerminal,
    openTerminalTab,
    closeBottomTerminal,
    dockToSide,
    toggleDock,
    toggleMaximize,
    unmaximize,
  };
}

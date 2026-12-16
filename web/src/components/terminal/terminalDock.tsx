import { motion } from "motion/react";
import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, type SetStateAction } from "react";
import { unfold } from "../../lib/motion";
import type { WorkbenchMode } from "../workspace/workbench/WorkspaceWorkbenchPane";

export type TerminalDock = "bottom" | "side";

const DOCK_KEY = "oort.terminal.dock";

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
  reduced,
}: {
  host: HTMLDivElement;
  className?: string;
  animateHeight?: "100%" | "auto";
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

  if (animateHeight) {
    return (
      <motion.div
        ref={slotRef}
        className={className}
        initial={false}
        animate={{ height: animateHeight }}
        transition={reduced ? { duration: 0 } : unfold}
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

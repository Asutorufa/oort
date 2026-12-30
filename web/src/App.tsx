import { AnimatePresence } from "motion/react";
import { memo, useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { CommandPalette, type ActiveSessionHandle } from "./components/common/CommandPalette";
import { ShortcutsDialog } from "./components/common/ShortcutsDialog";
import { ExportDialogHost } from "./components/chat/ExportDialog";
import { ShareHost } from "./components/share/ShareHost";
import { CLOSE_POPOVERS } from "./components/ui/Popover";
import { isChatView, isMainView, navigate, useHashRoute, type ChatRoute, type MainView, type SettingsView } from "./hooks/useHashRoute";
import { useSidebarSessions } from "./hooks/useSidebarSessions";
import { useSessionNotifications } from "./hooks/useSessionNotifications";
import { NotificationCenter } from "./components/notifications/NotificationCenter";
import { useNotificationFeed } from "./components/notifications/store";
import { useAttentionTracking } from "./components/notifications/attention";
import { usePrivateChat } from "./lib/privateChat";
import { useViewport } from "./hooks/useViewport";
import { useTheme } from "./theme/ThemeProvider";
import { PagerPane, useAway, useSlide } from "./layout/Pager";
import { Sidebar } from "./layout/Sidebar";
import { SHELL_PAGES } from "./lib/pager";
import { MISSION_FOCUS_SEARCH } from "./lib/missionBoard";
import { useGlobalShortcuts } from "./lib/shortcuts";
import { ChatView } from "./views/ChatView";
import { MissionControlView } from "./views/mission/MissionControlView";
import { LibraryView } from "./views/library/LibraryView";
import { ConnectAppsView } from "./views/apps/ConnectAppsView";
import { BotRosterView } from "./views/bots/BotRosterView";
import { FirstRunChoice } from "./components/onboarding/FirstRunChoice";
import { hydrateUiMode, useSimplified, useUiMode } from "./lib/uiMode";
import { SettingsWorkspace } from "./views/settings/SettingsWorkspace";

// Every change of the shell renders it: the sidebar's list, a slide that ends. Not these pages with it.
const MissionControl = memo(MissionControlView);
const Library = memo(LibraryView);
const ConnectApps = memo(ConnectAppsView);
const BotRoster = memo(BotRosterView);

/**
 * Oort shell: the conversation sidebar and the chat, with settings as a full-viewport page below
 * them: opening it slides the whole shell out to the top.
 * The route lives in the URL hash. The chat stays mounted underneath settings, so the stream,
 * scroll position and unsent draft survive a visit.
 */
export function App() {
  const { view, id } = useHashRoute();
  const missionOpen = view === "mission";
  const mainView = isMainView(view) ? view : null;
  const settingsOpen = !isChatView(view) && !mainView;
  const simplified = useSimplified();
  useEffect(() => void hydrateUiMode(), []);
  // My Bots and Connect My Apps belong to Everyday: switching to Workbench there goes back to the chat.
  const { mode: uiMode } = useUiMode();
  const lastMode = useRef(uiMode);
  useEffect(() => {
    const was = lastMode.current;
    lastMode.current = uiMode;
    if (was === "everyday" && uiMode === "workbench" && (view === "apps" || view === "bots")) navigate("chat");
  }, [uiMode, view]);
  const [paletteOpen, setPaletteOpen] = useState(false);
  const [shortcutsOpen, setShortcutsOpen] = useState(false);
  const [activeSession, setActiveSession] = useState<ActiveSessionHandle | null>(null);
  const [mobileSidebarOpen, setMobileSidebarOpen] = useState(false);
  const [rightPaneOpen, setRightPaneOpen] = useState(false);
  const [workbenchMaximized, setWorkbenchMaximized] = useState(false);
  const { isPhone, isTablet } = useViewport();

  // What to return to: the chat behind settings, and the settings page last looked at.
  const chatId = useRef<string | null>(null);
  // The private chat (#278) stands beside the ordinary one; behind settings it stays as well.
  const privateChat = usePrivateChat();
  const inPrivate = useRef(false);
  if (isChatView(view)) inPrivate.current = view === "private";
  const lastPage = useRef<SettingsView>("general");
  // Settings close back to where they were opened from: the chat, or a main view (My Bots, Apps…).
  const behind = useRef<{ view: ChatRoute | MainView; id: string | null }>({ view: "chat", id: null });
  if (view === "chat") chatId.current = id;
  else if (!isChatView(view) && !isMainView(view)) lastPage.current = view;
  if (isChatView(view) || isMainView(view)) behind.current = { view, id };

  // The shell keeps its page while settings slide over; once hidden, a main view is unmounted.
  const shellView = behind.current.view;
  const shellMain = isMainView(shellView) ? shellView : null;
  const pageAt = shellMain ? SHELL_PAGES.indexOf(shellMain) : 0;
  const slide = useSlide(pageAt, settingsOpen);
  const shell = useRef<HTMLDivElement>(null);
  const chatPane = useRef<HTMLDivElement>(null);
  // A desktop window does not scroll away for its settings.
  const shellGone = useAway(shell, settingsOpen, false, useTheme().theme === "native");
  const chatGone = useAway(chatPane, shellMain !== null, slide.instant);
  const shownMain = shellGone ? null : shellMain;
  // Menus of the chat live in portals and would stay open over the page that covers it.
  useLayoutEffect(() => {
    if (shellMain) window.dispatchEvent(new Event(CLOSE_POPOVERS));
  }, [shellMain]);

  const listed = inPrivate.current ? null : chatId.current;
  const list = useSidebarSessions(listed, simplified);
  const chatOrder = useMemo(() => (list.items ?? []).map((s) => s.id), [list.items]);
  useSessionNotifications(list.items, listed);
  useNotificationFeed();
  useAttentionTracking();

  useEffect(() => {
    if (!isPhone) setMobileSidebarOpen(false);
  }, [isPhone]);

  const closeMobileSidebar = useCallback(() => setMobileSidebarOpen(false), []);
  const openMobileSidebar = useCallback(() => {
    window.dispatchEvent(new Event(CLOSE_POPOVERS));
    setMobileSidebarOpen(true);
  }, []);

  // Optional left-edge swipe gesture on phones to open the off-canvas sidebar drawer.
  useEffect(() => {
    if (!isPhone || mobileSidebarOpen || settingsOpen) return;
    let startX = 0;
    let startY = 0;
    let tracking = false;
    const onStart = (e: TouchEvent) => {
      if (e.touches.length !== 1) return;
      const touch = e.touches[0];
      if (touch.clientX <= 24) {
        startX = touch.clientX;
        startY = touch.clientY;
        tracking = true;
      }
    };
    const onEnd = (e: TouchEvent) => {
      if (!tracking || e.changedTouches.length === 0) return;
      tracking = false;
      const touch = e.changedTouches[0];
      const dx = touch.clientX - startX;
      const dy = Math.abs(touch.clientY - startY);
      if (dx > 52 && dx > dy * 1.4) openMobileSidebar();
    };
    const onCancel = () => {
      tracking = false;
    };
    window.addEventListener("touchstart", onStart, { passive: true });
    window.addEventListener("touchend", onEnd, { passive: true });
    window.addEventListener("touchcancel", onCancel, { passive: true });
    return () => {
      window.removeEventListener("touchstart", onStart);
      window.removeEventListener("touchend", onEnd);
      window.removeEventListener("touchcancel", onCancel);
    };
  }, [isPhone, mobileSidebarOpen, settingsOpen, openMobileSidebar]);

  const openSettings = useCallback(() => {
    setMobileSidebarOpen(false);
    setPaletteOpen(false);
    setShortcutsOpen(false);
    navigate(lastPage.current);
  }, []);
  const closeSettings = useCallback(() => {
    const back = behind.current;
    navigate(back.view, back.view === "chat" ? chatId.current : back.id);
  }, []);

  const openPalette = useCallback(() => {
    setMobileSidebarOpen(false);
    setShortcutsOpen(false);
    window.dispatchEvent(new Event(CLOSE_POPOVERS));
    setPaletteOpen(true);
  }, []);

  const openShortcuts = useCallback(() => {
    setMobileSidebarOpen(false);
    setPaletteOpen(false);
    window.dispatchEvent(new Event(CLOSE_POPOVERS));
    setShortcutsOpen(true);
  }, []);

  // The chat is inert while covered; remember the focused control (the composer) and give it back.
  const focused = useRef<HTMLElement | null>(null);
  // Layout effect: runs before the settings overlay takes focus in its own effect.
  useLayoutEffect(() => {
    const el = shell.current;
    if (!el) return;
    if (settingsOpen) {
      focused.current = el.contains(document.activeElement) ? (document.activeElement as HTMLElement) : null;
      // Menus of the chat live in portals and would otherwise float above settings.
      window.dispatchEvent(new Event(CLOSE_POPOVERS));
      el.inert = true;
    } else {
      el.inert = false;
      focused.current?.focus({ preventScroll: true });
    }
  }, [settingsOpen]);

  const stepSession = useCallback(
    (delta: -1 | 1) => {
      const items = (list.items ?? []).filter((s) => !s.archived);
      if (items.length === 0) return;
      const curIdx = chatId.current && !inPrivate.current ? items.findIndex((s) => s.id === chatId.current) : -1;
      const nextIdx = curIdx < 0 ? 0 : (curIdx + delta + items.length) % items.length;
      if (settingsOpen) closeSettings();
      navigate("chat", items[nextIdx].id);
    },
    [list.items, settingsOpen, closeSettings],
  );

  useGlobalShortcuts({
    commandPalette: () => {
      // On Mission Control the shortcut filters the board (its search box shows the hint).
      if (missionOpen && !paletteOpen) {
        window.dispatchEvent(new Event(MISSION_FOCUS_SEARCH));
        return;
      }
      setMobileSidebarOpen(false);
      setShortcutsOpen(false);
      setPaletteOpen((open) => {
        if (!open) window.dispatchEvent(new Event(CLOSE_POPOVERS));
        return !open;
      });
    },
    newChat: () => {
      setMobileSidebarOpen(false);
      setPaletteOpen(false);
      setShortcutsOpen(false);
      navigate("chat", "new");
    },
    shortcutsHelp: () => {
      if (paletteOpen) return false;
      setMobileSidebarOpen(false);
      setShortcutsOpen((open) => {
        if (!open) window.dispatchEvent(new Event(CLOSE_POPOVERS));
        return !open;
      });
    },
    stopGeneration: () => {
      if (!activeSession?.busy) return false;
      activeSession.stop();
    },
    toggleInspector: () => {
      if (settingsOpen || mainView || !activeSession) return false;
      activeSession.toggleInspector();
    },
    toggleChanges: () => {
      if (settingsOpen || mainView || simplified || !activeSession?.hasWorkspace) return false;
      activeSession.toggleChanges();
    },
    toggleTerminal: () => {
      if (settingsOpen || mainView || simplified || !activeSession?.toggleTerminal) return false;
      activeSession.toggleTerminal();
    },
    toggleSettings: () => {
      setMobileSidebarOpen(false);
      setPaletteOpen(false);
      setShortcutsOpen(false);
      if (settingsOpen) closeSettings();
      else openSettings();
    },
    prevSession: () => {
      if (paletteOpen || shortcutsOpen) return false;
      stepSession(-1);
    },
    nextSession: () => {
      if (paletteOpen || shortcutsOpen) return false;
      stepSession(1);
    },
    closeOverlay: (e) => {
      if (paletteOpen) {
        // Let the Command Palette input handle Esc to pop sub-menus first.
        if (e.target instanceof HTMLElement && e.target.closest(".cmdk-dialog")) return false;
        setPaletteOpen(false);
        return;
      }
      if (shortcutsOpen) {
        setShortcutsOpen(false);
        return;
      }
      if (mobileSidebarOpen) {
        setMobileSidebarOpen(false);
        return;
      }
      if (settingsOpen && !e.defaultPrevented) {
        // An open dropdown or dialog takes Esc first.
        if (!document.querySelector(".pop, .lightbox, .settings .modal-backdrop, .share-host .modal-backdrop")) {
          closeSettings();
          return;
        }
      }
      return false;
    },
  });

  return (
    <>
      <div className="app" ref={shell}>
        <Sidebar
          selected={listed}
          privateActive={view === "private"}
          list={list}
          onOpenSettings={openSettings}
          onOpenPalette={openPalette}
          mobileOpen={mobileSidebarOpen}
          onCloseMobile={closeMobileSidebar}
          // Mission Control wants the board as wide as it can be: the sidebar folds to its 56px rail.
          autoCollapse={shellMain === "mission" || (isTablet && rightPaneOpen) || workbenchMaximized}
          missionActive={shellMain === "mission"}
          // Memory and Routines live in settings but are Everyday destinations too.
          activeView={mainView ?? (view === "memories" || view === "schedules" ? view : null)}
        />
        <main className="view">
          {/* The chat stays mounted: the stream, the scroll position and the draft survive a visit elsewhere. */}
          <div ref={chatPane} className={`view-pane chat-pane ${chatGone ? "gone" : ""}`} inert={shellMain !== null}>
            <ChatView
              selected={inPrivate.current ? privateChat : chatId.current}
              isPrivate={inPrivate.current}
              visible={!settingsOpen && !mainView}
              order={chatOrder}
              onListChanged={list.reload}
              onSessionHandle={setActiveSession}
              onOpenMenu={openMobileSidebar}
              onRightPaneChange={setRightPaneOpen}
              onWorkbenchMaximizeChange={setWorkbenchMaximized}
            />
          </div>
          <AnimatePresence initial={false} custom={slide}>
            {shownMain && (
              <PagerPane key={shownMain} at={pageAt} slide={slide} className="view-pane">
                {shownMain === "mission" && <MissionControl visible onListChanged={list.reload} onOpenMenu={isPhone ? openMobileSidebar : undefined} />}
                {shownMain === "library" && <Library selectedId={behind.current.id} onOpenMenu={isPhone ? openMobileSidebar : undefined} />}
                {shownMain === "apps" && <ConnectApps id={behind.current.id} onOpenMenu={isPhone ? openMobileSidebar : undefined} />}
                {shownMain === "bots" && <BotRoster id={behind.current.id} onOpenMenu={isPhone ? openMobileSidebar : undefined} />}
              </PagerPane>
            )}
          </AnimatePresence>
        </main>
      </div>
      <AnimatePresence initial={false}>{!isChatView(view) && !isMainView(view) && <SettingsWorkspace key="settings" view={view} id={id} onClose={closeSettings} />}</AnimatePresence>
      <FirstRunChoice />
      <AnimatePresence>
        {paletteOpen && (
          <CommandPalette
            key="cmdk"
            sessions={list.items ?? []}
            activeSession={activeSession}
            onClose={() => setPaletteOpen(false)}
            onListChanged={list.reload}
            onOpenSettings={openSettings}
            onOpenShortcuts={openShortcuts}
          />
        )}
      </AnimatePresence>
      <NotificationCenter />
      <AnimatePresence>{shortcutsOpen && <ShortcutsDialog key="shortcuts" onClose={() => setShortcutsOpen(false)} />}</AnimatePresence>
      <ExportDialogHost />
      <ShareHost />
    </>
  );
}

import { AnimatePresence } from "motion/react";
import { animate, motion, useReducedMotion } from "motion/react";
import { lazy, Suspense, useCallback, useEffect, useMemo, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { fadeSlow, unfold } from "../lib/motion";
import { useT } from "../i18n";
import { commands as commandsApi, errorText, providers as providersApi, sessions } from "../api";
import type { ActiveSessionHandle } from "../components/common/CommandPalette";
import { useToast } from "../components/common/Toast";
import type { ApprovalPolicy, CommandInfo, InputRequest, ReasoningEffort, ServerToolConfig, TurnUsage } from "../api/types";
import { supportsWebSearch } from "../api/vendorCatalog";
import { Composer } from "../components/chat/Composer";
import { PROPOSE_PLAN } from "../lib/plan";
import { placeOfRoot, placeOfSession, remoteKind } from "../lib/place";
import { lastPlan } from "../components/chat/PlanTracker";
import { AcpDockControls } from "../components/chat/AcpConfig";
import { QueuedBar } from "../components/chat/QueuedBar";
import { ChatSceneOverlay } from "../components/chat/scene/ChatSceneOverlay";
import { ScrollToBottom } from "../components/chat/ScrollToBottom";
import { Thread, type ThreadHandle } from "../components/chat/Thread";
import { Welcome } from "../components/chat/Welcome";
import { SelectionBar, type SelectionHandlers } from "../components/chat/SelectionActions";
import { useChatSlide } from "../hooks/useChatSlide";
import { paneSliding } from "../lib/paneSlide";
import { useQuoteSelection } from "../hooks/useQuoteSelection";
import { useViewport } from "../hooks/useViewport";
import type { TerminalRoot } from "../components/terminal/TerminalDrawer";
import { TERM_RESIZE_HANDLE_PX, TerminalPortalSlot, useTerminalLayout } from "../components/terminal/terminalDock";
import { MAX_QUOTES, newQuote, withQuotes } from "../lib/quote";
import type { Selected } from "../lib/selectionMarkdown";
import { ErrorBar } from "../components/common";
import { CLOSE_POPOVERS } from "../components/ui/Popover";
import { navigate } from "../hooks/useHashRoute";
import { useOnReturn } from "../hooks/useOnReturn";
import { useResource } from "../hooks/useResource";
import { useSessionStream } from "../hooks/useSessionStream";
import { forgetModelInfo } from "../hooks/useModelInfo";
import { clearModelLists, modelList } from "../lib/modelList";
import { deleteDraft, updateDraft, useDraft } from "../lib/drafts";
import { formatResponse, type WidgetActions } from "../widgets/protocol";
import { CanvasStreamPill } from "../components/canvas/CanvasStreamPill";
import { CanvasOpenContext } from "../components/canvas/context";
import { OfficePreviewContext, type OfficePreview } from "../components/attachments/office/context";
import type { Delivered } from "../components/attachments/deliverables";
import { AcpAuthBanner, ToolLocationContext } from "../components/chat/AcpPhase3Chat";
import { AcpSessionsDialog } from "../components/chat/AcpSessionsDialog";
import { acpCan, isAuthRequired } from "../api/acp";
import { SessionGoalBar } from "../components/chat/SessionGoalBar";
import { ForkLineageBar } from "../components/chat/ForkLineageBar";
import { download, openExportDialog } from "../components/chat/ExportDialog";
import {
  beginCanvasResize,
  commandError,
  commandMessage,
  NO_PROVIDERS,
  NO_SESSIONS,
  shortRoot,
  STATUS,
} from "./chatViewHelpers";
import { useSessionProjectAndBranches } from "../hooks/useSessionProjectAndBranches";
import { ChatHeader } from "./ChatHeader";
import { ChatLoading } from "./ChatLoading";
import { useSessionWork } from "./useSessionWork";
import { useRefreshPrefix } from "../components/chat/RefreshPrefix";
import { PlanReviewContext } from "../components/chat/plan/context";
import { ModelPicker } from "../components/chat/ModelPicker";
import { PrivateBar } from "../components/chat/PrivateBar";
import { closePrivateChat, isPrivateSession } from "../lib/privateChat";
import { useSiblingChats } from "./useSiblingChats";
import { HandoffBar } from "../components/chat/handoff/HandoffBar";
import { HandoffPeersContext } from "../components/chat/handoff/context";
import { PluginUiContext, usePluginUiState } from "../components/chat/plugins/context";
import { RunBanner, WriteBackCard } from "../components/chat/automation/cards";
import { automationPlaceholder } from "../components/chat/automation/useAutomationRead";
import { useSessionAttention } from "../components/notifications/attention";
import { ChatSidePanes } from "./ChatSidePanes";
import { useChatCanvas } from "./useChatCanvas";
import { useChatLibrary } from "./useChatLibrary";
import { LibraryLinkContext } from "./library/LibraryLinkContext";
import { useSimplified } from "../lib/uiMode";
import type { WorkbenchMode } from "../components/workspace/workbench/WorkspaceWorkbenchPane";
import { useGitChangesCount } from "../components/workspace/workbench/useGitChangesCount";
import { loadSize, saveSize, SIZE_KEYS } from "../components/workspace/workbench/workbenchPrefs";
import { AccentScope } from "../theme/ThemeProvider";
const TerminalDrawer = lazy(() => import("../components/terminal/TerminalDrawer"));
let pendingBranchJump: { sessionId: string; seq: number } | null = null;
export function ChatView({
  selected: wanted, isPrivate: wantsPrivate, visible, order, onListChanged, onSessionHandle, onOpenMenu, onRightPaneChange, onWorkbenchMaximizeChange,
}: {
  selected: string | null;
  /** The private chat (#278) of this tab: `selected`, or a new one. */
  isPrivate: boolean;
  /** False while settings cover the chat; turning true again reloads what settings may have changed. */
  visible: boolean;
  /** The chats of the sidebar, top to bottom. */
  order: readonly string[];
  onListChanged: () => void;
  onSessionHandle?: (handle: ActiveSessionHandle | null) => void;
  onOpenMenu?: () => void;
  onRightPaneChange?: (open: boolean) => void;
  onWorkbenchMaximizeChange?: (maximized: boolean) => void;
}) {
  // The same conversation goes on in a chat just made here, or in another branch: no sliding away.
  const created = useRef<string | null>(null);
  const goesOn = wanted !== null && (created.current === wanted || pendingBranchJump?.sessionId === wanted);
  // Another chat picked on another page: it slides in with this page, and must not slide within it too.
  const seen = useRef(visible);
  const { id: selected, isPrivate } = useChatSlide({ id: wanted, isPrivate: wantsPrivate }, order, !visible || !seen.current || goesOn);
  useEffect(() => void (seen.current = visible), [visible]);
  useEffect(() => {
    if (created.current === selected) created.current = null; // Only the first time.
    if (!selected || selected === "new") {
      onSessionHandle?.(null);
      onRightPaneChange?.(false);
      onWorkbenchMaximizeChange?.(false);
    }
  }, [selected, onSessionHandle, onRightPaneChange, onWorkbenchMaximizeChange]);

  if (!selected || selected === "new") {
    return <Welcome key={String(isPrivate)} isPrivate={isPrivate} visible={visible} onOpenMenu={onOpenMenu} onCreated={(id) => { created.current = id; onListChanged(); navigate("chat", id); }} />;
  }
  return (
    <Session
      key={selected} id={selected} visible={visible}
      onListChanged={onListChanged} onSessionHandle={onSessionHandle}
      onOpenMenu={onOpenMenu} onRightPaneChange={onRightPaneChange}
      onWorkbenchMaximizeChange={onWorkbenchMaximizeChange}
    />
  );
}

function Session({
  id, visible, onListChanged, onSessionHandle, onOpenMenu, onRightPaneChange, onWorkbenchMaximizeChange,
}: {
  id: string;
  visible: boolean;
  onListChanged: () => void;
  onSessionHandle?: (handle: ActiveSessionHandle | null) => void;
  onOpenMenu?: () => void;
  onRightPaneChange?: (open: boolean) => void;
  onWorkbenchMaximizeChange?: (maximized: boolean) => void;
}) {
  const toast = useToast();
  const t = useT();
  /** A private chat is gone: the page offers a new one. */
  const leavePrivate = () => {
    deleteDraft(id);
    if (closePrivateChat(id)) toast(t("private.erased"));
  };
  const { detail, live, log, conn, error: loadError, refresh, loadOlder, toolTimes, subagents, plan, planDeltaIds, planStreaming, queued, sessionTerminals } = useSessionStream(
    id,
    () => {
      deleteDraft(id);
      if (isPrivateSession(id)) return leavePrivate();
      onListChanged();
      navigate("chat");
    },
    (outcome) => toast(t(outcome === "done" ? "ctx.compactDone" : "ctx.compactSkipped")),
  );
  const commandList = useResource(commandsApi.list);
  const childList = useResource(() => sessions.children(id));
  const [models, setModels] = useState<string[] | "failed">([]);
  const reduced = useReducedMotion();
  const [trace, setTrace] = useState<string | null>(null);
  // Children appear as subagents start; refresh their list when one is new.
  const knownChildren = Object.values(subagents).map((s) => s.subSessionId).join(",");
  const reloadChildren = childList.reload;
  useEffect(() => {
    reloadChildren();
  }, [knownChildren, detail?.history.total_count, reloadChildren]);
  const [error, setError] = useState<string | null>(null);
  const [acpSessionsOpen, setAcpSessionsOpen] = useState(false);
  // Pick up the automatic retry when it fires (its events start a new loop on the server).
  const retryAt = detail?.last_error?.retry_at ?? null;
  useEffect(() => {
    if (retryAt == null) return;
    const timer = window.setTimeout(refresh, Math.max(0, retryAt - Date.now()) + 800);
    return () => window.clearTimeout(timer);
  }, [retryAt, refresh]);
  // Models of this chat's provider, for switching (cached per provider for the page's life).
  const providerId = detail?.settings.provider_id ?? null;
  useEffect(() => {
    if (!providerId) return;
    let active = true;
    modelList(providerId)
      .then((m) => active && setModels(m))
      .catch(() => active && setModels("failed"));
    return () => {
      active = false;
    };
  }, [providerId]);
  const providerList = useResource(() => providersApi.list());
  const { project, branchesResp, branchPoints } = useSessionProjectAndBranches(id, detail?.lineage.project_id ?? null, detail?.raw.length ?? 0);

  // Preserve scroll position around fork_point_seq after switching sibling branches.
  useEffect(() => {
    if (!detail || !pendingBranchJump || pendingBranchJump.sessionId !== id) return;
    const seq = pendingBranchJump.seq;
    pendingBranchJump = null;
    requestAnimationFrame(() => {
      thread.current?.jumpToSeq(seq);
    });
  }, [detail, id]);

  const reloadCommands = commandList.reload;
  const sessionProvider = providerList.data?.find((p) => p.id === providerId);
  const reloadProviders = providerList.reload;
  useOnReturn(visible, () => {
    reloadCommands();
    reloadProviders();
    refresh();
    clearModelLists();
    forgetModelInfo();
    if (providerId) modelList(providerId).then(setModels, () => setModels("failed"));
  });
  const { isPhone, isTablet, isCoarse } = useViewport();
  const [inspector, setInspector] = useState(false);
  const [workbenchMode, setWorkbenchMode] = useState<WorkbenchMode | null>(null);
  const [workbenchMaximized, setWorkbenchMaximized] = useState(false);
  /** An Office deliverable previewed beside the chat; it shares the right-hand slot. */
  const [officeFile, setOfficeFile] = useState<Delivered | null>(null);
  // Header "Changes" count: the primary root's Git status (the Git pane refreshes it while open).
  const [gitChangesCount, setChangesCount, gitBranch, reloadGit] = useGitChangesCount(
    id,
    !!(detail?.lineage.workspace_root || detail?.lineage.project_id),
    detail?.history.total_count ?? 0,
  );
  const changesCount = gitChangesCount ?? 0;
  const [planOpen, setPlanOpen] = useState(false);
  const {
    canvasOpen, setCanvasOpen, canvasMaximized, setCanvasMaximized, canvasHintDocId, setCanvasHintDocId,
    activeCanvasId, activeCanvasVersion, adhocCanvas, canvases, canvasContent,
    closeCanvas, openCanvasDoc, openCodeInCanvas, openWorkspaceFileInCanvas, openLocation, workbenchFileRequest,
  } = useChatCanvas({ id, detail, steps: live.steps, isPhone, isTablet, toast, setInspector, setWorkbenchMode });
  const {
    libraryOpen, setLibraryOpen, libraryMaximized, setLibraryMaximized, libraryItemId, libraryItem, libraryTree, libraryScrollTarget,
    openLibraryItem, openLibraryLink, closeLibrary, createAndOpenLibraryNote,
    handleLibraryUpdated, handleLibraryDeleted, handleMoveLibraryItem,
  } = useChatLibrary({
    id, detail, steps: live.steps, finishedTools: live.finishedTools, isPhone, isTablet, toast, setCanvasOpen, setInspector, setWorkbenchMode,
  });
  // Width of the side pane (Workspace / Canvas / Library share the slot), remembered across reloads.
  const [canvasWidthPct, setCanvasWidthPct] = useState(() => loadSize(SIZE_KEYS.sidePanePct, 50, 30, 72));
  const [resizingCanvas, setResizingCanvas] = useState(false);
  const chatRootRef = useRef<HTMLDivElement>(null);
  const [bgTasksOpen, setBgTasksOpen] = useState(false);
  const [bgTaskCount, setBgTaskCount] = useState(0);
  const bgTaskCountRef = useRef(0);

  // Inform App shell whenever a right-hand pane opens so tablet sidebar can auto-collapse.
  useEffect(() => {
    onRightPaneChange?.(canvasOpen || libraryOpen || inspector || workbenchMode !== null || officeFile !== null);
  }, [canvasOpen, libraryOpen, inspector, workbenchMode, officeFile, onRightPaneChange]);

  // Any other pane takes the right-hand slot from the Office preview.
  useEffect(() => {
    if (canvasOpen || libraryOpen || inspector || workbenchMode !== null) setOfficeFile(null);
  }, [canvasOpen, libraryOpen, inspector, workbenchMode]);
  useEffect(() => {
    if (canvasOpen) setLibraryOpen(false);
  }, [canvasOpen, setLibraryOpen]);
  const openWorkbench = useCallback((mode: WorkbenchMode | null) => {
    setWorkbenchMode(mode);
    if (mode !== null) {
      setInspector(false);
      setCanvasOpen(false);
      setLibraryOpen(false);
    } else {
      setWorkbenchMaximized(false);
    }
  }, [setCanvasOpen, setLibraryOpen]);

  useEffect(() => {
    return () => {
      onRightPaneChange?.(false);
      onWorkbenchMaximizeChange?.(false);
    };
  }, [onRightPaneChange, onWorkbenchMaximizeChange]);

  const [inspect, setInspect] = useState<TurnUsage | null>(null);
  const [title, setTitle] = useState<string | null>(null);
  // A new title (generated or renamed) fades into the header and reaches the sidebar at once.
  const titleRef = useRef<HTMLInputElement>(null);
  const shownTitle = useRef<string | undefined>(undefined);
  const savedTitle = detail?.title;
  useEffect(() => {
    if (savedTitle === undefined) return;
    if (shownTitle.current !== undefined && shownTitle.current !== savedTitle) {
      if (titleRef.current) animate(titleRef.current, { opacity: [0.2, 1] }, fadeSlow);
      onListChanged();
    }
    shownTitle.current = savedTitle;
  }, [savedTitle, onListChanged]);

  const [pendingAction, setPendingAction] = useState<"sending" | "approving" | null>(null);
  const [sent, setSent] = useState(0);
  const send = useCallback(
    async (input: InputRequest) => {
      // The composer holds its draft itself; this covers widgets and selection actions.
      if (live.compacting && (input.type === "steer" || input.type === "interrupt")) {
        toast(t("ctx.compactingPlaceholder"), "error");
        throw new Error("compacting");
      }
      const kind = input.type === "approval" ? "approving" : input.type === "steer" || input.type === "interrupt" ? "sending" : null;
      const timer = kind ? window.setTimeout(() => setPendingAction(kind), 150) : undefined;
      try {
        await sessions.input(id, input);
        if (kind === "sending") setSent((n) => n + 1);
        setError(null);
      } catch (e) {
        setError(errorText(e));
        throw e;
      } finally {
        if (timer !== undefined) window.clearTimeout(timer);
        if (kind) setPendingAction(null);
      }
    },
    [id, live.compacting, toast, t],
  );
  const actions: WidgetActions = useMemo(
    () => ({
      respond: (callId, type, payload) => send({ type: "steer", text: formatResponse(callId, type, payload) }),
      prompt: (text) => send({ type: "steer", text }),
      compact: () => send({ type: "compact" }),
      approve: (callId) => send({ type: "approval", call_id: callId, decision: "approve" }),
      deny: (callId, reason) => send({ type: "approval", call_id: callId, decision: "deny", reason }),
    }),
    [send],
  );
  /** Returns whether the change was saved (errors are shown in the bar). */
  const patch = useCallback(
    async (req: {
      title?: string;
      approval_policy?: ApprovalPolicy;
      reasoning_effort?: ReasoningEffort;
      model?: string;
      enabled_server_tools?: ServerToolConfig;
      acp_mode?: string;
      acp_config?: Record<string, string | boolean>;
    }) => {
      try {
        await sessions.patch(id, req);
        await refresh();
        onListChanged();
        return true;
      } catch (e) {
        setError(errorText(e));
        return false;
      }
    },
    [id, refresh, onListChanged],
  );

  const hasWorkbench = Boolean(detail?.lineage.workspace_root || detail?.lineage.project_id);
  const isWorkbenchMaximized = !isPhone && workbenchMaximized && workbenchMode !== null && hasWorkbench && !canvasOpen && !libraryOpen;
  useEffect(() => {
    onWorkbenchMaximizeChange?.(isWorkbenchMaximized);
  }, [isWorkbenchMaximized, onWorkbenchMaximizeChange]);
  const term = useTerminalLayout({
    sessionId: id,
    isPhone,
    hasWorkbench,
    workbenchMode,
    openWorkbench,
    canvasOpen,
    isWorkbenchMaximized,
  });
  // A maximized pane hides the chat, whose menus live in portals and would float above the pane.
  const chatHidden = isWorkbenchMaximized || term.maximized;
  useEffect(() => {
    if (chatHidden) window.dispatchEvent(new Event(CLOSE_POPOVERS));
  }, [chatHidden]);
  const openInspector = useCallback(
    (next: boolean) => {
      if (hasWorkbench) {
        if (next) {
          openWorkbench("inspect");
        } else {
          setWorkbenchMode((cur) => (cur === "inspect" ? null : cur));
          setTrace(null);
        }
        return;
      }
      setInspector(next);
      if (next) {
        setCanvasOpen(false);
        setLibraryOpen(false);
      }
    },
    [hasWorkbench, openWorkbench, setCanvasOpen, setLibraryOpen],
  );
  const inspectorOpen = hasWorkbench ? workbenchMode === "inspect" : inspector;
  // Everyday Mode (#255) hides the developer panes: close the ones left open.
  const simplified = useSimplified();
  const { closeBottomTerminal } = term;
  useEffect(() => {
    if (!simplified) return;
    setWorkbenchMode((cur) => (cur === null || cur === "inspect" ? cur : null));
    closeBottomTerminal();
  }, [simplified, id, closeBottomTerminal]);

  const toggleOfficePreview = useCallback(
    (file: Delivered) => {
      if (officeFile?.attachment_id === file.attachment_id) {
        setOfficeFile(null);
        return;
      }
      closeCanvas();
      setLibraryOpen(false);
      setInspector(false);
      setOfficeFile(file);
    },
    [officeFile, closeCanvas, setLibraryOpen],
  );
  const officePreview = useMemo<OfficePreview>(
    () => ({ toggle: toggleOfficePreview, activeId: officeFile?.attachment_id ?? null }),
    [toggleOfficePreview, officeFile],
  );
  const closeOfficePreview = useCallback(() => setOfficeFile(null), []);
  const clearRightSlot = useCallback(() => {
    closeCanvas();
    setLibraryOpen(false);
    setInspector(false);
    setWorkbenchMode(null);
    setOfficeFile(null);
  }, [closeCanvas, setLibraryOpen]);
  const pluginUi = usePluginUiState(id, detail?.history.total_count, clearRightSlot);
  const pluginTarget = canvasOpen || libraryOpen || inspector || workbenchMode !== null || officeFile !== null ? null : pluginUi.target;
  // Opening the chat (or coming back to it) reads its notifications and unattended run.
  useSessionAttention(
    visible && detail ? detail.id : null,
    !!detail?.automation?.unread && detail.automation.status !== "running",
    onListChanged,
  );

  // Saved once a drag ends (not on every pointer move).
  useEffect(() => {
    if (!resizingCanvas) saveSize(SIZE_KEYS.sidePanePct, canvasWidthPct);
  }, [resizingCanvas, canvasWidthPct]);

  const startCanvasResize = useCallback(
    (e: React.PointerEvent<HTMLDivElement>) =>
      beginCanvasResize(
        e, chatRootRef.current, setResizingCanvas, setCanvasWidthPct,
        workbenchMode !== null && !canvasOpen && !isPhone ? () => setWorkbenchMaximized(true) : undefined,
      ),
    [workbenchMode, canvasOpen, isPhone],
  );

  const handleBgTaskCount = useCallback((count: number) => {
    bgTaskCountRef.current = count;
    setBgTaskCount(count);
  }, []);

  // Selection quoting. The queued quotes are part of this chat's draft.
  const main = useRef<HTMLDivElement>(null);
  const touch = isCoarse;
  const { selected, clear: clearSelection } = useQuoteSelection(main, visible && !!detail, touch);
  const { quotes } = useDraft(id);
  const [focusSignal, setFocusSignal] = useState(0);
  const thread = useRef<ThreadHandle>(null);
  const [away, setAway] = useState(false);
  const [side, setSide] = useState<{ key: number; selected: Selected } | null>(null);
  const closeSide = useCallback(() => setSide(null), []);
  useEffect(() => {
    if (!visible) setSide(null);
  }, [visible]);

  const addQuote = (text: string) => {
    if (quotes.length >= MAX_QUOTES) return toast(t("quote.limit", { max: MAX_QUOTES }), "error");
    setWorkbenchMaximized(false);
    updateDraft(id, (d) => ({ quotes: [...d.quotes, newQuote(text)] }));
    // After the button press that got here has finished.
    requestAnimationFrame(() => setFocusSignal((n) => n + 1));
  };
  const takesInput = !!detail && detail.status !== "halted";
  const selectionHandlers: SelectionHandlers = {
    onQuote: takesInput
      ? (s) => {
          addQuote(s.text);
          clearSelection();
        }
      : undefined,
    // While the agent works this is a steer, like anything else sent then.
    onExplain: takesInput
      ? (s) => {
          clearSelection();
          void send({ type: "steer", text: withQuotes([s], t("quote.explainPrompt")) }).catch(() => {});
        }
      : undefined,
    onSideAsk: (s) => {
      clearSelection();
      setSide((cur) => ({ key: (cur?.key ?? 0) + 1, selected: s }));
    },
  };

  const hasWorkspace = !!detail?.lineage.workspace_root;
  const canTerminal = hasWorkspace || !!detail?.lineage.project_id;
  const workspaceRoot = detail?.lineage.workspace_root ?? null;
  const workspaceKind = remoteKind(detail ? placeOfSession(detail.lineage) : "");
  const terminalRoots = useMemo<TerminalRoot[]>(() => {
    if (project && project.roots.length > 0) {
      return [...project.roots]
        .sort((a, b) => Number(b.is_primary) - Number(a.is_primary) || a.sort_order - b.sort_order)
        .map((r) => ({ alias: r.alias, label: `${r.alias} · ${shortRoot(r.path)}`, remote: remoteKind(placeOfRoot(r)) }));
    }
    return workspaceRoot ? [{ alias: "", label: shortRoot(workspaceRoot), remote: workspaceKind }] : [];
  }, [project, workspaceRoot, workspaceKind]);
  const failed = !!detail?.last_error;
  const busy = detail?.status === "running" && !failed;
  const currentModel = detail?.model ?? "";

  const refreshPrefix = useRefreshPrefix(detail, refresh);
  // Expose active session controls to the global command palette and shortcut handler.
  useEffect(() => {
    if (!onSessionHandle) return;
    if (!detail) {
      onSessionHandle(null);
      return;
    }
    onSessionHandle({
      sessionId: id,
      providerId,
      currentModel,
      busy,
      hasWorkspace,
      inspectorOpen,
      changesOpen: workbenchMode === "git",
      bgTasksOpen,
      terminalOpen: term.active,
      toggleTerminal: canTerminal ? term.toggleTerminal : undefined,
      toggleInspector: () => openInspector(!inspectorOpen),
      toggleChanges: () => {
        if (hasWorkspace || detail?.lineage.project_id) openWorkbench(workbenchMode === "git" ? null : "git");
      },
      toggleBgTasks: () => {
        if (!hasWorkspace || bgTaskCountRef.current === 0) {
          toast(t("cmdk.noBgTasks"));
          return;
        }
        setBgTasksOpen((v) => !v);
      },
      refreshPrefix: refreshPrefix.ask,
      compact: () => {
        void send({ type: "compact" }).catch(() => {});
      },
      stop: () => {
        void sessions.cancel(id).catch((e) => setError(errorText(e)));
      },
      switchModel: async (m: string) => {
        if (await patch({ model: m })) toast(t("composer.modelSwitched", { model: m }));
      },
    });
  }, [onSessionHandle, detail, id, providerId, currentModel, busy, hasWorkspace, canTerminal, term.active, term.toggleTerminal, inspectorOpen, workbenchMode, bgTasksOpen, openInspector, openWorkbench, send, patch, toast, t, refreshPrefix.ask]);

  useEffect(() => {
    return () => {
      onSessionHandle?.(null);
    };
  }, [onSessionHandle]);

  const runCommand = async (name: string, args: string) => {
    try {
      const r = await commandsApi.run(name, id, args);
      toast(commandMessage(t, r.message));
      if (r.effect.download) download(r.effect.download);
      if (r.effect.export_dialog && id) openExportDialog(id, detail?.title ?? "");
      if (r.effect.navigate_session) {
        onListChanged();
        navigate("chat", r.effect.navigate_session);
      }
      refresh();
    } catch (e) {
      toast(commandError(t, errorText(e)), "error");
      throw e;
    }
  };

  const { continueSideAsk, startWithMcp } = useSiblingChats(detail, onListChanged, setError);
  const planSteps = useMemo(() => plan ?? (detail && (lastPlan(detail.raw) ?? detail.plan)), [plan, detail]);
  const work = useSessionWork({ id, detail, planSteps, send, refresh, onListChanged, openFile: openLocation, refreshPrefix });

  const [showLoading, setShowLoading] = useState(false);
  useEffect(() => {
    if (detail || loadError) {
      setShowLoading(false);
      return;
    }
    const timer = window.setTimeout(() => setShowLoading(true), 180);
    return () => window.clearTimeout(timer);
  }, [detail, loadError]);

  if (!detail) return <ChatLoading message={loadError ?? (showLoading ? t("common.loading") : null)} onOpenMenu={onOpenMenu} />;
  const statusKey = failed ? (detail.last_error?.retry_at ? "status.retryPending" : "status.error") : STATUS[detail.status];
  const status = statusKey ? t(statusKey) : "";
  // A chat driven by an external ACP agent (#118): the agent's slash commands are sent to it as
  // text; native-only controls (model, thinking, compaction, branches) are hidden.
  const acpView = detail.acp;
  const acpCommands: CommandInfo[] = (acpView?.commands ?? []).map((c) => ({
    name: c.name,
    kind: "command",
    description: c.description,
    argument_hint: c.input?.hint ?? null,
    subagent: false,
    needs_session: true,
    agent: true,
  }));
  const composerCommands = acpView
    ? [...acpCommands, ...[...(commandList.data ?? []), ...work.commands].filter((c) => c.kind === "command" && c.name !== "compact" && !acpCommands.some((a) => a.name === c.name))]
    : [...(commandList.data ?? []), ...work.commands];
  const composerCommand = async (name: string, args: string) => {
    if (acpCommands.some((c) => c.name === name)) return send({ type: "steer", text: `/${name}${args ? ` ${args}` : ""}` });
    if (await work.command(name, args)) return;
    return runCommand(name, args);
  };

  // Header (#chat-header): the status leads the context row; ACP session actions sit beside it.
  const branchCount = detail.branch_count ?? branchesResp?.total_branches ?? 1;
  const hasCanvas = canvases.length > 0 || canvasOpen;
  const toggleCanvas = () => {
    if (canvasOpen) {
      closeCanvas();
    } else if (adhocCanvas) {
      setCanvasHintDocId(null);
      setInspector(false);
      setCanvasOpen(true);
    } else if (canvases.length > 0) {
      openCanvasDoc(activeCanvasId ?? canvases[canvases.length - 1].id);
    }
  };
  return (
    // Keep the outer floating canvas card rock-steady so switching chats never flashes the shell behind it;
    // animate only the inner conversation body gliding in.
    <LibraryLinkContext.Provider value={openLibraryLink}>
    <AccentScope accent={detail.bot?.accent} ref={chatRootRef} className={isWorkbenchMaximized ? "chat workbench-maximized" : "chat"}>
      <div className="chat-col">
      <motion.div
        className="chat-main" ref={main} initial={false}
        animate={isWorkbenchMaximized
          ? { opacity: 1, marginRight: 0, borderWidth: 0, transitionEnd: { visibility: "hidden" } }
          : term.maximized
            ? { opacity: 1, marginRight: isPhone ? 0 : 8, borderWidth: 0, transitionEnd: { visibility: "hidden" } }
            : { opacity: 1, marginRight: isPhone ? 0 : 8, borderWidth: isPhone ? 0 : 1, visibility: "visible" }}
        transition={reduced || resizingCanvas ? { duration: 0 } : unfold}
        style={isWorkbenchMaximized || term.maximized ? { pointerEvents: "none" } : undefined}
        aria-hidden={isWorkbenchMaximized || term.maximized || undefined}
      >
        {conn !== "open" && (
          <div className="conn-banner" role="status">
            <span className="ctx-dot" />
            <span>{conn === "connecting" ? t("status.connecting") : t("status.reconnecting")}</span>
          </div>
        )}
        <ChatHeader
          id={id} detail={detail} project={project} branchCount={branchCount}
          status={status} failed={failed} hasWorkspace={hasWorkspace} canTerminal={canTerminal}
          planSteps={planSteps} planStreaming={planStreaming} planDeltaIds={planDeltaIds} isPhone={isPhone}
          title={title} setTitle={setTitle} titleRef={titleRef} thread={thread}
          patch={patch} refresh={refresh} onListChanged={onListChanged} onOpenMenu={onOpenMenu}
          planOpen={planOpen} setPlanOpen={setPlanOpen}
          bgTasksOpen={bgTasksOpen} setBgTasksOpen={setBgTasksOpen} bgTaskCount={bgTaskCount} handleBgTaskCount={handleBgTaskCount}
          changesCount={gitChangesCount} gitBranch={gitBranch} reloadGit={reloadGit}
          workbenchMode={workbenchMode} openWorkbench={openWorkbench}
          canvases={canvases} hasCanvas={hasCanvas} canvasOpen={canvasOpen} toggleCanvas={toggleCanvas}
          libraryOpen={libraryOpen} libraryItemId={libraryItemId}
          onOpenLibraryItem={openLibraryItem} onNewLibraryNote={(sectionId) => void createAndOpenLibraryNote(sectionId)} onCloseLibrary={closeLibrary}
          terminalOpen={term.active} setTerminalOpen={term.setTerminalOpen}
          inspector={inspectorOpen} openInspector={openInspector}
          setAcpSessionsOpen={setAcpSessionsOpen} setError={setError}
          mode={work.mode} onHandOff={work.canHandOff ? work.openHandoff : undefined} onRefreshPrefix={refreshPrefix.ask}
        />
        {detail.ephemeral && <PrivateBar id={id} onEnded={leavePrivate} onError={setError} />}
        {detail.handoff && <HandoffBar detail={detail} view={detail.handoff} isPhone={isPhone} onHandOff={work.openHandoff} onReturn={work.openReturn} onChanged={work.changed} />}
        <SessionGoalBar sessionId={id} acp={acpView} isPhone={isPhone} onUpdated={refresh} />
        <ForkLineageBar
          sessionId={id}
          branchCount={branchCount}
          branchesResp={branchesResp}
          canFork={!detail.ephemeral && Boolean(acpView ? acpCan(acpView, "fork") && acpView.acp_session_id : true)}
          isPhone={isPhone}
          onSwitchBranch={async (targetSessionId, forkPointSeq) => {
            try {
              await sessions.switchBranch(id, targetSessionId);
              pendingBranchJump = { sessionId: targetSessionId, seq: forkPointSeq };
              onListChanged();
              navigate("chat", targetSessionId);
            } catch (e) {
              setError(errorText(e));
            }
          }}
          onForkCurrent={async () => {
            try {
              const forked = await sessions.fork(id, {});
              onListChanged();
              toast(t(acpView ? "acp3.forked" : "thread.forked"));
              navigate("chat", forked.id);
            } catch (e) {
              setError(errorText(e));
            }
          }}
        />
        <ErrorBar error={error} onDismiss={() => setError(null)} />
        {/* The composer dock floats over the thread; the terminal drawer sits below both. */}
        <motion.div
          className="chat-body"
          initial={reduced || paneSliding() ? false : { opacity: 0, y: 8 }}
          animate={{ opacity: 1, y: 0 }}
          transition={reduced ? { duration: 0 } : fadeSlow}
        >
        <CanvasOpenContext.Provider value={openCodeInCanvas}>
        <OfficePreviewContext.Provider value={officePreview}>
        <ToolLocationContext.Provider value={openLocation}>
        <PluginUiContext.Provider value={pluginUi.env}>
        <PlanReviewContext.Provider value={work.planEnv}>
        <HandoffPeersContext.Provider value={work.handoffPeers}>
        {acpView?.agent_id && isAuthRequired(detail.last_error?.message) && (
          <AcpAuthBanner
            agentId={acpView.agent_id}
            onRetry={async () => {
              await sessions.retry(id);
              setError(null);
              refresh();
            }}
          />
        )}
        <Thread
          handle={thread}
          lead={detail.automation && <RunBanner run={detail.automation} runs={pluginUi.runs} />}
          writeBack={detail.automation?.write_back && <WriteBackCard run={detail.automation} onReview={detail.lineage.worktree ? () => openWorkbench("git") : undefined} />}
          pendingAction={pendingAction}
          canvases={canvases}
          activeCanvasId={canvasOpen && !adhocCanvas ? (activeCanvasId ?? canvases[canvases.length - 1]?.id ?? null) : null}
          onOpenCanvas={openCanvasDoc}
          activeLibraryId={libraryOpen ? libraryItemId : null}
          onOpenLibraryItem={openLibraryItem}
          sessionTerminals={sessionTerminals}
          onOpenTerminal={term.openTerminalTab}
          onAway={setAway}
          onQuote={takesInput ? addQuote : undefined}
          onInspect={setInspect}
          detail={detail}
          live={live}
          toolTimes={toolTimes}
          actions={actions}
          subagents={subagents}
          childSessions={childList.data ?? NO_SESSIONS}
          onLoadOlder={loadOlder}
          tracing={inspectorOpen ? trace : null}
          onTrace={(sid) => {
            setTrace(sid);
            openInspector(true);
          }}
          onAnswer={(callId, content) => send({ type: "approval", call_id: callId, decision: "answer", content })}
          onStartWithMcp={startWithMcp}
          onRetry={async () => {
            try {
              await sessions.retry(id);
              setError(null);
              refresh();
            } catch (e) {
              setError(errorText(e));
            }
          }}
          onCancelAutoRetry={async () => {
            await sessions.cancel(id).catch((e) => setError(errorText(e)));
            refresh();
          }}
          onStop={() => sessions.cancel(id).then(() => {}, (e) => setError(errorText(e)))}
          providers={providerList.data ?? NO_PROVIDERS}
          models={models === "failed" ? [] : models}
          branchPoints={branchPoints}
          onEditMessage={acpView ? undefined : async (seq, text, attachmentIds) => {
            try {
              const edited = await sessions.editMessage(id, seq, {
                content: text,
                ...(attachmentIds && attachmentIds.length > 0 ? { attachment_ids: attachmentIds } : {}),
              });
              pendingBranchJump = { sessionId: edited.id, seq };
              onListChanged();
              navigate("chat", edited.id);
            } catch (e) {
              setError(errorText(e));
            }
          }}
          onRegenerate={acpView ? undefined : async (seq, opts) => {
            try {
              const regen = await sessions.regenerateMessage(id, seq, {
                provider: opts?.provider,
                model: opts?.model,
              });
              pendingBranchJump = { sessionId: regen.id, seq };
              onListChanged();
              toast(t("branch.regenerating"));
              navigate("chat", regen.id);
            } catch (e) {
              setError(errorText(e));
            }
          }}
          onSwitchBranch={async (targetSessionId, forkPointSeq) => {
            try {
              await sessions.switchBranch(id, targetSessionId);
              pendingBranchJump = { sessionId: targetSessionId, seq: forkPointSeq };
              onListChanged();
              navigate("chat", targetSessionId);
            } catch (e) {
              setError(errorText(e));
            }
          }}
          onFork={acpView || detail.ephemeral ? undefined : async (upToSeq) => {
            try {
              const forked = await sessions.fork(id, { up_to_seq: upToSeq });
              onListChanged();
              toast(t("thread.forked"));
              navigate("chat", forked.id);
            } catch (e) {
              setError(errorText(e));
            }
          }}
        />
        </HandoffPeersContext.Provider>
        </PlanReviewContext.Provider>
        </PluginUiContext.Provider>
        </ToolLocationContext.Provider>
        </OfficePreviewContext.Provider>
        </CanvasOpenContext.Provider>
        {work.dialogs}
        <AnimatePresence>{acpSessionsOpen && acpView?.agent_id && (
          <AcpSessionsDialog
            key="acp-sessions"
            agentId={acpView.agent_id}
            agentName={acpView.agent_name ?? "ACP agent"}
            cwd={detail.lineage.workspace_root}
            onClose={() => setAcpSessionsOpen(false)}
            onImported={onListChanged}
          />
        )}</AnimatePresence>
        <Composer
          draftKey={id}
          sessionId={id}
          projectId={detail.lineage.project_id ?? null}
          mode={work.mode}
          modeBusy={work.switching}
          onToggleMode={work.planCapable ? work.toggleMode : undefined}
          placeholder={work.mode === "plan" ? t("plan.placeholderPlan") : detail.automation && !busy ? automationPlaceholder(t, detail.automation) : detail.lineage.worktree && !busy ? t("wt.continuePlaceholder", { branch: detail.lineage.worktree.branch }) : undefined}
          workspaceRoot={detail.lineage.worktree?.root_alias === "" ? detail.lineage.worktree.path : detail.lineage.workspace_root}
          projectRoots={project?.roots}
          busy={busy}
          disabled={detail.status === "halted"}
          compacting={live.compacting}
          commands={composerCommands}
          canOpenFiles={detail.can_open_files}
          policy={detail.approval_policy}
          onPolicy={(p) => patch({ approval_policy: p })}
          modelSlot={
            acpView ? (
              <AcpDockControls acp={acpView} onConfig={(cid, value) => patch({ acp_config: { [cid]: value } })} />
            ) : (
              <ModelPicker
                provider={sessionProvider ?? { id: providerId ?? "", name: detail.provider, vendor: detail.provider_vendor, default_model: "" }}
                model={detail.model}
                onModel={async (m) => {
                  const saved = await patch({ model: m });
                  if (saved) toast(t("composer.modelSwitched", { model: m }));
                  return saved;
                }}
                reasoning={detail.reasoning_effort ?? "default"}
                effectiveReasoning={detail.effective_reasoning_effort}
                onReasoning={(r) => patch({ reasoning_effort: r })}
              />
            )
          }
          webSearchSupported={!acpView && supportsWebSearch(detail.provider_vendor, detail.provider)}
          webSearch={!!detail.effective_server_tools?.web_search?.enabled}
          onWebSearch={async (enabled) => {
            const cur = detail.effective_server_tools ?? {};
            const next: ServerToolConfig = {
              ...cur,
              web_search: enabled ? { ...cur.web_search, enabled: true, max_uses: cur.web_search?.max_uses ?? 5 } : null,
            };
            if (await patch({ enabled_server_tools: next })) {
              toast(enabled ? t("composer.webSearchOn") : t("composer.webSearchOff"));
            }
          }}
          onSend={(text, skills, attachment_ids, mentioned_files) => send({ type: "steer", text, attachment_ids, invoked_skills: skills, mentioned_files })}
          onInterrupt={(text, skills, attachment_ids, mentioned_files) => send({ type: "interrupt", text, attachment_ids, invoked_skills: skills, mentioned_files })}
          quotes={quotes}
          onRemoveQuotes={(ids) => updateDraft(id, (d) => ({ quotes: d.quotes.filter((q) => !ids.includes(q.id)) }))}
          onOpenLibraryItem={openLibraryItem}
          focusSignal={focusSignal}
          above={
            <>
              {/* First, so that it floats over the thread and not over the bars below. */}
              <ScrollToBottom show={away} live={busy} onClick={() => thread.current?.toBottom()} />
              <QueuedBar
                queued={queued}
                // An external agent takes messages on its own terms; a native loop holds them for the answer.
                onShowApproval={!detail.acp && detail.pending_approvals.some((a) => a.kind === "approval" || a.call.name === PROPOSE_PLAN) ? () => thread.current?.toPending() : undefined}
              />
              {isPhone && canvasHintDocId && !canvasOpen && (
                <CanvasStreamPill doc={canvases.find((c) => c.id === canvasHintDocId)} onOpen={() => openCanvasDoc(canvasHintDocId)} onClose={() => setCanvasHintDocId(null)} />
              )}
              {touch && <SelectionBar selected={selected} {...selectionHandlers} />}
            </>
          }
          onCommand={composerCommand}
          onStop={() => sessions.cancel(id).catch((e) => setError(errorText(e)))}
        />
        {/* After the composer: it finds it in the page, and lies over it. */}
        <ChatSceneOverlay bot={detail.bot} visible={visible} pending={detail.pending_approvals.length > 0} busy={busy} sent={sent} />
        </motion.div>
      </motion.div>
      {term.dock === "bottom" && term.mounted && (canTerminal || sessionTerminals.length > 0) && (
        <TerminalPortalSlot
          host={term.portalHost}
          className={`term-slot-bottom ${term.maximized ? "maximized" : ""}`}
          animateHeight={
            !term.visible
              ? 0
              : term.maximized
                ? "100%"
                : isPhone
                  ? "auto"
                  : term.height + TERM_RESIZE_HANDLE_PX
          }
          instant={term.resizing}
          reduced={reduced}
        />
      )}
      </div>
      {term.mounted && (canTerminal || sessionTerminals.length > 0) && createPortal(
        <Suspense fallback={null}>
          <TerminalDrawer
            key={id}
            sessionId={id}
            roots={terminalRoots}
            visible={term.visible}
            compact={isPhone}
            touch={isCoarse}
            dockPosition={term.dock}
            onToggleDock={!isPhone && hasWorkbench ? term.toggleDock : undefined}
            height={term.height}
            onHeightChange={term.setHeight}
            resizing={term.resizing}
            onResizingChange={term.setResizing}
            maximized={term.maximized}
            onToggleMaximize={!isPhone && term.dock === "bottom" ? term.toggleMaximize : undefined}
            focusTermId={term.focusTermId}
            onFocusHandled={term.clearFocusTermId}
            liveTerminals={sessionTerminals}
            onClose={term.closeBottomTerminal}
            onSendToChat={(markdown) => {
              if (quotes.length >= MAX_QUOTES) {
                toast(t("quote.limit", { max: MAX_QUOTES }), "error");
                return;
              }
              term.unmaximize();
              setWorkbenchMaximized(false);
              updateDraft(id, (d) => ({ quotes: [...d.quotes, newQuote(markdown)] }));
            }}
          />
        </Suspense>,
        term.portalHost,
      )}
      <ChatSidePanes
        id={id} detail={detail} live={live} log={log} conn={conn} busy={busy}
        hasWorkspace={hasWorkspace} isPhone={isPhone} isTablet={isTablet} canTerminal={canTerminal} reduced={reduced} touch={touch} takesInput={takesInput}
        workbenchMode={workbenchMode} setWorkbenchMode={openWorkbench} workbenchMaximized={isWorkbenchMaximized} setWorkbenchMaximized={setWorkbenchMaximized} changesCount={changesCount} setChangesCount={setChangesCount} workbenchFileRequest={workbenchFileRequest}
        terminalContent={<TerminalPortalSlot host={term.portalHost} className="term-slot-side" />}
        openTerminal={term.dockToSide}
        canvasOpen={canvasOpen} canvasMaximized={canvasMaximized} setCanvasMaximized={setCanvasMaximized}
        canvasWidthPct={canvasWidthPct} resizingCanvas={resizingCanvas} startCanvasResize={startCanvasResize}
        canvases={canvases} canvasContent={canvasContent} activeCanvasId={activeCanvasId} activeCanvasVersion={activeCanvasVersion} adhocCanvas={adhocCanvas}
        openCanvasDoc={openCanvasDoc} openWorkspaceFileInCanvas={openWorkspaceFileInCanvas} closeCanvas={closeCanvas}
        libraryOpen={libraryOpen} libraryMaximized={libraryMaximized} setLibraryMaximized={setLibraryMaximized}
        libraryItem={libraryItem} libraryTree={libraryTree} libraryScrollTarget={libraryScrollTarget}
        onOpenLibraryItem={openLibraryItem} onNewLibraryNote={(sectionId) => void createAndOpenLibraryNote(sectionId)}
        onLibraryUpdated={handleLibraryUpdated} onLibraryDeleted={handleLibraryDeleted}
        onMoveLibraryItem={handleMoveLibraryItem} closeLibrary={closeLibrary}
        onWorktreeChanged={() => {
          void refresh();
          onListChanged();
        }}
        hookRuns={pluginUi.runs} pluginTarget={pluginTarget} closePluginUi={pluginUi.close}
        officeFile={officeFile} closeOfficePreview={closeOfficePreview}
        inspector={inspector} setInspector={setInspector} trace={trace} setTrace={setTrace}
        inspect={inspect} setInspect={setInspect} selected={selected} selectionHandlers={selectionHandlers}
        side={side} closeSide={closeSide} setSide={setSide} addQuote={addQuote}
        continueSideAsk={(selection, answer) => continueSideAsk(selection, answer).finally(closeSide)} send={send} setError={setError} onRefreshPrefix={refreshPrefix.ask}
      />
    </AccentScope>
    </LibraryLinkContext.Provider>
  );
}

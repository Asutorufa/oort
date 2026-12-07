import { animate, AnimatePresence, motion, useReducedMotion } from "motion/react";
import { Fragment, lazy, Suspense, useCallback, useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { fadeSlow, unfold } from "../lib/motion";
import { useT, type Key, type T } from "../i18n";
import { commands as commandsApi, errorText, projects as projectsApi, PROJECTS_CHANGED, providers as providersApi, sessions } from "../api";
import type { ActiveSessionHandle } from "../components/common/CommandPalette";
import { useToast } from "../components/common/Toast";
import type { ApprovalPolicy, BranchPoint, CommandInfo, InputRequest, Project, Provider, ReasoningEffort, ServerToolConfig, SessionBranchesResponse, SessionSummary, ToolResult, TurnUsage } from "../api/types";
import { supportsWebSearch } from "../api/vendorCatalog";
import { Composer } from "../components/chat/Composer";
import { Inspector } from "../components/chat/Inspector";
import { lastPlan, PlanPill } from "../components/chat/PlanTracker";
import { BgTasksPill } from "../components/chat/BgTasksPill";
import { SshHeaderBadge } from "../components/chat/SshHeaderBadge";
import { AcpDockControls } from "../components/chat/AcpConfig";
import { AcpAgentBadge, acpAgentState, AcpModeControls, acpHasModeControls } from "../components/chat/AcpHeader";
import { BottomSheet } from "../components/chat/BottomSheet";
import { QueuedBar } from "../components/chat/QueuedBar";
import { WorkspaceChangesPill } from "../components/chat/WorkspaceChangesPill";
import { WorktreeHeaderPill } from "../components/chat/WorktreeHeaderPill";
import { ScrollToBottom } from "../components/chat/ScrollToBottom";
import { Thread, type ThreadHandle } from "../components/chat/Thread";
import { SessionTurnInspector } from "../components/chat/TurnInspector";
import { Welcome } from "../components/chat/Welcome";
import { SelectionBar, SelectionPopover, type SelectionHandlers } from "../components/chat/SelectionActions";
import { SideAskCard } from "../components/chat/SideAskCard";
import { useQuoteSelection } from "../hooks/useQuoteSelection";
import { clampCanvasWidthPct, useViewport } from "../hooks/useViewport";
import { BotIcon, BranchIcon, ChevronRightIcon, EyeIcon, FolderOpenIcon, HistoryIcon, LayersIcon, MenuIcon, MoreIcon, Spinner, TerminalIcon, XIcon } from "../brand/Icons";
import type { TerminalRoot } from "../components/terminal/TerminalDrawer";
import { formatShortcut, SHORTCUTS } from "../lib/shortcuts";
import { Popover } from "../components/ui";
import { MAX_QUOTES, newQuote, withQuotes } from "../lib/quote";
import type { Selected } from "../lib/selectionMarkdown";
import { Empty, ErrorBar } from "../components/common";
import { navigate } from "../hooks/useHashRoute";
import { useOnReturn } from "../hooks/useOnReturn";
import { useResource } from "../hooks/useResource";
import { useSessionStream } from "../hooks/useSessionStream";
import { clearModelLists, modelList } from "../lib/modelList";
import { deleteDraft, updateDraft, useDraft } from "../lib/drafts";
import { formatResponse, type WidgetActions } from "../widgets/protocol";
import { parsePartialJson } from "../widgets/partialJson";
import { CanvasPane } from "../components/canvas/CanvasPane";
import { CanvasOpenContext, type OpenCodeCanvasArgs } from "../components/canvas/context";
import { OfficePreviewContext, type OfficePreview } from "../components/attachments/office/context";
import type { Delivered } from "../components/attachments/deliverables";
import { AcpAuthBanner, AcpSessionListButton, ToolLocationContext } from "../components/chat/AcpPhase3Chat";
import { AcpSessionsDialog } from "../components/chat/AcpSessionsDialog";
import { acpCan, isAuthRequired } from "../api/acp";
import { deriveCanvases, inferCanvasKindFromPath, type AdhocCanvas } from "../components/canvas/model";

/** Command results arrive in English from the server; shown in the UI language. */
const COMMAND_MESSAGES: Record<string, Key> = {
  "Compaction requested": "cmd.compacted",
  "Approval: run every tool automatically": "cmd.policyAll",
  "Approval: read-only tools run automatically": "cmd.policyReadonly",
  "Approval: ask every time": "cmd.policyAsk",
  Stopped: "cmd.stopped",
  "Nothing was running": "cmd.nothingRunning",
  "Export ready": "cmd.exportReady",
  "New chat started": "cmd.newChat",
};
const commandMessage = (t: T, m: string) => {
  const k = COMMAND_MESSAGES[m.replace(/^✓\s*/, "")];
  return k ? t(k) : m;
};
const commandError = (t: T, m: string) =>
  m.startsWith("/approval takes") ? t("cmd.approvalArgs") : /needs an open conversation/.test(m) ? t("cmd.needsChat") : m;

/** xterm.js is loaded only when a terminal is first opened (#107). */
const TerminalDrawer = lazy(() => import("../components/terminal/TerminalDrawer"));
/** The Office previewers and their parsers are loaded only when a document is first previewed (#59). */
const OfficePreviewPane = lazy(() => import("../components/attachments/office/OfficePreviewPane"));
const TERMINAL_SHORTCUT = formatShortcut(SHORTCUTS.toggleTerminal.combos[0]);

/** `/home/me/x` → `~/x` is not knowable here; keep the last two path segments. */
const shortRoot = (p: string) => {
  const parts = p.replace(/\/+$/, "").split("/");
  return parts.length > 2 ? `…/${parts.slice(-2).join("/")}` : p;
};

const NO_SESSIONS: SessionSummary[] = [];
const NO_PROVIDERS: Provider[] = [];
let pendingBranchJump: { sessionId: string; seq: number } | null = null;

const STATUS: Record<string, Key | null> = { running: null, needs_approval: "status.needsApproval", halted: "status.halted", idle: null };

export function ChatView({
  selected,
  visible,
  onListChanged,
  onSessionHandle,
  onOpenMenu,
  onRightPaneChange,
}: {
  selected: string | null;
  /** False while settings cover the chat; turning true again reloads what settings may have changed. */
  visible: boolean;
  onListChanged: () => void;
  onSessionHandle?: (handle: ActiveSessionHandle | null) => void;
  onOpenMenu?: () => void;
  onRightPaneChange?: (open: boolean) => void;
}) {
  useEffect(() => {
    if (!selected || selected === "new") {
      onSessionHandle?.(null);
      onRightPaneChange?.(false);
    }
  }, [selected, onSessionHandle, onRightPaneChange]);

  if (!selected || selected === "new") {
    return (
      <Welcome
        visible={visible}
        onOpenMenu={onOpenMenu}
        onCreated={(id) => {
          onListChanged();
          navigate("chat", id);
        }}
      />
    );
  }
  return (
    <Session
      key={selected}
      id={selected}
      visible={visible}
      onListChanged={onListChanged}
      onSessionHandle={onSessionHandle}
      onOpenMenu={onOpenMenu}
      onRightPaneChange={onRightPaneChange}
    />
  );
}

function Session({
  id,
  visible,
  onListChanged,
  onSessionHandle,
  onOpenMenu,
  onRightPaneChange,
}: {
  id: string;
  visible: boolean;
  onListChanged: () => void;
  onSessionHandle?: (handle: ActiveSessionHandle | null) => void;
  onOpenMenu?: () => void;
  onRightPaneChange?: (open: boolean) => void;
}) {
  const { detail, live, log, conn, error: loadError, refresh, loadOlder, toolTimes, subagents, plan, queued, sessionTerminals } = useSessionStream(
    id,
    () => {
      deleteDraft(id);
      onListChanged();
      navigate("chat");
    },
    (outcome) => toast(t(outcome === "done" ? "ctx.compactDone" : "ctx.compactSkipped")),
  );
  const commandList = useResource(commandsApi.list);
  const childList = useResource(() => sessions.children(id));
  const [models, setModels] = useState<string[] | "failed">([]);
  const toast = useToast();
  const t = useT();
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
  const [project, setProject] = useState<Project | null>(null);
  const sessionProjectId = detail?.lineage.project_id ?? null;
  useEffect(() => {
    if (!sessionProjectId) {
      setProject(null);
      return;
    }
    let active = true;
    const load = () => {
      projectsApi
        .get(sessionProjectId)
        .then((p) => {
          if (active) setProject(p);
        })
        .catch(() => {
          if (active) setProject(null);
        });
    };
    load();
    window.addEventListener(PROJECTS_CHANGED, load);
    return () => {
      active = false;
      window.removeEventListener(PROJECTS_CHANGED, load);
    };
  }, [sessionProjectId]);
  const [branchesResp, setBranchesResp] = useState<SessionBranchesResponse | null>(null);
  const msgCount = detail?.raw.length ?? 0;
  useEffect(() => {
    let live = true;
    sessions
      .branches(id)
      .then((res) => {
        if (live) setBranchesResp(res);
      })
      .catch(() => {
        if (live) setBranchesResp(null);
      });
    return () => {
      live = false;
    };
  }, [id, msgCount]);

  const branchPoints = useMemo(() => {
    const m = new Map<number, BranchPoint>();
    for (const bp of branchesResp?.branch_points ?? []) {
      m.set(bp.fork_point_seq, bp);
    }
    return m;
  }, [branchesResp]);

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
  const reloadProviders = providerList.reload;
  useOnReturn(visible, () => {
    reloadCommands();
    reloadProviders();
    refresh();
    clearModelLists();
    if (providerId) modelList(providerId).then(setModels, () => setModels("failed"));
  });
  const { isPhone, isTablet, isCoarse } = useViewport();
  const [inspector, setInspector] = useState(false);
  const [changesOpen, setChangesOpen] = useState(false);
  /** An Office deliverable previewed beside the chat; it shares the right-hand slot. */
  const [officeFile, setOfficeFile] = useState<Delivered | null>(null);
  const [changesCount, setChangesCount] = useState(0);
  const [planOpen, setPlanOpen] = useState(false);
  const [headerMoreOpen, setHeaderMoreOpen] = useState(false);
  const [sheetOpen, setSheetOpen] = useState(false);
  const closeSheet = useCallback(() => setSheetOpen(false), []);
  const [forking, setForking] = useState(false);
  const headerMoreRef = useRef<HTMLButtonElement>(null);
  const [canvasOpen, setCanvasOpen] = useState(false);
  const [canvasMaximized, setCanvasMaximized] = useState(false);
  const [canvasHintDocId, setCanvasHintDocId] = useState<string | null>(null);
  const [activeCanvasId, setActiveCanvasId] = useState<string | null>(null);
  const [activeCanvasVersion, setActiveCanvasVersion] = useState<number | null>(null);
  const [adhocCanvas, setAdhocCanvas] = useState<AdhocCanvas | null>(null);
  const [canvasWidthPct, setCanvasWidthPct] = useState(50);
  const [resizingCanvas, setResizingCanvas] = useState(false);
  const chatRootRef = useRef<HTMLDivElement>(null);
  const [bgTasksOpen, setBgTasksOpen] = useState(false);
  const [terminalOpen, setTerminalOpen] = useState(false);
  const [focusTermId, setFocusTermId] = useState<string | null>(null);
  const openTerminalTab = useCallback((termId: string) => {
    setFocusTermId(termId);
    setTerminalOpen(true);
  }, []);
  const [bgTaskCount, setBgTaskCount] = useState(0);
  const bgTaskCountRef = useRef(0);
  const pushedCanvasHistoryRef = useRef(false);

  // Inform App shell whenever a right-hand pane opens so tablet sidebar can auto-collapse.
  useEffect(() => {
    onRightPaneChange?.(canvasOpen || inspector || changesOpen || officeFile !== null);
  }, [canvasOpen, inspector, changesOpen, officeFile, onRightPaneChange]);

  // Any other pane takes the right-hand slot from the Office preview.
  useEffect(() => {
    if (canvasOpen || inspector || changesOpen) setOfficeFile(null);
  }, [canvasOpen, inspector, changesOpen]);

  useEffect(() => {
    return () => onRightPaneChange?.(false);
  }, [onRightPaneChange]);

  useEffect(() => {
    if (!isTablet || !canvasOpen) setCanvasMaximized(false);
  }, [isTablet, canvasOpen]);

  // Integrate phone full-screen Canvas with browser Back button/gesture.
  useEffect(() => {
    if (isPhone && canvasOpen && !pushedCanvasHistoryRef.current) {
      window.history.pushState({ oortCanvas: true }, "");
      pushedCanvasHistoryRef.current = true;
    }
  }, [isPhone, canvasOpen]);

  useEffect(() => {
    const onPopState = () => {
      if (pushedCanvasHistoryRef.current) {
        pushedCanvasHistoryRef.current = false;
        setCanvasOpen(false);
      }
    };
    window.addEventListener("popstate", onPopState);
    return () => window.removeEventListener("popstate", onPopState);
  }, []);

  const closeCanvas = useCallback(() => {
    setCanvasOpen(false);
    if (pushedCanvasHistoryRef.current) {
      pushedCanvasHistoryRef.current = false;
      window.history.back();
    }
  }, []);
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
        refresh();
        onListChanged();
        return true;
      } catch (e) {
        setError(errorText(e));
        return false;
      }
    },
    [id, refresh, onListChanged],
  );


  const toolResults = useMemo(() => {
    const m = new Map<string, ToolResult>();
    for (const msg of detail?.raw ?? []) {
      for (const p of msg.content) {
        if (p.kind === "tool_result") m.set(p.tool_call_id, p);
      }
    }
    return m;
  }, [detail?.raw]);

  const canvases = useMemo(
    () => (detail ? deriveCanvases(detail.raw, live.steps, toolResults, parsePartialJson) : []),
    [detail, live.steps, toolResults],
  );

  // Auto-open Canvas on desktop/tablet when streaming starts; on phones show a non-intrusive pill instead.
  const seenStreamingCallRef = useRef<string | null>(null);
  useEffect(() => {
    for (const doc of canvases) {
      const latest = doc.versions[doc.versions.length - 1];
      if (latest?.streaming && seenStreamingCallRef.current !== latest.callId) {
        seenStreamingCallRef.current = latest.callId;
        setAdhocCanvas(null);
        setActiveCanvasId(doc.id);
        setActiveCanvasVersion(null);
        if (isPhone) {
          setCanvasHintDocId(doc.id);
        } else {
          setInspector(false);
          setChangesOpen(false);
          setCanvasOpen(true);
        }
        break;
      }
    }
  }, [canvases, isPhone]);

  const openCanvasDoc = useCallback((docId: string, version?: number) => {
    setAdhocCanvas(null);
    setActiveCanvasId(docId);
    setActiveCanvasVersion(version ?? null);
    setCanvasHintDocId(null);
    setInspector(false);
    setChangesOpen(false);
    setCanvasOpen(true);
  }, []);

  const openCodeInCanvas = useCallback(
    ({ kind, content, title: customTitle }: OpenCodeCanvasArgs) => {
      setAdhocCanvas({
        source: "codeblock",
        id: `snippet-${kind}`,
        title: customTitle ?? `${kind.toUpperCase()} preview`,
        kind,
        content,
      });
      setInspector(false);
      setChangesOpen(false);
      setCanvasOpen(true);
    },
    [],
  );

  const openWorkspaceFileInCanvas = useCallback(
    async (filePath: string) => {
      const kind = inferCanvasKindFromPath(filePath);
      if (!kind) return;
      try {
        const res = await sessions.readWorkspaceFile(id, filePath);
        const name = filePath.split("/").pop() || filePath;
        setAdhocCanvas({
          source: "workspace",
          id: name.replace(/\.[^.]+$/, "") || "workspace-file",
          title: filePath,
          kind,
          content: res.content,
          path: filePath,
        });
        setInspector(false);
        setChangesOpen(false);
        setCanvasOpen(true);
      } catch (e) {
        toast(errorText(e), "error");
      }
    },
    [id, toast],
  );

  // A tool call location (#126): absolute paths inside the workspace open relative to it.
  const workspaceRootForFiles = detail?.lineage.worktree?.path ?? detail?.lineage.workspace_root ?? null;
  const openLocation = useCallback(
    (path: string) => {
      const root = workspaceRootForFiles?.replace(/\/+$/, "");
      const rel = root && path.startsWith(`${root}/`) ? path.slice(root.length + 1) : path;
      void openWorkspaceFileInCanvas(rel);
    },
    [workspaceRootForFiles, openWorkspaceFileInCanvas],
  );

  const openInspector = useCallback((next: boolean) => {
    setInspector(next);
    if (next) {
      setCanvasOpen(false);
      setChangesOpen(false);
    }
  }, []);

  const openChanges = useCallback((next: boolean) => {
    setChangesOpen(next);
    if (next) {
      setCanvasOpen(false);
      setInspector(false);
    }
  }, []);

  const toggleOfficePreview = useCallback(
    (file: Delivered) => {
      if (officeFile?.attachment_id === file.attachment_id) {
        setOfficeFile(null);
        return;
      }
      closeCanvas();
      setInspector(false);
      setChangesOpen(false);
      setOfficeFile(file);
    },
    [officeFile, closeCanvas],
  );
  const officePreview = useMemo<OfficePreview>(
    () => ({ toggle: toggleOfficePreview, activeId: officeFile?.attachment_id ?? null }),
    [toggleOfficePreview, officeFile],
  );
  const closeOfficePreview = useCallback(() => setOfficeFile(null), []);

  const startCanvasResize = useCallback((e: React.PointerEvent<HTMLDivElement>) => {
    if (e.button !== 0) return;
    e.preventDefault();
    const root = chatRootRef.current;
    if (!root) return;
    setResizingCanvas(true);
    const onMove = (ev: PointerEvent) => {
      const rect = root.getBoundingClientRect();
      if (rect.width <= 0) return;
      const pct = ((rect.right - ev.clientX) / rect.width) * 100;
      setCanvasWidthPct(clampCanvasWidthPct(rect.width, pct));
    };
    const onUp = () => {
      setResizingCanvas(false);
      window.removeEventListener("pointermove", onMove);
      window.removeEventListener("pointerup", onUp);
    };
    window.addEventListener("pointermove", onMove);
    window.addEventListener("pointerup", onUp);
  }, []);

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
  const workspaceSsh = !!detail?.lineage.workspace_ssh_host_id;
  const terminalRoots = useMemo<TerminalRoot[]>(() => {
    if (project && project.roots.length > 0) {
      return [...project.roots]
        .sort((a, b) => Number(b.is_primary) - Number(a.is_primary) || a.sort_order - b.sort_order)
        .map((r) => ({ alias: r.alias, label: `${r.alias} · ${shortRoot(r.path)}`, ssh: !!r.ssh_host_id }));
    }
    return workspaceRoot ? [{ alias: "", label: shortRoot(workspaceRoot), ssh: workspaceSsh }] : [];
  }, [project, workspaceRoot, workspaceSsh]);
  const failed = !!detail?.last_error;
  const busy = detail?.status === "running" && !failed;
  const currentModel = detail?.model ?? "";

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
      inspectorOpen: inspector,
      changesOpen,
      bgTasksOpen,
      terminalOpen,
      toggleTerminal: canTerminal ? () => setTerminalOpen((v) => !v) : undefined,
      toggleInspector: () => openInspector(!inspector),
      toggleChanges: () => {
        if (hasWorkspace) openChanges(!changesOpen);
      },
      toggleBgTasks: () => {
        if (!hasWorkspace || bgTaskCountRef.current === 0) {
          toast(t("cmdk.noBgTasks"));
          return;
        }
        setBgTasksOpen((v) => !v);
      },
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
  }, [onSessionHandle, detail, id, providerId, currentModel, busy, hasWorkspace, canTerminal, terminalOpen, inspector, changesOpen, bgTasksOpen, openInspector, openChanges, send, patch, toast, t]);

  useEffect(() => {
    return () => {
      onSessionHandle?.(null);
    };
  }, [onSessionHandle]);

  const runCommand = async (name: string, args: string) => {
    try {
      const r = await commandsApi.run(name, id, args);
      toast(commandMessage(t, r.message));
      if (r.effect.download) window.location.href = r.effect.download;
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

  /** A new chat like this one, starting from what a side ask explained. */
  const continueSideAsk = async (selection: string, answer: string) => {
    if (!detail) return;
    try {
      const d = await sessions.create({
        provider_id: detail.settings.provider_id,
        model: detail.model,
        mcp_server_ids: detail.settings.mcp_servers.map((b) => b.id),
        builtin_groups: detail.lineage.builtin_groups,
        workspace_root: detail.lineage.workspace_root ?? undefined,
        workspace_ssh_host_id: detail.lineage.workspace_ssh_host_id ?? undefined,
        approval_policy: detail.approval_policy,
        message: withQuotes([newQuote(selection), newQuote(answer)], t("side.followUp")),
      });
      setSide(null);
      onListChanged();
      navigate("chat", d.id);
    } catch (e) {
      setSide(null);
      setError(errorText(e));
    }
  };

  /** A new chat like this one, plus the MCP server just registered. */
  const startWithMcp = async (serverId: string) => {
    if (!detail) return;
    try {
      const d = await sessions.create({
        provider_id: detail.settings.provider_id,
        model: detail.settings.model,
        mcp_server_ids: [...detail.settings.mcp_servers.map((b) => b.id), serverId],
        builtin_groups: detail.lineage.builtin_groups,
        workspace_root: detail.lineage.workspace_root ?? undefined,
        workspace_ssh_host_id: detail.lineage.workspace_ssh_host_id ?? undefined,
        approval_policy: detail.approval_policy,
        title: t("chat.mcpSessionTitle", { title: detail.title || t("chat.newSessionTitle") }),
      });
      onListChanged();
      navigate("chat", d.id);
    } catch (e) {
      setError(errorText(e));
    }
  };

  if (!detail)
    return (
      <div className="chat-loading">
        <header className="chat-top">
          <div className="chat-top-left">
            {onOpenMenu && (
              <button
                type="button"
                className="insp-icon mobile-menu-btn"
                onClick={onOpenMenu}
                aria-label={t("sidebar.openMenu")}
                title={t("sidebar.openMenu")}
              >
                <MenuIcon size={17} />
              </button>
            )}
          </div>
        </header>
        <Empty>{loadError ?? t("common.loading")}</Empty>
      </div>
    );
  const statusKey = failed ? (detail.last_error?.retry_at ? "status.retryPending" : "status.error") : STATUS[detail.status];
  const status = statusKey ? t(statusKey) : "";
  const planSteps = plan ?? lastPlan(detail.raw) ?? detail.plan;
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
    ? [...acpCommands, ...(commandList.data ?? []).filter((c) => c.kind === "command" && c.name !== "compact" && !acpCommands.some((a) => a.name === c.name))]
    : (commandList.data ?? []);
  const composerCommand = async (name: string, args: string) => {
    if (acpCommands.some((c) => c.name === name)) return send({ type: "steer", text: `/${name}${args ? ` ${args}` : ""}` });
    return runCommand(name, args);
  };

  // Header (#chat-header): the status leads the context row; ACP session actions sit beside it.
  const canList = !!acpView && acpCan(acpView, "list") && !!acpView.agent_id;
  const canFork = !!acpView && acpCan(acpView, "fork") && !!acpView.acp_session_id;
  const forkAcp = async () => {
    setForking(true);
    try {
      const forked = await sessions.fork(id, {});
      onListChanged();
      toast(t("acp3.forked"));
      navigate("chat", forked.id);
    } catch (e) {
      setError(errorText(e));
    } finally {
      setForking(false);
    }
  };
  const headStatus: { kind: "running" | "warn" | "danger"; label: string; title?: string; onClick?: () => void } | null = failed
    ? { kind: detail.last_error?.retry_at ? "warn" : "danger", label: status, onClick: () => thread.current?.toBottom() }
    : detail.status === "needs_approval"
      ? { kind: "warn", label: status, title: t("status.jumpToPending"), onClick: () => thread.current?.toPending() }
      : detail.status === "running"
        ? { kind: "running", label: t("status.running"), onClick: () => thread.current?.toBottom() }
        : detail.status === "halted"
          ? { kind: "danger", label: status }
          : null;
  const sshHostIds = [
    ...(detail.lineage.workspace_ssh_host_id ? [detail.lineage.workspace_ssh_host_id] : []),
    ...(project?.roots.flatMap((r) => (r.ssh_host_id ? [r.ssh_host_id] : [])) ?? []),
  ];
  const branchCount = detail.branch_count ?? branchesResp?.total_branches ?? 1;
  // Context row items, grouped: status | workspace and agent | ACP session controls. A bar splits groups, a dot splits items.
  const ctx: { group: "status" | "ws" | "acp"; node: ReactNode }[] = [];
  const push = (group: "status" | "ws" | "acp", node: ReactNode) => ctx.push({ group, node });
  if (headStatus)
    push(
      "status",
      <button type="button" className={`ctx-item ctx-status ${headStatus.kind}`} title={headStatus.title} disabled={!headStatus.onClick} onClick={headStatus.onClick}>
        <span className="ctx-dot" />
        <span>{headStatus.label}</span>
      </button>,
    );
  if (sshHostIds.length > 0) push("ws", <SshHeaderBadge compact hostIds={sshHostIds} />);
  if (project)
    push(
      "ws",
      <button type="button" className="ctx-item" onClick={() => navigate("projects", project.id)} title={project.description ?? project.name}>
        <FolderOpenIcon size={13} />
        <span>{project.name}</span>
        <span className="ctx-muted">· {t("projects.rootCount", { count: project.roots.length })}</span>
      </button>,
    );
  if (detail.lineage.worktree) push("ws", <WorktreeHeaderPill worktree={detail.lineage.worktree} compact onClick={() => openChanges(true)} />);
  if (branchCount > 1)
    push(
      "ws",
      <span className="ctx-item" title={t("branch.countTooltip", { count: branchCount })}>
        <BranchIcon size={13} />
        <span className="mono">{branchCount}</span>
      </span>,
    );
  if (acpView) {
    push("ws", <AcpAgentBadge acp={acpView} />);
    if (canList) push("acp", <AcpSessionListButton onList={() => setAcpSessionsOpen(true)} />);
    if (acpHasModeControls(acpView))
      push(
        "acp",
        <span className="ctx-group">
          <AcpModeControls acp={acpView} compact={isTablet} onMode={(mode) => void patch({ acp_mode: mode })} onConfig={(cid, value) => void patch({ acp_config: { [cid]: value } })} />
        </span>,
      );
  }
  // Phone: one line under the title that opens the sheet.
  const summary = [headStatus?.label, project?.name, acpView && (acpView.agent_name ? t("acp.badge", { name: acpView.agent_name }) : t("acp.agentGone"))].filter(Boolean) as string[];
  const hasCanvas = canvases.length > 0 || canvasOpen;
  const toggleCanvas = () => {
    if (canvasOpen) {
      closeCanvas();
    } else if (adhocCanvas) {
      setCanvasHintDocId(null);
      setInspector(false);
      setChangesOpen(false);
      setCanvasOpen(true);
    } else if (canvases.length > 0) {
      openCanvasDoc(activeCanvasId ?? canvases[canvases.length - 1].id);
    }
  };
  const sheetAction = (run: () => void) => {
    setSheetOpen(false);
    run();
  };

  return (
    // Mounted per conversation, so switching chats fades the new one in.
    <motion.div ref={chatRootRef} className="chat" initial={{ opacity: 0 }} animate={{ opacity: 1 }} transition={fadeSlow}>
      <div className="chat-main" ref={main}>
        {conn !== "open" && (
          <div className="conn-banner" role="status">
            <span className="ctx-dot" />
            <span>{conn === "connecting" ? t("status.connecting") : t("status.reconnecting")}</span>
          </div>
        )}
        <header className={`chat-top ${!isPhone && ctx.length > 0 ? "two-row" : ""}`}>
          <div className="chat-top-left">
            {onOpenMenu && (
              <button
                type="button"
                className="insp-icon mobile-menu-btn"
                onClick={onOpenMenu}
                aria-label={t("sidebar.openMenu")}
                title={t("sidebar.openMenu")}
              >
                <MenuIcon size={17} />
              </button>
            )}
            <div className="chat-head-main">
              {/* The hidden copy sizes the column, so the input hugs its text in every browser. */}
              <div className="chat-title-fit">
                <span className="chat-title" aria-hidden="true">
                  {(title ?? detail.title) || t("chat.titlePlaceholder")}
                </span>
                <input
                  ref={titleRef}
                  className="chat-title"
                  size={1}
                  value={title ?? detail.title}
                  placeholder={t("chat.titlePlaceholder")}
                  title={detail.title}
                  onChange={(e) => setTitle(e.target.value)}
                  onBlur={() => {
                    if (title !== null && title !== detail.title) patch({ title });
                    setTitle(null);
                  }}
                  onKeyDown={(e) => e.key === "Enter" && e.currentTarget.blur()}
                />
              </div>
              {isPhone
                ? summary.length > 0 && (
                    <button type="button" className={`chat-head-summary ${headStatus?.kind ?? ""}`} onClick={() => setSheetOpen(true)} aria-haspopup="dialog">
                      {headStatus && <span className="ctx-dot" />}
                      <span>{summary.join(" · ")}</span>
                    </button>
                  )
                : ctx.length > 0 && (
                    <div className="chat-ctx">
                      {ctx.map(({ group, node }, i) => (
                        <Fragment key={i}>
                          {i > 0 &&
                            (group !== ctx[i - 1].group ? (
                              <span className="ctx-bar" aria-hidden="true" />
                            ) : (
                              <span className="ctx-sep" aria-hidden="true">
                                ·
                              </span>
                            ))}
                          {node}
                        </Fragment>
                      ))}
                    </div>
                  )}
            </div>
          </div>
          <div className="chat-top-right">
            {/* Popovers: plan and background tasks open over the thread and leave the panes alone. */}
            <div className="chat-pops">
              {planSteps && planSteps.length > 0 && (
                <PlanPill steps={planSteps} open={planOpen} onOpenChange={setPlanOpen} hideTrigger={isPhone} />
              )}
              <BgTasksPill
                sessionId={id}
                enabled={!!detail.lineage.workspace_root || !!detail.lineage.project_id}
                refreshKey={detail.history.total_count}
                open={bgTasksOpen}
                onOpenChange={setBgTasksOpen}
                onTaskCountChange={handleBgTaskCount}
                hideTrigger={isPhone}
              />
            </div>
            {/* Panes: Changes, Canvas and Terminal switch what sits beside the thread. */}
            <div className="chat-panes" role="group" aria-label={t("head.panes")}>
              <WorkspaceChangesPill
                sessionId={id}
                workspaceRoot={detail.lineage.workspace_root}
                hasProject={!!detail.lineage.project_id}
                worktree={detail.lineage.worktree}
                busySession={busy}
                onWorktreeChanged={() => {
                  void refresh();
                  onListChanged();
                }}
                refreshKey={detail.history.total_count}
                open={changesOpen}
                onOpenChange={openChanges}
                onOpenCanvasFile={(path) => void openWorkspaceFileInCanvas(path)}
                hideTrigger={isPhone}
                onCountChange={setChangesCount}
              />
              {!isPhone && hasCanvas && (
                <button type="button" className={`btn ghost nowrap ${canvasOpen ? "on" : ""}`} onClick={toggleCanvas} aria-pressed={canvasOpen} title={t("canvas.title")}>
                  <span>{t("canvas.title")}</span>
                  {canvases.length > 0 && <span className="obs-pill-count">{canvases.length}</span>}
                </button>
              )}
              {canTerminal && !isPhone && (
                <button
                  type="button"
                  className={`btn ghost nowrap term-toggle ${terminalOpen ? "on" : ""}`}
                  onClick={() => setTerminalOpen((v) => !v)}
                  aria-pressed={terminalOpen}
                  title={`${t("term.title")} (${TERMINAL_SHORTCUT})`}
                >
                  <TerminalIcon size={14} />
                  {!isTablet && <span>{t("term.toggle")}</span>}
                </button>
              )}
            </div>
            {isPhone ? (
              <>
                {hasCanvas && (
                  <button type="button" className={`chat-canvas-pill ${canvasOpen ? "on" : ""}`} onClick={toggleCanvas} aria-pressed={canvasOpen} title={t("canvas.title")}>
                    <span>{t("canvas.title")}</span>
                    {canvases.length > 0 && <span className="mono">{canvases.length}</span>}
                  </button>
                )}
                <button
                  type="button"
                  className={`insp-icon ${sheetOpen ? "on" : ""}`}
                  onClick={() => setSheetOpen(true)}
                  aria-expanded={sheetOpen}
                  aria-haspopup="dialog"
                  aria-label={t("chat.moreActions")}
                  title={t("chat.moreActions")}
                >
                  <MoreIcon size={16} />
                </button>
              </>
            ) : (
              <>
                <span className="chat-top-div" aria-hidden="true" />
                <button className={`btn ghost nowrap ${inspector ? "on" : ""}`} onClick={() => openInspector(!inspector)} title={t("chat.inspectorHint")}>
                  <EyeIcon size={14} />
                  {!isTablet && <span>{t("chat.inspector")}</span>}
                </button>
                {canFork && (
                  <>
                    <button
                      ref={headerMoreRef}
                      type="button"
                      className={`insp-icon ${headerMoreOpen ? "on" : ""}`}
                      onClick={() => setHeaderMoreOpen((o) => !o)}
                      aria-expanded={headerMoreOpen}
                      aria-haspopup="menu"
                      aria-label={t("chat.moreActions")}
                      title={t("chat.moreActions")}
                    >
                      <MoreIcon size={16} />
                    </button>
                    <Popover anchor={headerMoreRef} open={headerMoreOpen} onClose={() => setHeaderMoreOpen(false)} placement="bottom" align="end" className="menu-pop" role="menu">
                      <div className="menu-list">
                        <button
                          type="button"
                          role="menuitem"
                          className="menu-item"
                          disabled={forking}
                          title={t("acp3.forkTitle")}
                          onClick={() => {
                            setHeaderMoreOpen(false);
                            void forkAcp();
                          }}
                        >
                          {forking ? <Spinner size={14} /> : <BranchIcon size={14} />}
                          <span className="menu-item-label">{t("head.forkAcp")}</span>
                        </button>
                      </div>
                    </Popover>
                  </>
                )}
              </>
            )}
          </div>
        </header>
        {isPhone && (
          <BottomSheet
            open={sheetOpen}
            onClose={closeSheet}
            title={t("head.sheetTitle")}
            badge={
              headStatus && (
                <span className={`ctx-status ${headStatus.kind}`}>
                  <span className="ctx-dot" />
                  {headStatus.label}
                </span>
              )
            }
          >
            {(acpView || project || detail.lineage.worktree || sshHostIds.length > 0) && (
              <div className="sheet-group">
                {acpView && (
                  <button type="button" className={`sheet-row acp-agent ${acpAgentState(acpView)}`} onClick={() => acpView.agent_id && navigate("acp", acpView.agent_id)}>
                    <BotIcon size={18} />
                    <span className="sheet-row-text">
                      <span>{acpView.agent_name ? t("acp.badge", { name: acpView.agent_name }) : t("acp.agentGone")}</span>
                    </span>
                    <ChevronRightIcon size={16} />
                  </button>
                )}
                {canList && (
                  <button type="button" className="sheet-row" onClick={() => sheetAction(() => setAcpSessionsOpen(true))}>
                    <HistoryIcon size={18} />
                    <span className="sheet-row-text">
                      <span>{t("acp3.sessions.open")}</span>
                      <span className="sheet-row-sub">{t("head.acpSessionsSub")}</span>
                    </span>
                    <ChevronRightIcon size={16} />
                  </button>
                )}
                {acpView && acpHasModeControls(acpView) && (
                  <div className="sheet-row">
                    <LayersIcon size={18} />
                    <span className="sheet-row-ctrls">
                      <AcpModeControls acp={acpView} onMode={(mode) => void patch({ acp_mode: mode })} onConfig={(cid, value) => void patch({ acp_config: { [cid]: value } })} />
                    </span>
                  </div>
                )}
                {(project || detail.lineage.worktree) && (
                  <button
                    type="button"
                    className="sheet-row"
                    onClick={() => sheetAction(() => (project ? navigate("projects", project.id) : openChanges(true)))}
                  >
                    <FolderOpenIcon size={18} />
                    <span className="sheet-row-text">
                      <span>{project ? t("projects.headerBadge", { name: project.name, count: t("projects.rootCount", { count: project.roots.length }) }) : detail.lineage.worktree?.branch}</span>
                      {project && (detail.lineage.worktree || branchCount > 1) && (
                        <span className="sheet-row-sub mono">{[detail.lineage.worktree?.branch, branchCount > 1 && t("branch.countTooltip", { count: branchCount })].filter(Boolean).join(" · ")}</span>
                      )}
                    </span>
                    <ChevronRightIcon size={16} />
                  </button>
                )}
                {sshHostIds.length > 0 && (
                  <div className="sheet-row sheet-row-ssh">
                    <SshHeaderBadge hostIds={sshHostIds} />
                  </div>
                )}
              </div>
            )}
            <div className="sheet-tiles">
              {hasWorkspace && (
                <button type="button" className="sheet-tile" onClick={() => sheetAction(() => openChanges(true))}>
                  <span>{t("obs.changes")}</span>
                  {changesCount > 0 && <span className="obs-pill-count">{changesCount}</span>}
                </button>
              )}
              {planSteps && planSteps.length > 0 && (
                <button type="button" className="sheet-tile" onClick={() => sheetAction(() => setPlanOpen(true))}>
                  <span>{t("plan.title")}</span>
                  <span className="obs-pill-count">
                    {planSteps.filter((st) => st.status === "done" || st.status === "skipped").length}/{planSteps.length}
                  </span>
                </button>
              )}
              {hasWorkspace && bgTaskCount > 0 && (
                <button type="button" className="sheet-tile" onClick={() => sheetAction(() => setBgTasksOpen(true))}>
                  <span>{t("obs.bgTasks")}</span>
                  <span className="obs-pill-count">{bgTaskCount}</span>
                </button>
              )}
              {canTerminal && (
                <button type="button" className={`sheet-tile ${terminalOpen ? "on" : ""}`} onClick={() => sheetAction(() => setTerminalOpen((v) => !v))}>
                  <TerminalIcon size={16} />
                  <span>{t("term.title")}</span>
                </button>
              )}
              <button type="button" className={`sheet-tile ${inspector ? "on" : ""}`} onClick={() => sheetAction(() => openInspector(!inspector))}>
                <EyeIcon size={16} />
                <span>{t("chat.inspector")}</span>
              </button>
              {canFork && (
                <button type="button" className="sheet-tile" disabled={forking} title={t("acp3.forkTitle")} onClick={() => sheetAction(() => void forkAcp())}>
                  {forking ? <Spinner size={16} /> : <BranchIcon size={16} />}
                  <span>{t("head.forkAcp")}</span>
                </button>
              )}
            </div>
          </BottomSheet>
        )}
        <ErrorBar error={error} onDismiss={() => setError(null)} />
        {/* The composer dock floats over the thread; the terminal drawer sits below both. */}
        <div className="chat-body">
        <CanvasOpenContext.Provider value={openCodeInCanvas}>
        <OfficePreviewContext.Provider value={officePreview}>
        <ToolLocationContext.Provider value={openLocation}>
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
          pendingAction={pendingAction}
          canvases={canvases}
          activeCanvasId={canvasOpen && !adhocCanvas ? (activeCanvasId ?? canvases[canvases.length - 1]?.id ?? null) : null}
          onOpenCanvas={openCanvasDoc}
          sessionTerminals={sessionTerminals}
          onOpenTerminal={openTerminalTab}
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
          providers={providerList.data ?? NO_PROVIDERS}
          models={models === "failed" ? [] : models}
          branchPoints={branchPoints}
          onEditMessage={acpView ? undefined : async (seq, text) => {
            try {
              const edited = await sessions.editMessage(id, seq, { content: text });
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
          onFork={acpView ? undefined : async (upToSeq) => {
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
        </ToolLocationContext.Provider>
        </OfficePreviewContext.Provider>
        </CanvasOpenContext.Provider>
        {acpSessionsOpen && acpView?.agent_id && (
          <AcpSessionsDialog
            agentId={acpView.agent_id}
            agentName={acpView.agent_name ?? "ACP agent"}
            cwd={detail.lineage.workspace_root}
            onClose={() => setAcpSessionsOpen(false)}
            onImported={onListChanged}
          />
        )}
        <Composer
          draftKey={id}
          sessionId={id}
          placeholder={detail.lineage.worktree && !busy ? t("wt.continuePlaceholder", { branch: detail.lineage.worktree.branch }) : undefined}
          workspaceRoot={detail.lineage.worktree?.root_alias === "" ? detail.lineage.worktree.path : detail.lineage.workspace_root}
          projectRoots={project?.roots}
          busy={busy}
          disabled={detail.status === "halted"}
          compacting={live.compacting}
          commands={composerCommands}
          policy={detail.approval_policy}
          onPolicy={(p) => patch({ approval_policy: p })}
          reasoning={acpView ? undefined : (detail.reasoning_effort ?? "default")}
          effectiveReasoning={detail.effective_reasoning_effort}
          onReasoning={acpView ? undefined : (r) => patch({ reasoning_effort: r })}
          model={acpView ? undefined : detail.model}
          modelSlot={acpView && <AcpDockControls acp={acpView} onConfig={(cid, value) => void patch({ acp_config: { [cid]: value } })} />}
          vendor={detail.provider_vendor}
          models={models === "failed" ? [] : models}
          modelsFailed={models === "failed"}
          onModel={acpView ? undefined : async (m) => {
            if (await patch({ model: m })) toast(t("composer.modelSwitched", { model: m }));
          }}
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
          focusSignal={focusSignal}
          above={
            <>
              <QueuedBar queued={queued} />
              {isPhone && canvasHintDocId && !canvasOpen && (() => {
                const hintDoc = canvases.find((c) => c.id === canvasHintDocId);
                const hintStreaming = !!hintDoc?.versions[hintDoc.versions.length - 1]?.streaming;
                return (
                  <div className="canvas-stream-pill" role="status">
                    <button
                      type="button"
                      className="canvas-stream-pill-btn"
                      onClick={() => openCanvasDoc(canvasHintDocId)}
                    >
                      {hintStreaming ? <Spinner size={12} /> : <LayersIcon size={13} />}
                      <span>{t(hintStreaming ? "canvas.generatingPill" : "canvas.readyPill")}</span>
                    </button>
                    <button
                      type="button"
                      className="canvas-stream-pill-close"
                      aria-label={t("common.close")}
                      onClick={() => setCanvasHintDocId(null)}
                    >
                      <XIcon size={12} />
                    </button>
                  </div>
                );
              })()}
              <ScrollToBottom show={away} live={busy} onClick={() => thread.current?.toBottom()} />
              {touch && <SelectionBar selected={selected} {...selectionHandlers} />}
            </>
          }
          onCommand={composerCommand}
          onStop={() => sessions.cancel(id).catch((e) => setError(errorText(e)))}
        />
        </div>
        <AnimatePresence>
        {terminalOpen && (canTerminal || sessionTerminals.length > 0) && (
          <Suspense key="terminal" fallback={null}>
            <TerminalDrawer
              sessionId={id}
              roots={terminalRoots}
              compact={isPhone}
              touch={isCoarse}
              focusTermId={focusTermId}
              onFocusHandled={() => setFocusTermId(null)}
              liveTerminals={sessionTerminals}
              onClose={() => setTerminalOpen(false)}
              onSendToChat={(markdown) => {
                if (quotes.length >= MAX_QUOTES) {
                  toast(t("quote.limit", { max: MAX_QUOTES }), "error");
                  return;
                }
                updateDraft(id, (d) => ({ quotes: [...d.quotes, newQuote(markdown)] }));
              }}
            />
          </Suspense>
        )}
        </AnimatePresence>
      </div>
      <AnimatePresence initial={false}>
      {canvasOpen && !inspector && (canvases.length > 0 || adhocCanvas) && (
        <motion.aside
          key="canvas"
          className={`canvas-wrap ${isTablet && canvasMaximized ? "maximized" : ""}`}
          aria-label={t("canvas.title")}
          initial={{ width: 0, opacity: 0 }}
          animate={{ width: isTablet && canvasMaximized ? "100%" : `${canvasWidthPct}%`, opacity: 1 }}
          exit={{ width: 0, opacity: 0 }}
          transition={reduced || resizingCanvas ? { duration: 0 } : unfold}
        >
          <div
            className={`canvas-resize-handle ${resizingCanvas ? "dragging" : ""}`}
            onPointerDown={startCanvasResize}
            role="separator"
            aria-orientation="vertical"
          />
          <CanvasPane
            sessionId={id}
            hasWorkspace={hasWorkspace}
            canvases={canvases}
            activeId={activeCanvasId}
            activeVersion={activeCanvasVersion}
            adhoc={adhocCanvas}
            onSelectCanvas={openCanvasDoc}
            onReloadWorkspaceFile={openWorkspaceFileInCanvas}
            onAsk={(prompt) => send({ type: "steer", text: prompt })}
            onClose={closeCanvas}
            maximized={isTablet && canvasMaximized}
            onToggleMaximize={isTablet ? () => setCanvasMaximized((m) => !m) : undefined}
          />
        </motion.aside>
      )}
      {officeFile && !canvasOpen && !inspector && (
        <motion.aside
          key="office"
          className="canvas-wrap office-wrap"
          aria-label={officeFile.filename}
          initial={{ width: 0, opacity: 0 }}
          animate={{ width: `${canvasWidthPct}%`, opacity: 1 }}
          exit={{ width: 0, opacity: 0 }}
          transition={reduced || resizingCanvas ? { duration: 0 } : unfold}
        >
          <div
            className={`canvas-resize-handle ${resizingCanvas ? "dragging" : ""}`}
            onPointerDown={startCanvasResize}
            role="separator"
            aria-orientation="vertical"
          />
          <Suspense fallback={null}>
            {/* Keyed so that another file starts from its own loading state. */}
            <OfficePreviewPane key={officeFile.attachment_id} file={officeFile} onClose={closeOfficePreview} />
          </Suspense>
        </motion.aside>
      )}
      {inspector && (
        // The frame's width moves; the card inside keeps its own, so tables never reflow.
        <motion.aside
          key="inspector"
          className="inspector-wrap"
          aria-label={trace ? t("trace.title") : t("insp.title")}
          initial={{ width: 0, opacity: 0 }}
          animate={{ width: "auto", opacity: 1 }}
          exit={{ width: 0, opacity: 0 }}
          transition={reduced ? { duration: 0 } : unfold}
        >
        <Inspector
          trace={trace}
          onCloseTrace={() => setTrace(null)}
          detail={detail}
          log={log}
          conn={conn}
          onInspect={setInspect}
          compacting={live.compacting}
          onCompact={() =>
            send({ type: "compact" })
              // While a reply is running the request waits for the next safe point.
              .then(() => busy && toast(t("cmdk.compactRequested")))
              .catch(() => {})
          }
          onStop={() => sessions.cancel(id).catch((e) => setError(errorText(e)))}
          onClose={() => {
            setInspector(false);
            setTrace(null);
          }}
        />
        </motion.aside>
      )}
      </AnimatePresence>
      {!touch && <SelectionPopover selected={selected} {...selectionHandlers} />}
      <AnimatePresence>
        {side && (
          <SideAskCard
            key={side.key}
            sessionId={id}
            selected={side.selected}
            onClose={closeSide}
            onQuote={
              takesInput
                ? (answer) => {
                    addQuote(answer);
                    setSide(null);
                  }
                : undefined
            }
            onContinue={continueSideAsk}
          />
        )}
      </AnimatePresence>
      <AnimatePresence>
        {inspect && <SessionTurnInspector key="turn" sessionId={id} turn={inspect} held={detail.usage.per_turn} onClose={() => setInspect(null)} />}
      </AnimatePresence>
    </motion.div>
  );
}

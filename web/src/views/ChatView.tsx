import { animate, AnimatePresence, motion, useReducedMotion } from "motion/react";
import { lazy, Suspense, useCallback, useEffect, useMemo, useRef, useState } from "react";
import { fadeSlow, unfold } from "../lib/motion";
import { useT } from "../i18n";
import { commands as commandsApi, errorText, providers as providersApi, sessions } from "../api";
import type { ActiveSessionHandle } from "../components/common/CommandPalette";
import { useToast } from "../components/common/Toast";
import type { ApprovalPolicy, CommandInfo, InputRequest, ReasoningEffort, ServerToolConfig, ToolResult, TurnUsage } from "../api/types";
import { supportsWebSearch } from "../api/vendorCatalog";
import { Composer } from "../components/chat/Composer";
import { lastPlan } from "../components/chat/PlanTracker";
import { AcpDockControls } from "../components/chat/AcpConfig";
import { QueuedBar } from "../components/chat/QueuedBar";
import { ScrollToBottom } from "../components/chat/ScrollToBottom";
import { Thread, type ThreadHandle } from "../components/chat/Thread";
import { Welcome } from "../components/chat/Welcome";
import { SelectionBar, type SelectionHandlers } from "../components/chat/SelectionActions";
import { useQuoteSelection } from "../hooks/useQuoteSelection";
import { useViewport } from "../hooks/useViewport";
import { LayersIcon, MenuIcon, Spinner, XIcon } from "../brand/Icons";
import type { TerminalRoot } from "../components/terminal/TerminalDrawer";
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
import { CanvasOpenContext, type OpenCodeCanvasArgs } from "../components/canvas/context";
import { OfficePreviewContext, type OfficePreview } from "../components/attachments/office/context";
import type { Delivered } from "../components/attachments/deliverables";
import { AcpAuthBanner, ToolLocationContext } from "../components/chat/AcpPhase3Chat";
import { AcpSessionsDialog } from "../components/chat/AcpSessionsDialog";
import { acpCan, isAuthRequired } from "../api/acp";
import { SessionGoalBar } from "../components/chat/SessionGoalBar";
import { ForkLineageBar } from "../components/chat/ForkLineageBar";
import { deriveCanvases, inferCanvasKindFromPath, type AdhocCanvas } from "../components/canvas/model";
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
import { ChatSidePanes } from "./ChatSidePanes";
import type { WorkbenchMode } from "../components/workspace/workbench/WorkspaceWorkbenchPane";
import { useGitChangesCount } from "../components/workspace/workbench/useGitChangesCount";
import { loadSize, saveSize, SIZE_KEYS } from "../components/workspace/workbench/workbenchPrefs";
const TerminalDrawer = lazy(() => import("../components/terminal/TerminalDrawer"));
let pendingBranchJump: { sessionId: string; seq: number } | null = null;
export function ChatView({
  selected, visible, onListChanged, onSessionHandle, onOpenMenu, onRightPaneChange, onWorkbenchMaximizeChange,
}: {
  selected: string | null;
  /** False while settings cover the chat; turning true again reloads what settings may have changed. */
  visible: boolean;
  onListChanged: () => void;
  onSessionHandle?: (handle: ActiveSessionHandle | null) => void;
  onOpenMenu?: () => void;
  onRightPaneChange?: (open: boolean) => void;
  onWorkbenchMaximizeChange?: (maximized: boolean) => void;
}) {
  useEffect(() => {
    if (!selected || selected === "new") {
      onSessionHandle?.(null);
      onRightPaneChange?.(false);
      onWorkbenchMaximizeChange?.(false);
    }
  }, [selected, onSessionHandle, onRightPaneChange, onWorkbenchMaximizeChange]);

  if (!selected || selected === "new") {
    return <Welcome visible={visible} onOpenMenu={onOpenMenu} onCreated={(id) => { onListChanged(); navigate("chat", id); }} />;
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
  const { detail, live, log, conn, error: loadError, refresh, loadOlder, toolTimes, subagents, plan, planDeltaIds, planStreaming, queued, sessionTerminals } = useSessionStream(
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
  const [workbenchMode, setWorkbenchMode] = useState<WorkbenchMode | null>(null);
  const [workbenchMaximized, setWorkbenchMaximized] = useState(false);
  /** An Office deliverable previewed beside the chat; it shares the right-hand slot. */
  const [officeFile, setOfficeFile] = useState<Delivered | null>(null);
  // Header "Changes" count: the primary root's Git status (the Git pane refreshes it while open).
  const [gitChangesCount, setChangesCount] = useGitChangesCount(
    id,
    !!(detail?.lineage.workspace_root || detail?.lineage.project_id),
    detail?.history.total_count ?? 0,
  );
  const changesCount = gitChangesCount ?? 0;
  const [planOpen, setPlanOpen] = useState(false);
  const [canvasOpen, setCanvasOpen] = useState(false);
  const [canvasMaximized, setCanvasMaximized] = useState(false);
  const [canvasHintDocId, setCanvasHintDocId] = useState<string | null>(null);
  const [activeCanvasId, setActiveCanvasId] = useState<string | null>(null);
  const [activeCanvasVersion, setActiveCanvasVersion] = useState<number | null>(null);
  const [adhocCanvas, setAdhocCanvas] = useState<AdhocCanvas | null>(null);
  // Width of the side pane (Workspace / Canvas share the slot), remembered across reloads.
  const [canvasWidthPct, setCanvasWidthPct] = useState(() => loadSize(SIZE_KEYS.sidePanePct, 50, 30, 72));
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
    onRightPaneChange?.(canvasOpen || inspector || workbenchMode !== null || officeFile !== null);
  }, [canvasOpen, inspector, workbenchMode, officeFile, onRightPaneChange]);

  // Any other pane takes the right-hand slot from the Office preview.
  useEffect(() => {
    if (canvasOpen || inspector || workbenchMode !== null) setOfficeFile(null);
  }, [canvasOpen, inspector, workbenchMode]);
  const openWorkbench = useCallback((mode: WorkbenchMode | null) => {
    setWorkbenchMode(mode);
    if (mode !== null) {
      setInspector(false);
      setCanvasOpen(false);
    } else {
      setWorkbenchMaximized(false);
    }
  }, []);

  useEffect(() => {
    return () => {
      onRightPaneChange?.(false);
      onWorkbenchMaximizeChange?.(false);
    };
  }, [onRightPaneChange, onWorkbenchMaximizeChange]);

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
      setWorkbenchMode(null);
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

  const hasWorkbench = Boolean(detail?.lineage.workspace_root || detail?.lineage.project_id);
  const isWorkbenchMaximized = !isPhone && workbenchMaximized && workbenchMode !== null && hasWorkbench && !canvasOpen;
  useEffect(() => {
    onWorkbenchMaximizeChange?.(isWorkbenchMaximized);
  }, [isWorkbenchMaximized, onWorkbenchMaximizeChange]);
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
      }
    },
    [hasWorkbench, openWorkbench],
  );
  const inspectorOpen = hasWorkbench ? workbenchMode === "inspect" : inspector;

  const toggleOfficePreview = useCallback(
    (file: Delivered) => {
      if (officeFile?.attachment_id === file.attachment_id) {
        setOfficeFile(null);
        return;
      }
      closeCanvas();
      setInspector(false);
      setOfficeFile(file);
    },
    [officeFile, closeCanvas],
  );
  const officePreview = useMemo<OfficePreview>(
    () => ({ toggle: toggleOfficePreview, activeId: officeFile?.attachment_id ?? null }),
    [toggleOfficePreview, officeFile],
  );
  const closeOfficePreview = useCallback(() => setOfficeFile(null), []);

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
      inspectorOpen,
      changesOpen: workbenchMode === "git",
      bgTasksOpen,
      terminalOpen,
      toggleTerminal: canTerminal ? () => setTerminalOpen((v) => !v) : undefined,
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
  }, [onSessionHandle, detail, id, providerId, currentModel, busy, hasWorkspace, canTerminal, terminalOpen, inspectorOpen, workbenchMode, bgTasksOpen, openInspector, openWorkbench, send, patch, toast, t]);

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

  const [showLoading, setShowLoading] = useState(false);
  useEffect(() => {
    if (detail || loadError) {
      setShowLoading(false);
      return;
    }
    const timer = window.setTimeout(() => setShowLoading(true), 180);
    return () => window.clearTimeout(timer);
  }, [detail, loadError]);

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
        {(loadError || showLoading) && <Empty>{loadError ?? t("common.loading")}</Empty>}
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
    <div ref={chatRootRef} className={isWorkbenchMaximized ? "chat workbench-maximized" : "chat"}>
      <motion.div
        className="chat-main" ref={main} initial={false}
        animate={isWorkbenchMaximized
          ? { opacity: 0, marginRight: 0, borderWidth: 0, transitionEnd: { visibility: "hidden" } }
          : { opacity: 1, marginRight: isPhone ? 0 : 8, borderWidth: isPhone ? 0 : 1, visibility: "visible" }}
        transition={reduced || resizingCanvas ? { duration: 0 } : unfold}
        style={isWorkbenchMaximized ? { pointerEvents: "none" } : undefined}
        aria-hidden={isWorkbenchMaximized || undefined}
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
          planSteps={planSteps} planStreaming={planStreaming} planDeltaIds={planDeltaIds} isPhone={isPhone} isTablet={isTablet}
          title={title} setTitle={setTitle} titleRef={titleRef} thread={thread}
          patch={patch} refresh={refresh} onListChanged={onListChanged} onOpenMenu={onOpenMenu}
          planOpen={planOpen} setPlanOpen={setPlanOpen}
          bgTasksOpen={bgTasksOpen} setBgTasksOpen={setBgTasksOpen} bgTaskCount={bgTaskCount} handleBgTaskCount={handleBgTaskCount}
          changesCount={gitChangesCount}
          workbenchMode={workbenchMode} openWorkbench={openWorkbench}
          canvases={canvases} hasCanvas={hasCanvas} canvasOpen={canvasOpen} toggleCanvas={toggleCanvas}
          terminalOpen={terminalOpen} setTerminalOpen={setTerminalOpen}
          inspector={inspectorOpen} openInspector={openInspector}
          setAcpSessionsOpen={setAcpSessionsOpen} setError={setError}
        />
        <SessionGoalBar sessionId={id} acp={acpView} isPhone={isPhone} onUpdated={refresh} />
        <ForkLineageBar
          sessionId={id}
          branchCount={branchCount}
          branchesResp={branchesResp}
          canFork={Boolean(acpView ? acpCan(acpView, "fork") && acpView.acp_session_id : true)}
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
          initial={reduced ? false : { opacity: 0, y: 8 }}
          animate={{ opacity: 1, y: 0 }}
          transition={reduced ? { duration: 0 } : fadeSlow}
        >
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
        </motion.div>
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
      </motion.div>
      <ChatSidePanes
        id={id} detail={detail} live={live} log={log} conn={conn} busy={busy}
        hasWorkspace={hasWorkspace} isPhone={isPhone} isTablet={isTablet} canTerminal={canTerminal} reduced={reduced} touch={touch} takesInput={takesInput}
        workbenchMode={workbenchMode} setWorkbenchMode={openWorkbench} workbenchMaximized={isWorkbenchMaximized} setWorkbenchMaximized={setWorkbenchMaximized} changesCount={changesCount} setChangesCount={setChangesCount} openTerminal={() => setTerminalOpen(true)}
        canvasOpen={canvasOpen} canvasMaximized={canvasMaximized} setCanvasMaximized={setCanvasMaximized}
        canvasWidthPct={canvasWidthPct} resizingCanvas={resizingCanvas} startCanvasResize={startCanvasResize}
        canvases={canvases} activeCanvasId={activeCanvasId} activeCanvasVersion={activeCanvasVersion} adhocCanvas={adhocCanvas}
        openCanvasDoc={openCanvasDoc} openWorkspaceFileInCanvas={openWorkspaceFileInCanvas} closeCanvas={closeCanvas}
        onWorktreeChanged={() => {
          void refresh();
          onListChanged();
        }}
        officeFile={officeFile} closeOfficePreview={closeOfficePreview}
        inspector={inspector} setInspector={setInspector} trace={trace} setTrace={setTrace}
        inspect={inspect} setInspect={setInspect} selected={selected} selectionHandlers={selectionHandlers}
        side={side} closeSide={closeSide} setSide={setSide} addQuote={addQuote}
        continueSideAsk={continueSideAsk} send={send} setError={setError}
      />
    </div>
  );
}

import { AnimatePresence, LayoutGroup, motion, useReducedMotion } from "motion/react";
import { useCallback, useEffect, useRef, useState, type ReactNode } from "react";
import {
  EtagConflictError,
  workspaceWorkbench,
  type DefinitionLocation,
  type GitStatusResponse,
  type GitWorktreeEntry,
  type WorkbenchRootInfo,
} from "../../../api/workspaceWorkbench";
import { errorText } from "../../../api";
import { useT } from "../../../i18n";
import { collapse, fadeSlow, instantCollapse, snappy, unfold } from "../../../lib/motion";
import { useToast } from "../../common/Toast";
import { FileExplorerTree } from "./FileExplorerTree";
import { MobileFilesView } from "./MobileFilesView";
import { ArrowLeftIcon, MaximizeIcon, MinimizeIcon, RefreshIcon, SearchIcon, XIcon } from "../../../brand/Icons";
import { EditorArea, type OpenEditorTab } from "./EditorArea";
import type { GotoDefinitionRequest } from "./CodeEditor";
import {
  clearTabViewState,
  pushNavJump,
  stepNavBack,
  stepNavForward,
  type NavHistoryState,
} from "./codeNav";
import { GitBranchSyncBar, GitPanel } from "./GitPanel";
import { WorktreeContextBanner, WorktreeSwitcher } from "./WorktreeSwitcher";
import { formatSelectionRef } from "./diffUtils";
import { CtxIcon } from "./treeIcons";
import { loadSize, saveSize, SIZE_KEYS } from "./workbenchPrefs";
import { loadSessionTabs, saveSessionTabs } from "./workbenchTabsStore";

export type WorkbenchMode = "files" | "git" | "inspect" | "terminal";

/** Keep at most this many inactive clean tabs hydrated in memory; older ones reload on select. */
const MAX_LIVE_TABS = 12;

function evictColdTabs(tabs: OpenEditorTab[], activeKey: string | null): OpenEditorTab[] {
  const liveCount = tabs.filter((t) => !t.evicted).length;
  if (liveCount <= MAX_LIVE_TABS) return tabs;
  const victims = tabs
    .filter((t) => !t.evicted && t.key !== activeKey && t.content === t.savedContent)
    .sort((a, b) => (a.lastUsedAt ?? 0) - (b.lastUsedAt ?? 0));
  const dropCount = Math.min(victims.length, liveCount - MAX_LIVE_TABS);
  if (dropCount <= 0) return tabs;
  const dropKeys = new Set(victims.slice(0, dropCount).map((t) => t.key));
  return tabs.map((t) =>
    dropKeys.has(t.key)
      ? { ...t, content: "", savedContent: "", imageDataUrl: undefined, evicted: true }
      : t,
  );
}

interface WorkspaceWorkbenchPaneProps {
  sessionId: string;
  mode: WorkbenchMode;
  onModeChange: (mode: WorkbenchMode) => void;
  refreshKey: number;
  changesCount: number;
  onChangesCountChange?: (count: number) => void;
  isPhone: boolean;
  canTerminal: boolean;
  /** Whether the Workspace fills the full width (hiding the left Chat column). */
  maximized?: boolean;
  onToggleMaximize?: () => void;
  /** Embedded Inspector content rendered directly inside the Inspect tab. */
  inspectorContent?: ReactNode;
  /** Embedded Terminal content rendered directly inside the Terminal tab. */
  terminalContent?: ReactNode;
  onSwitchTerminal: () => void;
  onQuoteToChat: (text: string) => void;
  onSendToAgent?: (prompt: string) => void;
  onClose: () => void;
  openFileRequest?: { root?: string; path: string; seq: number } | null;
  /** The session runs in its own Git worktree (#106). */
  worktreeActive?: boolean;
  busySession?: boolean;
  onWorktreeChanged?: () => void;
}

export function WorkspaceWorkbenchPane({
  sessionId,
  mode,
  onModeChange,
  refreshKey,
  changesCount,
  onChangesCountChange,
  isPhone,
  canTerminal,
  maximized = false,
  onToggleMaximize,
  inspectorContent,
  terminalContent,
  onSwitchTerminal,
  onQuoteToChat,
  onSendToAgent,
  onClose,
  openFileRequest,
  worktreeActive,
  busySession,
  onWorktreeChanged,
}: WorkspaceWorkbenchPaneProps) {
  const t = useT();
  const toast = useToast();
  const reduced = useReducedMotion();
  const [roots, setRoots] = useState<WorkbenchRootInfo[]>([]);
  const [activeRoot, setActiveRoot] = useState("");
  const [worktrees, setWorktrees] = useState<GitWorktreeEntry[]>([]);
  const [activeWorktreeId, setActiveWorktreeId] = useState<string | null>(null);
  const [unlockedWorktrees, setUnlockedWorktrees] = useState<Record<string, boolean>>({});
  const [historyRefRequest, setHistoryRefRequest] = useState<{ ref: string; seq: number } | null>(null);
  const initialTabs = useRef<{ sessionId: string; snap: ReturnType<typeof loadSessionTabs> } | null>(null);
  if (!initialTabs.current || initialTabs.current.sessionId !== sessionId) {
    initialTabs.current = { sessionId, snap: loadSessionTabs(sessionId) };
  }
  const [tabs, setTabs] = useState<OpenEditorTab[]>(() => initialTabs.current!.snap.tabs);
  const [activeTabKey, setActiveTabKey] = useState<string | null>(() => initialTabs.current!.snap.activeTabKey);
  const [saving, setSaving] = useState(false);
  const [localRefresh, setLocalRefresh] = useState(0);
  const [mobileTab, setMobileTab] = useState<"files" | "editor" | "git" | "inspect">(
    mode === "git" ? "git" : mode === "inspect" ? "inspect" : "files",
  );
  const [gitInitialFile, setGitInitialFile] = useState<{ root: string; path: string } | null>(null);
  const [gitStatus, setGitStatus] = useState<GitStatusResponse | null>(null);
  const [errMsg, setErrMsg] = useState<string | null>(null);
  const [explorerWidth, setExplorerWidth] = useState(() => loadSize(SIZE_KEYS.explorerPx, 244, 168, 480));
  const [resizingExplorer, setResizingExplorer] = useState(false);
  const [explorerCollapsed, setExplorerCollapsed] = useState(false);
  const [browseSeq, setBrowseSeq] = useState(0);
  const [navHistory, setNavHistory] = useState<NavHistoryState>(() => initialTabs.current!.snap.navHistory);
  const [resolvingDef, setResolvingDef] = useState(false);
  const [definitions, setDefinitions] = useState<{ items: DefinitionLocation[]; anchorLine: number } | null>(null);
  const [jumpRequest, setJumpRequest] = useState<{ tabKey: string; line: number; col: number; seq: number } | null>(null);
  const tabUseSeqRef = useRef(initialTabs.current.snap.tabUseSeq);
  const nextTabUse = () => {
    tabUseSeqRef.current += 1;
    return tabUseSeqRef.current;
  };

  // Persist open tabs & navigation history across Workspace panel close/reopen and reloads.
  useEffect(() => {
    saveSessionTabs(sessionId, {
      tabs,
      activeTabKey,
      navHistory,
      tabUseSeq: tabUseSeqRef.current,
    });
  }, [sessionId, tabs, activeTabKey, navHistory]);

  const startExplorerResize = (e: React.PointerEvent<HTMLDivElement>) => {
    if (e.button !== 0) return;
    e.preventDefault();
    const startX = e.clientX;
    const startW = explorerWidth;
    setResizingExplorer(true);
    const onMove = (ev: PointerEvent) => {
      last = Math.max(168, Math.min(480, Math.round(startW + (ev.clientX - startX))));
      setExplorerWidth(last);
    };
    let last = startW;
    const onUp = () => {
      setResizingExplorer(false);
      saveSize(SIZE_KEYS.explorerPx, last);
      window.removeEventListener("pointermove", onMove);
      window.removeEventListener("pointerup", onUp);
    };
    window.addEventListener("pointermove", onMove);
    window.addEventListener("pointerup", onUp);
  };

  useEffect(() => {
    setMobileTab(mode === "git" ? "git" : mode === "inspect" ? "inspect" : "files");
  }, [mode]);

  // Reset inspected worktree whenever the user switches chat sessions or workspace roots.
  useEffect(() => {
    setActiveWorktreeId(null);
    setUnlockedWorktrees({});
  }, [sessionId, activeRoot]);

  const loadWorktrees = useCallback(async () => {
    try {
      const res = await workspaceWorkbench.gitWorktrees(sessionId, activeRoot || undefined);
      setWorktrees(res.worktrees);
      setActiveWorktreeId((cur) =>
        cur && res.worktrees.some((w) => w.id === cur) ? cur : null,
      );
    } catch {
      setWorktrees([]);
    }
  }, [sessionId, activeRoot]);

  useEffect(() => {
    void loadWorktrees();
  }, [loadWorktrees, refreshKey, localRefresh]);

  const inspectedWorktree = activeWorktreeId
    ? (worktrees.find((w) => w.id === activeWorktreeId) ?? null)
    : null;
  const isViewingOtherWorktree = !!inspectedWorktree && !inspectedWorktree.is_current_session;
  const isConcurrentReadOnly =
    isViewingOtherWorktree &&
    !!inspectedWorktree?.oort_session_running &&
    !unlockedWorktrees[inspectedWorktree.id];
  const worktreeArg = activeWorktreeId ?? undefined;

  const openLinkedSession = useCallback((targetSessionId: string) => {
    window.location.hash = `#/chat/${encodeURIComponent(targetSessionId)}`;
  }, []);

  const refreshWorkspace = useCallback(() => {
    setLocalRefresh((n) => n + 1);
    if (onChangesCountChange) {
      void workspaceWorkbench
        .gitStatus(sessionId, activeRoot || undefined, worktreeArg)
        .then((res) => {
          setGitStatus(res);
          const count = res.is_git_repo ? res.staged.length + res.unstaged.length + res.untracked.length : 0;
          onChangesCountChange(count);
        })
        .catch(() => {});
    }
  }, [sessionId, activeRoot, worktreeArg, onChangesCountChange]);

  const loadRoots = useCallback(async () => {
    try {
      const res = await workspaceWorkbench.roots(sessionId);
      setRoots(res.roots);
      setActiveRoot((cur) => {
        if (cur && res.roots.some((r) => r.alias === cur)) return cur;
        return res.roots.find((r) => r.is_primary)?.alias ?? res.roots[0]?.alias ?? "";
      });
    } catch (e) {
      setErrMsg(errorText(e));
    }
  }, [sessionId]);

  useEffect(() => {
    void loadRoots();
  }, [loadRoots, refreshKey, localRefresh]);

  const openFile = useCallback(
    async (root: string, path: string, target?: { line: number; col?: number }) => {
      const wt = root === activeRoot ? worktreeArg : undefined;
      const key = `${root}::${wt ?? ""}::${path}`;
      const existing = tabs.find((tab) => tab.key === key);
      if (existing && !existing.evicted) {
        setActiveTabKey(key);
        setActiveRoot(root);
        setTabs((prev) =>
          prev.map((x) => (x.key === key ? { ...x, lastUsedAt: nextTabUse() } : x)),
        );
        if (isPhone) setMobileTab("editor");
        if (target) {
          setJumpRequest((prev) => ({ tabKey: key, line: target.line, col: target.col ?? 1, seq: (prev?.seq ?? 0) + 1 }));
        }
        return;
      }
      try {
        const res = await workspaceWorkbench.readFile(sessionId, path, root || undefined, wt);
        const tab: OpenEditorTab = {
          key,
          root,
          worktreeId: wt,
          path: res.path,
          content: res.content,
          savedContent: res.content,
          etag: res.etag,
          sizeBytes: res.size_bytes,
          isBinary: res.is_binary,
          truncated: res.truncated,
          readOnly: res.read_only,
          imageDataUrl: res.image_data_url,
          conflict: null,
          evicted: false,
          lastUsedAt: nextTabUse(),
        };
        setTabs((prev) =>
          evictColdTabs(
            existing
              ? prev.map((x) => (x.key === key ? tab : x))
              : [...prev.filter((x) => x.key !== key), tab],
            key,
          ),
        );
        setActiveTabKey(key);
        setActiveRoot(root);
        if (isPhone) setMobileTab("editor");
        if (target) {
          setJumpRequest((prev) => ({ tabKey: key, line: target.line, col: target.col ?? 1, seq: (prev?.seq ?? 0) + 1 }));
        }
      } catch (e) {
        setErrMsg(errorText(e));
      }
    },
    [sessionId, activeRoot, worktreeArg, tabs, isPhone],
  );

  const selectTab = useCallback(
    (key: string) => {
      const target = tabs.find((t) => t.key === key);
      if (!target) {
        setActiveTabKey(key);
        return;
      }
      if (target.evicted) {
        void openFile(target.root, target.path);
        return;
      }
      setActiveTabKey(key);
      setTabs((prev) =>
        evictColdTabs(
          prev.map((x) => (x.key === key ? { ...x, lastUsedAt: nextTabUse() } : x)),
          key,
        ),
      );
    },
    [tabs, openFile],
  );

  const navigateToLocation = useCallback(
    (from: { root: string; path: string; line: number; col: number }, loc: DefinitionLocation) => {
      setDefinitions(null);
      setNavHistory((cur) => pushNavJump(cur, from, { root: loc.root, path: loc.path, line: loc.line, col: loc.col }));
      void openFile(loc.root, loc.path, { line: loc.line, col: loc.col });
    },
    [openFile],
  );

  const handleGotoDefinition = useCallback(
    async (tab: OpenEditorTab, req: GotoDefinitionRequest) => {
      if (resolvingDef) return;
      setResolvingDef(true);
      setDefinitions(null);
      try {
        const res = await workspaceWorkbench.definition(sessionId, {
          root: tab.root || undefined,
          path: tab.path,
          line: req.line,
          col: req.col,
          symbol: req.symbol || undefined,
          line_text: req.lineText,
          content: tab.content,
        });
        if (res.locations.length === 0) {
          toast(t("wb.noDefinition"));
        } else if (res.locations.length === 1) {
          navigateToLocation({ root: tab.root, path: tab.path, line: req.line, col: req.col }, res.locations[0]);
        } else {
          setDefinitions({ items: res.locations, anchorLine: req.line });
        }
      } catch (e) {
        setErrMsg(errorText(e));
      } finally {
        setResolvingDef(false);
      }
    },
    [resolvingDef, sessionId, toast, t, navigateToLocation],
  );

  const handleNavBack = useCallback(() => {
    const step = stepNavBack(navHistory);
    if (!step.target) return;
    setDefinitions(null);
    setNavHistory(step.state);
    void openFile(step.target.root, step.target.path, { line: step.target.line, col: step.target.col });
  }, [navHistory, openFile]);

  const handleNavForward = useCallback(() => {
    const step = stepNavForward(navHistory);
    if (!step.target) return;
    setDefinitions(null);
    setNavHistory(step.state);
    void openFile(step.target.root, step.target.path, { line: step.target.line, col: step.target.col });
  }, [navHistory, openFile]);

  // Hydrate active tab if restored from localStorage (evicted placeholder) on reload.
  useEffect(() => {
    if (!activeTabKey) return;
    const cur = tabs.find((t) => t.key === activeTabKey);
    if (cur?.evicted) {
      void openFile(cur.root, cur.path);
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [activeTabKey]);

  useEffect(() => {
    if (!openFileRequest) return;
    onModeChange("files");
    void openFile(openFileRequest.root ?? activeRoot, openFileRequest.path);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [openFileRequest?.seq]);

  const saveTab = async (key: string, forceOverwrite = false) => {
    const tab = tabs.find((x) => x.key === key);
    if (!tab) return;
    if (tab.worktreeId && tab.worktreeId === activeWorktreeId && isConcurrentReadOnly) return;
    setSaving(true);
    setErrMsg(null);
    try {
      const res = await workspaceWorkbench.writeFile(sessionId, {
        root: tab.root || undefined,
        worktree: tab.worktreeId,
        path: tab.path,
        content: tab.content,
        expected_etag: forceOverwrite ? undefined : tab.etag,
      });
      setTabs((prev) =>
        prev.map((x) =>
          x.key === key
            ? {
                ...x,
                savedContent: tab.content,
                etag: res.etag,
                sizeBytes: res.size_bytes,
                conflict: null,
              }
            : x,
        ),
      );
      toast(t("wb.saved"));
      setLocalRefresh((n) => n + 1);
    } catch (e) {
      if (e instanceof EtagConflictError) {
        setTabs((prev) => prev.map((x) => (x.key === key ? { ...x, conflict: e.conflict } : x)));
      } else {
        setErrMsg(errorText(e));
      }
    } finally {
      setSaving(false);
    }
  };

  const reloadTab = async (key: string) => {
    const tab = tabs.find((x) => x.key === key);
    if (!tab) return;
    try {
      const res = await workspaceWorkbench.readFile(
        sessionId,
        tab.path,
        tab.root || undefined,
        tab.worktreeId,
      );
      setTabs((prev) =>
        prev.map((x) =>
          x.key === key
            ? {
                ...x,
                content: res.content,
                savedContent: res.content,
                etag: res.etag,
                sizeBytes: res.size_bytes,
                conflict: null,
              }
            : x,
        ),
      );
    } catch (e) {
      setErrMsg(errorText(e));
    }
  };

  const closeTab = (key: string) => {
    clearTabViewState(key);
    const remaining = tabs.filter((x) => x.key !== key);
    setTabs(remaining);
    if (activeTabKey === key) {
      if (remaining.length === 0) {
        setActiveTabKey(null);
      } else {
        // Return to the most recently used remaining tab (e.g. the file jumped from).
        const mru = remaining.reduce((best, cur) =>
          (cur.lastUsedAt ?? 0) > (best.lastUsedAt ?? 0) ? cur : best,
        );
        if (mru.evicted) {
          void openFile(mru.root, mru.path);
        } else {
          setActiveTabKey(mru.key);
        }
      }
    }
  };

  const reorderTab = useCallback((key: string, toIndex: number) => {
    setTabs((prev) => {
      const from = prev.findIndex((t) => t.key === key);
      if (from < 0) return prev;
      const to = Math.max(0, Math.min(toIndex, prev.length - 1));
      if (from === to) return prev;
      const next = prev.slice();
      const [item] = next.splice(from, 1);
      next.splice(to, 0, item);
      return next;
    });
  }, []);

  const primaryRoot = roots.find((r) => r.alias === activeRoot) ?? roots[0];
  const branchText = gitStatus?.branch ?? primaryRoot?.branch ?? null;
  const badgeText = [primaryRoot?.ssh_host ? `ssh://${primaryRoot.ssh_host}` : null, branchText]
    .filter(Boolean)
    .join(" · ");

  const effectiveTabs = tabs.map((tab) => {
    const locked =
      !!tab.worktreeId &&
      worktrees.some(
        (w) =>
          w.id === tab.worktreeId &&
          !w.is_current_session &&
          w.oort_session_running &&
          !unlockedWorktrees[w.id],
      );
    return locked ? { ...tab, readOnly: true } : tab;
  });

  const activeTab = effectiveTabs.find((x) => x.key === activeTabKey) ?? null;

  return (
    <section className={`wb-pane ${isPhone ? "wb-mobile" : ""}`} aria-label={t("wb.title")}>
      <header className="wb-header">
        {isPhone ? (
          <>
            <div className="wb-header-left">
              <button type="button" className="wb-icon-btn" onClick={onClose} aria-label={t("wb.back")}>
                <ArrowLeftIcon size={16} />
              </button>
              <span className="wb-header-title">{t("wb.title")}</span>
            </div>
            <div className="wb-header-right">
              <WorktreeSwitcher
                worktrees={worktrees}
                activeWorktreeId={activeWorktreeId}
                onSelectWorktree={setActiveWorktreeId}
              />
              {branchText && <span className="wb-env-pill wb-env-pill-sq mono">{branchText}</span>}
              <button
                type="button"
                className="wb-icon-btn"
                aria-label={t("wb.reload")}
                title={t("wb.reload")}
                onClick={refreshWorkspace}
              >
                <RefreshIcon size={15} />
              </button>
              <button
                type="button"
                className="wb-icon-btn"
                aria-label={t("wb.quickOpen")}
                title={t("wb.quickOpen")}
                onClick={() => {
                  setMobileTab("files");
                  onModeChange("files");
                  setBrowseSeq((n) => n + 1);
                }}
              >
                <SearchIcon size={16} />
              </button>
            </div>
          </>
        ) : (
          <>
            <div className="wb-header-left">
              <AnimatePresence initial={false}>
                {maximized && onToggleMaximize && (
                  <motion.div
                    key="chat-restore"
                    className="wb-chat-restore-wrap"
                    initial={reduced ? false : { width: 0, opacity: 0, x: -6 }}
                    animate={{ width: "auto", opacity: 1, x: 0 }}
                    exit={reduced ? { opacity: 0 } : { width: 0, opacity: 0, x: -6 }}
                    transition={reduced ? { duration: 0 } : unfold}
                  >
                    <button
                      type="button"
                      className="wb-chat-restore-btn"
                      onClick={onToggleMaximize}
                      title={t("wb.restoreChat")}
                      aria-label={t("wb.restoreChat")}
                    >
                      <CtxIcon kind="panelOpen" />
                      <span>{t("wb.showChat")}</span>
                    </button>
                    <span className="wb-header-sep" aria-hidden="true" />
                  </motion.div>
                )}
              </AnimatePresence>
              <LayoutGroup id="wb-mode">
                <div className="wb-mode-tabs">
                  <button
                    type="button"
                    className={`wb-mode-tab ${mode === "files" ? "active" : ""}`}
                    onClick={() => onModeChange("files")}
                  >
                    {mode === "files" &&
                      (reduced ? (
                        <span className="wb-mode-tab-pill" />
                      ) : (
                        <motion.span layoutId="wb-mode-pill" className="wb-mode-tab-pill" transition={snappy} />
                      ))}
                    <span>{t("wb.files")}</span>
                  </button>
                  <button
                    type="button"
                    className={`wb-mode-tab ${mode === "git" ? "active" : ""}`}
                    onClick={() => onModeChange("git")}
                  >
                    {mode === "git" &&
                      (reduced ? (
                        <span className="wb-mode-tab-pill" />
                      ) : (
                        <motion.span layoutId="wb-mode-pill" className="wb-mode-tab-pill" transition={snappy} />
                      ))}
                    <span>{t("wb.git")}</span>
                    {changesCount > 0 && <span className="wb-count-pill mono">{changesCount}</span>}
                  </button>
                  {inspectorContent && (
                    <button
                      type="button"
                      className={`wb-mode-tab ${mode === "inspect" ? "active" : ""}`}
                      onClick={() => onModeChange("inspect")}
                    >
                      {mode === "inspect" &&
                        (reduced ? (
                          <span className="wb-mode-tab-pill" />
                        ) : (
                          <motion.span layoutId="wb-mode-pill" className="wb-mode-tab-pill" transition={snappy} />
                        ))}
                      <span>{t("wb.inspect")}</span>
                    </button>
                  )}
                  {canTerminal && (
                    <button
                      type="button"
                      className={`wb-mode-tab ${mode === "terminal" ? "active" : ""}`}
                      onClick={onSwitchTerminal}
                    >
                      {mode === "terminal" &&
                        (reduced ? (
                          <span className="wb-mode-tab-pill" />
                        ) : (
                          <motion.span layoutId="wb-mode-pill" className="wb-mode-tab-pill" transition={snappy} />
                        ))}
                      <span>{t("wb.terminal")}</span>
                    </button>
                  )}
                </div>
              </LayoutGroup>
            </div>
            <div className="wb-header-right">
              <WorktreeSwitcher
                worktrees={worktrees}
                activeWorktreeId={activeWorktreeId}
                onSelectWorktree={setActiveWorktreeId}
              />
              {mode === "git" && (!gitStatus || gitStatus.is_git_repo) ? (
                <GitBranchSyncBar
                  sessionId={sessionId}
                  activeRoot={activeRoot}
                  worktreeId={worktreeArg}
                  worktrees={worktrees}
                  forceReadOnly={isConcurrentReadOnly}
                  status={gitStatus}
                  onSelectWorktree={setActiveWorktreeId}
                  onViewBranchHistory={(branch) => {
                    onModeChange("git");
                    setHistoryRefRequest((prev) => ({ ref: branch, seq: (prev?.seq ?? 0) + 1 }));
                  }}
                  onOpenSession={openLinkedSession}
                  onMutated={() => setLocalRefresh((n) => n + 1)}
                  onError={setErrMsg}
                  onToast={toast}
                />
              ) : (
                badgeText && <span className="wb-env-pill mono">{badgeText}</span>
              )}
              {onToggleMaximize && (
                <button
                  type="button"
                  className={`wb-icon-btn wb-max-btn ${maximized ? "active" : ""}`}
                  onClick={onToggleMaximize}
                  title={maximized ? t("wb.restore") : t("wb.maximize")}
                  aria-label={maximized ? t("wb.restore") : t("wb.maximize")}
                  aria-pressed={maximized}
                >
                  {maximized ? <MinimizeIcon size={14} /> : <MaximizeIcon size={14} />}
                </button>
              )}
              <button type="button" className="wb-icon-btn wb-close-btn" onClick={onClose} aria-label={t("wb.close")}>
                <XIcon size={15} />
              </button>
            </div>
          </>
        )}
      </header>

      {isPhone && (
        <div className="wb-mobile-switcher">
          <div className={`wb-seg ${inspectorContent ? "wb-seg-4" : "wb-seg-3"}`}>
            <button
              type="button"
              className={mobileTab === "files" ? "active" : ""}
              onClick={() => {
                setMobileTab("files");
                onModeChange("files");
              }}
            >
              {t("wb.files")}
            </button>
            <button
              type="button"
              className={mobileTab === "editor" ? "active" : ""}
              onClick={() => {
                setMobileTab("editor");
                onModeChange("files");
              }}
            >
              {t("wb.editor")}
            </button>
            <button
              type="button"
              className={mobileTab === "git" ? "active" : ""}
              onClick={() => {
                setMobileTab("git");
                onModeChange("git");
              }}
            >
              {t("wb.git")}
              {changesCount > 0 ? ` (${changesCount})` : ""}
            </button>
            {inspectorContent && (
              <button
                type="button"
                className={mobileTab === "inspect" ? "active" : ""}
                onClick={() => {
                  setMobileTab("inspect");
                  onModeChange("inspect");
                }}
              >
                {t("wb.inspect")}
              </button>
            )}
          </div>
        </div>
      )}

      <AnimatePresence initial={false}>
        {isViewingOtherWorktree && inspectedWorktree && (
          <motion.div
            key="wb-wt-banner"
            variants={reduced ? instantCollapse : collapse}
            initial="closed"
            animate="open"
            exit="closed"
            style={{ overflow: "hidden" }}
          >
            <WorktreeContextBanner
              sessionId={sessionId}
              worktree={inspectedWorktree}
              unlocked={!!unlockedWorktrees[inspectedWorktree.id]}
              onToggleUnlock={() =>
                setUnlockedWorktrees((prev) => ({
                  ...prev,
                  [inspectedWorktree.id]: !prev[inspectedWorktree.id],
                }))
              }
              onReturnToSession={() => setActiveWorktreeId(null)}
              onOpenSession={openLinkedSession}
            />
          </motion.div>
        )}
      </AnimatePresence>

      <AnimatePresence initial={false}>
        {errMsg && (
          <motion.div
            key="wb-err"
            className="wb-err-banner"
            variants={reduced ? instantCollapse : collapse}
            initial="closed"
            animate="open"
            exit="closed"
            style={{ overflow: "hidden" }}
          >
            <span>{errMsg}</span>
            <button type="button" onClick={() => setErrMsg(null)} aria-label={t("wb.close")}>
              <XIcon size={13} />
            </button>
          </motion.div>
        )}
      </AnimatePresence>

      <motion.div
        key={isPhone ? mobileTab : mode}
        className="wb-body"
        initial={reduced ? false : { opacity: 0, y: 4 }}
        animate={{ opacity: 1, y: 0 }}
        transition={reduced ? { duration: 0 } : fadeSlow}
      >
        {(isPhone ? mobileTab === "inspect" : mode === "inspect") && inspectorContent ? (
          <div className="wb-inspect-body">{inspectorContent}</div>
        ) : !isPhone && mode === "terminal" && terminalContent ? (
          <div className="wb-terminal-body">{terminalContent}</div>
        ) : (isPhone ? mobileTab === "git" : mode === "git") ? (
          <GitPanel
            sessionId={sessionId}
            roots={roots}
            activeRoot={activeRoot}
            onSelectRoot={setActiveRoot}
            worktreeId={worktreeArg}
            worktrees={worktrees}
            inspectedWorktree={inspectedWorktree}
            forceReadOnly={isConcurrentReadOnly}
            onSelectWorktree={setActiveWorktreeId}
            onOpenSession={openLinkedSession}
            historyRefRequest={historyRefRequest}
            refreshKey={refreshKey + localRefresh}
            isPhone={isPhone}
            initialFile={gitInitialFile}
            onStatusChanged={(count, st) => {
              setGitStatus(st);
              onChangesCountChange?.(count);
            }}
            onSendReviewComment={(prompt) => {
              if (onSendToAgent) onSendToAgent(prompt);
              else onQuoteToChat(prompt);
            }}
            onError={setErrMsg}
            onToast={toast}
            worktreeActive={worktreeActive}
            busySession={busySession}
            onWorktreeChanged={onWorktreeChanged}
          />
        ) : isPhone ? (
          mobileTab === "files" ? (
            <MobileFilesView
              sessionId={sessionId}
              roots={roots}
              activeRoot={activeRoot}
              worktreeId={worktreeArg}
              forceReadOnly={isConcurrentReadOnly}
              activePath={activeTab?.path ?? null}
              refreshKey={refreshKey + localRefresh}
              browseSeq={browseSeq}
              onOpenFile={(r, p) => void openFile(r, p)}
              onQuoteToChat={onQuoteToChat}
              onChanged={refreshWorkspace}
              onError={setErrMsg}
              onToast={toast}
            />
          ) : (
            <EditorArea
              tabs={effectiveTabs}
              activeKey={activeTabKey}
              saving={saving}
              onSelectTab={selectTab}
              onCloseTab={closeTab}
              onChangeContent={(k, next) =>
                setTabs((prev) => prev.map((x) => (x.key === k ? { ...x, content: next } : x)))
              }
              onSave={(k, force) => void saveTab(k, force)}
              onReload={(k) => void reloadTab(k)}
              onCompareDiff={(tab) => {
                setGitInitialFile({ root: tab.root, path: tab.path });
                onModeChange("git");
              }}
              onQuoteSelection={(tab, sel) => {
                const ref = formatSelectionRef(tab.path, sel.startLine, sel.endLine, tab.root || undefined);
                onQuoteToChat(`${ref}\n\`\`\`\n${sel.text}\n\`\`\``);
                toast(t("wb.quoteToChat"));
              }}
              onGotoDefinition={(tab, req) => void handleGotoDefinition(tab, req)}
              definitions={definitions}
              onPickDefinition={(loc) => {
                if (!activeTab) return;
                navigateToLocation(
                  { root: activeTab.root, path: activeTab.path, line: definitions?.anchorLine ?? 1, col: 1 },
                  loc,
                );
              }}
              onDismissDefinitions={() => setDefinitions(null)}
              resolvingDef={resolvingDef}
              canNavBack={navHistory.index > 0}
              canNavForward={navHistory.index >= 0 && navHistory.index < navHistory.entries.length - 1}
              onNavBack={handleNavBack}
              onNavForward={handleNavForward}
              jumpRequest={jumpRequest}
            />
          )
        ) : (
          <div className={`wb-files-split ${explorerCollapsed ? "sidebar-collapsed" : ""}`}>
            <AnimatePresence initial={false}>
              {!explorerCollapsed && (
                <motion.div
                  key="explorer-slot"
                  className="wb-explorer-slot"
                  initial={{ width: 0, opacity: 0 }}
                  animate={{ width: explorerWidth, opacity: 1 }}
                  exit={{ width: 0, opacity: 0 }}
                  transition={reduced || resizingExplorer ? { duration: 0 } : unfold}
                >
                  <FileExplorerTree
                    sessionId={sessionId}
                    roots={roots}
                    activeRoot={activeRoot}
                    worktreeId={worktreeArg}
                    forceReadOnly={isConcurrentReadOnly}
                    activePath={activeTab?.path ?? null}
                    refreshKey={refreshKey + localRefresh}
                    onSelectFile={(r, p) => void openFile(r, p)}
                    onQuotePath={(r, p) => onQuoteToChat(r ? `@${r}/${p}` : `@${p}`)}
                    onChanged={refreshWorkspace}
                    onError={setErrMsg}
                    onCollapse={() => setExplorerCollapsed(true)}
                  />
                </motion.div>
              )}
            </AnimatePresence>
            <div className="wb-split-right">
              {!explorerCollapsed && (
                <div
                  className={`wb-split-resizer ${resizingExplorer ? "dragging" : ""}`}
                  onPointerDown={startExplorerResize}
                  role="separator"
                  aria-orientation="vertical"
                />
              )}
              <EditorArea
                leading={
                  explorerCollapsed ? (
                    <button
                      type="button"
                      className="wb-square-btn sm"
                      title={t("wb.expandFileList")}
                      aria-label={t("wb.expandFileList")}
                      onClick={() => setExplorerCollapsed(false)}
                    >
                      <CtxIcon kind="panelOpen" />
                    </button>
                  ) : undefined
                }
                tabs={effectiveTabs}
                activeKey={activeTabKey}
                saving={saving}
                onSelectTab={selectTab}
                onCloseTab={closeTab}
                onReorderTab={reorderTab}
                onChangeContent={(k, next) =>
                  setTabs((prev) => prev.map((x) => (x.key === k ? { ...x, content: next } : x)))
                }
                onSave={(k, force) => void saveTab(k, force)}
                onReload={(k) => void reloadTab(k)}
                onCompareDiff={(tab) => {
                  setGitInitialFile({ root: tab.root, path: tab.path });
                  onModeChange("git");
                }}
                onQuoteSelection={(tab, sel) => {
                  const ref = formatSelectionRef(tab.path, sel.startLine, sel.endLine, tab.root || undefined);
                  onQuoteToChat(`${ref}\n\`\`\`\n${sel.text}\n\`\`\``);
                  toast(t("wb.quoteToChat"));
                }}
                onGotoDefinition={(tab, req) => void handleGotoDefinition(tab, req)}
                definitions={definitions}
                onPickDefinition={(loc) => {
                  if (!activeTab) return;
                  navigateToLocation(
                    { root: activeTab.root, path: activeTab.path, line: definitions?.anchorLine ?? 1, col: 1 },
                    loc,
                  );
                }}
                onDismissDefinitions={() => setDefinitions(null)}
                resolvingDef={resolvingDef}
                canNavBack={navHistory.index > 0}
                canNavForward={navHistory.index >= 0 && navHistory.index < navHistory.entries.length - 1}
                onNavBack={handleNavBack}
                onNavForward={handleNavForward}
                jumpRequest={jumpRequest}
              />
            </div>
          </div>
        )}
      </motion.div>
    </section>
  );
}

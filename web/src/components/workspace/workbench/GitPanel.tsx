import { AnimatePresence, motion, useReducedMotion } from "motion/react";
import { useCallback, useEffect, useRef, useState } from "react";
import {
  workspaceWorkbench,
  type GitBranchEntry,
  type GitCommitFile,
  type GitCompareResponse,
  type GitDiffResponse,
  type GitLogEntry,
  type GitShowResponse,
  type GitStatusEntry,
  type GitStatusResponse,
  type GitWorktreeEntry,
  type WorkbenchRootInfo,
} from "../../../api/workspaceWorkbench";
import { errorText } from "../../../api";
import { useT } from "../../../i18n";
import { NO_AUTOFILL_PROPS } from "../../../lib/noAutofill";
import {
  ChevronRightIcon,
  HistoryIcon,
  MinusIcon,
  PlusIcon,
  RefreshIcon,
  SparkIcon,
  Spinner,
  UndoIcon,
} from "../../../brand/Icons";
import { collapse, glide, instantCollapse, unfold } from "../../../lib/motion";
import { selectedIn, sideOfNext, slidePane } from "../../../lib/paneSlide";
import { Select } from "../../ui";
import { EditableDiffView } from "./EditableDiffView";
import { GitBranchSyncBar } from "./GitBranchSyncBar";
import { CompareFileDiffView, CompareFileList } from "./GitCompareView";
import { CommitDetailView, CommitHistoryList } from "./GitHistoryView";
import { GitWorktreeFooter } from "./GitWorktreeFooter";
import { FileNodeIcon } from "./treeIcons";
import { loadSize, saveSize, SIZE_KEYS } from "./workbenchPrefs";

export { GitBranchSyncBar };

interface GitPanelProps {
  sessionId: string;
  roots: WorkbenchRootInfo[];
  activeRoot: string;
  onSelectRoot: (alias: string) => void;
  worktreeId?: string;
  worktrees?: GitWorktreeEntry[];
  inspectedWorktree?: GitWorktreeEntry | null;
  forceReadOnly?: boolean;
  onSelectWorktree?: (worktreeId: string | null) => void;
  onOpenSession?: (targetSessionId: string) => void;
  historyRefRequest?: { ref: string; seq: number } | null;
  refreshKey: number;
  isPhone?: boolean;
  initialFile?: { root: string; path: string } | null;
  onStatusChanged: (count: number, status: GitStatusResponse | null) => void;
  onSendReviewComment?: (prompt: string) => void;
  onError: (msg: string) => void;
  onToast: (msg: string) => void;
  /** The session runs in its own Git worktree (#106): show merge / PR / discard. */
  worktreeActive?: boolean;
  busySession?: boolean;
  onWorktreeChanged?: () => void;
}

export function GitPanel({
  sessionId,
  roots,
  activeRoot,
  onSelectRoot,
  worktreeId,
  worktrees = [],
  inspectedWorktree = null,
  forceReadOnly = false,
  onSelectWorktree,
  onOpenSession,
  historyRefRequest,
  refreshKey,
  isPhone = false,
  initialFile,
  onStatusChanged,
  onSendReviewComment,
  onError,
  onToast,
  worktreeActive = false,
  busySession = false,
  onWorktreeChanged,
}: GitPanelProps) {
  const t = useT();
  const reduced = useReducedMotion();
  const move = reduced ? { duration: 0 } : unfold;
  const [status, setStatus] = useState<GitStatusResponse | null>(null);
  const [branches, setBranches] = useState<GitBranchEntry[]>([]);
  const [selected, setSelected] = useState<{ path: string; staged: boolean; untracked?: boolean } | null>(null);
  const [diff, setDiff] = useState<GitDiffResponse | null>(null);
  const [loadingDiff, setLoadingDiff] = useState(false);
  const [refreshing, setRefreshing] = useState(false);
  const [commitMsg, setCommitMsg] = useState("");
  const [amend, setAmend] = useState(false);
  const [busyAction, setBusyAction] = useState(false);
  const [generatingMsg, setGeneratingMsg] = useState(false);
  const [collapsedGroups, setCollapsedGroups] = useState<Record<"staged" | "unstaged" | "untracked", boolean>>({
    staged: false,
    unstaged: false,
    untracked: false,
  });

  const [view, setView] = useState<"changes" | "compare" | "history">("changes");
  const [historyRef, setHistoryRef] = useState("");
  const [commits, setCommits] = useState<GitLogEntry[]>([]);
  const [selectedSha, setSelectedSha] = useState<string | null>(null);
  const [expandedSha, setExpandedSha] = useState<string | null>(null);
  const [commitDetail, setCommitDetail] = useState<GitShowResponse | null>(null);
  const [loadingCommitDetail, setLoadingCommitDetail] = useState(false);
  const [activeCommitFile, setActiveCommitFile] = useState<GitCommitFile | null>(null);

  const [compareBase, setCompareBase] = useState("");
  const [compare, setCompare] = useState<GitCompareResponse | null>(null);
  const [loadingCompare, setLoadingCompare] = useState(false);
  const [activeCompareFile, setActiveCompareFile] = useState<GitCommitFile | null>(null);

  const [sidebarWidth, setSidebarWidth] = useState(() => loadSize(SIZE_KEYS.gitSidebarPx, 296, 180, 480));
  const [resizingSidebar, setResizingSidebar] = useState(false);
  const [historyCollapsed, setHistoryCollapsed] = useState(false);

  const layoutRef = useRef<HTMLDivElement>(null);
  /** Shows another diff; it slides in from the side its entry of `list` lies on. */
  const slideDiff = (list: string, change: () => void) => {
    const part = (selector: string) => layoutRef.current?.querySelector<HTMLElement>(selector) ?? null;
    slidePane({ pane: () => part(".wb-git-main"), side: sideOfNext(() => selectedIn([part(list)])), change });
  };
  const showView = (next: typeof view) => next !== view && slideDiff(".wb-git-view-switch", () => setView(next));

  const effectiveReadOnly = !!status?.read_only || forceReadOnly;

  // Reset per-worktree state when switching worktree or root.
  useEffect(() => {
    setSelected(null);
    setDiff(null);
    setHistoryRef("");
    setCompareBase(inspectedWorktree?.base_ref ?? "");
    setCompare(null);
    setActiveCompareFile(null);
  }, [activeRoot, worktreeId, inspectedWorktree?.base_ref]);

  // Honor external "View commit history" requests from the header branch picker.
  useEffect(() => {
    if (!historyRefRequest) return;
    setHistoryRef(historyRefRequest.ref);
    setView("history");
  }, [historyRefRequest]);

  const startSidebarResize = (e: React.PointerEvent<HTMLDivElement>) => {
    if (e.button !== 0) return;
    e.preventDefault();
    const startX = e.clientX;
    const startW = sidebarWidth;
    setResizingSidebar(true);
    const onMove = (ev: PointerEvent) => {
      last = Math.max(180, Math.min(480, Math.round(startW + (ev.clientX - startX))));
      setSidebarWidth(last);
    };
    let last = startW;
    const onUp = () => {
      setResizingSidebar(false);
      saveSize(SIZE_KEYS.gitSidebarPx, last);
      window.removeEventListener("pointermove", onMove);
      window.removeEventListener("pointerup", onUp);
    };
    window.addEventListener("pointermove", onMove);
    window.addEventListener("pointerup", onUp);
  };

  const onStatusChangedRef = useRef(onStatusChanged);
  onStatusChangedRef.current = onStatusChanged;

  const loadStatus = useCallback(async () => {
    try {
      const res = await workspaceWorkbench.gitStatus(sessionId, activeRoot || undefined, worktreeId);
      setStatus(res);
      const total = res.staged.length + res.unstaged.length + res.untracked.length;
      onStatusChangedRef.current(total, res);
    } catch (e) {
      onError(errorText(e));
    }
  }, [sessionId, activeRoot, worktreeId, onError]);

  const loadBranches = useCallback(async () => {
    try {
      const res = await workspaceWorkbench.gitBranches(sessionId, activeRoot || undefined, worktreeId);
      setBranches(res.branches);
    } catch {
      // Non-fatal; status already surfaces git errors.
    }
  }, [sessionId, activeRoot, worktreeId]);

  useEffect(() => {
    void loadStatus();
  }, [loadStatus, refreshKey]);

  useEffect(() => {
    if (status?.is_git_repo) void loadBranches();
  }, [loadBranches, refreshKey, status?.is_git_repo, status?.branch]);

  useEffect(() => {
    if (initialFile && initialFile.root === activeRoot) {
      setSelected({ path: initialFile.path, staged: false });
    }
  }, [initialFile, activeRoot]);

  // Auto-select first changed file when nothing is selected.
  useEffect(() => {
    if (!status) return;
    if (selected) {
      const exists =
        (selected.staged && status.staged.some((f) => f.path === selected.path)) ||
        (!selected.staged &&
          (status.unstaged.some((f) => f.path === selected.path) ||
            status.untracked.some((f) => f.path === selected.path)));
      if (exists) return;
    }
    if (status.unstaged[0]) {
      setSelected({ path: status.unstaged[0].path, staged: false });
    } else if (status.staged[0]) {
      setSelected({ path: status.staged[0].path, staged: true });
    } else if (status.untracked[0]) {
      setSelected({ path: status.untracked[0].path, staged: false, untracked: true });
    } else {
      setSelected(null);
      setDiff(null);
    }
  }, [status, selected]);

  const loadDiff = useCallback(async () => {
    if (!selected) {
      setDiff(null);
      return;
    }
    setLoadingDiff(true);
    try {
      const res = await workspaceWorkbench.gitDiff(sessionId, {
        root: activeRoot || undefined,
        worktree: worktreeId,
        path: selected.path,
        staged: selected.staged,
      });
      setDiff(res);
    } catch (e) {
      onError(errorText(e));
    } finally {
      setLoadingDiff(false);
    }
  }, [sessionId, activeRoot, worktreeId, selected, onError]);

  useEffect(() => {
    void loadDiff();
  }, [loadDiff]);

  const loadLog = useCallback(async () => {
    try {
      const res = await workspaceWorkbench.gitLog(sessionId, activeRoot || undefined, 30, {
        worktree: worktreeId,
        refName: historyRef || undefined,
      });
      setCommits(res.commits);
      setSelectedSha((cur) => {
        const next = cur && res.commits.some((c) => c.sha === cur) ? cur : (res.commits[0]?.sha ?? null);
        setExpandedSha((prev) => (prev && res.commits.some((c) => c.sha === prev) ? prev : next));
        return next;
      });
    } catch (e) {
      onError(errorText(e));
    }
  }, [sessionId, activeRoot, worktreeId, historyRef, onError]);

  useEffect(() => {
    if (status?.is_git_repo) void loadLog();
  }, [loadLog, refreshKey, status?.is_git_repo, status?.head_sha]);

  const loadCompare = useCallback(async () => {
    setLoadingCompare(true);
    try {
      const res = await workspaceWorkbench.gitCompare(sessionId, {
        root: activeRoot || undefined,
        worktree: worktreeId,
        base: compareBase || undefined,
      });
      setCompare(res);
      if (!compareBase && res.base) setCompareBase(res.base);
      setActiveCompareFile((cur) =>
        cur && res.files.some((f) => f.path === cur.path) ? cur : (res.files[0] ?? null),
      );
    } catch (e) {
      onError(errorText(e));
    } finally {
      setLoadingCompare(false);
    }
  }, [sessionId, activeRoot, worktreeId, compareBase, onError]);

  useEffect(() => {
    if (view === "compare" && status?.is_git_repo) {
      void loadCompare();
    }
  }, [view, status?.is_git_repo, status?.head_sha, refreshKey, loadCompare]);

  const refreshAll = async () => {
    setRefreshing(true);
    try {
      await loadStatus();
      await loadDiff();
      if (view === "history") await loadLog();
      if (view === "compare") await loadCompare();
    } finally {
      setRefreshing(false);
    }
  };

  const runAction = async (fn: () => Promise<unknown>, toastMsg?: string) => {
    setBusyAction(true);
    try {
      await fn();
      if (toastMsg) onToast(toastMsg);
      await refreshAll();
    } catch (e) {
      onError(errorText(e));
    } finally {
      setBusyAction(false);
    }
  };

  const handleAiMessage = async () => {
    setGeneratingMsg(true);
    try {
      const res = await workspaceWorkbench.gitCommitMessage(
        sessionId,
        activeRoot || undefined,
        worktreeId,
      );
      setCommitMsg(res.message);
    } catch (e) {
      onError(errorText(e));
    } finally {
      setGeneratingMsg(false);
    }
  };

  const handleCommit = () =>
    void runAction(async () => {
      const res = await workspaceWorkbench.gitCommit(sessionId, {
        root: activeRoot || undefined,
        worktree: worktreeId,
        message: commitMsg,
        amend,
      });
      setCommitMsg("");
      setAmend(false);
      onToast(res.sha ? `Committed ${res.sha}` : "Committed");
    });

  useEffect(() => {
    if (view !== "history" || !selectedSha) return;
    let cancelled = false;
    setLoadingCommitDetail(true);
    setCommitDetail(null);
    setActiveCommitFile(null);
    workspaceWorkbench
      .gitShow(sessionId, selectedSha, activeRoot || undefined, worktreeId)
      .then((res) => {
        if (cancelled) return;
        setCommitDetail(res);
        setActiveCommitFile(res.files[0] ?? null);
      })
      .catch((e) => {
        if (!cancelled) onError(errorText(e));
      })
      .finally(() => {
        if (!cancelled) setLoadingCommitDetail(false);
      });
    return () => {
      cancelled = true;
    };
  }, [view, sessionId, activeRoot, worktreeId, selectedSha, onError]);

  const handleSelectCommit = (sha: string) => {
    if (sha === selectedSha) {
      setExpandedSha((prev) => (prev === sha ? null : sha));
    } else {
      slideDiff(".wb-commit-list", () => {
        setSelectedSha(sha);
        setExpandedSha(sha);
      });
    }
  };

  if (status && !status.is_git_repo) {
    return <div className="wb-editor-empty">{t("wb.notGitRepo")}</div>;
  }

  const totalChanges = status ? status.staged.length + status.unstaged.length + status.untracked.length : 0;

  // Target consistency for GitWorktreeFooter: never show Merge/Discard for the current chat's
  // worktree while inspecting a different worktree.
  const isViewingOtherWorktree = !!inspectedWorktree && !inspectedWorktree.is_current_session;
  const footerSessionId = isViewingOtherWorktree
    ? (inspectedWorktree?.oort_session_id ?? null)
    : worktreeActive
      ? sessionId
      : null;
  const footerBusy = isViewingOtherWorktree
    ? !!inspectedWorktree?.oort_session_running
    : busySession;

  const renderGroup = (
    title: string,
    entries: GitStatusEntry[],
    kind: "staged" | "unstaged" | "untracked",
  ) => {
    const isCollapsed = collapsedGroups[kind];
    const listId = `wb-git-group-${kind}`;
    return (
      <div className="wb-git-group">
        <div className="wb-git-group-head">
          <button
            type="button"
            className="wb-git-group-toggle"
            aria-expanded={!isCollapsed}
            aria-controls={listId}
            onClick={() => setCollapsedGroups((prev) => ({ ...prev, [kind]: !prev[kind] }))}
          >
            <motion.span
              className="wb-git-group-chev"
              aria-hidden="true"
              initial={false}
              animate={{ rotate: isCollapsed ? 0 : 90 }}
              transition={move}
            >
              <ChevronRightIcon size={13} />
            </motion.span>
            <span>{title}</span>
            <span className="wb-git-group-count mono">{entries.length}</span>
          </button>
          {!effectiveReadOnly && entries.length > 0 && kind === "staged" && (
            <button
              type="button"
              className="wb-link-btn"
              disabled={busyAction}
              onClick={() =>
                void runAction(() =>
                  workspaceWorkbench.gitUnstage(sessionId, {
                    root: activeRoot || undefined,
                    worktree: worktreeId,
                    all: true,
                  }),
                )
              }
            >
              {t("wb.unstageAll")}
            </button>
          )}
          {!effectiveReadOnly && entries.length > 0 && kind === "unstaged" && (
            <button
              type="button"
              className="wb-link-btn"
              disabled={busyAction}
              onClick={() =>
                void runAction(() =>
                  workspaceWorkbench.gitStage(sessionId, {
                    root: activeRoot || undefined,
                    worktree: worktreeId,
                    all: true,
                  }),
                )
              }
            >
              {t("wb.stageAll")}
            </button>
          )}
        </div>
        <AnimatePresence initial={false}>
          {!isCollapsed && (
            <motion.div
              key={listId}
              id={listId}
              className="wb-git-group-motion"
              variants={reduced ? instantCollapse : collapse}
              initial="closed"
              animate="open"
              exit="closed"
            >
              <div className="wb-git-group-list">
                {entries.map((entry) => {
                  const isSel = selected?.path === entry.path && selected.staged === (kind === "staged");
                  const name = entry.path.split("/").pop() ?? entry.path;
                  return (
                    <div
                      key={`${kind}:${entry.path}`}
                      className={`wb-git-row ${isSel ? "selected" : ""}`}
                      aria-current={isSel ? "page" : undefined}
                    >
                      <button
                        type="button"
                        className="wb-git-row-btn mono"
                        title={entry.path}
                        onClick={() => {
                          if (isSel) return;
                          slideDiff(".wb-git-changes-scroll", () =>
                            setSelected({ path: entry.path, staged: kind === "staged", untracked: kind === "untracked" }),
                          );
                        }}
                      >
                        <FileNodeIcon name={name} />
                        <span className="wb-tree-name">{name}</span>
                      </button>
                      <div className="wb-tree-meta">
                        {!effectiveReadOnly && (
                          <span className="wb-row-actions">
                            {kind === "staged" ? (
                              <button
                                type="button"
                                className="wb-mini-btn"
                                title={t("wb.unstageFile")}
                                aria-label={t("wb.unstageFile")}
                                onClick={() =>
                                  void runAction(() =>
                                    workspaceWorkbench.gitUnstage(sessionId, {
                                      root: activeRoot || undefined,
                                      worktree: worktreeId,
                                      paths: [entry.path],
                                    }),
                                  )
                                }
                              >
                                <MinusIcon size={13} />
                              </button>
                            ) : kind === "unstaged" ? (
                              <>
                                <button
                                  type="button"
                                  className="wb-mini-btn is-danger"
                                  title={t("wb.discardFile")}
                                  aria-label={t("wb.discardFile")}
                                  onClick={() => {
                                    if (!window.confirm(t("wb.confirmDiscard", { path: entry.path }))) return;
                                    void runAction(() =>
                                      workspaceWorkbench.gitDiscard(sessionId, {
                                        root: activeRoot || undefined,
                                        worktree: worktreeId,
                                        paths: [entry.path],
                                        untracked: false,
                                      }),
                                    );
                                  }}
                                >
                                  <UndoIcon size={13} />
                                </button>
                                <button
                                  type="button"
                                  className="wb-mini-btn"
                                  title={t("wb.stageFile")}
                                  aria-label={t("wb.stageFile")}
                                  onClick={() =>
                                    void runAction(() =>
                                      workspaceWorkbench.gitStage(sessionId, {
                                        root: activeRoot || undefined,
                                        worktree: worktreeId,
                                        paths: [entry.path],
                                      }),
                                    )
                                  }
                                >
                                  <PlusIcon size={13} />
                                </button>
                              </>
                            ) : (
                              <button
                                type="button"
                                className="wb-mini-btn"
                                title={t("wb.stageFile")}
                                aria-label={t("wb.stageFile")}
                                onClick={() =>
                                  void runAction(() =>
                                    workspaceWorkbench.gitStage(sessionId, {
                                      root: activeRoot || undefined,
                                      worktree: worktreeId,
                                      paths: [entry.path],
                                    }),
                                  )
                                }
                              >
                                <PlusIcon size={13} />
                              </button>
                            )}
                          </span>
                        )}
                        <span className={`wb-git-badge st-${entry.status.toLowerCase()} ${kind === "staged" ? "is-staged" : ""}`}>
                          {entry.status}
                        </span>
                      </div>
                    </div>
                  );
                })}
              </div>
            </motion.div>
          )}
        </AnimatePresence>
      </div>
    );
  };

  const sidebarHidden = historyCollapsed && view === "history" && !isPhone;
  const compareTabLabel = compare?.base || compareBase
    ? t("wb.compareTab", { base: compare?.base || compareBase })
    : t("wb.compareLabel");

  return (
    <div ref={layoutRef} className={`wb-git-layout view-${view} ${sidebarHidden ? "sidebar-collapsed" : ""}`}>
      <AnimatePresence initial={false}>
        {!sidebarHidden && (
          <motion.div
            key="git-sidebar"
            className="wb-git-sidebar"
            initial={isPhone ? false : { width: 0, opacity: 0 }}
            animate={isPhone ? undefined : { width: sidebarWidth, opacity: 1 }}
            exit={isPhone ? undefined : { width: 0, opacity: 0 }}
            transition={reduced || resizingSidebar || isPhone ? { duration: 0 } : unfold}
          >
            {roots.length > 1 && (
              <div className="wb-git-root-select">
                <Select
                  value={activeRoot}
                  onChange={onSelectRoot}
                  ariaLabel="Workspace root"
                  align="stretch"
                  options={roots.map((r) => ({ value: r.alias, label: r.label }))}
                />
              </div>
            )}

            {isPhone && (
              <div className="wb-git-branch-bar">
                <GitBranchSyncBar
                  sessionId={sessionId}
                  activeRoot={activeRoot}
                  worktreeId={worktreeId}
                  worktrees={worktrees}
                  forceReadOnly={forceReadOnly}
                  status={status}
                  onSelectWorktree={onSelectWorktree}
                  onViewBranchHistory={(branch) => {
                    setHistoryRef(branch);
                    setView("history");
                  }}
                  onOpenSession={onOpenSession}
                  onMutated={() => void refreshAll()}
                  onError={onError}
                  onToast={onToast}
                />
              </div>
            )}

            <div className="wb-git-view-switch">
              <div className="wb-seg wb-seg-3">
                {(["changes", "compare", "history"] as const).map((tab) => (
                  <button
                    key={tab}
                    type="button"
                    className={view === tab ? "active" : ""}
                    aria-current={view === tab || undefined}
                    onClick={() => showView(tab)}
                  >
                    {view === tab && (
                      <motion.span
                        layoutId="wb-git-view-pill"
                        className="wb-seg-pill"
                        transition={reduced ? { duration: 0 } : glide}
                      />
                    )}
                    <span className="wb-seg-label">
                      {tab === "changes"
                        ? t("wb.changesTab", { count: totalChanges })
                        : tab === "compare"
                          ? compareTabLabel
                          : t("wb.historyTab", { count: commits.length })}
                    </span>
                  </button>
                ))}
              </div>
              <button
                type="button"
                className="wb-icon-btn"
                title={t("wb.reload")}
                aria-label={t("wb.reload")}
                disabled={refreshing}
                onClick={() => void refreshAll()}
              >
                {refreshing ? <Spinner size={12} /> : <RefreshIcon size={13} />}
              </button>
            </div>

            {view === "history" ? (
              <CommitHistoryList
                commits={commits}
                selectedSha={selectedSha}
                expandedSha={expandedSha}
                activeDetail={commitDetail}
                loadingDetail={loadingCommitDetail}
                activeFile={activeCommitFile}
                branches={branches}
                historyRef={historyRef}
                onHistoryRefChange={setHistoryRef}
                onSelectCommit={handleSelectCommit}
                onSelectFile={(f) => f !== activeCommitFile && slideDiff(".wb-commit-files-drawer", () => setActiveCommitFile(f))}
                onCollapse={isPhone ? undefined : () => setHistoryCollapsed(true)}
              />
            ) : view === "compare" ? (
              <CompareFileList
                compare={compare}
                loading={loadingCompare}
                branches={branches}
                baseRef={compareBase || compare?.base || ""}
                onBaseChange={setCompareBase}
                activeFile={activeCompareFile}
                onSelectFile={(f) => f !== activeCompareFile && slideDiff(".wb-git-changes-scroll", () => setActiveCompareFile(f))}
              />
            ) : (
              <>
                {!effectiveReadOnly && (
                  <div className="wb-commit-box">
                    <textarea
                      {...NO_AUTOFILL_PROPS}
                      rows={2}
                      value={commitMsg}
                      onChange={(e) => setCommitMsg(e.target.value)}
                      placeholder={t("wb.commitPlaceholder")}
                      aria-label={t("wb.commitPlaceholder")}
                    />
                    <div className="wb-commit-controls">
                      <label className="wb-amend-label">
                        <input type="checkbox" checked={amend} onChange={(e) => setAmend(e.target.checked)} />
                        <span>{t("wb.amend")}</span>
                      </label>
                      <div className="wb-commit-btns">
                        <button
                          type="button"
                          className="wb-btn-outline wb-ai-msg-btn"
                          disabled={generatingMsg || busyAction}
                          onClick={() => void handleAiMessage()}
                        >
                          <span className="wb-ai-spark" aria-hidden="true">
                            <SparkIcon size={13} />
                          </span>
                          <span>{generatingMsg ? "…" : t("wb.aiMsg")}</span>
                        </button>
                        <button
                          type="button"
                          className="wb-btn-primary"
                          disabled={!commitMsg.trim() || busyAction}
                          onClick={handleCommit}
                        >
                          {t("wb.commit")}
                        </button>
                      </div>
                    </div>
                  </div>
                )}

                <div className="wb-git-changes-scroll">
                  {status &&
                  status.staged.length === 0 &&
                  status.unstaged.length === 0 &&
                  status.untracked.length === 0 ? (
                    <div className="wb-tree-empty">{t("wb.noChanges")}</div>
                  ) : (
                    <>
                      {status && status.staged.length > 0 && renderGroup(t("wb.statusStaged"), status.staged, "staged")}
                      {status && status.unstaged.length > 0 && renderGroup(t("wb.statusUnstaged"), status.unstaged, "unstaged")}
                      {status && status.untracked.length > 0 && renderGroup(t("wb.statusUntracked"), status.untracked, "untracked")}
                    </>
                  )}
                </div>

                <button type="button" className="wb-log-footer" onClick={() => showView("history")}>
                  <span className="wb-log-footer-left">
                    <HistoryIcon size={14} />
                    <span>
                      {t("wb.commitLog")} ({commits.length})
                    </span>
                  </span>
                  <span className="wb-log-footer-sha mono">{status?.head_sha ?? ""}</span>
                </button>
              </>
            )}
            {footerSessionId && (
              <GitWorktreeFooter
                sessionId={footerSessionId}
                refreshKey={status}
                busySession={footerBusy}
                onChanged={() => {
                  void refreshAll();
                  onWorktreeChanged?.();
                }}
              />
            )}
          </motion.div>
        )}
      </AnimatePresence>

      <div className="wb-git-main">
        {!isPhone && !sidebarHidden && (
          <div
            className={`wb-split-resizer ${resizingSidebar ? "dragging" : ""}`}
            onPointerDown={startSidebarResize}
            role="separator"
            aria-orientation="vertical"
          />
        )}
        {view === "history" ? (
          selectedSha ? (
            <CommitDetailView
              sessionId={sessionId}
              root={activeRoot}
              worktreeId={worktreeId}
              detail={commitDetail}
              loadingDetail={loadingCommitDetail}
              activeFile={activeCommitFile}
              onError={onError}
              onToast={onToast}
              onExpandSidebar={sidebarHidden ? () => setHistoryCollapsed(false) : undefined}
            />
          ) : (
            <div className="wb-editor-empty">{t("wb.noCommits")}</div>
          )
        ) : view === "compare" ? (
          <CompareFileDiffView
            sessionId={sessionId}
            root={activeRoot}
            worktreeId={worktreeId}
            baseRef={compare?.base ?? compareBase}
            activeFile={activeCompareFile}
            onError={onError}
          />
        ) : selected ? (
          <EditableDiffView
            sessionId={sessionId}
            root={activeRoot}
            worktreeId={worktreeId}
            path={selected.path}
            staged={selected.staged}
            readOnly={effectiveReadOnly}
            diff={diff}
            loading={loadingDiff}
            onRefresh={() => void refreshAll()}
            onSendReviewComment={onSendReviewComment}
            onError={onError}
          />
        ) : (
          <div className="wb-editor-empty">{t("wb.noChanges")}</div>
        )}
      </div>
    </div>
  );
}

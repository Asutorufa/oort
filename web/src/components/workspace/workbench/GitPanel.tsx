import { AnimatePresence, motion, useReducedMotion } from "motion/react";
import { useCallback, useEffect, useRef, useState } from "react";
import {
  workspaceWorkbench,
  type GitBranchEntry,
  type GitCommitFile,
  type GitDiffResponse,
  type GitLogEntry,
  type GitShowResponse,
  type GitStatusEntry,
  type GitStatusResponse,
  type WorkbenchRootInfo,
} from "../../../api/workspaceWorkbench";
import { errorText } from "../../../api";
import { useT } from "../../../i18n";
import { BranchIcon, CheckIcon, ChevronDown, ChevronRightIcon, HistoryIcon, MinusIcon, PlusIcon, RefreshIcon, SearchIcon, SparkIcon, Spinner, UndoIcon, XIcon } from "../../../brand/Icons";
import { collapse, instantCollapse, snappy, unfold } from "../../../lib/motion";
import { Popover } from "../../ui";
import { EditableDiffView } from "./EditableDiffView";
import { CommitDetailView, CommitHistoryList } from "./GitHistoryView";
import { GitWorktreeFooter } from "./GitWorktreeFooter";
import { FileNodeIcon } from "./treeIcons";
import { loadSize, saveSize, SIZE_KEYS } from "./workbenchPrefs";

interface GitBranchSyncBarProps {
  sessionId: string;
  activeRoot: string;
  status: GitStatusResponse | null;
  onMutated: () => void;
  onError: (msg: string) => void;
  onToast: (msg: string) => void;
}

export function GitBranchSyncBar({
  sessionId,
  activeRoot,
  status,
  onMutated,
  onError,
  onToast,
}: GitBranchSyncBarProps) {
  const t = useT();
  const branchBtnRef = useRef<HTMLButtonElement>(null);
  const [branchesOpen, setBranchesOpen] = useState(false);
  const [branches, setBranches] = useState<GitBranchEntry[]>([]);
  const [loadingBranches, setLoadingBranches] = useState(false);
  const [branchQuery, setBranchQuery] = useState("");
  const [newBranchName, setNewBranchName] = useState("");
  const [busy, setBusy] = useState(false);

  const runSync = async (fn: () => Promise<unknown>, toastMsg?: string) => {
    setBusy(true);
    try {
      await fn();
      if (toastMsg) onToast(toastMsg);
      onMutated();
    } catch (e) {
      onError(errorText(e));
    } finally {
      setBusy(false);
    }
  };

  const toggleBranches = async () => {
    const next = !branchesOpen;
    setBranchesOpen(next);
    if (next) {
      setBranchQuery("");
      setLoadingBranches(true);
      try {
        const res = await workspaceWorkbench.gitBranches(sessionId, activeRoot || undefined);
        setBranches(res.branches);
      } catch (e) {
        onError(errorText(e));
      } finally {
        setLoadingBranches(false);
      }
    }
  };

  const q = branchQuery.trim().toLowerCase();
  const visibleBranches = [...branches]
    .sort((a, b) => Number(b.current) - Number(a.current))
    .filter((b) => !q || b.name.toLowerCase().includes(q));

  const createBranch = () => {
    const name = newBranchName.trim();
    if (!name || busy) return;
    setNewBranchName("");
    setBranchesOpen(false);
    void runSync(
      () => workspaceWorkbench.gitCheckout(sessionId, { root: activeRoot || undefined, branch: name, create: true }),
      `Created ${name}`,
    );
  };

  return (
    <div className="wb-branch-sync-bar">
      <button
        ref={branchBtnRef}
        type="button"
        className="wb-btn-outline wb-branch-trigger mono"
        aria-expanded={branchesOpen}
        aria-haspopup="menu"
        title={status?.branch ?? "HEAD"}
        onClick={() => void toggleBranches()}
      >
        <BranchIcon size={13} />
        <span className="wb-branch-name">{status?.branch ?? "HEAD"}</span>
        <span className="wb-branch-caret" aria-hidden="true">
          <ChevronDown size={12} />
        </span>
      </button>
      <Popover
        anchor={branchBtnRef}
        open={branchesOpen}
        onClose={() => setBranchesOpen(false)}
        placement="bottom"
        align="end"
        className="wb-branch-popover"
        role="menu"
      >
        <div className="pop-search">
          <SearchIcon size={13} />
          <input
            type="text"
            autoFocus
            value={branchQuery}
            onChange={(e) => setBranchQuery(e.target.value)}
            placeholder={t("wb.searchBranches")}
            aria-label={t("wb.searchBranches")}
            onKeyDown={(e) => {
              if (e.key === "Enter" && visibleBranches.length === 1) {
                const target = visibleBranches[0];
                setBranchesOpen(false);
                if (!target.current) {
                  void runSync(
                    () => workspaceWorkbench.gitCheckout(sessionId, { root: activeRoot || undefined, branch: target.name }),
                    `Switched to ${target.name}`,
                  );
                }
              }
            }}
          />
          {branchQuery && (
            <button
              type="button"
              className="pop-search-clear"
              aria-label={t("common.close")}
              onClick={() => setBranchQuery("")}
            >
              <XIcon size={11} />
            </button>
          )}
          <span className="pop-count">{visibleBranches.length}</span>
        </div>
        <div className="wb-branch-list">
          {loadingBranches && branches.length === 0 ? (
            <div className="wb-branch-empty">
              <Spinner size={14} />
            </div>
          ) : visibleBranches.length === 0 ? (
            <div className="wb-branch-empty">{t("wb.noBranches")}</div>
          ) : (
            visibleBranches.map((b) => (
              <button
                key={b.name}
                type="button"
                role="menuitem"
                className={`wb-branch-item mono ${b.current ? "current" : ""}`}
                title={b.name}
                onClick={() => {
                  setBranchesOpen(false);
                  if (!b.current) {
                    void runSync(
                      () => workspaceWorkbench.gitCheckout(sessionId, { root: activeRoot || undefined, branch: b.name }),
                      `Switched to ${b.name}`,
                    );
                  }
                }}
              >
                <span className="wb-branch-icon" aria-hidden="true">
                  <BranchIcon size={12} />
                </span>
                <span className="wb-branch-item-label">{b.name}</span>
                {b.current && (
                  <span className="wb-branch-check" aria-hidden="true">
                    <CheckIcon size={13} />
                  </span>
                )}
              </button>
            ))
          )}
        </div>
        {!status?.read_only && (
          <div className="wb-branch-create">
            <input
              type="text"
              value={newBranchName}
              onChange={(e) => setNewBranchName(e.target.value)}
              placeholder={t("wb.newBranch")}
              onKeyDown={(e) => {
                if (e.key === "Enter") createBranch();
              }}
            />
            <button
              type="button"
              className="wb-btn-primary"
              disabled={!newBranchName.trim() || busy}
              onClick={createBranch}
            >
              <PlusIcon size={12} />
              <span>{t("wb.createBranch")}</span>
            </button>
          </div>
        )}
      </Popover>

      <div className="wb-sync-btns">
        <button
          type="button"
          className="wb-btn-outline"
          disabled={busy}
          onClick={() =>
            void runSync(
              () => workspaceWorkbench.gitSync(sessionId, { root: activeRoot || undefined, action: "fetch" }),
              "Fetched",
            )
          }
        >
          {t("wb.fetch")}
        </button>
        {!status?.read_only && (
          <>
            <button
              type="button"
              className="wb-btn-outline"
              disabled={busy}
              onClick={() =>
                void runSync(
                  () => workspaceWorkbench.gitSync(sessionId, { root: activeRoot || undefined, action: "pull" }),
                  "Pulled",
                )
              }
            >
              {t("wb.pull")}
              {status && status.behind > 0 ? ` ↓${status.behind}` : ""}
            </button>
            <button
              type="button"
              className="wb-btn-primary"
              disabled={busy}
              onClick={() =>
                void runSync(
                  () => workspaceWorkbench.gitSync(sessionId, { root: activeRoot || undefined, action: "push" }),
                  "Pushed",
                )
              }
            >
              {t("wb.push")}
              {status && status.ahead > 0 ? ` ↑${status.ahead}` : ""}
            </button>
          </>
        )}
      </div>
    </div>
  );
}

interface GitPanelProps {
  sessionId: string;
  roots: WorkbenchRootInfo[];
  activeRoot: string;
  onSelectRoot: (alias: string) => void;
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

  const [view, setView] = useState<"changes" | "history">("changes");
  const [commits, setCommits] = useState<GitLogEntry[]>([]);
  const [selectedSha, setSelectedSha] = useState<string | null>(null);
  const [expandedSha, setExpandedSha] = useState<string | null>(null);
  const [commitDetail, setCommitDetail] = useState<GitShowResponse | null>(null);
  const [loadingCommitDetail, setLoadingCommitDetail] = useState(false);
  const [activeCommitFile, setActiveCommitFile] = useState<GitCommitFile | null>(null);
  const [sidebarWidth, setSidebarWidth] = useState(() => loadSize(SIZE_KEYS.gitSidebarPx, 296, 180, 480));
  const [resizingSidebar, setResizingSidebar] = useState(false);
  const [historyCollapsed, setHistoryCollapsed] = useState(false);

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

  // Parent callbacks are often inline closures; keep them in a ref so a re-render of the parent
  // (e.g. from `onStatusChanged` itself) does not re-trigger the status fetch in a loop.
  const onStatusChangedRef = useRef(onStatusChanged);
  onStatusChangedRef.current = onStatusChanged;

  const loadStatus = useCallback(async () => {
    try {
      const res = await workspaceWorkbench.gitStatus(sessionId, activeRoot || undefined);
      setStatus(res);
      const total = res.staged.length + res.unstaged.length + res.untracked.length;
      onStatusChangedRef.current(total, res);
    } catch (e) {
      onError(errorText(e));
    }
  }, [sessionId, activeRoot, onError]);

  useEffect(() => {
    void loadStatus();
  }, [loadStatus, refreshKey]);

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
        path: selected.path,
        staged: selected.staged,
      });
      setDiff(res);
    } catch (e) {
      onError(errorText(e));
    } finally {
      setLoadingDiff(false);
    }
  }, [sessionId, activeRoot, selected, onError]);

  useEffect(() => {
    void loadDiff();
  }, [loadDiff]);

  const refreshAll = async () => {
    setRefreshing(true);
    try {
      await loadStatus();
      await loadDiff();
      if (view === "history") await loadLog();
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
      const res = await workspaceWorkbench.gitCommitMessage(sessionId, activeRoot || undefined);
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
        message: commitMsg,
        amend,
      });
      setCommitMsg("");
      setAmend(false);
      onToast(res.sha ? `Committed ${res.sha}` : "Committed");
    });

  const loadLog = useCallback(async () => {
    try {
      const res = await workspaceWorkbench.gitLog(sessionId, activeRoot || undefined, 30);
      setCommits(res.commits);
      setSelectedSha((cur) => {
        const next = cur && res.commits.some((c) => c.sha === cur) ? cur : (res.commits[0]?.sha ?? null);
        setExpandedSha((prev) => (prev && res.commits.some((c) => c.sha === prev) ? prev : next));
        return next;
      });
    } catch (e) {
      onError(errorText(e));
    }
  }, [sessionId, activeRoot, onError]);

  useEffect(() => {
    if (status?.is_git_repo) void loadLog();
  }, [loadLog, refreshKey, status?.is_git_repo, status?.head_sha]);

  useEffect(() => {
    if (view !== "history" || !selectedSha) return;
    let cancelled = false;
    setLoadingCommitDetail(true);
    setCommitDetail(null);
    setActiveCommitFile(null);
    workspaceWorkbench
      .gitShow(sessionId, selectedSha, activeRoot || undefined)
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
  }, [view, sessionId, activeRoot, selectedSha, onError]);

  const handleSelectCommit = (sha: string) => {
    if (sha === selectedSha) {
      setExpandedSha((prev) => (prev === sha ? null : sha));
    } else {
      setSelectedSha(sha);
      setExpandedSha(sha);
    }
  };

  if (status && !status.is_git_repo) {
    return <div className="wb-editor-empty">{t("wb.notGitRepo")}</div>;
  }

  const totalChanges = status ? status.staged.length + status.unstaged.length + status.untracked.length : 0;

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
          {!status?.read_only && entries.length > 0 && kind === "staged" && (
            <button
              type="button"
              className="wb-link-btn"
              disabled={busyAction}
              onClick={() => void runAction(() => workspaceWorkbench.gitUnstage(sessionId, { root: activeRoot || undefined, all: true }))}
            >
              {t("wb.unstageAll")}
            </button>
          )}
          {!status?.read_only && entries.length > 0 && kind === "unstaged" && (
            <button
              type="button"
              className="wb-link-btn"
              disabled={busyAction}
              onClick={() => void runAction(() => workspaceWorkbench.gitStage(sessionId, { root: activeRoot || undefined, all: true }))}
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
                          setSelected({ path: entry.path, staged: kind === "staged", untracked: kind === "untracked" });
                        }}
                      >
                        <FileNodeIcon name={name} />
                        <span className="wb-tree-name">{name}</span>
                      </button>
                      <div className="wb-tree-meta">
                        {!status?.read_only && (
                          <span className="wb-row-actions">
                            {kind === "staged" ? (
                              <button
                                type="button"
                                className="wb-mini-btn"
                                title={t("wb.unstageFile")}
                                aria-label={t("wb.unstageFile")}
                                onClick={() =>
                                  void runAction(() =>
                                    workspaceWorkbench.gitUnstage(sessionId, { root: activeRoot || undefined, paths: [entry.path] }),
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
                                      workspaceWorkbench.gitStage(sessionId, { root: activeRoot || undefined, paths: [entry.path] }),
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
                                    workspaceWorkbench.gitStage(sessionId, { root: activeRoot || undefined, paths: [entry.path] }),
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

  // Only the history sub-view can collapse its list (Stitch "Git Commit History"); desktop only.
  const sidebarHidden = historyCollapsed && view === "history" && !isPhone;

  return (
    <div className={`wb-git-layout view-${view} ${sidebarHidden ? "sidebar-collapsed" : ""}`}>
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
              <select
                value={activeRoot}
                onChange={(e) => onSelectRoot(e.target.value)}
                aria-label="Workspace root"
              >
                {roots.map((r) => (
                  <option key={r.alias || r.path} value={r.alias}>
                    {r.label}
                  </option>
                ))}
              </select>
            </div>
          )}

          {isPhone && (
            <div className="wb-git-branch-bar">
              <GitBranchSyncBar
                sessionId={sessionId}
                activeRoot={activeRoot}
                status={status}
                onMutated={() => void refreshAll()}
                onError={onError}
                onToast={onToast}
              />
            </div>
          )}

          <div className="wb-git-view-switch">
            <div className="wb-seg wb-seg-2">
              {(["changes", "history"] as const).map((tab) => (
                <button
                  key={tab}
                  type="button"
                  className={view === tab ? "active" : ""}
                  onClick={() => setView(tab)}
                >
                  {view === tab && (
                    <motion.span
                      layoutId="wb-git-view-pill"
                      className="wb-seg-pill"
                      transition={reduced ? { duration: 0 } : snappy}
                    />
                  )}
                  <span className="wb-seg-label">
                    {tab === "changes"
                      ? t("wb.changesTab", { count: totalChanges })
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
              onSelectCommit={handleSelectCommit}
              onSelectFile={setActiveCommitFile}
              onCollapse={isPhone ? undefined : () => setHistoryCollapsed(true)}
            />
          ) : (
            <>
          {!status?.read_only && (
            <div className="wb-commit-box">
              <textarea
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

          <button type="button" className="wb-log-footer" onClick={() => setView("history")}>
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
          {worktreeActive && (
            <GitWorktreeFooter
              sessionId={sessionId}
              refreshKey={status}
              busySession={busySession}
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
        ) : selected ? (
          <EditableDiffView
            sessionId={sessionId}
            root={activeRoot}
            path={selected.path}
            staged={selected.staged}
            readOnly={!!status?.read_only}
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

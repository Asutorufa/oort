import { useCallback, useEffect, useRef, useState } from "react";
import {
  workspaceWorkbench,
  type GitBranchEntry,
  type GitDiffResponse,
  type GitLogEntry,
  type GitStatusEntry,
  type GitStatusResponse,
  type WorkbenchRootInfo,
} from "../../../api/workspaceWorkbench";
import { errorText } from "../../../api";
import { useT } from "../../../i18n";
import { BranchIcon, CheckIcon, ChevronDown, MinusIcon, PlusIcon, SparkIcon, UndoIcon } from "../../../brand/Icons";
import { Popover } from "../../ui";
import { EditableDiffView } from "./EditableDiffView";
import { CommitDetailView, CommitHistoryList } from "./GitHistoryView";
import { GitWorktreeFooter } from "./GitWorktreeFooter";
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
      try {
        const res = await workspaceWorkbench.gitBranches(sessionId, activeRoot || undefined);
        setBranches(res.branches);
      } catch (e) {
        onError(errorText(e));
      }
    }
  };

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
        <div className="wb-branch-list">
          {branches.map((b) => (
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
              <span className="wb-branch-check" aria-hidden="true">
                {b.current ? <CheckIcon size={12} /> : null}
              </span>
              <span className="wb-branch-item-label">{b.name}</span>
            </button>
          ))}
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
              {t("wb.createBranch")}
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
  const [status, setStatus] = useState<GitStatusResponse | null>(null);
  const [selected, setSelected] = useState<{ path: string; staged: boolean; untracked?: boolean } | null>(null);
  const [diff, setDiff] = useState<GitDiffResponse | null>(null);
  const [loadingDiff, setLoadingDiff] = useState(false);
  const [commitMsg, setCommitMsg] = useState("");
  const [amend, setAmend] = useState(false);
  const [busyAction, setBusyAction] = useState(false);
  const [generatingMsg, setGeneratingMsg] = useState(false);

  const [view, setView] = useState<"changes" | "history">("changes");
  const [commits, setCommits] = useState<GitLogEntry[]>([]);
  const [selectedSha, setSelectedSha] = useState<string | null>(null);
  const [sidebarWidth, setSidebarWidth] = useState(() => loadSize(SIZE_KEYS.gitSidebarPx, 260, 180, 480));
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
    await loadStatus();
    await loadDiff();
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
      setSelectedSha((cur) => (cur && res.commits.some((c) => c.sha === cur) ? cur : (res.commits[0]?.sha ?? null)));
    } catch (e) {
      onError(errorText(e));
    }
  }, [sessionId, activeRoot, onError]);

  useEffect(() => {
    if (status?.is_git_repo) void loadLog();
  }, [loadLog, refreshKey, status?.is_git_repo, status?.head_sha]);

  if (status && !status.is_git_repo) {
    return <div className="wb-editor-empty">{t("wb.notGitRepo")}</div>;
  }

  const totalChanges = status ? status.staged.length + status.unstaged.length + status.untracked.length : 0;

  const renderGroup = (
    title: string,
    entries: GitStatusEntry[],
    kind: "staged" | "unstaged" | "untracked",
  ) => (
    <div className="wb-git-group">
      <div className="wb-git-group-head">
        <span>{title}</span>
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
      {entries.map((entry) => {
        const isSel = selected?.path === entry.path && selected.staged === (kind === "staged");
        const name = entry.path.split("/").pop() ?? entry.path;
        return (
          <div key={`${kind}:${entry.path}`} className={`wb-git-row ${isSel ? "selected" : ""}`}>
            <button
              type="button"
              className="wb-git-row-btn mono"
              title={entry.path}
              onClick={() => {
                setSelected({ path: entry.path, staged: kind === "staged", untracked: kind === "untracked" });
              }}
            >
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
                      onClick={() =>
                        void runAction(() =>
                          workspaceWorkbench.gitUnstage(sessionId, { root: activeRoot || undefined, paths: [entry.path] }),
                        )
                      }
                    >
                      <MinusIcon size={12} />
                    </button>
                  ) : (
                    <>
                      <button
                        type="button"
                        className="wb-mini-btn"
                        title={t("wb.stageFile")}
                        onClick={() =>
                          void runAction(() =>
                            workspaceWorkbench.gitStage(sessionId, { root: activeRoot || undefined, paths: [entry.path] }),
                          )
                        }
                      >
                        <PlusIcon size={12} />
                      </button>
                      <button
                        type="button"
                        className="wb-mini-btn is-danger"
                        title={t("wb.discardFile")}
                        onClick={() => {
                          if (!window.confirm(t("wb.confirmDiscard", { path: entry.path }))) return;
                          void runAction(() =>
                            workspaceWorkbench.gitDiscard(sessionId, {
                              root: activeRoot || undefined,
                              paths: [entry.path],
                              untracked: kind === "untracked",
                            }),
                          );
                        }}
                      >
                        <UndoIcon size={12} />
                      </button>
                    </>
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
  );

  // Only the history sub-view can collapse its list (Stitch "Git Commit History"); desktop only.
  const sidebarHidden = historyCollapsed && view === "history" && !isPhone;

  return (
    <div
      className={`wb-git-layout view-${view} ${sidebarHidden ? "sidebar-collapsed" : ""}`}
      style={
        isPhone
          ? undefined
          : { gridTemplateColumns: sidebarHidden ? "minmax(0, 1fr)" : `${sidebarWidth}px minmax(0, 1fr)` }
      }
    >
      {!sidebarHidden && (
        <div className="wb-git-sidebar">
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
              <button type="button" className={view === "changes" ? "active" : ""} onClick={() => setView("changes")}>
                {t("wb.changesTab", { count: totalChanges })}
              </button>
              <button type="button" className={view === "history" ? "active" : ""} onClick={() => setView("history")}>
                {t("wb.historyTab", { count: commits.length })}
              </button>
            </div>
          </div>

          {view === "history" ? (
            <CommitHistoryList
              commits={commits}
              selectedSha={selectedSha}
              onSelect={setSelectedSha}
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
                    className="wb-btn-outline"
                    disabled={generatingMsg || busyAction}
                    onClick={() => void handleAiMessage()}
                  >
                    <SparkIcon size={13} />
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
                {status && status.staged.length > 0 && renderGroup(t("wb.staged", { count: status.staged.length }), status.staged, "staged")}
                {status && status.unstaged.length > 0 && renderGroup(t("wb.unstaged", { count: status.unstaged.length }), status.unstaged, "unstaged")}
                {status && status.untracked.length > 0 && renderGroup(t("wb.untracked", { count: status.untracked.length }), status.untracked, "untracked")}
              </>
            )}
          </div>

          <button type="button" className="wb-log-footer" onClick={() => setView("history")}>
            <span>
              {t("wb.commitLog")} ({commits.length})
            </span>
            <span className="mono">{status?.head_sha ?? ""}</span>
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
        </div>
      )}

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
              key={selectedSha}
              sessionId={sessionId}
              root={activeRoot}
              sha={selectedSha}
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

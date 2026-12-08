import { useCallback, useEffect, useState } from "react";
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
import { EditableDiffView } from "./EditableDiffView";

interface GitPanelProps {
  sessionId: string;
  roots: WorkbenchRootInfo[];
  activeRoot: string;
  onSelectRoot: (alias: string) => void;
  refreshKey: number;
  initialFile?: { root: string; path: string } | null;
  onStatusChanged: (count: number, status: GitStatusResponse | null) => void;
  onSendReviewComment?: (prompt: string) => void;
  onError: (msg: string) => void;
  onToast: (msg: string) => void;
}

export function GitPanel({
  sessionId,
  roots,
  activeRoot,
  onSelectRoot,
  refreshKey,
  initialFile,
  onStatusChanged,
  onSendReviewComment,
  onError,
  onToast,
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

  const [branchesOpen, setBranchesOpen] = useState(false);
  const [branches, setBranches] = useState<GitBranchEntry[]>([]);
  const [newBranchName, setNewBranchName] = useState("");

  const [logOpen, setLogOpen] = useState(false);
  const [commits, setCommits] = useState<GitLogEntry[]>([]);
  const [commitDiff, setCommitDiff] = useState<{ sha: string; diff: string } | null>(null);

  const loadStatus = useCallback(async () => {
    try {
      const res = await workspaceWorkbench.gitStatus(sessionId, activeRoot || undefined);
      setStatus(res);
      const total = res.staged.length + res.unstaged.length + res.untracked.length;
      onStatusChanged(total, res);
    } catch (e) {
      onError(errorText(e));
    }
  }, [sessionId, activeRoot, onStatusChanged, onError]);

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

  const openBranches = async () => {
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

  const toggleLog = async () => {
    const next = !logOpen;
    setLogOpen(next);
    setCommitDiff(null);
    if (next) {
      try {
        const res = await workspaceWorkbench.gitLog(sessionId, activeRoot || undefined, 30);
        setCommits(res.commits);
      } catch (e) {
        onError(errorText(e));
      }
    }
  };

  if (status && !status.is_git_repo) {
    return <div className="wb-editor-empty">{t("wb.notGitRepo")}</div>;
  }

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
                setLogOpen(false);
                setCommitDiff(null);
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
                      −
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
                        +
                      </button>
                      <button
                        type="button"
                        className="wb-mini-btn danger"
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
                        ↺
                      </button>
                    </>
                  )}
                </span>
              )}
              <span className={`wb-git-badge st-${entry.status.toLowerCase()}`}>{entry.status}</span>
            </div>
          </div>
        );
      })}
    </div>
  );

  return (
    <div className="wb-git-layout">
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

        <div className="wb-git-branch-bar">
          <div className="wb-branch-wrap">
            <button type="button" className="wb-btn-outline mono" onClick={() => void openBranches()}>
              ⎇ {status?.branch ?? "HEAD"} ▾
            </button>
            {branchesOpen && (
              <div className="wb-branch-popover">
                <div className="wb-branch-list">
                  {branches.map((b) => (
                    <button
                      key={b.name}
                      type="button"
                      className={`wb-branch-item mono ${b.current ? "current" : ""}`}
                      onClick={() => {
                        setBranchesOpen(false);
                        if (!b.current) {
                          void runAction(
                            () => workspaceWorkbench.gitCheckout(sessionId, { root: activeRoot || undefined, branch: b.name }),
                            `Switched to ${b.name}`,
                          );
                        }
                      }}
                    >
                      {b.current ? "• " : ""}
                      {b.name}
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
                    />
                    <button
                      type="button"
                      className="wb-btn-primary"
                      disabled={!newBranchName.trim() || busyAction}
                      onClick={() => {
                        const name = newBranchName.trim();
                        setNewBranchName("");
                        setBranchesOpen(false);
                        void runAction(
                          () =>
                            workspaceWorkbench.gitCheckout(sessionId, {
                              root: activeRoot || undefined,
                              branch: name,
                              create: true,
                            }),
                          `Created ${name}`,
                        );
                      }}
                    >
                      {t("wb.createBranch")}
                    </button>
                  </div>
                )}
              </div>
            )}
          </div>
          <div className="wb-sync-btns">
            <button
              type="button"
              className="wb-btn-outline"
              disabled={busyAction}
              onClick={() =>
                void runAction(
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
                  disabled={busyAction}
                  onClick={() =>
                    void runAction(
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
                  disabled={busyAction}
                  onClick={() =>
                    void runAction(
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
                  ✦ {generatingMsg ? "…" : t("wb.aiMsg")}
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

        <button type="button" className="wb-log-footer" onClick={() => void toggleLog()}>
          <span>
            {t("wb.commitLog")} {logOpen ? "▾" : "▸"}
          </span>
          <span className="mono">{status?.head_sha ?? ""}</span>
        </button>
      </div>

      <div className="wb-git-main">
        {logOpen ? (
          <div className="wb-log-view">
            {commitDiff ? (
              <div className="wb-diff-pane">
                <div className="wb-diff-bar">
                  <button type="button" className="wb-btn-outline" onClick={() => setCommitDiff(null)}>
                    ← {t("wb.commitLog")}
                  </button>
                  <span className="mono">{commitDiff.sha.slice(0, 7)}</span>
                </div>
                <pre className="wb-raw-diff mono">{commitDiff.diff}</pre>
              </div>
            ) : (
              <div className="wb-log-list">
                {commits.map((c) => (
                  <button
                    key={c.sha}
                    type="button"
                    className="wb-log-row"
                    onClick={() => {
                      void workspaceWorkbench
                        .gitShow(sessionId, c.sha, activeRoot || undefined)
                        .then((r) => setCommitDiff({ sha: r.sha, diff: r.diff }))
                        .catch((e) => onError(errorText(e)));
                    }}
                  >
                    <span className="wb-log-sha mono">{c.short_sha}</span>
                    <span className="wb-log-subj">{c.subject}</span>
                    <span className="wb-log-meta">
                      {c.author} · {c.relative_date}
                    </span>
                  </button>
                ))}
              </div>
            )}
          </div>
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

import { useRef, useState } from "react";
import {
  workspaceWorkbench,
  type GitBranchEntry,
  type GitStatusResponse,
  type GitWorktreeEntry,
} from "../../../api/workspaceWorkbench";
import { errorText } from "../../../api";
import { useT } from "../../../i18n";
import {
  BranchIcon,
  CheckIcon,
  ChevronDown,
  HistoryIcon,
  PlusIcon,
  RefreshIcon,
  SearchIcon,
  Spinner,
  XIcon,
} from "../../../brand/Icons";
import { Popover } from "../../ui";
import { WorktreeSwitcher } from "./WorktreeSwitcher";

interface GitBranchSyncBarProps {
  sessionId: string;
  activeRoot: string;
  worktreeId?: string;
  worktrees?: GitWorktreeEntry[];
  /** The worktree looked at, when it is not the one of the chat. */
  inspectedWorktreeId?: string | null;
  forceReadOnly?: boolean;
  status: GitStatusResponse | null;
  onSelectWorktree?: (worktreeId: string | null) => void;
  onViewBranchHistory?: (branch: string) => void;
  onOpenSession?: (targetSessionId: string) => void;
  refreshing: boolean;
  /** Left out where the bar above has a reload button (phones). */
  onRefresh?: () => void;
  onMutated: () => void;
  onError: (msg: string) => void;
  onToast: (msg: string) => void;
}

/** The bar of the Git tab: which worktree and branch, then syncing with the remote. */
export function GitBranchSyncBar({
  sessionId,
  activeRoot,
  worktreeId,
  worktrees = [],
  inspectedWorktreeId = null,
  forceReadOnly = false,
  status,
  onSelectWorktree,
  onViewBranchHistory,
  onOpenSession,
  refreshing,
  onRefresh,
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

  const effectiveReadOnly = !!status?.read_only || forceReadOnly;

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
        const res = await workspaceWorkbench.gitBranches(
          sessionId,
          activeRoot || undefined,
          worktreeId,
        );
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

  const worktreeFor = (b: GitBranchEntry): GitWorktreeEntry | undefined =>
    b.worktree_id ? worktrees.find((w) => w.id === b.worktree_id) : undefined;

  const handleBranchClick = (b: GitBranchEntry) => {
    setBranchesOpen(false);
    if (b.current) return;
    // Branch is checked out in another worktree: switch Workbench view instead of failing `git checkout`.
    if (b.is_other_worktree && b.worktree_id && onSelectWorktree) {
      const wt = worktreeFor(b);
      onSelectWorktree(wt?.is_current_session ? null : b.worktree_id);
      const label = wt?.label ?? b.worktree_path?.split("/").pop() ?? b.name;
      onToast(t("wb.switchedToWorktree", { label }));
      return;
    }
    if (effectiveReadOnly) return;
    void runSync(
      () =>
        workspaceWorkbench.gitCheckout(sessionId, {
          root: activeRoot || undefined,
          worktree: worktreeId,
          branch: b.name,
        }),
      `Switched to ${b.name}`,
    );
  };

  const createBranch = () => {
    const name = newBranchName.trim();
    if (!name || busy || effectiveReadOnly) return;
    setNewBranchName("");
    setBranchesOpen(false);
    void runSync(
      () =>
        workspaceWorkbench.gitCheckout(sessionId, {
          root: activeRoot || undefined,
          worktree: worktreeId,
          branch: name,
          create: true,
        }),
      `Created ${name}`,
    );
  };

  const ahead = status?.ahead ?? 0;
  const behind = status?.behind ?? 0;
  const syncBtn = (action: "fetch" | "pull" | "push", label: string, done: string, count = "") => (
    <button
      type="button"
      className={`wb-bar-btn ${count ? "is-due" : ""}`}
      disabled={busy}
      onClick={() =>
        void runSync(
          () => workspaceWorkbench.gitSync(sessionId, { root: activeRoot || undefined, worktree: worktreeId, action }),
          done,
        )
      }
    >
      <span>{label}</span>
      {count && <span className="wb-bar-count">{count}</span>}
    </button>
  );

  return (
    <div className="wb-branch-sync-bar">
      {onSelectWorktree && (
        <WorktreeSwitcher worktrees={worktrees} activeWorktreeId={inspectedWorktreeId} onSelectWorktree={onSelectWorktree} />
      )}
      <button
        ref={branchBtnRef}
        type="button"
        className="wb-bar-btn wb-branch-trigger"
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
        align="start"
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
                handleBranchClick(visibleBranches[0]);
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
            visibleBranches.map((b) => {
              const wt = worktreeFor(b);
              const wtFolder = wt?.label ?? b.worktree_path?.split("/").pop();
              const linkedSessionId =
                wt?.oort_session_id && wt.oort_session_id !== sessionId
                  ? wt.oort_session_id
                  : null;
              return (
                <div key={b.name} className={`wb-branch-row ${b.current ? "current" : ""}`}>
                  <button
                    type="button"
                    role="menuitem"
                    className={`wb-branch-item mono ${b.current ? "current" : ""}`}
                    title={b.worktree_path ? `${b.name} (${b.worktree_path})` : b.name}
                    onClick={() => handleBranchClick(b)}
                  >
                    <span className="wb-branch-icon" aria-hidden="true">
                      <BranchIcon size={12} />
                    </span>
                    <span className="wb-branch-item-label">{b.name}</span>
                    {b.is_other_worktree && wtFolder && (
                      <span className="wb-branch-wt-badge" title={b.worktree_path}>
                        {wt?.oort_session_running && (
                          <span className="wb-wt-dot" aria-hidden="true" />
                        )}
                        <span>{wtFolder}</span>
                      </span>
                    )}
                    {b.current && (
                      <span className="wb-branch-check" aria-hidden="true">
                        <CheckIcon size={13} />
                      </span>
                    )}
                  </button>
                  <div className="wb-branch-row-actions">
                    {onViewBranchHistory && (
                      <button
                        type="button"
                        className="wb-mini-btn"
                        title={t("wb.viewBranchHistory")}
                        aria-label={t("wb.viewBranchHistory")}
                        onClick={(e) => {
                          e.stopPropagation();
                          setBranchesOpen(false);
                          onViewBranchHistory(b.name);
                        }}
                      >
                        <HistoryIcon size={12} />
                      </button>
                    )}
                    {linkedSessionId && onOpenSession && (
                      <button
                        type="button"
                        className="wb-mini-btn wb-branch-session-btn"
                        title={wt?.oort_session_title ?? t("wb.openLinkedSession")}
                        aria-label={t("wb.openLinkedSession")}
                        onClick={(e) => {
                          e.stopPropagation();
                          setBranchesOpen(false);
                          onOpenSession(linkedSessionId);
                        }}
                      >
                        ↗
                      </button>
                    )}
                  </div>
                </div>
              );
            })
          )}
        </div>
        {!effectiveReadOnly && (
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
        {syncBtn("fetch", t("wb.fetch"), "Fetched")}
        {!effectiveReadOnly && syncBtn("pull", t("wb.pull"), "Pulled", behind > 0 ? `↓${behind}` : "")}
        {!effectiveReadOnly && syncBtn("push", t("wb.push"), "Pushed", ahead > 0 ? `↑${ahead}` : "")}
        {onRefresh && (
          <button
            type="button"
            className="wb-bar-btn wb-bar-icon"
            title={t("wb.reload")}
            aria-label={t("wb.reload")}
            disabled={refreshing}
            onClick={onRefresh}
          >
            {refreshing ? <Spinner size={12} /> : <RefreshIcon size={13} />}
          </button>
        )}
      </div>
    </div>
  );
}

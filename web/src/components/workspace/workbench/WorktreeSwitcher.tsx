import { useRef, useState } from "react";
import type { GitWorktreeEntry } from "../../../api/workspaceWorkbench";
import { useT } from "../../../i18n";
import { BranchIcon, CheckIcon, ChevronDown } from "../../../brand/Icons";
import { Popover } from "../../ui";

interface WorktreeSwitcherProps {
  worktrees: GitWorktreeEntry[];
  activeWorktreeId: string | null;
  onSelectWorktree: (worktreeId: string | null) => void;
}

/** Compact worktree selector shown in the Workbench header when the repo has >= 2 worktrees. */
export function WorktreeSwitcher({
  worktrees,
  activeWorktreeId,
  onSelectWorktree,
}: WorktreeSwitcherProps) {
  const t = useT();
  const btnRef = useRef<HTMLButtonElement>(null);
  const [open, setOpen] = useState(false);

  if (worktrees.length < 2) return null;

  const active =
    (activeWorktreeId ? worktrees.find((w) => w.id === activeWorktreeId) : null) ??
    worktrees.find((w) => w.is_current_session) ??
    worktrees[0];

  const isOther = !!active && !active.is_current_session;

  return (
    <div className="wb-wt-switcher">
      <button
        ref={btnRef}
        type="button"
        className={`wb-btn-outline wb-wt-trigger mono ${isOther ? "is-other" : ""}`}
        aria-expanded={open}
        aria-haspopup="menu"
        title={t("wb.switchWorktree")}
        onClick={() => setOpen((v) => !v)}
      >
        {active?.oort_session_running && <span className="wb-wt-dot" aria-hidden="true" />}
        <span className="wb-wt-trigger-label">{active?.label ?? t("wb.worktrees")}</span>
        <span className="wb-branch-caret" aria-hidden="true">
          <ChevronDown size={11} />
        </span>
      </button>
      <Popover
        anchor={btnRef}
        open={open}
        onClose={() => setOpen(false)}
        placement="bottom"
        align="end"
        className="wb-wt-popover"
        role="menu"
      >
        <div className="wb-wt-pop-head">{t("wb.worktrees")}</div>
        <div className="wb-wt-list">
          {worktrees.map((w) => {
            const isSelected = active?.id === w.id;
            return (
              <button
                key={w.id}
                type="button"
                role="menuitem"
                className={`wb-wt-item ${isSelected ? "current" : ""}`}
                title={w.path}
                onClick={() => {
                  setOpen(false);
                  onSelectWorktree(w.is_current_session ? null : w.id);
                }}
              >
                <div className="wb-wt-item-main">
                  <div className="wb-wt-item-top">
                    {w.oort_session_running && <span className="wb-wt-dot" aria-hidden="true" />}
                    <span className="wb-wt-item-label mono">{w.label}</span>
                    {w.is_current_session && (
                      <span className="wb-wt-pill is-session">{t("wb.currentSessionBadge")}</span>
                    )}
                    {w.is_main && <span className="wb-wt-pill">{t("wb.mainWorktreeBadge")}</span>}
                  </div>
                  <div className="wb-wt-item-sub mono">
                    <BranchIcon size={11} />
                    <span>{w.branch ?? (w.detached ? `detached@${w.head_sha ?? "HEAD"}` : "HEAD")}</span>
                    {w.oort_session_title && (
                      <span className="wb-wt-session-title">· {w.oort_session_title}</span>
                    )}
                  </div>
                </div>
                {isSelected && (
                  <span className="wb-branch-check" aria-hidden="true">
                    <CheckIcon size={13} />
                  </span>
                )}
              </button>
            );
          })}
        </div>
      </Popover>
    </div>
  );
}

interface WorktreeContextBannerProps {
  sessionId: string;
  worktree: GitWorktreeEntry;
  unlocked: boolean;
  onToggleUnlock: () => void;
  onReturnToSession: () => void;
  onOpenSession: (targetSessionId: string) => void;
}

/**
 * Top context banner shown whenever the Workbench is inspecting a sibling worktree
 * rather than the current chat session's own workspace.
 */
export function WorktreeContextBanner({
  sessionId,
  worktree,
  unlocked,
  onToggleUnlock,
  onReturnToSession,
  onOpenSession,
}: WorktreeContextBannerProps) {
  const t = useT();
  const branchLabel =
    worktree.branch ?? (worktree.detached ? `detached@${worktree.head_sha ?? "HEAD"}` : "HEAD");
  const canOpenLinked =
    !!worktree.oort_session_id && worktree.oort_session_id !== sessionId;

  return (
    <div
      className={`wb-wt-banner ${worktree.oort_session_running ? (unlocked ? "is-unlocked" : "is-locked") : ""}`}
      role="status"
    >
      <div className="wb-wt-banner-text">
        <span className="wb-wt-banner-title mono">
          {t("wb.viewingWorktree", { label: worktree.label, branch: branchLabel })}
        </span>
        {worktree.oort_session_running && (
          <span className="wb-wt-banner-warn">
            <span className="wb-wt-dot" aria-hidden="true" />
            <span>{unlocked ? t("wb.unlockedWarning") : t("wb.agentRunningReadOnly")}</span>
          </span>
        )}
      </div>
      <div className="wb-wt-banner-actions">
        {worktree.oort_session_running && (
          <button
            type="button"
            className={`wb-wt-banner-btn ${unlocked ? "is-warn" : ""}`}
            onClick={onToggleUnlock}
          >
            {unlocked ? t("wb.lockEdits") : t("wb.unlockEdits")}
          </button>
        )}
        {canOpenLinked && worktree.oort_session_id && (
          <button
            type="button"
            className="wb-wt-banner-btn"
            onClick={() => onOpenSession(worktree.oort_session_id!)}
          >
            {t("wb.openLinkedSession")}
          </button>
        )}
        <button
          type="button"
          className="wb-wt-banner-btn is-primary"
          onClick={onReturnToSession}
        >
          {t("wb.returnToSession")}
        </button>
      </div>
    </div>
  );
}

import { useCallback, useEffect, useState } from "react";
import { worktrees, WORKTREES_CHANGED, type WorktreeStatus } from "../../../api/worktrees";
import { WorktreeFooter } from "../../chat/WorktreeFooter";

/**
 * The session worktree's lifecycle (#106: merge / squash, open PR, discard) at the bottom of
 * the Git pane. Renders nothing unless the session runs in an active worktree.
 */
export function GitWorktreeFooter({
  sessionId,
  refreshKey,
  busySession,
  onChanged,
}: {
  sessionId: string;
  /** Refetch the worktree status when this changes (Git status refreshes, new turns). */
  refreshKey: unknown;
  busySession: boolean;
  /** Called after a merge, discard or commit, so the Git pane and chat header refresh. */
  onChanged: (cleanedUp: boolean) => void;
}) {
  const [status, setStatus] = useState<WorktreeStatus | null>(null);

  const load = useCallback(async () => {
    try {
      const res = await worktrees.status(sessionId);
      setStatus(res.worktree);
    } catch {
      setStatus(null);
    }
  }, [sessionId]);

  useEffect(() => {
    void load();
  }, [load, refreshKey]);

  useEffect(() => {
    const onWorktrees = () => void load();
    window.addEventListener(WORKTREES_CHANGED, onWorktrees);
    return () => window.removeEventListener(WORKTREES_CHANGED, onWorktrees);
  }, [load]);

  if (!status || status.status !== "active") return null;
  return (
    <WorktreeFooter
      sessionId={sessionId}
      status={status}
      busySession={busySession}
      onChanged={(cleanedUp) => {
        if (cleanedUp) setStatus(null);
        else void load();
        onChanged(cleanedUp);
      }}
    />
  );
}

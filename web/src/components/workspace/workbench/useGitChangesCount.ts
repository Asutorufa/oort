import { useCallback, useEffect, useState } from "react";
import { WORKTREES_CHANGED } from "../../../api/worktrees";
import { workspaceWorkbench } from "../../../api/workspaceWorkbench";

/**
 * Number of changed files (staged + unstaged + untracked) in the session's primary Git root,
 * for the header "Changes" button. `null` when the session has no workspace or it is not a
 * Git repository. Refetched when `refreshKey` changes (e.g. after each turn) and when a
 * worktree is merged or discarded. While the Git pane is open it reports a fresher count
 * through `setCount`.
 */
export function useGitChangesCount(sessionId: string, enabled: boolean, refreshKey: number) {
  const [count, setCount] = useState<number | null>(null);

  const load = useCallback(async () => {
    if (!enabled) {
      setCount(null);
      return;
    }
    try {
      const st = await workspaceWorkbench.gitStatus(sessionId);
      setCount(st.is_git_repo ? st.staged.length + st.unstaged.length + st.untracked.length : null);
    } catch {
      // Transient errors keep the last count.
    }
  }, [sessionId, enabled]);

  useEffect(() => {
    setCount(null);
  }, [sessionId]);

  useEffect(() => {
    void load();
  }, [load, refreshKey]);

  useEffect(() => {
    const onChanged = () => void load();
    window.addEventListener(WORKTREES_CHANGED, onChanged);
    return () => window.removeEventListener(WORKTREES_CHANGED, onChanged);
  }, [load]);

  return [count, setCount] as const;
}

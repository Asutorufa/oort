import { useEffect, useRef, useState } from "react";
import { workspaceLsp, type LspSyncResponse } from "../../../api/workspaceLsp";
import type { OpenEditorTab } from "./EditorArea";

/** Pause in typing after which the buffer is sent. */
const IDLE_MS = 700;
/** Least time between two requests of one round. */
const GAP_MS = 400;
/** Follow-ups while the server is idle: slow checks still report after the first answer. */
const QUIET_ROUNDS = 3;
/** Stops following a server that never finishes its work. */
const MAX_ROUNDS = 60;

const pause = (ms: number) => new Promise<void>((resolve) => window.setTimeout(resolve, ms));

/**
 * Keeps the language server's view of the open document current and returns its status and
 * diagnostics.
 *
 * There is no continuous polling: opening, editing, saving, or a change of `refreshKey` (files may
 * have changed elsewhere) starts a round. It follows the server with long requests while it
 * reports work in progress, and ends shortly after.
 */
export function useLspDocument(
  sessionId: string,
  tab: OpenEditorTab | null,
  refreshKey: number,
): LspSyncResponse | null {
  const [state, setState] = useState<{ key: string; res: LspSyncResponse } | null>(null);
  const sentKey = useRef<string | null>(null);
  const seenRefresh = useRef(refreshKey);

  const usable = !!tab && !tab.isBinary && !tab.evicted && !tab.truncated;
  const key = usable ? tab.key : null;
  const { root = "", worktreeId, path = "", content = "", etag } = tab ?? {};

  useEffect(() => {
    if (key === null) return;
    const ctl = new AbortController();
    const round = async () => {
      sentKey.current = key;
      let since: string | undefined;
      let refresh = seenRefresh.current !== refreshKey;
      let quiet = 0;
      for (let i = 0; i < MAX_ROUNDS && quiet < QUIET_ROUNDS; i += 1) {
        const res = await workspaceLsp.sync(
          sessionId,
          { root: root || undefined, worktree: worktreeId, path, content, since, refresh },
          ctl.signal,
        );
        if (ctl.signal.aborted) return;
        seenRefresh.current = refreshKey;
        refresh = false;
        setState({ key, res });
        if (res.status === "none" || res.status === "failed") return;
        quiet = res.status === "busy" ? 0 : quiet + 1;
        since = res.token;
        await pause(GAP_MS);
        if (ctl.signal.aborted) return;
      }
    };
    const timer = window.setTimeout(
      () => {
        round().catch(() => {
          // The status is a hint: navigation reports its own errors.
          if (!ctl.signal.aborted) setState(null);
        });
      },
      sentKey.current === key ? IDLE_MS : 0,
    );
    return () => {
      window.clearTimeout(timer);
      ctl.abort();
    };
    // `etag` changes on save, when some servers run their checks.
  }, [sessionId, key, root, worktreeId, path, content, etag, refreshKey]);

  return state && state.key === key ? state.res : null;
}

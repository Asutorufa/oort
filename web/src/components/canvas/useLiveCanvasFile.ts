// The source of a live canvas (`render_canvas(path=…)`): the workspace file, read now and
// re-read while the pane is visible. An unchanged file costs a tiny reply (its etag only).
import { useEffect, useRef, useState } from "react";
import { errorText, sessions } from "../../api";
import type { CanvasLiveFile } from "./model";

const POLL_MS = 1500;

export interface LiveFileState {
  content: string | null;
  error: string | null;
  /** When the content last changed (ms); null before the first read. */
  updatedAt: number | null;
  /** The path as the server resolved it (`root/path` for a named folder). */
  shownPath: string;
}

export function useLiveCanvasFile(sessionId: string, live: CanvasLiveFile | null | undefined): LiveFileState {
  const path = live?.path ?? "";
  const root = live?.root;
  const [state, setState] = useState<LiveFileState>({ content: null, error: null, updatedAt: null, shownPath: path });
  const etag = useRef<string | undefined>(undefined);

  useEffect(() => {
    etag.current = undefined;
    setState({ content: null, error: null, updatedAt: null, shownPath: root ? `${root}/${path}` : path });
    if (!path) return;
    let stopped = false;
    let timer: number | undefined;
    const tick = async () => {
      window.clearTimeout(timer);
      if (stopped) return;
      if (!document.hidden) {
        try {
          const r = await sessions.canvasFile(sessionId, path, root, etag.current);
          if (stopped) return;
          const shownPath = r.root ? `${r.root}/${r.path}` : r.path;
          if (r.content != null) {
            etag.current = r.etag;
            const content = r.content;
            setState({ content, error: null, updatedAt: Date.now(), shownPath });
          } else {
            setState((s) => (s.error ? { ...s, error: null } : s));
          }
        } catch (e) {
          if (stopped) return;
          // Keep showing the last good version; say why it is not current.
          setState((s) => ({ ...s, error: errorText(e) }));
        }
      }
      if (!stopped) timer = window.setTimeout(tick, POLL_MS);
    };
    const onVisible = () => {
      if (!document.hidden) void tick();
    };
    void tick();
    document.addEventListener("visibilitychange", onVisible);
    return () => {
      stopped = true;
      window.clearTimeout(timer);
      document.removeEventListener("visibilitychange", onVisible);
    };
  }, [sessionId, path, root]);

  return state;
}

import { useCallback, useEffect, useRef, type RefObject } from "react";
import { library, type LibraryItemDetail } from "../../api";
import { openInNewChat } from "./stageHelpers";

const SAVE_STATE_MS = 400;

function parseState(json: string | null | undefined): unknown {
  if (!json) return undefined;
  try {
    return JSON.parse(json);
  } catch {
    return undefined;
  }
}

/**
 * The other end of `window.oort` in an HTML item: keeps what `saveState` was given and hands `ask`
 * to the chat. Returns how to read the app's state, for the next time its frame is built: a save must
 * not rebuild the running app.
 */
export function useAppBridge(
  item: LibraryItemDetail,
  frame: RefObject<HTMLIFrameElement | null>,
  onAsk?: (prompt: string) => Promise<void> | void,
): () => unknown {
  const { id, kind, state_json: stateJson } = item;
  const state = useRef<unknown>(parseState(stateJson));
  const unsaved = useRef<string | null>(null);
  const askRef = useRef(onAsk);
  askRef.current = onAsk;

  useEffect(() => {
    if (unsaved.current === null) state.current = parseState(stateJson);
  }, [stateJson]);

  useEffect(() => {
    if (kind !== "html") return;
    let timer: number | undefined;
    const save = () => {
      window.clearTimeout(timer);
      const json = unsaved.current;
      unsaved.current = null;
      // Like the quota errors of a canvas in a chat: the app goes on without.
      if (json !== null) void library.saveState(id, json).catch(() => {});
    };
    const onMessage = (e: MessageEvent) => {
      // Only our own frame may write this item's state or talk to the chat.
      if (!frame.current || e.source !== frame.current.contentWindow) return;
      const d = e.data as Record<string, unknown> | null;
      if (!d || typeof d !== "object") return;
      if (d.type === "oort:canvas:save-state") {
        state.current = d.data;
        // Structured clones hold more than JSON does (cycles, big integers).
        try {
          unsaved.current = JSON.stringify(d.data ?? null);
        } catch {
          return;
        }
        window.clearTimeout(timer);
        timer = window.setTimeout(save, SAVE_STATE_MS);
      } else if (d.type === "oort:canvas:ask" && typeof d.prompt === "string" && d.prompt.trim()) {
        const prompt = d.prompt.trim();
        if (askRef.current) void Promise.resolve(askRef.current(prompt)).catch(() => {});
        else openInNewChat(id, prompt);
      }
    };
    window.addEventListener("message", onMessage);
    return () => {
      window.removeEventListener("message", onMessage);
      save();
    };
  }, [id, kind, frame]);

  return useCallback(() => state.current, []);
}

import { useEffect, useState } from "react";
import { errorText, library, type LibraryItemSummary } from "../../api";
import { useToast } from "../common/Toast";
import { useT } from "../../i18n";
import { loadCanvasState } from "./canvasState";
import type { CanvasKind } from "./model";

export interface SaveToLibraryTarget {
  sessionId: string;
  canvasId: string;
  title: string;
  kind: CanvasKind;
  /** The version that is shown, which is the one saved. */
  version: number | null;
  content: string;
  /** Not a canvas of the chat (a code block, a workspace file): the server does not know it. */
  inline: boolean;
}

/** Promotes the active canvas to the Library, or updates it there (#318). Its owner is keyed by the canvas. */
export function useSaveToLibrary({ sessionId, canvasId, title, kind, version, content, inline }: SaveToLibraryTarget) {
  const t = useT();
  const toast = useToast();
  const [saved, setSaved] = useState<LibraryItemSummary | null>(null);
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    if (inline) return;
    let active = true;
    void library
      .byCanvas(sessionId, canvasId)
      .then((found) => active && setSaved(found))
      .catch(() => {});
    return () => {
      active = false;
    };
  }, [sessionId, canvasId, inline]);

  const save = () => {
    if (inline && saved) return library.updateItem(saved.id, { title: title || undefined, content });
    // Later the app keeps its own state in the Library, which the one of the chat must not replace.
    const state = kind === "html" && !saved ? loadCanvasState(sessionId, canvasId) : null;
    const state_json = state === null ? undefined : JSON.stringify(state);
    return inline
      ? library.createItem({ title: title || "Untitled", kind, content, source_session_id: sessionId, state_json })
      : library.promoteCanvas({ session_id: sessionId, canvas_id: canvasId, version: version ?? undefined, title, state_json });
  };

  const onSave = async () => {
    if (busy) return;
    setBusy(true);
    try {
      const result = await save();
      setSaved(result);
      toast(t(saved ? "lib.updatedToast" : "lib.savedToast", { title: result.title }));
    } catch (e) {
      toast(errorText(e), "error");
    } finally {
      setBusy(false);
    }
  };

  return { saved: saved !== null, busy, save: onSave };
}

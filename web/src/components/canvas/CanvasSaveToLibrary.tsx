import { useEffect, useState } from "react";
import { errorText, library, type LibraryItemSummary } from "../../api";
import { CheckIcon, LayersIcon, Spinner } from "../../brand/Icons";
import { useToast } from "../common/Toast";
import { IconSwap } from "../ui";
import { useT } from "../../i18n";
import { loadCanvasState } from "./canvasState";
import type { CanvasKind } from "./model";

interface Props {
  sessionId: string;
  canvasId: string;
  title: string;
  kind: CanvasKind;
  /** The version that is shown, which is the one saved. */
  version: number | null;
  content: string;
  /** Not a canvas of the chat (a code block, a workspace file): the server does not know it. */
  inline: boolean;
  disabled?: boolean;
}

/** Header button in CanvasPane to promote or update the active canvas in the Library (#318). Keyed by the canvas. */
export function CanvasSaveToLibrary({ sessionId, canvasId, title, kind, version, content, inline, disabled }: Props) {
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
    if (busy || disabled) return;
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

  const label = saved ? t("lib.updateInLibrary") : t("lib.saveToLibrary");
  return (
    <button
      type="button"
      className={`insp-icon ${saved ? "on" : ""}`}
      disabled={disabled || busy}
      title={label}
      aria-label={label}
      onClick={() => void onSave()}
    >
      <IconSwap id={busy ? "busy" : saved ? "saved" : "new"}>
        {busy ? <Spinner size={13} /> : saved ? <CheckIcon size={14} /> : <LayersIcon size={14} />}
      </IconSwap>
    </button>
  );
}

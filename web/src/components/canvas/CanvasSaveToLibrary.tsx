import { useEffect, useState } from "react";
import { errorText, library, type LibraryItemSummary } from "../../api";
import { CheckIcon, LayersIcon, Spinner } from "../../brand/Icons";
import { useToast } from "../common/Toast";
import { useT } from "../../i18n";
import { loadCanvasState } from "./canvasState";
import type { CanvasKind } from "./model";

interface Props {
  sessionId: string;
  canvasId: string;
  title: string;
  kind: CanvasKind;
  content: string;
  inline: boolean;
  disabled?: boolean;
}

/** Header button in CanvasPane to promote or update the active canvas in the Library (#318). */
export function CanvasSaveToLibrary({ sessionId, canvasId, title, kind, content, inline, disabled }: Props) {
  const t = useT();
  const toast = useToast();
  const [saved, setSaved] = useState<LibraryItemSummary | null>(null);
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    if (inline || !sessionId || !canvasId) {
      setSaved(null);
      return;
    }
    let active = true;
    void library
      .byCanvas(sessionId, canvasId)
      .then((found) => {
        if (active) setSaved(found);
      })
      .catch(() => {
        if (active) setSaved(null);
      });
    return () => {
      active = false;
    };
  }, [sessionId, canvasId, inline]);

  const onSave = async () => {
    if (busy || disabled) return;
    setBusy(true);
    try {
      const localState = kind === "html" ? loadCanvasState(sessionId, canvasId) : undefined;
      const stateJson = localState !== undefined ? JSON.stringify(localState) : undefined;
      if (!inline && sessionId && canvasId) {
        const result = await library.promoteCanvas({
          session_id: sessionId,
          canvas_id: canvasId,
          title,
          state_json: stateJson,
        });
        const wasExisting = saved !== null;
        setSaved(result);
        toast(
          wasExisting
            ? t("lib.updatedToast", { title: result.title })
            : t("lib.savedToast", { title: result.title }),
        );
      } else {
        const result = await library.createItem({
          title: title || "Untitled",
          kind,
          content,
          source_session_id: sessionId || undefined,
          state_json: stateJson,
        });
        setSaved(result);
        toast(t("lib.savedToast", { title: result.title }));
      }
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
      {busy ? <Spinner size={13} /> : saved ? <CheckIcon size={14} /> : <LayersIcon size={14} />}
    </button>
  );
}

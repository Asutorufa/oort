import { LayersIcon, Spinner, XIcon } from "../../brand/Icons";
import { useT } from "../../i18n";
import type { CanvasDocument } from "./model";

/** On a phone: a canvas is being written, or done, and one tap away. */
export function CanvasStreamPill({ doc, onOpen, onClose }: { doc: CanvasDocument | undefined; onOpen: () => void; onClose: () => void }) {
  const t = useT();
  const streaming = !!doc?.versions[doc.versions.length - 1]?.streaming;
  return (
    <div className="canvas-stream-pill" role="status">
      <button type="button" className="canvas-stream-pill-btn" onClick={onOpen}>
        {streaming ? <Spinner size={12} /> : <LayersIcon size={13} />}
        <span>{t(streaming ? "canvas.generatingPill" : "canvas.readyPill")}</span>
      </button>
      <button type="button" className="canvas-stream-pill-close" aria-label={t("common.close")} onClick={onClose}>
        <XIcon size={12} />
      </button>
    </div>
  );
}

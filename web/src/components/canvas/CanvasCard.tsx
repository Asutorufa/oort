import { LayersIcon, Spinner } from "../../brand/Icons";
import { useT } from "../../i18n";
import type { CanvasKind } from "./model";

export function CanvasCard({
  title,
  kind,
  version,
  patched,
  streaming,
  active,
  onOpen,
}: {
  title: string;
  kind: CanvasKind;
  version: number;
  patched?: boolean;
  streaming?: boolean;
  active?: boolean;
  onOpen: () => void;
}) {
  const t = useT();
  return (
    <button
      type="button"
      className={`canvas-card ${active ? "active" : ""} ${streaming ? "streaming" : ""}`}
      onClick={onOpen}
      title={t("canvas.cardClickHint")}
    >
      <span className="canvas-card-body">
        <span className="canvas-card-icon" aria-hidden="true">
          {streaming ? <Spinner size={14} /> : <LayersIcon size={15} />}
        </span>
        <span className="canvas-card-main">
          <span className="canvas-card-title">{title}</span>
          <span className="canvas-card-meta">
            <span className="canvas-kind-badge">{kind}</span>
            <span className="canvas-ver-badge">{t("canvas.version", { n: version })}</span>
            {patched && <span className="canvas-meta-note">{t("canvas.patched")}</span>}
            {streaming && <span className="canvas-meta-note live">{t("canvas.streaming")}</span>}
          </span>
        </span>
      </span>
      <span className="canvas-card-cta">{t("canvas.open")}</span>
    </button>
  );
}

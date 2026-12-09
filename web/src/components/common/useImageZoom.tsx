import { useCallback, useEffect, useRef, useState } from "react";
import { MinusIcon, PlusIcon } from "../../brand/Icons";
import { useT } from "../../i18n";

const MIN_SCALE = 0.25;
const MAX_SCALE = 4;
const STEP = 0.25;

function clampScale(next: number): number {
  return Math.min(MAX_SCALE, Math.max(MIN_SCALE, Math.round(next * 100) / 100));
}

/** Shared zoom + drag-pan state for image previews (chat Lightbox & Workspace editor). */
export function useImageZoom(resetKey: string) {
  const [scale, setScale] = useState(1);
  const [pan, setPan] = useState({ x: 0, y: 0 });
  const [dragging, setDragging] = useState(false);
  const [stageEl, setStageEl] = useState<HTMLElement | null>(null);
  const scaleRef = useRef(scale);
  scaleRef.current = scale;
  const dragOrigin = useRef<{ x: number; y: number; px: number; py: number } | null>(null);

  useEffect(() => {
    setScale(1);
    setPan({ x: 0, y: 0 });
    setDragging(false);
    dragOrigin.current = null;
  }, [resetKey]);

  const applyScale = useCallback((updater: (prev: number) => number) => {
    setScale((prev) => {
      const next = clampScale(updater(prev));
      if (next <= 1) setPan({ x: 0, y: 0 });
      return next;
    });
  }, []);

  const zoomIn = useCallback(() => applyScale((s) => s + STEP), [applyScale]);
  const zoomOut = useCallback(() => applyScale((s) => s - STEP), [applyScale]);
  const reset = useCallback(() => {
    setScale(1);
    setPan({ x: 0, y: 0 });
  }, []);
  const toggleDoubleClick = useCallback(() => {
    setScale((prev) => {
      if (prev > 1.01) {
        setPan({ x: 0, y: 0 });
        return 1;
      }
      return 2;
    });
  }, []);

  // Attach a non-passive wheel listener so trackpad pinch-to-zoom (ctrlKey) and two-finger pan
  // while zoomed reliably prevent browser zoom / back-forward gestures.
  useEffect(() => {
    if (!stageEl) return;
    const onWheel = (e: WheelEvent) => {
      if (e.ctrlKey || e.metaKey) {
        e.preventDefault();
        const delta = e.deltaY < 0 ? 0.15 : -0.15;
        applyScale((s) => s + delta);
        return;
      }
      if (scaleRef.current > 1 && (e.deltaX !== 0 || e.deltaY !== 0)) {
        e.preventDefault();
        setPan((p) => ({ x: p.x - e.deltaX, y: p.y - e.deltaY }));
      }
    };
    stageEl.addEventListener("wheel", onWheel, { passive: false });
    return () => stageEl.removeEventListener("wheel", onWheel);
  }, [stageEl, applyScale]);

  const onPointerDown = useCallback(
    (e: React.PointerEvent<HTMLElement>) => {
      if (scale <= 1 || e.button !== 0) return;
      e.preventDefault();
      e.currentTarget.setPointerCapture(e.pointerId);
      setDragging(true);
      dragOrigin.current = { x: e.clientX, y: e.clientY, px: pan.x, py: pan.y };
    },
    [scale, pan.x, pan.y],
  );

  const onPointerMove = useCallback((e: React.PointerEvent<HTMLElement>) => {
    const o = dragOrigin.current;
    if (!o) return;
    setPan({ x: o.px + (e.clientX - o.x), y: o.py + (e.clientY - o.y) });
  }, []);

  const endDrag = useCallback(() => {
    dragOrigin.current = null;
    setDragging(false);
  }, []);

  return {
    stageRef: setStageEl,
    scale,
    pan,
    dragging,
    canZoomIn: scale < MAX_SCALE,
    canZoomOut: scale > MIN_SCALE,
    zoomIn,
    zoomOut,
    reset,
    toggleDoubleClick,
    onPointerDown,
    onPointerMove,
    onPointerUp: endDrag,
    onPointerCancel: endDrag,
    imgStyle: {
      transform: `translate(${pan.x}px, ${pan.y}px) scale(${scale})`,
      transition: dragging ? "none" : "transform 80ms ease-out",
    },
  };
}

export function ImageZoomControls({
  scale,
  canZoomIn,
  canZoomOut,
  onZoomIn,
  onZoomOut,
  onReset,
  className,
}: {
  scale: number;
  canZoomIn: boolean;
  canZoomOut: boolean;
  onZoomIn: () => void;
  onZoomOut: () => void;
  onReset: () => void;
  className?: string;
}) {
  const t = useT();
  const pct = `${Math.round(scale * 100)}%`;
  return (
    <div className={className ? `img-zoom-controls ${className}` : "img-zoom-controls"}>
      <button
        type="button"
        className="img-zoom-btn"
        disabled={!canZoomOut}
        aria-label={t("office.zoomOut")}
        title={t("office.zoomOut")}
        onClick={onZoomOut}
      >
        <MinusIcon size={13} />
      </button>
      <button
        type="button"
        className="img-zoom-pct tabular"
        title="100%"
        onClick={onReset}
      >
        {pct}
      </button>
      <button
        type="button"
        className="img-zoom-btn"
        disabled={!canZoomIn}
        aria-label={t("office.zoomIn")}
        title={t("office.zoomIn")}
        onClick={onZoomIn}
      >
        <PlusIcon size={13} />
      </button>
    </div>
  );
}

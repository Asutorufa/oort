import { useEffect, useMemo, useRef, useState } from "react";
import { Spinner, ZoomInIcon, ZoomOutIcon } from "../../../brand/Icons";
import { useT } from "../../../i18n";
import { loadPdfJs, type PDFDocumentProxy, type PdfJs, type RenderTask } from "./pdf";

const MIN_ZOOM = 0.5;
const MAX_ZOOM = 2.5;
const ZOOM_STEP = 0.25;
/** Horizontal padding around the page inside `.pdf-scroll`. */
const STAGE_PADDING_X = 32;

interface PdfViewProps {
  data: ArrayBuffer;
  onPageCount?: (count: number) => void;
}

export function PdfView({ data, onPageCount }: PdfViewProps) {
  const t = useT();
  const scrollRef = useRef<HTMLDivElement>(null);
  const [pdfjs, setPdfjs] = useState<PdfJs | null>(null);
  const [doc, setDoc] = useState<PDFDocumentProxy | null>(null);
  const [baseSize, setBaseSize] = useState<{ width: number; height: number } | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [stageWidth, setStageWidth] = useState(0);
  /** `null` means fit-to-width; a number is an explicit zoom factor relative to fit width. */
  const [zoom, setZoom] = useState<number | null>(null);
  const [currentPage, setCurrentPage] = useState(1);

  useEffect(() => {
    const el = scrollRef.current;
    if (!el || typeof ResizeObserver === "undefined") return;
    const update = () => setStageWidth(Math.max(0, Math.floor(el.clientWidth - STAGE_PADDING_X)));
    update();
    const ro = new ResizeObserver(update);
    ro.observe(el);
    return () => ro.disconnect();
  }, []);

  useEffect(() => {
    let cancelled = false;
    let loadingTask: ReturnType<PdfJs["getDocument"]> | null = null;
    setDoc(null);
    setBaseSize(null);
    setError(null);
    setCurrentPage(1);

    (async () => {
      const lib = await loadPdfJs();
      if (cancelled) return;
      setPdfjs(lib);
      // Copy the buffer so transferring ownership to the PDF worker never detaches `data`.
      const task = lib.getDocument({ data: new Uint8Array(data.slice(0)) });
      loadingTask = task;
      const nextDoc = await task.promise;
      if (cancelled) {
        void task.destroy();
        return;
      }
      const firstPage = await nextDoc.getPage(1);
      if (cancelled) {
        void task.destroy();
        return;
      }
      const vp = firstPage.getViewport({ scale: 1 });
      setBaseSize({ width: vp.width, height: vp.height });
      setDoc(nextDoc);
      onPageCount?.(nextDoc.numPages);
    })().catch(() => {
      if (!cancelled) setError(t("office.failed"));
    });

    return () => {
      cancelled = true;
      if (loadingTask) void loadingTask.destroy();
    };
  }, [data, onPageCount, t]);

  const fitScale = useMemo(() => {
    if (!baseSize || stageWidth <= 0) return 1;
    return Math.max(0.4, Math.min(2.0, stageWidth / baseSize.width));
  }, [baseSize, stageWidth]);

  const effectiveScale = zoom ?? fitScale;
  const zoomPercent = Math.round((effectiveScale / fitScale) * 100);

  const stepZoom = (delta: number) => {
    setZoom((prev) => {
      const cur = prev ?? fitScale;
      const next = Math.round((cur / fitScale + delta) * 100) / 100;
      const clamped = Math.max(MIN_ZOOM, Math.min(MAX_ZOOM, next));
      return Math.abs(clamped - 1) < 0.01 ? null : clamped * fitScale;
    });
  };

  if (error) {
    return <div className="office-status error">{error}</div>;
  }

  return (
    <div className="pdf-view">
      <div className="pdf-toolbar">
        <span className="pdf-page-indicator">
          {doc ? `${currentPage} / ${doc.numPages}` : "—"}
        </span>
        <div className="pdf-zoom-group" role="group" aria-label={t("office.zoom")}>
          <button
            type="button"
            className="pdf-tool-btn"
            disabled={!doc || zoomPercent <= MIN_ZOOM * 100}
            onClick={() => stepZoom(-ZOOM_STEP)}
            aria-label={t("office.zoomOut")}
            title={t("office.zoomOut")}
          >
            <ZoomOutIcon size={13} />
          </button>
          <button
            type="button"
            className={`pdf-tool-btn pdf-zoom-label ${zoom === null ? "on" : ""}`}
            disabled={!doc}
            onClick={() => setZoom(null)}
            title={t("office.fitWidth")}
          >
            {zoom === null ? t("office.fitWidth") : `${zoomPercent}%`}
          </button>
          <button
            type="button"
            className="pdf-tool-btn"
            disabled={!doc || zoomPercent >= MAX_ZOOM * 100}
            onClick={() => stepZoom(ZOOM_STEP)}
            aria-label={t("office.zoomIn")}
            title={t("office.zoomIn")}
          >
            <ZoomInIcon size={13} />
          </button>
        </div>
      </div>

      <div ref={scrollRef} className="pdf-scroll">
        {!doc || !pdfjs || !baseSize ? (
          <div className="office-status">
            <Spinner size={14} />
            <span>{t("office.loading")}</span>
          </div>
        ) : (
          <div className="pdf-pages">
            {Array.from({ length: doc.numPages }, (_, i) => (
              <PdfPage
                key={i + 1}
                pdfjs={pdfjs}
                doc={doc}
                pageNumber={i + 1}
                scale={effectiveScale}
                fallbackSize={baseSize}
                scrollRoot={scrollRef}
                onVisible={setCurrentPage}
              />
            ))}
          </div>
        )}
      </div>
    </div>
  );
}

interface PdfPageProps {
  pdfjs: PdfJs;
  doc: PDFDocumentProxy;
  pageNumber: number;
  scale: number;
  fallbackSize: { width: number; height: number };
  scrollRoot: React.RefObject<HTMLDivElement | null>;
  onVisible: (pageNumber: number) => void;
}

function PdfPage({ pdfjs, doc, pageNumber, scale, fallbackSize, scrollRoot, onVisible }: PdfPageProps) {
  const wrapRef = useRef<HTMLDivElement>(null);
  const canvasRef = useRef<HTMLCanvasElement>(null);
  const textLayerRef = useRef<HTMLDivElement>(null);
  const [inView, setInView] = useState(pageNumber <= 2);
  const [dims, setDims] = useState<{ width: number; height: number } | null>(null);

  // Lazy-render pages near the viewport and track the most visible page for the indicator.
  useEffect(() => {
    const el = wrapRef.current;
    if (!el || typeof IntersectionObserver === "undefined") {
      setInView(true);
      return;
    }
    const renderObserver = new IntersectionObserver(
      (entries) => {
        if (entries[0]?.isIntersecting) setInView(true);
      },
      { root: scrollRoot.current, rootMargin: "320px 0px" },
    );
    const activeObserver = new IntersectionObserver(
      (entries) => {
        if (entries[0]?.isIntersecting) onVisible(pageNumber);
      },
      { root: scrollRoot.current, threshold: 0.4 },
    );
    renderObserver.observe(el);
    activeObserver.observe(el);
    return () => {
      renderObserver.disconnect();
      activeObserver.disconnect();
    };
  }, [pageNumber, scrollRoot, onVisible]);

  useEffect(() => {
    if (!inView) return;
    let cancelled = false;
    let renderTask: RenderTask | null = null;
    let textLayer: InstanceType<PdfJs["TextLayer"]> | null = null;

    (async () => {
      const page = await doc.getPage(pageNumber);
      if (cancelled) return;
      const viewport = page.getViewport({ scale });
      setDims({ width: viewport.width, height: viewport.height });

      const canvas = canvasRef.current;
      if (!canvas) return;
      const dpr = Math.min(window.devicePixelRatio || 1, 2);
      canvas.width = Math.floor(viewport.width * dpr);
      canvas.height = Math.floor(viewport.height * dpr);
      canvas.style.width = `${viewport.width}px`;
      canvas.style.height = `${viewport.height}px`;

      renderTask = page.render({
        canvas,
        viewport,
        transform: dpr !== 1 ? [dpr, 0, 0, dpr, 0, 0] : undefined,
      });
      await renderTask.promise;
      if (cancelled) return;

      const textEl = textLayerRef.current;
      if (textEl) {
        textEl.replaceChildren();
        textEl.style.setProperty("--scale-factor", String(viewport.scale));
        const textContent = await page.getTextContent();
        if (cancelled) return;
        textLayer = new pdfjs.TextLayer({
          textContentSource: textContent,
          container: textEl,
          viewport,
        });
        await textLayer.render();
      }
    })().catch((err: unknown) => {
      if (cancelled) return;
      if (err && typeof err === "object" && "name" in err && err.name === "RenderingCancelledException") return;
    });

    return () => {
      cancelled = true;
      renderTask?.cancel();
      textLayer?.cancel();
    };
  }, [doc, inView, pageNumber, pdfjs, scale]);

  const width = dims?.width ?? fallbackSize.width * scale;
  const height = dims?.height ?? fallbackSize.height * scale;

  return (
    <div
      ref={wrapRef}
      className="pdf-page"
      style={{ width: `${width}px`, height: `${height}px` }}
      data-page={pageNumber}
    >
      <canvas ref={canvasRef} className="pdf-canvas" />
      <div ref={textLayerRef} className="pdf-text-layer" />
    </div>
  );
}

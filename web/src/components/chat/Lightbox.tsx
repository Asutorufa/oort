import { createContext, useCallback, useContext, useEffect, useRef, useState, type ReactNode } from "react";
import { createPortal } from "react-dom";
import { AnimatePresence, motion, useReducedMotion, type Variants } from "motion/react";
import { ChevronLeftIcon, ChevronRightIcon, DownloadIcon, XIcon } from "../../brand/Icons";
import { ImageZoomControls, useImageZoom } from "../common/useImageZoom";
import { useT } from "../../i18n";
import { attachmentBaseUrl, imageKey } from "../../lib/markdownImages";
import { backdrop, dialog, fade, unfold } from "../../lib/motion";
import { fromPress } from "../../lib/press";

const slide = (reduced: boolean): Variants => ({
  enter: (dir: number) => (reduced ? { opacity: 0 } : { opacity: 0, x: dir * 32, scale: 0.98 }),
  center: { opacity: 1, x: 0, scale: 1, transition: reduced ? fade : { x: unfold, scale: unfold, opacity: fade } },
  exit: (dir: number) =>
    reduced
      ? { opacity: 0, pointerEvents: "none", transition: { duration: 0.12 } }
      : { opacity: 0, x: -dir * 32, scale: 0.98, pointerEvents: "none", transition: { x: unfold, scale: unfold, opacity: { duration: 0.14 } } },
});

export interface LightboxImage {
  url: string;
  filename?: string;
  width?: number;
  height?: number;
}

const GalleryCtx = createContext<((url: string) => boolean) | null>(null);

/** Whether an image is shown large: Escape belongs to it, not to what lies under it. */
export const lightboxOpen = () => document.querySelector("body > .lightbox") !== null;

/** Opens an image inside the enclosing thread gallery when available. */
export function useLightboxGallery() {
  return useContext(GalleryCtx);
}

/** Provides a single shared Lightbox for all images in a conversation thread. */
export function LightboxGalleryProvider({ images, children }: { images: LightboxImage[]; children: ReactNode }) {
  const [index, setIndex] = useState<number | null>(null);
  const open = useCallback(
    (url: string) => {
      const key = imageKey(url);
      const i = images.findIndex((img) => imageKey(img.url) === key);
      if (i >= 0) {
        setIndex(i);
        return true;
      }
      return false;
    },
    [images],
  );
  return (
    <GalleryCtx.Provider value={open}>
      {children}
      <Lightbox images={images} index={index} onIndex={setIndex} />
    </GalleryCtx.Provider>
  );
}

/** Modal preview of one or more images. `index === null` is closed. */
export function Lightbox({ images, index, onIndex }: { images: LightboxImage[]; index: number | null; onIndex: (i: number | null) => void }) {
  return createPortal(
    <AnimatePresence>{index !== null && images[index] && <Viewer key="viewer" images={images} index={index} onIndex={onIndex} />}</AnimatePresence>,
    document.body,
  );
}

function Viewer({ images, index, onIndex }: { images: LightboxImage[]; index: number; onIndex: (i: number | null) => void }) {
  const t = useT();
  const reduced = useReducedMotion() ?? false;
  const root = useRef<HTMLDivElement>(null);
  const swipeStart = useRef<{ x: number; y: number } | null>(null);
  const [natural, setNatural] = useState<Record<string, string>>({});
  const [dir, setDir] = useState<1 | -1>(1);
  const image = images[index];
  const many = images.length > 1;
  const zoom = useImageZoom(image.url);
  const step = (d: 1 | -1) => {
    setDir(d);
    zoom.reset();
    onIndex((index + d + images.length) % images.length);
  };

  // Preload adjacent gallery images so stepping prev/next never flashes blank while decoding.
  useEffect(() => {
    if (!many) return;
    for (const d of [-1, 1]) {
      const next = images[(index + d + images.length) % images.length];
      if (!next) continue;
      const pre = new Image();
      pre.src = next.url;
    }
  }, [images, index, many]);

  useEffect(() => {
    const before = document.activeElement as HTMLElement | null;
    root.current?.focus();
    return () => before?.focus();
  }, []);

  useEffect(() => {
    // Captured so that Escape closes only the preview, not what lies under it.
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") onIndex(null);
      else if (e.key === "ArrowLeft" && many) step(-1);
      else if (e.key === "ArrowRight" && many) step(1);
      else if (e.key === "+" || e.key === "=") zoom.zoomIn();
      else if (e.key === "-" || e.key === "_") zoom.zoomOut();
      else if (e.key === "0") zoom.reset();
      else return;
      e.preventDefault();
      e.stopPropagation();
    };
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  });

  const size = image.width && image.height ? `${image.width} × ${image.height}` : natural[image.url];
  const name = image.filename ?? t("image.alt");
  // The browser opens a file of another site instead of saving it: not in place of the app.
  const elsewhere = /^(https?:)?\/\//i.test(image.url) && !image.url.startsWith(`${window.location.origin}/`);

  return (
    <motion.div
      ref={root}
      className="lightbox"
      role="dialog"
      aria-modal="true"
      aria-label={name}
      tabIndex={-1}
      variants={backdrop}
      initial="hidden"
      animate="shown"
      exit="exit"
      onClick={(e) => e.target === e.currentTarget && onIndex(null)}
    >
      <motion.div className="lightbox-dialog" ref={fromPress} variants={dialog}>
        <div className="lightbox-actions">
          <ImageZoomControls
            scale={zoom.scale}
            canZoomIn={zoom.canZoomIn}
            canZoomOut={zoom.canZoomOut}
            onZoomIn={zoom.zoomIn}
            onZoomOut={zoom.zoomOut}
            onReset={zoom.reset}
          />
          <a className="lightbox-btn" href={attachmentBaseUrl(image.url)} download={image.filename ?? "image"} {...(elsewhere && { target: "_blank", rel: "noreferrer noopener" })} aria-label={t("image.download")} title={t("image.download")}>
            <DownloadIcon size={15} />
            <span>{t("attachment.download")}</span>
          </a>
          <button type="button" className="lightbox-btn lightbox-close" aria-label={t("image.close")} title={t("image.close")} onClick={() => onIndex(null)}>
            <XIcon size={16} />
          </button>
        </div>
        <div
          ref={zoom.stageRef}
          className="lightbox-stage"
          onTouchStart={(e) => {
            if (!many || zoom.scale > 1 || e.touches.length !== 1) return;
            swipeStart.current = { x: e.touches[0].clientX, y: e.touches[0].clientY };
          }}
          onTouchEnd={(e) => {
            if (!many || zoom.scale > 1 || !swipeStart.current) return;
            const t = e.changedTouches[0];
            if (!t) return;
            const dx = t.clientX - swipeStart.current.x;
            const dy = t.clientY - swipeStart.current.y;
            swipeStart.current = null;
            if (Math.abs(dx) > 50 && Math.abs(dx) > Math.abs(dy) * 1.2) {
              step(dx < 0 ? 1 : -1);
            }
          }}
        >
          {many && (
            <button type="button" className="lightbox-nav lightbox-prev" aria-label={t("image.prev")} title={t("image.prev")} onClick={() => step(-1)}>
              <ChevronLeftIcon size={18} />
            </button>
          )}
          <div
            className={`lightbox-frame ${zoom.scale > 1 ? "is-zoomed" : ""} ${zoom.dragging ? "is-dragging" : ""}`}
            onDoubleClick={zoom.toggleDoubleClick}
            onPointerDown={zoom.onPointerDown}
            onPointerMove={zoom.onPointerMove}
            onPointerUp={zoom.onPointerUp}
            onPointerCancel={zoom.onPointerCancel}
          >
            <AnimatePresence initial={false} custom={dir}>
              <motion.div
                key={image.url}
                className="lightbox-slide"
                custom={dir}
                variants={slide(reduced)}
                initial="enter"
                animate="center"
                exit="exit"
              >
                <img
                  src={image.url}
                  alt={name}
                  draggable={false}
                  style={zoom.imgStyle}
                  onLoad={(e) => {
                    const { naturalWidth: w, naturalHeight: h } = e.currentTarget;
                    setNatural((n) => ({ ...n, [image.url]: `${w} × ${h}` }));
                  }}
                />
              </motion.div>
            </AnimatePresence>
          </div>
          {many && (
            <button type="button" className="lightbox-nav lightbox-next" aria-label={t("image.next")} title={t("image.next")} onClick={() => step(1)}>
              <ChevronRightIcon size={18} />
            </button>
          )}
          <div className="lightbox-caption">
            <span className="lightbox-name" title={name}>
              {name}
            </span>
            {many && <span className="lightbox-count tabular">{index + 1} / {images.length}</span>}
            {size && <span className="lightbox-size tabular">{size}</span>}
          </div>
        </div>
      </motion.div>
    </motion.div>
  );
}

import { createContext, useCallback, useContext, useEffect, useRef, useState, type ReactNode } from "react";
import { createPortal } from "react-dom";
import { AnimatePresence, motion } from "motion/react";
import { ChevronLeftIcon, ChevronRightIcon, DownloadIcon, ImageIcon, XIcon } from "../../brand/Icons";
import { useT } from "../../i18n";
import { backdrop, dialog } from "../../lib/motion";

export interface LightboxImage {
  url: string;
  filename?: string;
  width?: number;
  height?: number;
}

const GalleryCtx = createContext<((url: string) => void) | null>(null);

/** Opens an image inside the enclosing thread gallery when available. */
export function useLightboxGallery() {
  return useContext(GalleryCtx);
}

/** Provides a single shared Lightbox for all images in a conversation thread. */
export function LightboxGalleryProvider({ images, children }: { images: LightboxImage[]; children: ReactNode }) {
  const [index, setIndex] = useState<number | null>(null);
  const open = useCallback(
    (url: string) => {
      const i = images.findIndex((img) => img.url === url);
      if (i >= 0) setIndex(i);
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
  const root = useRef<HTMLDivElement>(null);
  const swipeStart = useRef<{ x: number; y: number } | null>(null);
  const [natural, setNatural] = useState<Record<string, string>>({});
  const image = images[index];
  const many = images.length > 1;
  const step = (d: number) => onIndex((index + d + images.length) % images.length);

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
      else return;
      e.preventDefault();
      e.stopPropagation();
    };
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  });

  const size = image.width && image.height ? `${image.width}×${image.height}` : natural[image.url];
  const name = image.filename ?? t("image.alt");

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
      <motion.div className="lightbox-dialog" variants={dialog}>
        <div className="lightbox-head">
          <div className="lightbox-title">
            <span className="lightbox-icon" aria-hidden="true">
              <ImageIcon size={15} />
            </span>
            <h3 title={name}>{name}</h3>
            {many && (
              <span className="lightbox-pill tabular">
                {index + 1} / {images.length}
              </span>
            )}
          </div>
          <div className="lightbox-actions">
            {size && <span className="lightbox-size tabular">{size}</span>}
            <a className="cv-btn" href={image.url} download={image.filename ?? "image"} aria-label={t("image.download")} title={t("image.download")}>
              <DownloadIcon size={14} />
              <span>{t("attachment.download")}</span>
            </a>
            <button type="button" className="icon-btn" aria-label={t("image.close")} title={t("image.close")} onClick={() => onIndex(null)}>
              <XIcon size={16} />
            </button>
          </div>
        </div>
        <div
          className="lightbox-stage"
          onTouchStart={(e) => {
            if (!many || e.touches.length !== 1) return;
            swipeStart.current = { x: e.touches[0].clientX, y: e.touches[0].clientY };
          }}
          onTouchEnd={(e) => {
            if (!many || !swipeStart.current) return;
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
          <div className="lightbox-frame">
            <AnimatePresence mode="wait" initial={false}>
              <motion.img
                key={image.url}
                src={image.url}
                alt={name}
                initial={{ opacity: 0, scale: 0.985 }}
                animate={{ opacity: 1, scale: 1 }}
                exit={{ opacity: 0, scale: 0.985 }}
                transition={{ duration: 0.14, ease: [0.2, 0, 0, 1] }}
                onLoad={(e) => {
                  const { naturalWidth: w, naturalHeight: h } = e.currentTarget;
                  setNatural((n) => ({ ...n, [image.url]: `${w}×${h}` }));
                }}
              />
            </AnimatePresence>
          </div>
          {many && (
            <button type="button" className="lightbox-nav lightbox-next" aria-label={t("image.next")} title={t("image.next")} onClick={() => step(1)}>
              <ChevronRightIcon size={18} />
            </button>
          )}
          {many && (
            <div className="lightbox-dots" role="tablist" aria-label={t("image.alt")}>
              {images.map((img, i) => (
                <button
                  key={`${img.url}-${i}`}
                  type="button"
                  role="tab"
                  aria-selected={i === index}
                  aria-label={`${i + 1} / ${images.length}`}
                  className={`lightbox-dot ${i === index ? "is-active" : ""}`}
                  onClick={() => onIndex(i)}
                />
              ))}
            </div>
          )}
        </div>
      </motion.div>
    </motion.div>
  );
}

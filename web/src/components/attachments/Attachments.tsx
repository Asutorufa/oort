import { AnimatePresence, motion } from "motion/react";
import { useEffect, useRef, useState, type CSSProperties, type ReactNode } from "react";
import { createPortal } from "react-dom";
import { attachmentUrl } from "../../api";
import { CopyIcon, DownloadIcon, EyeIcon, LayersIcon, PauseIcon, PlayIcon, XIcon } from "../../brand/Icons";
import { useT } from "../../i18n";
import { useScopeLook } from "../../theme/ThemeProvider";
import { modalBackdrop, modalCard } from "../../lib/motion";
import { fromPress } from "../../lib/press";
import { useToast } from "../common/Toast";
import { Lightbox, useLightboxGallery } from "../chat/Lightbox";
import { CodeViewer } from "./CodeViewer";
import { formatBytes, formatTime, type Delivered } from "./deliverables";
import { resolveRenderer, type PreviewKind } from "./registry";
import { useOpenInCanvas } from "../canvas/context";
import { buildCsvCanvasHtml } from "../canvas/csv";
import type { CanvasKind } from "../canvas/model";
import { useOfficePreview } from "./office/context";

/** The browser shows these in place; everything else is only downloaded. */
const inlineUrl = (id: string) => `${attachmentUrl(id)}?inline=1`;

/** A card with a preview falls back to the plain one when the caller asked for that. */
const previewOf = (file: Delivered): PreviewKind => (file.display === "card" ? "file" : resolveRenderer(file.mime_type, file.filename).preview);

const MAX_CANVAS_DELIVERABLE_BYTES = 2 * 1024 * 1024;

type DeliverableCanvasTarget = CanvasKind | "csv" | "tsv";

function canvasTargetForFile(file: Delivered): DeliverableCanvasTarget | null {
  if (file.size_bytes > MAX_CANVAS_DELIVERABLE_BYTES) return null;
  const mime = file.mime_type.toLowerCase();
  const name = file.filename.toLowerCase();
  if (mime === "text/html" || name.endsWith(".html") || name.endsWith(".htm")) return "html";
  if (mime === "image/svg+xml" || name.endsWith(".svg")) return "svg";
  if (mime === "text/markdown" || name.endsWith(".md") || name.endsWith(".markdown")) return "markdown";
  if (name.endsWith(".mmd") || name.endsWith(".mermaid")) return "mermaid";
  if (mime === "text/csv" || name.endsWith(".csv")) return "csv";
  if (mime === "text/tab-separated-values" || name.endsWith(".tsv")) return "tsv";
  return null;
}

interface CardProps {
  file: Delivered;
  onPreview?: () => void;
  /** The preview is open beside the chat (its button then closes it). */
  previewing?: boolean;
  /** Fills the card's width above its details. */
  media?: ReactNode;
  /** Takes the place of the format badge. */
  leading?: ReactNode;
  /** A full row under the details. */
  below?: ReactNode;
}

function FileCard({ file, onPreview, previewing, media, leading, below }: CardProps) {
  const t = useT();
  const toast = useToast();
  const openInCanvas = useOpenInCanvas();
  const [openingCanvas, setOpeningCanvas] = useState(false);
  const canvasTarget = openInCanvas ? canvasTargetForFile(file) : null;
  const handleOpenInCanvas = async () => {
    if (!openInCanvas || !canvasTarget || openingCanvas) return;
    setOpeningCanvas(true);
    try {
      const res = await fetch(attachmentUrl(file.attachment_id));
      if (!res.ok) throw new Error(`HTTP ${res.status}`);
      const text = await res.text();
      if (canvasTarget === "csv" || canvasTarget === "tsv") {
        const html = buildCsvCanvasHtml(text, file.filename, canvasTarget === "tsv" ? "\t" : ",");
        openInCanvas({ kind: "html", content: html, title: file.filename });
      } else {
        openInCanvas({ kind: canvasTarget, content: text, title: file.filename });
      }
    } catch (e) {
      toast(e instanceof Error ? e.message : String(e), "error");
    } finally {
      setOpeningCanvas(false);
    }
  };
  const copyPath = async (path: string) => {
    try {
      // Absent outside secure contexts, which lands in `catch` too.
      await navigator.clipboard.writeText(path);
      toast(t("attachment.pathCopied"));
    } catch {
      toast(t("msg.copyFailed"), "error");
    }
  };
  return (
    <div className={`file-card ${previewing ? "previewing" : ""}`}>
      {media}
      <div className="file-card-row">
        {leading ?? <span className="file-card-badge">{resolveRenderer(file.mime_type, file.filename).badge}</span>}
        <div className="file-card-text">
          <span className="file-card-name" title={file.filename}>
            {file.filename}
          </span>
          <span className="file-card-meta">
            {formatBytes(file.size_bytes)}
            {file.caption && ` · ${file.caption}`}
          </span>
        </div>
        <div className="file-card-actions">
          {canvasTarget && (
            <button
              type="button"
              className="msg-action-btn"
              disabled={openingCanvas}
              title={t("canvas.openHint")}
              onClick={() => void handleOpenInCanvas()}
            >
              <LayersIcon size={13} />
              <span>{t("canvas.open")}</span>
            </button>
          )}
          {onPreview && (
            <button
              type="button"
              className={`msg-action-btn ${previewing ? "on" : ""}`}
              aria-pressed={previewing === undefined ? undefined : previewing}
              title={previewing ? t("office.close") : undefined}
              onClick={onPreview}
            >
              <EyeIcon size={13} />
              <span>{previewing ? t("office.previewing") : t("attachment.preview")}</span>
            </button>
          )}
          {file.source_path && (
            <button type="button" className="msg-action-btn" title={file.source_path} onClick={() => void copyPath(file.source_path!)}>
              <CopyIcon size={13} />
              <span>{t("attachment.copyPath")}</span>
            </button>
          )}
          <a className="msg-action-btn" href={attachmentUrl(file.attachment_id)} download={file.filename}>
            <DownloadIcon size={13} />
            <span>{t("attachment.download")}</span>
          </a>
        </div>
        {below}
      </div>
    </div>
  );
}

/** The file's card with its own player: the browser's cannot be styled to match. */
function AudioCard({ file }: { file: Delivered }) {
  const t = useT();
  const audio = useRef<HTMLAudioElement>(null);
  const [playing, setPlaying] = useState(false);
  const [time, setTime] = useState(0);
  const [duration, setDuration] = useState(0);
  const [failed, setFailed] = useState(false);
  const length = Number.isFinite(duration) ? duration : 0;
  // `timeupdate` comes a few times a second, too coarse for a short clip's slider.
  useEffect(() => {
    if (!playing) return;
    let frame = requestAnimationFrame(function follow() {
      setTime(audio.current?.currentTime ?? 0);
      frame = requestAnimationFrame(follow);
    });
    return () => cancelAnimationFrame(frame);
  }, [playing]);
  const toggle = () => {
    const el = audio.current;
    if (!el) return;
    if (el.paused) void el.play().catch(() => setPlaying(false));
    else el.pause();
  };
  const label = t(playing ? "attachment.pause" : "attachment.play");
  const player = (
    <div className="audio-bar">
      <input
        type="range"
        className="audio-seek"
        aria-label={t("attachment.seek")}
        aria-valuetext={`${formatTime(time)} / ${formatTime(length)}`}
        min={0}
        max={length || 1}
        step="any"
        value={Math.min(time, length)}
        disabled={failed || !length}
        style={{ "--fill": `${length ? (Math.min(time, length) / length) * 100 : 0}%` } as CSSProperties}
        onChange={(e) => {
          const to = Number(e.target.value);
          if (audio.current) audio.current.currentTime = to;
          setTime(to);
        }}
      />
      <span className="audio-time">
        {formatTime(time)} / {formatTime(length)}
      </span>
      <audio
        ref={audio}
        preload="metadata"
        src={inlineUrl(file.attachment_id)}
        onPlay={() => setPlaying(true)}
        onPause={() => setPlaying(false)}
        onTimeUpdate={(e) => setTime(e.currentTarget.currentTime)}
        onDurationChange={(e) => setDuration(e.currentTarget.duration)}
        onError={() => setFailed(true)}
      />
    </div>
  );
  return (
    <FileCard
      file={file}
      leading={
        <button type="button" className="audio-play" onClick={toggle} disabled={failed} aria-label={label} title={label}>
          {playing ? <PauseIcon size={16} /> : <PlayIcon size={16} />}
        </button>
      }
      below={player}
    />
  );
}

function PdfViewer({ file, onClose }: { file: Delivered; onClose: () => void }) {
  const look = useScopeLook();
  const t = useT();
  const close = useRef<HTMLButtonElement>(null);
  useEffect(() => {
    const before = document.activeElement as HTMLElement | null;
    close.current?.focus();
    return () => before?.focus();
  }, []);
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== "Escape") return;
      e.preventDefault();
      e.stopPropagation();
      onClose();
    };
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, [onClose]);
  return createPortal(
    <motion.div className="modal-backdrop pdf-backdrop" variants={modalBackdrop} initial="hidden" animate="shown" exit="exit" onClick={(e) => e.target === e.currentTarget && onClose()}>
      <motion.div className="modal pdf-modal" {...look} ref={fromPress} variants={modalCard} role="dialog" aria-modal="true" aria-label={file.filename}>
        <div className="modal-head">
          <h3>{file.filename}</h3>
          <button ref={close} type="button" className="msg-action-btn" onClick={onClose} aria-label={t("image.close")} title={t("image.close")}>
            <XIcon size={15} />
          </button>
        </div>
        <iframe src={inlineUrl(file.attachment_id)} title={file.filename} />
      </motion.div>
    </motion.div>,
    document.body,
  );
}

function ImageGrid({ images }: { images: Delivered[] }) {
  const t = useT();
  const openInGallery = useLightboxGallery();
  const [open, setOpen] = useState<number | null>(null);
  return (
    <>
      <div className={`msg-images count-${Math.min(images.length, 3)}`}>
        {images.map((image, i) => {
          const url = attachmentUrl(image.attachment_id);
          return (
            <button
              key={i}
              type="button"
              onClick={() => (openInGallery ? openInGallery(url) : setOpen(i))}
              aria-label={t("image.open", { name: image.filename })}
            >
              <img src={url} alt={image.caption ?? image.filename} width={image.width} height={image.height} loading="lazy" decoding="async" />
            </button>
          );
        })}
      </div>
      {!openInGallery && (
        <Lightbox
          images={images.map((i) => ({ url: attachmentUrl(i.attachment_id), filename: i.filename, width: i.width, height: i.height }))}
          index={open}
          onIndex={setOpen}
        />
      )}
    </>
  );
}

function FileItem({ file }: { file: Delivered }) {
  const [viewing, setViewing] = useState(false);
  const office = useOfficePreview();
  const preview = previewOf(file);
  const inPane = (preview === "office" || preview === "pdf") && office !== null;
  return (
    <div className="delivered-item">
      {preview === "audio" ? (
        <AudioCard file={file} />
      ) : (
        <FileCard
          file={file}
          media={preview === "video" ? <video controls playsInline preload="metadata" src={inlineUrl(file.attachment_id)} /> : undefined}
          onPreview={inPane ? () => office.toggle(file) : preview === "pdf" || preview === "code" ? () => setViewing(true) : undefined}
          previewing={inPane ? office.activeId === file.attachment_id : undefined}
        />
      )}
      {/* Both always there, so that closing can animate. */}
      <AnimatePresence>{preview === "pdf" && !inPane && viewing && <PdfViewer key="pdf" file={file} onClose={() => setViewing(false)} />}</AnimatePresence>
      {preview === "code" && <CodeViewer file={file} open={viewing} onClose={() => setViewing(false)} />}
    </div>
  );
}

/** Delivered files in the chat: images as a grid with their cards, everything else as cards. */
export function Attachments({ files }: { files: Delivered[] }) {
  if (files.length === 0) return null;
  const images = files.filter((f) => previewOf(f) === "image");
  const rest = files.filter((f) => previewOf(f) !== "image");
  return (
    <div className="delivered">
      {images.length > 0 && (
        <div className="delivered-item">
          <ImageGrid images={images} />
          {images.map((f, i) => (
            <FileCard key={i} file={f} />
          ))}
        </div>
      )}
      {rest.map((f, i) => (
        <FileItem key={i} file={f} />
      ))}
    </div>
  );
}

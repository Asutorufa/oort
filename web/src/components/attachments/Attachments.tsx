import { useEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { attachmentUrl } from "../../api";
import { CopyIcon, DownloadIcon, EyeIcon, XIcon } from "../../brand/Icons";
import { useT } from "../../i18n";
import { useToast } from "../common/Toast";
import { Lightbox } from "../chat/Lightbox";
import { formatBytes, type Delivered } from "./deliverables";
import { resolveRenderer, type PreviewKind } from "./registry";

/** The browser shows these in place; everything else is only downloaded. */
const inlineUrl = (id: string) => `${attachmentUrl(id)}?inline=1`;

/** A card with a preview falls back to the plain one when the caller asked for that. */
const previewOf = (file: Delivered): PreviewKind => (file.display === "card" ? "file" : resolveRenderer(file.mime_type, file.filename).preview);

function FileCard({ file, onPreview }: { file: Delivered; onPreview?: () => void }) {
  const t = useT();
  const toast = useToast();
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
    <div className="file-card">
      <span className="file-card-badge">{resolveRenderer(file.mime_type, file.filename).badge}</span>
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
        {onPreview && (
          <button type="button" className="msg-action-btn" onClick={onPreview}>
            <EyeIcon size={13} />
            <span>{t("attachment.preview")}</span>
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
    </div>
  );
}

function PdfViewer({ file, onClose }: { file: Delivered; onClose: () => void }) {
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
    <div className="modal-backdrop pdf-backdrop" onClick={(e) => e.target === e.currentTarget && onClose()}>
      <div className="modal pdf-modal" role="dialog" aria-modal="true" aria-label={file.filename}>
        <div className="modal-head">
          <h3>{file.filename}</h3>
          <button ref={close} type="button" className="msg-action-btn" onClick={onClose} aria-label={t("image.close")} title={t("image.close")}>
            <XIcon size={15} />
          </button>
        </div>
        <iframe src={inlineUrl(file.attachment_id)} title={file.filename} />
      </div>
    </div>,
    document.body,
  );
}

function ImageGrid({ images }: { images: Delivered[] }) {
  const t = useT();
  const [open, setOpen] = useState<number | null>(null);
  return (
    <>
      <div className={`msg-images count-${Math.min(images.length, 3)}`}>
        {images.map((image, i) => (
          <button key={i} type="button" onClick={() => setOpen(i)} aria-label={t("image.open", { name: image.filename })}>
            <img src={attachmentUrl(image.attachment_id)} alt={image.caption ?? image.filename} width={image.width} height={image.height} loading="lazy" />
          </button>
        ))}
      </div>
      <Lightbox
        images={images.map((i) => ({ url: attachmentUrl(i.attachment_id), filename: i.filename, width: i.width, height: i.height }))}
        index={open}
        onIndex={setOpen}
      />
    </>
  );
}

function FileItem({ file }: { file: Delivered }) {
  const [viewing, setViewing] = useState(false);
  const preview = previewOf(file);
  return (
    <div className="delivered-item">
      {preview === "video" && <video controls preload="metadata" src={inlineUrl(file.attachment_id)} />}
      {preview === "audio" && <audio controls preload="metadata" src={inlineUrl(file.attachment_id)} />}
      <FileCard file={file} onPreview={preview === "pdf" ? () => setViewing(true) : undefined} />
      {viewing && <PdfViewer file={file} onClose={() => setViewing(false)} />}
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

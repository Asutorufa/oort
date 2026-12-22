import { useState } from "react";
import type { ContentPart, DocumentAttachment, ImageAttachment } from "../../api/types";
import { attachmentUrl } from "../../api";
import { useT } from "../../i18n";
import { formatBytes } from "../../lib/toolSummary";
import { Lightbox, useLightboxGallery, type LightboxImage } from "./Lightbox";

/** The stored images among a message's blocks. */
export const imagesOf = (content: ContentPart[]): ImageAttachment[] =>
  content.flatMap((p) => (p.kind === "image" && p.source.type === "attachment" ? [p.source] : []));

/** The image grid of one message: 1 natural, 2 side by side, 3–6 in rows of three. */
export function MessageImages({ images }: { images: ImageAttachment[] }) {
  const t = useT();
  const openInGallery = useLightboxGallery();
  const [open, setOpen] = useState<number | null>(null);
  const shown: LightboxImage[] = images.map((i) => ({ url: attachmentUrl(i.attachment_id), filename: i.filename, width: i.width, height: i.height }));
  return (
    <>
      <div className={`msg-images count-${Math.min(images.length, 3)}`}>
        {shown.map((image, i) => (
          <button
            key={i}
            type="button"
            onClick={() => {
              if (!openInGallery?.(image.url)) setOpen(i);
            }}
            aria-label={t("image.open", { name: image.filename ?? `${i + 1}` })}
          >
            <img src={image.url} alt={image.filename ?? t("image.alt")} width={image.width} height={image.height} loading="lazy" decoding="async" />
          </button>
        ))}
      </div>
      <Lightbox images={shown} index={open} onIndex={setOpen} />
    </>
  );
}

/** The stored non-image documents (PDF, text/code, any other file) among a message's blocks. */
export const documentsOf = (content: ContentPart[]): DocumentAttachment[] =>
  content.flatMap((p) => {
    if (p.kind !== "document") return [];
    if (p.source.type === "attachment") return [{ ...p.source, filename: p.filename ?? p.source.filename }];
    if (p.source.type === "file_id" && p.source.file_id.startsWith("oort-attachment:")) {
      return [{
        type: "attachment",
        attachment_id: p.source.file_id.slice("oort-attachment:".length),
        media_type: p.source.media_type ?? "application/octet-stream",
        filename: p.filename,
        size_bytes: p.source.size_bytes,
      }];
    }
    return [];
  });

function docBadge(doc: DocumentAttachment): string {
  if (doc.media_type === "application/pdf") return "PDF";
  const name = doc.filename ?? "";
  const dot = name.lastIndexOf(".");
  if (dot >= 0 && dot < name.length - 1) return name.slice(dot + 1, dot + 6).toUpperCase();
  return "FILE";
}

export function MessageDocuments({ documents }: { documents: DocumentAttachment[] }) {
  return (
    <div className="msg-docs">
      {documents.map((doc) => (
        <a
          key={doc.attachment_id}
          className="msg-doc-chip"
          href={attachmentUrl(doc.attachment_id)}
          target="_blank"
          rel="noreferrer noopener"
          download={doc.filename ?? undefined}
          title={doc.filename ?? doc.media_type}
        >
          <span className="dock-file-badge">{docBadge(doc)}</span>
          <span className="dock-file-name">{doc.filename ?? doc.attachment_id}</span>
          {doc.size_bytes != null && <span className="dock-file-size">{formatBytes(doc.size_bytes)}</span>}
        </a>
      ))}
    </div>
  );
}

/**
 * How a delivered file is shown, by `(mime type, filename)`. The first matching entry wins; a
 * file no entry claims gets the plain download card. Supporting a new format means adding an
 * entry here (and, for a new kind of preview, its component).
 */

/** `file` is the download card alone; the others add a native browser preview. */
export type PreviewKind = "image" | "audio" | "video" | "pdf" | "file";

export interface Renderer {
  preview: PreviewKind;
  /** Short format label on the card. */
  badge?: string;
  matches: (mime: string, ext: string) => boolean;
}

const mimes =
  (...list: string[]) =>
  (mime: string) =>
    list.includes(mime);

const OOXML = "application/vnd.openxmlformats-officedocument.";

/** Only types the server serves inline may have a preview (SVG and HTML never do). */
export const RENDERERS: Renderer[] = [
  { preview: "image", matches: mimes("image/png", "image/jpeg", "image/gif", "image/webp") },
  { preview: "audio", matches: (mime) => mime.startsWith("audio/") },
  { preview: "video", matches: (mime) => mime.startsWith("video/") },
  { preview: "pdf", badge: "PDF", matches: mimes("application/pdf") },
  { preview: "file", badge: "DOCX", matches: mimes(`${OOXML}wordprocessingml.document`) },
  { preview: "file", badge: "XLSX", matches: mimes(`${OOXML}spreadsheetml.sheet`) },
  { preview: "file", badge: "PPTX", matches: mimes(`${OOXML}presentationml.presentation`) },
  { preview: "file", badge: "ZIP", matches: mimes("application/zip") },
];

const extensionOf = (filename: string) => {
  const dot = filename.lastIndexOf(".");
  return dot >= 0 && dot < filename.length - 1 ? filename.slice(dot + 1).toLowerCase() : "";
};

export function resolveRenderer(mime: string, filename: string): { preview: PreviewKind; badge: string } {
  const ext = extensionOf(filename);
  const found = RENDERERS.find((r) => r.matches(mime, ext));
  return { preview: found?.preview ?? "file", badge: found?.badge ?? (ext ? ext.slice(0, 5).toUpperCase() : "FILE") };
}

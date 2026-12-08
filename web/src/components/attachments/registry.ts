/**
 * How a delivered file is shown, by `(mime type, filename)`. The first matching entry wins; a
 * file no entry claims gets the plain download card. Supporting a new format means adding an
 * entry here (and, for a new kind of preview, its component).
 */

/**
 * `file` is the download card alone. `code` is fetched and shown as text; `office` opens in the
 * side pane, which loads its parsers only then (L3); the others are native browser previews.
 */
export type PreviewKind = "image" | "audio" | "video" | "pdf" | "code" | "office" | "file";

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

/** What the server calls text and code (`text_mime_for_filename`). CSV is data, not code. */
const CODE = mimes(
  "text/plain",
  "text/markdown",
  "text/tab-separated-values",
  "application/json",
  "text/yaml",
  "application/xml",
  "text/html",
  "text/css",
  "text/javascript",
  "text/typescript",
  "text/x-python",
  "text/x-rust",
  "text/x-go",
  "text/x-java",
  "text/x-kotlin",
  "text/x-c",
  "text/x-c++",
  "text/x-csharp",
  "text/x-ruby",
  "text/x-php",
  "text/x-swift",
  "text/x-shellscript",
  "application/sql",
  "image/svg+xml",
);

/**
 * Native previews are only for types the server serves inline. SVG and HTML are not among them:
 * they are `code`, shown as their source and never rendered.
 */
export const RENDERERS: Renderer[] = [
  { preview: "code", matches: CODE },
  { preview: "image", matches: mimes("image/png", "image/jpeg", "image/gif", "image/webp") },
  { preview: "audio", matches: (mime) => mime.startsWith("audio/") },
  { preview: "video", matches: (mime) => mime.startsWith("video/") },
  { preview: "pdf", badge: "PDF", matches: mimes("application/pdf") },
  { preview: "office", badge: "DOCX", matches: mimes(`${OOXML}wordprocessingml.document`) },
  { preview: "office", badge: "XLSX", matches: mimes(`${OOXML}spreadsheetml.sheet`) },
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

export type OfficeFormat = "xlsx" | "docx" | "pdf";

/** Which side-pane document previewer reads a file, if one does. */
export function officeFormatOf(mime: string, filename: string): OfficeFormat | null {
  const { preview, badge } = resolveRenderer(mime, filename);
  if (preview === "pdf") return "pdf";
  if (preview !== "office") return null;
  return badge === "XLSX" ? "xlsx" : badge === "DOCX" ? "docx" : null;
}

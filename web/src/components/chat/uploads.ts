/** What can be attached: any file, within the server's size limits (#270). */

const MODEL_IMAGES = ["image/png", "image/jpeg", "image/webp", "image/gif"];

const MB = 1024 * 1024;
/** Images and PDFs go to the model whole. */
const MAX_MODEL_FILE_BYTES = 10 * MB;
const MAX_FILE_BYTES = 100 * MB;

export function sizeLimit(file: { name: string; type: string }): number {
  const whole = MODEL_IMAGES.includes(file.type) || file.type === "application/pdf" || file.name.toLowerCase().endsWith(".pdf");
  return whole ? MAX_MODEL_FILE_BYTES : MAX_FILE_BYTES;
}

/** Whether the model gets only a note about a file of this (server-detected) type. */
export function isOpaqueFile(mime: string): boolean {
  return !(
    [...MODEL_IMAGES, "application/pdf", "application/json", "application/xml", "application/sql"].includes(mime) ||
    mime.startsWith("text/")
  );
}

const decode = (s: string) => {
  try {
    return decodeURIComponent(s);
  } catch {
    return s;
  }
};

/**
 * Whether clipboard text only names the files next to it, as file managers put it there: every
 * line is a `file://` URI, or a path to or the name of one of them.
 */
export function onlyNamesFiles(text: string, names: string[]): boolean {
  const lines = text.split(/\r?\n/).map((l) => l.trim()).filter(Boolean);
  return lines.every(
    (line) => line.startsWith("file://") || names.some((n) => [line, decode(line)].some((l) => l === n || l.endsWith(`/${n}`) || l.endsWith(`\\${n}`))),
  );
}

/**
 * The files of a paste or drop, and whether its text is to be inserted too (as with rich content copied
 * together with a picture). Folders are left out.
 */
export function pastedFiles(data: DataTransfer): { files: File[]; keepText: boolean } {
  const files = [...data.items].flatMap((i) => {
    if (i.kind !== "file" || i.webkitGetAsEntry?.()?.isDirectory) return [];
    const file = i.getAsFile();
    return file ? [file] : [];
  });
  const text = data.getData("text/plain");
  return { files, keepText: text.trim() !== "" && !onlyNamesFiles(text, files.map((f) => f.name)) };
}

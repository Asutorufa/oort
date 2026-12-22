/** Reading delivered files out of tool results. */

export interface Delivered {
  attachment_id: string;
  filename: string;
  mime_type: string;
  size_bytes: number;
  width?: number;
  height?: number;
  /** Workspace-relative path it was copied from. */
  source_path?: string;
  caption?: string;
  display?: "auto" | "inline" | "card";
}

const ID = /^att_(private_)?[0-9a-f]+$/;

/** One delivered file from its JSON, or `null` if that is not what it is. */
export function parseDelivered(json: string): Delivered | null {
  try {
    const v = JSON.parse(json) as Partial<Delivered> | null;
    if (!v || typeof v.attachment_id !== "string" || !ID.test(v.attachment_id)) return null;
    if (typeof v.mime_type !== "string" || typeof v.filename !== "string" || typeof v.size_bytes !== "number") return null;
    return v as Delivered;
  } catch {
    return null;
  }
}

/** The reference lines the server appends to a result that had binary content. */
const REFERENCE = /^<oort_attachment>(.*)<\/oort_attachment>$/gm;

export const referencesIn = (content: string): Delivered[] =>
  [...content.matchAll(REFERENCE)].flatMap((m) => parseDelivered(m[1]) ?? []);

/** Removes appended `<oort_attachment>` lines so raw tool output stays readable. */
export const stripReferences = (content: string): string =>
  content
    .replace(REFERENCE, "")
    .replace(/\n{3,}/g, "\n\n")
    .trim();

/** Only results of MCP tools carry references; the same text elsewhere is just text. */
export const isMcpTool = (name: string) => name === "call_mcp_tool" || name.includes("__");

/** `m:ss` (`h:mm:ss` from an hour); unknown lengths (streams, not loaded yet) are `0:00`. */
export function formatTime(seconds: number): string {
  const s = Number.isFinite(seconds) && seconds > 0 ? Math.floor(seconds) : 0;
  const two = (n: number) => String(n).padStart(2, "0");
  const minutes = Math.floor(s / 60);
  return minutes < 60 ? `${minutes}:${two(s % 60)}` : `${Math.floor(minutes / 60)}:${two(minutes % 60)}:${two(s % 60)}`;
}

export function formatBytes(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  const units = ["KB", "MB", "GB"];
  let value = bytes / 1024;
  let unit = 0;
  while (value >= 1024 && unit < units.length - 1) {
    value /= 1024;
    unit++;
  }
  return `${value < 10 ? value.toFixed(1) : Math.round(value)} ${units[unit]}`;
}

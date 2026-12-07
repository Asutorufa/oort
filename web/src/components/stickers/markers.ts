/** `[sticker:<pack>/<id>]` markers (#45): a whole line each, never inside a code block. */

export const PREFIX = "[sticker:";

export interface StickerRef {
  pack: string;
  id: string;
}

export type Segment = { kind: "text"; text: string } | { kind: "sticker"; pack: string; id: string };

const ID = /^[A-Za-z0-9][A-Za-z0-9_-]{0,63}$/;

/** The marker a line consists of, if any. */
export function parseLine(line: string): StickerRef | null {
  const t = line.trim();
  if (!t.startsWith(PREFIX) || !t.endsWith("]")) return null;
  const inner = t.slice(PREFIX.length, -1);
  const slash = inner.indexOf("/");
  if (slash < 0) return null;
  const pack = inner.slice(0, slash);
  const id = inner.slice(slash + 1);
  return ID.test(pack) && ID.test(id) ? { pack, id } : null;
}

const isFence = (line: string) => {
  const t = line.trimStart();
  return t.startsWith("```") || t.startsWith("~~~");
};

/**
 * Splits text into prose and sticker lines. While `streaming`, a last line that may still grow
 * into a marker (`[st…`, `[sticker:pack/i`) is hidden instead of flashing as text.
 */
export function segments(text: string, streaming = false): Segment[] {
  if (!text.includes("[")) return text ? [{ kind: "text", text }] : [];
  const lines = text.split("\n");
  if (streaming) {
    const last = lines[lines.length - 1].trim();
    if (last && last.length <= 140 && (PREFIX.startsWith(last) || (last.startsWith(PREFIX) && !last.endsWith("]")))) {
      lines.pop();
    }
  }
  const out: Segment[] = [];
  let buf: string[] = [];
  let fenced = false;
  const flush = () => {
    // Blank lines around a sticker belong to neither side.
    while (buf.length && !buf[0].trim()) buf.shift();
    while (buf.length && !buf[buf.length - 1].trim()) buf.pop();
    if (buf.length) out.push({ kind: "text", text: buf.join("\n") });
    buf = [];
  };
  for (const line of lines) {
    if (isFence(line)) fenced = !fenced;
    const m = fenced ? null : parseLine(line);
    if (m) {
      flush();
      out.push({ kind: "sticker", ...m });
    } else {
      buf.push(line);
    }
  }
  flush();
  return out;
}

export const hasMarker = (text: string) => text.includes(PREFIX);

/** Text with every marker line replaced (`label(ref)` may return `null` to keep it). */
export function replaceMarkers(text: string, label: (ref: StickerRef) => string | null): string {
  if (!hasMarker(text)) return text;
  let fenced = false;
  return text
    .split("\n")
    .map((line) => {
      if (isFence(line)) fenced = !fenced;
      const m = fenced ? null : parseLine(line);
      return m ? (label(m) ?? line) : line;
    })
    .join("\n");
}

/** Inline markers (as in a one-line excerpt) replaced by `label`. */
export function replaceInline(text: string, label: (ref: StickerRef) => string | null): string {
  if (!hasMarker(text)) return text;
  return text.replace(/\[sticker:([A-Za-z0-9][A-Za-z0-9_-]{0,63})\/([A-Za-z0-9][A-Za-z0-9_-]{0,63})\]/g, (m, pack: string, id: string) =>
    label({ pack, id }) ?? m,
  );
}

export const marker = (r: StickerRef) => `${PREFIX}${r.pack}/${r.id}]`;

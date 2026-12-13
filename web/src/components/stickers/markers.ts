/** `[sticker:<pack>/<id>]` markers (#45): whole-line or inline, never inside code. */

export const PREFIX = "[sticker:";
const MAX_INNER = 64 + 1 + 64; // <pack>/<id>, each at most 64 chars

export interface StickerRef {
  pack: string;
  id: string;
}

export type Segment = { kind: "text"; text: string } | { kind: "sticker"; pack: string; id: string };

/** Stickers one message takes along at most. */
export const MAX_PENDING_STICKERS = 3;

/** What the composer sends: the typed text, then each sticker on a line of its own. */
export const withStickers = (text: string, stickers: { pack_id: string; id: string }[]) =>
  [text, ...stickers.map((s) => marker({ pack: s.pack_id, id: s.id }))].filter(Boolean).join("\n");

const ID = /^[A-Za-z0-9][A-Za-z0-9_-]{0,63}$/;

interface MarkerMatch extends StickerRef {
  start: number;
  end: number;
}

function parseMarkerAt(line: string, start: number): MarkerMatch | null {
  if (!line.startsWith(PREFIX, start)) return null;
  const bodyStart = start + PREFIX.length;
  const close = line.indexOf("]", bodyStart);
  if (close < 0 || close - bodyStart > MAX_INNER) return null;
  const inner = line.slice(bodyStart, close);
  const slash = inner.indexOf("/");
  if (slash < 0) return null;
  const pack = inner.slice(0, slash);
  const id = inner.slice(slash + 1);
  return ID.test(pack) && ID.test(id) ? { start, end: close + 1, pack, id } : null;
}

/** The marker a line consists of, if any. */
export function parseLine(line: string): StickerRef | null {
  const t = line.trim();
  if (!t.startsWith(PREFIX) || !t.endsWith("]")) return null;
  const m = parseMarkerAt(t, 0);
  return m && m.end === t.length ? { pack: m.pack, id: m.id } : null;
}

const isFence = (line: string) => {
  const t = line.trimStart();
  return t.startsWith("```") || t.startsWith("~~~");
};

/** Finds the end index (exclusive) of a CommonMark inline code span starting at `start`, or -1. */
function findCodeSpanEnd(line: string, start: number, tickLen: number): number {
  let i = start + tickLen;
  while (i < line.length) {
    if (line.charCodeAt(i) === 96 /* ` */) {
      let end = i;
      while (end < line.length && line.charCodeAt(end) === 96) end++;
      if (end - i === tickLen) return end;
      i = end;
    } else {
      i++;
    }
  }
  return -1;
}

/**
 * Single-pass O(n) scan of a non-fenced line for `[sticker:<pack>/<id>]` markers outside inline
 * code spans. Unmatched backtick run lengths are memoized so pathological inputs stay linear.
 */
function scanLine(line: string): MarkerMatch[] {
  if (!line.includes(PREFIX)) return [];
  const matches: MarkerMatch[] = [];
  let unmatchedTicks: Set<number> | null = null;
  let i = 0;
  while (i < line.length) {
    const ch = line.charCodeAt(i);
    if (ch === 96 /* ` */) {
      let runEnd = i + 1;
      while (runEnd < line.length && line.charCodeAt(runEnd) === 96) runEnd++;
      const tickLen = runEnd - i;
      if (!unmatchedTicks?.has(tickLen)) {
        const closeEnd = findCodeSpanEnd(line, i, tickLen);
        if (closeEnd >= 0) {
          i = closeEnd;
          continue;
        }
        (unmatchedTicks ??= new Set()).add(tickLen);
      }
      i = runEnd;
      continue;
    }
    if (ch === 91 /* [ */) {
      const m = parseMarkerAt(line, i);
      if (m) {
        matches.push(m);
        i = m.end;
        continue;
      }
    }
    i++;
  }
  return matches;
}

/**
 * While streaming, strips a trailing incomplete marker (`[st…`, `[sticker:pack/i`) at the end of
 * a non-fenced line outside inline code so it does not flash as raw text.
 */
function trimStreamingTail(line: string): string {
  if (!line.includes("[")) return line;
  let unmatchedTicks: Set<number> | null = null;
  let lastOpen = -1;
  let i = 0;
  while (i < line.length) {
    const ch = line.charCodeAt(i);
    if (ch === 96 /* ` */) {
      let runEnd = i + 1;
      while (runEnd < line.length && line.charCodeAt(runEnd) === 96) runEnd++;
      const tickLen = runEnd - i;
      if (!unmatchedTicks?.has(tickLen)) {
        const closeEnd = findCodeSpanEnd(line, i, tickLen);
        if (closeEnd >= 0) {
          i = closeEnd;
          continue;
        }
        (unmatchedTicks ??= new Set()).add(tickLen);
      }
      i = runEnd;
      continue;
    }
    if (ch === 91 /* [ */) {
      const m = parseMarkerAt(line, i);
      if (m) {
        i = m.end;
        continue;
      }
      lastOpen = i;
    }
    i++;
  }
  if (lastOpen < 0) return line;
  const tail = line.slice(lastOpen).trimEnd();
  if (tail && tail.length <= 140 && (PREFIX.startsWith(tail) || (tail.startsWith(PREFIX) && !tail.includes("]")))) {
    return line.slice(0, lastOpen).trimEnd();
  }
  return line;
}

/**
 * Splits text into prose and sticker segments. Markers may appear on their own line or inline
 * (outside fenced code blocks and inline code spans). While `streaming`, a trailing fragment that
 * may still grow into a marker (`[st…`, `[sticker:pack/i`) is hidden instead of flashing as text.
 */
export function segments(text: string, streaming = false): Segment[] {
  if (streaming ? !text.includes("[") : !text.includes(PREFIX)) {
    return text ? [{ kind: "text", text }] : [];
  }
  const lines = text.split("\n");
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
  for (let li = 0; li < lines.length; li++) {
    let line = lines[li];
    if (isFence(line)) {
      fenced = !fenced;
      buf.push(line);
      continue;
    }
    if (fenced) {
      buf.push(line);
      continue;
    }
    if (streaming && li === lines.length - 1) {
      line = trimStreamingTail(line);
    }
    const matches = scanLine(line);
    if (!matches.length) {
      buf.push(line);
      continue;
    }
    let pos = 0;
    for (const m of matches) {
      const before = line.slice(pos, m.start);
      const trimmedBefore = pos === 0 ? before.trimEnd() : before.trim();
      if (trimmedBefore) buf.push(trimmedBefore);
      flush();
      out.push({ kind: "sticker", pack: m.pack, id: m.id });
      pos = m.end;
    }
    const after = line.slice(pos).trimStart();
    if (after) buf.push(after);
  }
  flush();
  return out;
}

export const hasMarker = (text: string) => text.includes(PREFIX);

/** Text with every marker outside code replaced (`label(ref)` may return `null` to keep it). */
export function replaceMarkers(text: string, label: (ref: StickerRef) => string | null): string {
  if (!hasMarker(text)) return text;
  let fenced = false;
  return text
    .split("\n")
    .map((line) => {
      if (isFence(line)) {
        fenced = !fenced;
        return line;
      }
      if (fenced) return line;
      const matches = scanLine(line);
      if (!matches.length) return line;
      let out = "";
      let pos = 0;
      for (const m of matches) {
        out += line.slice(pos, m.start);
        out += label({ pack: m.pack, id: m.id }) ?? line.slice(m.start, m.end);
        pos = m.end;
      }
      out += line.slice(pos);
      return out;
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

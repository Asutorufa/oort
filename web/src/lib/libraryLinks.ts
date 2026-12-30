/**
 * Cross-article reference links for the Notes & Artifacts Library (`library:<id>`,
 * `library:<id>#Heading`, `library:<id>#L10-L25`). Pure helpers with zero DOM/React deps.
 */

export interface ParsedLibraryHref {
  id: string;
  /** URI-decoded heading/anchor target when fragment is not a line range. */
  heading?: string;
  /** 1-based start line when fragment is `#L10` or `#L10-L25`. */
  lineStart?: number;
  /** 1-based inclusive end line when fragment is `#L10-L25`. */
  lineEnd?: number;
  /** Raw fragment after `#`. */
  fragment?: string;
}

export interface ExtractedSection {
  text: string;
  heading?: string;
  lineStart?: number;
  lineEnd?: number;
  truncated: boolean;
}

const LIBRARY_HREF_RE = /^library:([^#\s]+)(?:#(.+))?$/;
const LINE_RANGE_RE = /^L(\d+)(?:-L?(\d+))?$/i;

function safeDecode(s: string): string {
  try {
    return decodeURIComponent(s);
  } catch {
    return s;
  }
}

/** Parses `library:<id>`, `library:<id>#Heading`, or `library:<id>#L10-L25`. */
export function parseLibraryHref(href: string | undefined | null): ParsedLibraryHref | null {
  if (!href) return null;
  const trimmed = href.trim();
  const match = LIBRARY_HREF_RE.exec(trimmed);
  if (!match) return null;
  const id = safeDecode(match[1]).trim();
  if (!id) return null;

  const rawFrag = match[2]?.trim();
  if (!rawFrag) return { id };

  const decodedFrag = safeDecode(rawFrag).trim();
  const lineMatch = LINE_RANGE_RE.exec(decodedFrag);
  if (lineMatch) {
    const a = Number(lineMatch[1]);
    const b = lineMatch[2] ? Number(lineMatch[2]) : a;
    if (Number.isFinite(a) && a >= 1) {
      const lineStart = Math.min(a, Math.max(1, b));
      const lineEnd = Math.max(a, b);
      return { id, lineStart, lineEnd, fragment: rawFrag };
    }
  }
  return { id, heading: decodedFrag, fragment: rawFrag };
}

/** Unicode-safe heading slugifier so `#Rate Limiting`, `#rate-limiting`, and `#限流策略` match reliably. */
export function slugifyHeading(text: string): string {
  return text
    .trim()
    .toLowerCase()
    .replace(/[*_`~]/g, "")
    .replace(/[^\p{L}\p{N}\s-]/gu, "")
    .replace(/\s+/g, "-")
    .replace(/-+/g, "-")
    .replace(/^-|-$/g, "");
}

/** Builds a Markdown-safe `library:<id>#...` href (encoding spaces and parens in fragments). */
export function buildLibraryHref(
  id: string,
  opts?: { heading?: string; lineStart?: number; lineEnd?: number },
): string {
  const base = `library:${encodeURIComponent(id)}`;
  if (opts?.lineStart && opts.lineStart >= 1) {
    const end = opts.lineEnd && opts.lineEnd > opts.lineStart ? `-L${opts.lineEnd}` : "";
    return `${base}#L${opts.lineStart}${end}`;
  }
  const heading = opts?.heading?.trim();
  if (heading) {
    // Percent-encode spaces, parentheses, and hashes so Markdown link syntax stays intact.
    const encoded = encodeURIComponent(heading).replace(/\(/g, "%28").replace(/\)/g, "%29");
    return `${base}#${encoded}`;
  }
  return base;
}

/** Formats a standard Markdown link `[label](library:<id>#...)`. */
export function buildLibraryMarkdownLink(
  label: string,
  id: string,
  opts?: { heading?: string; lineStart?: number; lineEnd?: number },
): string {
  const cleanLabel = label.replace(/\s+/g, " ").trim().replace(/\[/g, "\\[").replace(/\]/g, "\\]") || id;
  return `[${cleanLabel}](${buildLibraryHref(id, opts)})`;
}

const DEFAULT_PREVIEW_CHARS = 1200;
const DEFAULT_PREVIEW_LINES = 28;

function clampPreview(text: string, maxChars: number, maxLines: number): { text: string; truncated: boolean } {
  const lines = text.split("\n");
  let truncated = false;
  let sliced = text;
  if (lines.length > maxLines) {
    sliced = lines.slice(0, maxLines).join("\n");
    truncated = true;
  }
  if (sliced.length > maxChars) {
    sliced = sliced.slice(0, maxChars).trimEnd();
    truncated = true;
  }
  return { text: sliced.trim(), truncated };
}

/**
 * Extracts the referenced section (heading block, line range, or leading preview) from a Library
 * document's content for hover preview cards.
 */
export function extractLibrarySection(
  content: string,
  ref: ParsedLibraryHref,
  maxChars = DEFAULT_PREVIEW_CHARS,
): ExtractedSection {
  const normalized = content.replace(/\r\n/g, "\n");
  const lines = normalized.split("\n");

  if (ref.lineStart != null) {
    const startIdx = Math.max(0, ref.lineStart - 1);
    const endIdx = Math.min(lines.length, ref.lineEnd ?? ref.lineStart);
    const slice = lines.slice(startIdx, endIdx).join("\n");
    const clamped = clampPreview(slice, maxChars, DEFAULT_PREVIEW_LINES);
    return {
      text: clamped.text,
      lineStart: ref.lineStart,
      lineEnd: Math.min(lines.length, ref.lineEnd ?? ref.lineStart),
      truncated: clamped.truncated,
    };
  }

  if (ref.heading) {
    const targetRaw = ref.heading.trim().toLowerCase();
    const targetSlug = slugifyHeading(ref.heading);
    let inFence = false;
    let foundIdx = -1;
    let foundLevel = 0;
    let foundHeadingText = "";

    for (let i = 0; i < lines.length; i++) {
      const trimmed = lines[i].trim();
      if (trimmed.startsWith("```")) {
        inFence = !inFence;
        continue;
      }
      if (inFence) continue;
      const m = /^(#{1,6})\s+(.+?)\s*#*$/.exec(trimmed);
      if (!m) continue;
      const level = m[1].length;
      const headingText = m[2].trim();
      if (
        headingText.toLowerCase() === targetRaw ||
        (targetSlug && slugifyHeading(headingText) === targetSlug)
      ) {
        foundIdx = i;
        foundLevel = level;
        foundHeadingText = headingText;
        break;
      }
    }

    if (foundIdx >= 0) {
      let endIdx = lines.length;
      inFence = false;
      for (let i = foundIdx + 1; i < lines.length; i++) {
        const trimmed = lines[i].trim();
        if (trimmed.startsWith("```")) {
          inFence = !inFence;
          continue;
        }
        if (inFence) continue;
        const m = /^(#{1,6})\s+/.exec(trimmed);
        if (m && m[1].length <= foundLevel) {
          endIdx = i;
          break;
        }
      }
      const sectionText = lines.slice(foundIdx, endIdx).join("\n");
      const clamped = clampPreview(sectionText, maxChars, DEFAULT_PREVIEW_LINES);
      return {
        text: clamped.text,
        heading: foundHeadingText,
        lineStart: foundIdx + 1,
        lineEnd: endIdx,
        truncated: clamped.truncated,
      };
    }
  }

  const clamped = clampPreview(normalized, maxChars, DEFAULT_PREVIEW_LINES);
  return { text: clamped.text, truncated: clamped.truncated };
}

/**
 * Resolves a user's selected text in a Markdown preview back to either an exact heading anchor
 * (if the selection is a heading) or a 1-based line range in the Markdown source.
 */
export function locateSelectionAnchor(
  content: string,
  selectedText: string,
): { heading?: string; lineStart?: number; lineEnd?: number } {
  const needle = selectedText.trim();
  if (!needle) return {};
  const normalized = content.replace(/\r\n/g, "\n");
  const lines = normalized.split("\n");

  // 1. Check if selection matches a heading text directly.
  const needleSlug = slugifyHeading(needle);
  let inFence = false;
  for (const line of lines) {
    const trimmed = line.trim();
    if (trimmed.startsWith("```")) {
      inFence = !inFence;
      continue;
    }
    if (inFence) continue;
    const m = /^(#{1,6})\s+(.+?)\s*#*$/.exec(trimmed);
    if (!m) continue;
    const headingText = m[2].trim();
    if (headingText.toLowerCase() === needle.toLowerCase() || (needleSlug && slugifyHeading(headingText) === needleSlug)) {
      return { heading: headingText };
    }
  }

  // 2. Exact substring match -> 1-based line range.
  const exactIdx = normalized.indexOf(needle);
  if (exactIdx >= 0) {
    const lineStart = normalized.slice(0, exactIdx).split("\n").length;
    const lineEnd = lineStart + needle.split("\n").length - 1;
    return { lineStart, lineEnd };
  }

  // 3. Fallback: match first non-empty line stripped of markdown punctuation.
  const firstNeedle = needle
    .split("\n")
    .map((s) => s.trim())
    .find(Boolean);
  if (firstNeedle) {
    const cleanFirst = firstNeedle.replace(/[*_`~#]/g, "").trim().toLowerCase();
    if (cleanFirst.length >= 4) {
      for (let i = 0; i < lines.length; i++) {
        const cleanLine = lines[i].replace(/[*_`~#]/g, "").toLowerCase();
        if (cleanLine.includes(cleanFirst)) {
          const span = Math.max(1, needle.split("\n").filter((s) => s.trim()).length);
          return { lineStart: i + 1, lineEnd: Math.min(lines.length, i + span) };
        }
      }
    }
  }

  return {};
}

/** Detects an active `[[query` trigger right before `cursorOffset` on the current line. */
export function detectWikiLinkTrigger(
  content: string,
  cursorOffset: number,
): { startOffset: number; query: string } | null {
  const before = content.slice(0, cursorOffset);
  const lineStart = before.lastIndexOf("\n") + 1;
  const linePrefix = before.slice(lineStart);
  const m = /\[\[([^[\]\n]*)$/.exec(linePrefix);
  if (!m) return null;
  return {
    startOffset: lineStart + m.index,
    query: m[1],
  };
}

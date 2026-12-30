import type { LibraryKind } from "../api";

/**
 * Produces a calm, human-readable single-line preview for a Library list item.
 * Strips raw Mermaid directives, HTML/SVG boilerplate, and Markdown punctuation so
 * the list reads like an editorial library rather than a raw source dump.
 */
export function formatLibraryExcerpt(kind: LibraryKind, raw: string): string {
  const src = raw.trim();
  if (!src) return "";

  if (kind === "mermaid") {
    // Drop %%{init: ...}%% directives and %% comments.
    const withoutDirectives = src
      .replace(/%%\{[\s\S]*?\}%%/g, " ")
      .replace(/%%[^\n]*/g, " ")
      .trim();
    if (!withoutDirectives) return "";

    // Extract human-readable node/subgraph labels such as `subgraph Client ["客户端层"]` or `A["Web 浏览器"]`.
    const labels: string[] = [];
    const seen = new Set<string>();
    const quoted = /["「]([^"」\n]{1,40})["」]/g;
    for (const match of withoutDirectives.matchAll(quoted)) {
      const text = match[1].replace(/<br\s*\/?>/gi, " ").replace(/\s+/g, " ").trim();
      if (text && !seen.has(text)) {
        seen.add(text);
        labels.push(text);
        if (labels.length >= 4) break;
      }
    }
    if (labels.length > 0) {
      return labels.join(" · ");
    }

    // Fall back to empty string rather than showing raw `flowchart TB` / `sequenceDiagram` syntax.
    return "";
  }

  if (kind === "html" || kind === "svg") {
    const cleaned = src
      .replace(/<!doctype[^>]*>/gi, " ")
      .replace(/<style[\s\S]*?<\/style>/gi, " ")
      .replace(/<script[\s\S]*?<\/script>/gi, " ")
      .replace(/<[^>]+>/g, " ")
      .replace(/\s+/g, " ")
      .trim();
    // Avoid showing truncated opening tags when the raw excerpt was cut off mid-tag.
    if (!cleaned || cleaned.startsWith("<")) return "";
    return cleaned;
  }

  // Markdown: strip YAML frontmatter fences, headings, code fences, and inline syntax noise.
  const cleaned = src
    .replace(/^---\s*[\s\S]*?---/m, " ")
    .replace(/```[a-zA-Z0-9_-]*/g, " ")
    .replace(/^#{1,6}\s+/gm, "")
    .replace(/[*_`~]/g, "")
    .replace(/\[([^\]]+)\]\([^)]*\)/g, "$1")
    .replace(/\s+/g, " ")
    .trim();
  return cleaned;
}

/** What of a snapshot only a browser can draw, and names for what is made from it. */
import type { ShareBlock, ShareTurn } from "../../api/share";

/**
 * The Mermaid sources in a Markdown text, normalized to match CommonMark / `pulldown_cmark`
 * (`\r\n` → `\n`, blockquote and fence indentation stripped, trimmed).
 */
export function mermaidSources(text: string): string[] {
  const lines = text.replace(/\r\n?/g, "\n").split("\n");
  const out: string[] = [];
  let open: { char: "`" | "~"; len: number; bqDepth: number; indent: number; isMermaid: boolean; buf: string[] } | null = null;

  const stripBlockquotes = (line: string, maxDepth?: number): { depth: number; rest: string } => {
    let rest = line;
    let depth = 0;
    while (maxDepth === undefined || depth < maxDepth) {
      const m = /^[ ]{0,3}>[ ]?/.exec(rest);
      if (!m) break;
      rest = rest.slice(m[0].length);
      depth += 1;
    }
    return { depth, rest };
  };

  const stripLeadingSpaces = (line: string, max: number): string => {
    let i = 0;
    while (i < line.length && i < max && line[i] === " ") i += 1;
    return line.slice(i);
  };

  const flush = () => {
    if (open?.isMermaid) {
      const body = open.buf.join("\n").trim();
      if (body) out.push(body);
    }
    open = null;
  };

  for (const line of lines) {
    if (open) {
      const { depth, rest } = stripBlockquotes(line, open.bqDepth);
      if (depth < open.bqDepth) {
        flush();
      } else {
        const afterIndent = stripLeadingSpaces(rest, open.indent);
        const closeRe = open.char === "`" ? /^[ ]{0,3}(`{3,})[ \t]*$/ : /^[ ]{0,3}(~{3,})[ \t]*$/;
        const closeMatch = closeRe.exec(afterIndent);
        if (closeMatch && closeMatch[1].length >= open.len) {
          flush();
          continue;
        }
        open.buf.push(afterIndent);
        continue;
      }
    }

    const { depth: bqDepth, rest } = stripBlockquotes(line);
    const fenceLine = /^([ \t]*(?:(?:[-*+]|\d+[.)])[ \t]+)?)(`{3,}|~{3,})(.*)$/.exec(rest);
    if (!fenceLine) continue;
    const prefix = fenceLine[1];
    const fence = fenceLine[2];
    const info = fenceLine[3];
    const char = fence[0] as "`" | "~";
    if (char === "`" && info.includes("`")) continue;
    const indent = prefix.replace(/\t/g, "    ").length;
    const lang = info.trim().split(/\s+/)[0]?.toLowerCase() ?? "";
    open = { char, len: fence.length, bqDepth, indent, isMermaid: lang === "mermaid", buf: [] };
  }
  flush();
  return out;
}

/** Every diagram in `turns`, each source once. */
export function diagramsIn(turns: ShareTurn[]): string[] {
  const found = new Set<string>();
  for (const b of turns.flatMap((t) => t.blocks)) {
    if (b.type === "text" || b.type === "thinking") for (const s of mermaidSources(b.text)) found.add(s);
    else if (b.type === "canvas" && b.canvas.kind === "mermaid") found.add(b.canvas.content.trim());
    else if (b.type === "canvas" && b.canvas.kind === "markdown") for (const s of mermaidSources(b.canvas.content)) found.add(s);
  }
  found.delete("");
  return [...found];
}

export type WidgetBlock = Extract<ShareBlock, { type: "widget" }>;

export function widgetsIn(turns: ShareTurn[]): WidgetBlock[] {
  return turns.flatMap((t) => t.blocks).filter((b): b is WidgetBlock => b.type === "widget");
}

/** A line that tells a turn from the others. `null`: it shows only what has no words. */
export function turnLine(turn: ShareTurn, max = 120): string | null {
  const words = (b: ShareBlock): string => {
    switch (b.type) {
      case "text":
        return b.text;
      case "answer":
        return b.lines.join(" ");
      case "canvas":
        return b.canvas.title;
      case "widget":
        return b.title;
      case "image":
      case "file":
        return b.name;
      default:
        return "";
    }
  };
  const line = turn.blocks.map(words).find((w) => w.trim());
  const flat = (line ?? "").replace(/```[^\n]*\n?/g, " ").replace(/[*_#>`|]+/g, " ").replace(/\s+/g, " ").trim();
  if (!flat) return null;
  const chars = [...flat];
  return chars.length > max ? `${chars.slice(0, max).join("")}…` : flat;
}

/** `title` as a file name without its extension; `fallback` when nothing of it can be used. */
export function fileStem(title: string, fallback = "oort"): string {
  const words = title.toLowerCase().match(/[\p{L}\p{N}]+/gu);
  return words?.join("-").slice(0, 80) || fallback;
}

/** `null`: all turns of `all`, else the chosen ones in their order. */
export function chosenTurns(all: number[], chosen: ReadonlySet<number>): number[] | null {
  return all.every((s) => chosen.has(s)) ? null : all.filter((s) => chosen.has(s));
}

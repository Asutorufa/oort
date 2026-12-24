/** What of a snapshot only a browser can draw, and names for what is made from it. */
import type { ShareBlock, ShareTurn } from "../../api/share";

/** The Mermaid sources in a Markdown text. */
export function mermaidSources(text: string): string[] {
  return [...text.matchAll(/^[ \t]*(`{3,}|~{3,})[ \t]*mermaid\b[^\n]*\n([\s\S]*?)^[ \t]*\1[ \t]*$/gim)].map((m) => m[2].trim()).filter(Boolean);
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

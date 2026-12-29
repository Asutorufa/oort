/** Loaded only when a code preview opens: the grammars stay out of the first load. */
import { common, createLowlight } from "lowlight";
import type { HastNode } from "./codeLines";

// Shared lowlight grammars and `.hljs-*` class names for Markdown, Canvas, and code previews.
const lowlight = createLowlight(common);

const MERMAID_KEYWORDS = new Set([
  "graph",
  "flowchart",
  "sequenceDiagram",
  "classDiagram",
  "stateDiagram",
  "stateDiagram-v2",
  "erDiagram",
  "gantt",
  "pie",
  "journey",
  "gitGraph",
  "mindmap",
  "timeline",
  "xychart-beta",
  "subgraph",
  "end",
  "participant",
  "actor",
  "activate",
  "deactivate",
  "note",
  "Note",
  "loop",
  "alt",
  "else",
  "opt",
  "par",
  "and",
  "rect",
  "classDef",
  "class",
  "style",
  "linkStyle",
  "click",
  "direction",
  "TD",
  "TB",
  "BT",
  "RL",
  "LR",
]);

function highlightMermaid(source: string): HastNode[] {
  const nodes: HastNode[] = [];
  const tokenRe = /(%%[^\n]*)|("(?:\\.|[^"\\])*")|(-->|-\.->|==>|---|<-->|o--o|x--x|->>|-->>)|([A-Za-z_][A-Za-z0-9_-]*)/g;
  let last = 0;
  for (const m of source.matchAll(tokenRe)) {
    const idx = m.index ?? 0;
    if (idx > last) nodes.push({ type: "text", value: source.slice(last, idx) });
    if (m[1]) nodes.push({ type: "element", tagName: "span", properties: { className: ["hljs-comment"] }, children: [{ type: "text", value: m[1] }] });
    else if (m[2]) nodes.push({ type: "element", tagName: "span", properties: { className: ["hljs-string"] }, children: [{ type: "text", value: m[2] }] });
    else if (m[3]) nodes.push({ type: "element", tagName: "span", properties: { className: ["hljs-operator"] }, children: [{ type: "text", value: m[3] }] });
    else if (m[4]) {
      if (MERMAID_KEYWORDS.has(m[4])) {
        nodes.push({ type: "element", tagName: "span", properties: { className: ["hljs-keyword"] }, children: [{ type: "text", value: m[4] }] });
      } else {
        nodes.push({ type: "text", value: m[4] });
      }
    }
    last = idx + m[0].length;
  }
  if (last < source.length) nodes.push({ type: "text", value: source.slice(last) });
  return nodes;
}

/** `null` if the language is not among the grammars. */
export const highlight = (source: string, language: string): HastNode[] | null => {
  if (language === "mermaid") return highlightMermaid(source);
  return lowlight.registered(language) ? (lowlight.highlight(language, source).children as HastNode[]) : null;
};

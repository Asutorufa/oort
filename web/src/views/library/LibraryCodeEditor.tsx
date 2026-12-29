import { useDeferredValue, useMemo, useRef, type KeyboardEvent, type ReactNode } from "react";
import type { LibraryKind } from "../../api";
import type { HastNode } from "../../components/attachments/codeLines";
import { renderHast, useHighlighter } from "../../components/workspace/workbench/highlighter";

const MAX_HIGHLIGHT_CHARS = 200_000;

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

function spanNode(cls: string, value: string): HastNode {
  return {
    type: "element",
    tagName: "span",
    properties: { className: [cls] },
    children: [{ type: "text", value }],
  };
}

/** Lightweight Mermaid tokenizer emitting `.hljs-*` HAST nodes matching Oort's syntax theme. */
function highlightMermaid(source: string): HastNode[] {
  const nodes: HastNode[] = [];
  const tokenRe = /(%%[^\n]*)|("(?:\\.|[^"\\])*")|(-->|-\.->|==>|---|<-->|o--o|x--x|->>|-->>)|([A-Za-z_][A-Za-z0-9_-]*)/g;
  let last = 0;
  for (const m of source.matchAll(tokenRe)) {
    const idx = m.index ?? 0;
    if (idx > last) nodes.push({ type: "text", value: source.slice(last, idx) });
    if (m[1]) nodes.push(spanNode("hljs-comment", m[1]));
    else if (m[2]) nodes.push(spanNode("hljs-string", m[2]));
    else if (m[3]) nodes.push(spanNode("hljs-operator", m[3]));
    else if (m[4]) {
      if (MERMAID_KEYWORDS.has(m[4])) nodes.push(spanNode("hljs-keyword", m[4]));
      else nodes.push({ type: "text", value: m[4] });
    }
    last = idx + m[0].length;
  }
  if (last < source.length) nodes.push({ type: "text", value: source.slice(last) });
  return nodes;
}

function lowlightLanguageFor(kind: LibraryKind): string | null {
  switch (kind) {
    case "markdown":
      return "markdown";
    case "html":
    case "svg":
      return "xml";
    case "mermaid":
      return null;
  }
}

interface Props {
  kind: LibraryKind;
  value: string;
  placeholder?: string;
  onChange: (next: string) => void;
}

/**
 * Syntax-highlighted editor using a transparent `<textarea>` over a scroll-synced `.hljs-*`
 * backdrop (matching the workspace workbench editor's zero-dependency architecture).
 */
export function LibraryCodeEditor({ kind, value, placeholder, onChange }: Props) {
  const preRef = useRef<HTMLPreElement>(null);
  const taRef = useRef<HTMLTextAreaElement>(null);
  const deferredValue = useDeferredValue(value);
  const lang = lowlightLanguageFor(kind);
  const highlighter = useHighlighter(lang);

  const highlighted = useMemo<ReactNode | null>(() => {
    if (!deferredValue || deferredValue.length > MAX_HIGHLIGHT_CHARS) return null;
    if (kind === "mermaid") {
      return highlightMermaid(deferredValue).map(renderHast);
    }
    if (!lang || !highlighter) return null;
    const nodes = highlighter(deferredValue, lang);
    return nodes ? nodes.map(renderHast) : null;
  }, [deferredValue, kind, lang, highlighter]);

  const syncScroll = () => {
    const ta = taRef.current;
    const pre = preRef.current;
    if (!ta || !pre) return;
    pre.scrollTop = ta.scrollTop;
    pre.scrollLeft = ta.scrollLeft;
  };

  const handleKeyDown = (e: KeyboardEvent<HTMLTextAreaElement>) => {
    if (e.key === "Tab" && !e.shiftKey && !e.ctrlKey && !e.metaKey && !e.altKey) {
      e.preventDefault();
      const ta = e.currentTarget;
      const start = ta.selectionStart;
      const end = ta.selectionEnd;
      const next = `${value.slice(0, start)}  ${value.slice(end)}`;
      onChange(next);
      requestAnimationFrame(() => {
        ta.selectionStart = ta.selectionEnd = start + 2;
      });
    }
  };

  return (
    <div className="lib-code-editor">
      <pre ref={preRef} className="lib-code-backdrop" aria-hidden="true">
        {highlighted ?? deferredValue}
        {deferredValue.endsWith("\n") ? "\n" : ""}
      </pre>
      <textarea
        ref={taRef}
        className={`lib-code-textarea ${highlighted ? "has-hl" : ""}`}
        value={value}
        placeholder={placeholder}
        spellCheck={kind === "markdown"}
        onScroll={syncScroll}
        onKeyDown={handleKeyDown}
        onChange={(e) => onChange(e.target.value)}
      />
    </div>
  );
}

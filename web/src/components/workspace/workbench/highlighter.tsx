import { useEffect, useState, type ReactNode } from "react";
import type { HastNode } from "../../attachments/codeLines";

/** highlight.js via lowlight, loaded on first use so the grammars stay out of the first load. */
export type HighlightFn = (source: string, language: string) => HastNode[] | null;

let highlightCache: HighlightFn | null = null;
let highlightPromise: Promise<HighlightFn> | null = null;

function loadHighlight(): Promise<HighlightFn> {
  if (highlightCache) return Promise.resolve(highlightCache);
  if (!highlightPromise) {
    highlightPromise = import("../../attachments/highlight").then((m) => {
      highlightCache = m.highlight;
      return m.highlight;
    });
  }
  return highlightPromise;
}

/** The highlighter once loaded, or `null` (still loading, or no language to highlight). */
export function useHighlighter(language: string | null): HighlightFn | null {
  const [highlighter, setHighlighter] = useState<HighlightFn | null>(() => highlightCache);
  useEffect(() => {
    if (!language || highlighter) return;
    let active = true;
    void loadHighlight().then(
      (fn) => {
        if (active) setHighlighter(() => fn);
      },
      () => {},
    );
    return () => {
      active = false;
    };
  }, [language, highlighter]);
  return language ? highlighter : null;
}

/** Renders lowlight's HAST as `<span class="hljs-…">` (colors come from the app's `.hljs-*`). */
export const renderHast = (node: HastNode, key: number): ReactNode =>
  node.type === "text" ? (
    node.value
  ) : (
    <span key={key} className={node.properties?.className?.join(" ")}>
      {node.children.map(renderHast)}
    </span>
  );

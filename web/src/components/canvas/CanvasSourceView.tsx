import { useMemo, type RefObject } from "react";
import { useT } from "../../i18n";
import {
  highlightHunkLines,
  MAX_HIGHLIGHT_BYTES,
  MAX_HIGHLIGHT_LINE,
  skipHighlight,
  type HastNode,
} from "../attachments/codeLines";
import { renderHast, useHighlighter } from "../workspace/workbench/highlighter";
import type { CanvasKind, DiffLine } from "./model";

export function canvasHighlightLanguage(kind: CanvasKind): string | null {
  switch (kind) {
    case "html":
      return "html";
    case "svg":
      return "xml";
    case "markdown":
      return "markdown";
    case "mermaid":
      return null;
  }
}

export function CanvasSourceView({
  content,
  kind,
  streaming,
  preRef,
}: {
  content: string;
  kind: CanvasKind;
  streaming: boolean;
  preRef: RefObject<HTMLPreElement | null>;
}) {
  const language = canvasHighlightLanguage(kind);
  const highlighter = useHighlighter(streaming ? null : language);

  const highlighted = useMemo<HastNode[] | null>(() => {
    if (streaming || !highlighter || !language || !content) return null;
    if (skipHighlight(content, content.length)) return null;
    return highlighter(content, language);
  }, [streaming, highlighter, language, content]);

  return (
    <pre ref={preRef} className="canvas-source">
      <code className={highlighted && language ? `hljs language-${language}` : undefined}>
        {highlighted ? highlighted.map(renderHast) : content}
      </code>
    </pre>
  );
}

function highlightCanvasDiff(
  diffLines: DiffLine[],
  language: string | null,
  highlighter: ((source: string, language: string) => HastNode[] | null) | null,
): (HastNode[] | null)[] | null {
  if (!language || !highlighter || diffLines.length === 0) return null;
  let bytes = 0;
  for (const l of diffLines) {
    if (l.text.length > MAX_HIGHLIGHT_LINE) return null;
    bytes += l.text.length + 1;
  }
  if (bytes > MAX_HIGHLIGHT_BYTES) return null;
  return highlightHunkLines(
    diffLines.map((l) => ({ kind: l.kind === "same" ? "context" : l.kind, text: l.text })),
    language,
    highlighter,
  );
}

export function CanvasDiffView({
  diffLines,
  kind,
  prevVersion,
  currVersion,
}: {
  diffLines: DiffLine[];
  kind: CanvasKind;
  prevVersion: number;
  currVersion: number;
}) {
  const t = useT();
  const language = canvasHighlightLanguage(kind);
  const highlighter = useHighlighter(language);

  const tokens = useMemo(
    () => highlightCanvasDiff(diffLines, language, highlighter),
    [diffLines, language, highlighter],
  );

  return (
    <div className="canvas-diff">
      <div className="canvas-diff-head">
        {t("canvas.diffHeader", { prev: prevVersion, curr: currVersion })}
      </div>
      {diffLines.every((l) => l.kind === "same") ? (
        <div className="canvas-diff-empty">
          {t("canvas.diffEmpty", { prev: prevVersion, curr: currVersion })}
        </div>
      ) : (
        <pre className="canvas-diff-code">
          {diffLines.map((line, i) => {
            const tok = tokens?.[i];
            return (
              <span key={i} className={`canvas-diff-line ${line.kind}`}>
                <span className="canvas-diff-ln canvas-diff-ln-old">{line.oldLine ?? ""}</span>
                <span className="canvas-diff-ln">{line.newLine ?? ""}</span>
                <span className="canvas-diff-sig">
                  {line.kind === "add" ? "+" : line.kind === "del" ? "-" : " "}
                </span>
                <span className="canvas-diff-txt">{tok ? tok.map(renderHast) : line.text || " "}</span>
              </span>
            );
          })}
        </pre>
      )}
    </div>
  );
}

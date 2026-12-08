import { useMemo, type ReactNode } from "react";
import type { DiffHunk, DiffLine } from "../../../api/workspaceWorkbench";
import { highlightHunkLines, languageFor, MAX_HIGHLIGHT_BYTES, MAX_HIGHLIGHT_LINE, type HastNode } from "../../attachments/codeLines";
import { buildSplitRows } from "./diffUtils";
import { renderHast, useHighlighter } from "./highlighter";

/** Syntax tokens per hunk line (same object identity as `hunk.lines`), or empty when uncolored. */
function useHunkTokens(hunk: DiffHunk, path: string | undefined): Map<DiffLine, HastNode[] | null> {
  const language = path ? languageFor(path) : null;
  const highlighter = useHighlighter(language);
  return useMemo(() => {
    const map = new Map<DiffLine, HastNode[] | null>();
    if (!language || !highlighter) return map;
    let bytes = 0;
    for (const l of hunk.lines) {
      if (l.text.length > MAX_HIGHLIGHT_LINE) return map;
      bytes += l.text.length + 1;
    }
    if (bytes > MAX_HIGHLIGHT_BYTES) return map;
    const tokens = highlightHunkLines(hunk.lines, language, highlighter);
    hunk.lines.forEach((l, i) => map.set(l, tokens[i]));
    return map;
  }, [hunk, language, highlighter]);
}

function lineText(line: DiffLine, tokens: Map<DiffLine, HastNode[] | null>): ReactNode {
  const tok = tokens.get(line);
  return tok ? tok.map(renderHast) : line.text || " ";
}

/**
 * Read-only unified / side-by-side rendering of one hunk's lines (shared by working-tree and
 * commit diffs). With `path`, code is syntax-highlighted per side by the file's language.
 */
export function DiffHunkLines({ hunk, viewMode, path }: { hunk: DiffHunk; viewMode: "unified" | "split"; path?: string }) {
  const tokens = useHunkTokens(hunk, path);
  if (viewMode === "unified") {
    return (
      <div className="wb-diff-lines mono">
        {hunk.lines.map((line, i) => (
          <div key={i} className={`wb-dline ${line.kind}`}>
            <span className="wb-dln">{line.old_line ?? ""}</span>
            <span className="wb-dln">{line.new_line ?? ""}</span>
            <span className="wb-dsig">{line.kind === "add" ? "+" : line.kind === "del" ? "-" : " "}</span>
            <span className={`wb-dtxt ${tokens.get(line) ? "hl" : ""}`}>{lineText(line, tokens)}</span>
          </div>
        ))}
      </div>
    );
  }
  return (
    <div className="wb-split-lines mono">
      {buildSplitRows(hunk.lines).map((row, i) => (
        <div key={i} className="wb-split-row">
          <div className={`wb-split-cell ${row.left?.kind ?? "empty"}`}>
            <span className="wb-dln">{row.left?.old_line ?? ""}</span>
            <span className={`wb-dtxt ${row.left && tokens.get(row.left) ? "hl" : ""}`}>
              {row.left ? lineText(row.left, tokens) : ""}
            </span>
          </div>
          <div className={`wb-split-cell ${row.right?.kind ?? "empty"}`}>
            <span className="wb-dln">{row.right?.new_line ?? ""}</span>
            <span className={`wb-dtxt ${row.right && tokens.get(row.right) ? "hl" : ""}`}>
              {row.right ? lineText(row.right, tokens) : ""}
            </span>
          </div>
        </div>
      ))}
    </div>
  );
}

/** Unified / Split segmented toggle used by diff toolbars. */
export function DiffModeToggle({
  value,
  onChange,
  unifiedLabel,
  splitLabel,
}: {
  value: "unified" | "split";
  onChange: (v: "unified" | "split") => void;
  unifiedLabel: string;
  splitLabel: string;
}) {
  return (
    <div className="wb-seg">
      <button type="button" className={value === "unified" ? "active" : ""} onClick={() => onChange("unified")}>
        {unifiedLabel}
      </button>
      <button type="button" className={value === "split" ? "active" : ""} onClick={() => onChange("split")}>
        {splitLabel}
      </button>
    </div>
  );
}

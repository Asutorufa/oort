import type { DiffHunk } from "../../../api/workspaceWorkbench";
import { buildSplitRows } from "./diffUtils";

/** Read-only unified / side-by-side rendering of one hunk's lines (shared by working-tree and commit diffs). */
export function DiffHunkLines({ hunk, viewMode }: { hunk: DiffHunk; viewMode: "unified" | "split" }) {
  if (viewMode === "unified") {
    return (
      <div className="wb-diff-lines mono">
        {hunk.lines.map((line, i) => (
          <div key={i} className={`wb-dline ${line.kind}`}>
            <span className="wb-dln">{line.old_line ?? ""}</span>
            <span className="wb-dln">{line.new_line ?? ""}</span>
            <span className="wb-dsig">{line.kind === "add" ? "+" : line.kind === "del" ? "-" : " "}</span>
            <span className="wb-dtxt">{line.text || " "}</span>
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
            <span className="wb-dtxt">{row.left?.text ?? ""}</span>
          </div>
          <div className={`wb-split-cell ${row.right?.kind ?? "empty"}`}>
            <span className="wb-dln">{row.right?.new_line ?? ""}</span>
            <span className="wb-dtxt">{row.right?.text ?? ""}</span>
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

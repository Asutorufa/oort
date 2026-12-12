import type { DiffLine } from "../../lib/missionFocus";

/** Diff lines colored by kind. */
export function DiffLines({ lines, className = "" }: { lines: DiffLine[]; className?: string }) {
  return (
    <pre className={`mc-diff mono ${className}`}>
      {lines.map((l, i) => (
        <span key={i} className={l.kind}>
          {l.text}
          {"\n"}
        </span>
      ))}
    </pre>
  );
}

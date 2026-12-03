import { forwardRef, useMemo, type CSSProperties } from "react";
import { parseAnsi, type AnsiSegment } from "../../lib/ansi";

function segStyle(s: AnsiSegment): CSSProperties | undefined {
  if (!s.fg && !s.bg && !s.bold && !s.dim && !s.italic && !s.underline) return undefined;
  return {
    color: s.fg,
    background: s.bg,
    fontWeight: s.bold ? 600 : undefined,
    opacity: s.dim ? 0.7 : undefined,
    fontStyle: s.italic ? "italic" : undefined,
    textDecoration: s.underline ? "underline" : undefined,
  };
}

/** Command output with ANSI colors, in a dark terminal-style viewport. */
export const AnsiOutput = forwardRef<HTMLPreElement, { text: string; className?: string; onScroll?: () => void }>(
  function AnsiOutput({ text, className, onScroll }, ref) {
    const segs = useMemo(() => parseAnsi(text), [text]);
    return (
      <pre ref={ref} className={`ansi-out ${className ?? ""}`} onScroll={onScroll}>
        {segs.map((s, i) => {
          const style = segStyle(s);
          return style ? (
            <span key={i} style={style}>
              {s.text}
            </span>
          ) : (
            s.text
          );
        })}
      </pre>
    );
  },
);

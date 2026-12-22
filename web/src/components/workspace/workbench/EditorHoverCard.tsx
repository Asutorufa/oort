import { memo, useLayoutEffect, useMemo, useRef, useState, type CSSProperties } from "react";
import ReactMarkdown, { type Components } from "react-markdown";
import remarkGfm from "remark-gfm";
import type { LspDiagnostic } from "../../../api/workspaceLsp";
import { useT } from "../../../i18n";
import { renderHast, useHighlighter } from "./highlighter";
import { splitHover } from "./hoverContent";

function HoverCode({ language, source }: { language: string; source: string }) {
  const highlight = useHighlighter(language || null);
  const nodes = useMemo(() => highlight?.(source, language), [highlight, source, language]);
  return <code>{nodes ? nodes.map(renderHast) : source}</code>;
}

const COMPONENTS: Components = {
  // Links of the documentation must not replace the app.
  a: ({ href, children }) => (
    <a href={href} target="_blank" rel="noreferrer">
      {children}
    </a>
  ),
  code: ({ className, children }) => {
    const language = /language-([\w+#.-]+)/.exec(className ?? "")?.[1];
    if (!language || typeof children !== "string") return <code>{children}</code>;
    return <HoverCode language={language.toLowerCase()} source={children.replace(/\n$/, "")} />;
  },
};

/** Signature and documentation of a symbol, and what the language server complains about there. */
export const EditorHoverCard = memo(function EditorHoverCard({
  style,
  contents,
  diagnostics,
  onSendDiagnostics,
  onMouseEnter,
  onMouseLeave,
}: {
  style: CSSProperties;
  contents: string | null;
  diagnostics: LspDiagnostic[];
  onSendDiagnostics: (diagnostics: LspDiagnostic[]) => void;
  /** Mouse events like the editor's: pointer events would arrive before its `mouseleave`. */
  onMouseEnter?: () => void;
  onMouseLeave?: () => void;
}) {
  const t = useT();
  const { signature, doc } = useMemo(() => splitHover(contents ?? ""), [contents]);
  const scrollRef = useRef<HTMLDivElement>(null);
  /** Text continues below: the last line fades out instead of being cut. */
  const [more, setMore] = useState(false);
  const measure = () => {
    const el = scrollRef.current;
    if (el) setMore(el.scrollHeight - el.scrollTop - el.clientHeight > 2);
  };
  useLayoutEffect(measure);

  return (
    <div
      className="wb-hover-card"
      role="tooltip"
      style={style}
      onMouseEnter={onMouseEnter}
      onMouseLeave={onMouseLeave}
    >
      <div ref={scrollRef} className={`wb-hover-scroll ${more ? "has-more" : ""}`} onScroll={measure}>
        {diagnostics.length > 0 && (
          <div className="wb-hover-diags">
            {diagnostics.map((d) => (
              <div key={`${d.line}:${d.col}:${d.code ?? ""}:${d.message}`} className={`wb-hover-diag sev-${d.severity}`}>
                <span className="wb-hover-msg">{d.message}</span>
                {(d.source || d.code) && (
                  <span className="wb-hover-src mono">{[d.source, d.code].filter(Boolean).join(" ")}</span>
                )}
              </div>
            ))}
            <button type="button" className="wb-btn-outline" onClick={() => onSendDiagnostics(diagnostics)}>
              {t("wb.sendErrorToAgent")}
            </button>
          </div>
        )}
        {signature.length > 0 && (
          <div className="wb-hover-sig">
            {signature.map((code, i) => (
              <pre key={i}>
                <HoverCode {...code} />
              </pre>
            ))}
          </div>
        )}
        {doc && (
          <div className="wb-hover-doc markdown">
            <ReactMarkdown remarkPlugins={[remarkGfm]} components={COMPONENTS}>
              {doc}
            </ReactMarkdown>
          </div>
        )}
      </div>
    </div>
  );
});

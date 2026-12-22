import { memo, type CSSProperties } from "react";
import ReactMarkdown, { type Components } from "react-markdown";
import remarkGfm from "remark-gfm";
import type { LspDiagnostic } from "../../../api/workspaceLsp";
import { useT } from "../../../i18n";

const COMPONENTS: Components = {
  // Links of the documentation must not replace the app.
  a: ({ href, children }) => (
    <a href={href} target="_blank" rel="noreferrer">
      {children}
    </a>
  ),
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
  return (
    <div
      className="wb-hover-card"
      role="tooltip"
      style={style}
      onMouseEnter={onMouseEnter}
      onMouseLeave={onMouseLeave}
    >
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
      {contents && (
        <div className="wb-hover-doc md">
          <ReactMarkdown remarkPlugins={[remarkGfm]} components={COMPONENTS}>
            {contents}
          </ReactMarkdown>
        </div>
      )}
    </div>
  );
});

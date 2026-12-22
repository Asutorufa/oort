import type { LspDiagnostic, LspSyncResponse } from "../../../api/workspaceLsp";
import { Spinner } from "../../../brand/Icons";
import { useT } from "../../../i18n";

/** Footer: which language server answers and what it found. */
export function LspStatus({
  lsp,
  line,
  onJump,
}: {
  lsp: LspSyncResponse | null;
  /** Cursor line: the counter jumps to the next problem after it. */
  line: number;
  onJump: (line: number, col: number) => void;
}) {
  const t = useT();
  if (!lsp) return null;
  const count = (severity: LspDiagnostic["severity"]) =>
    lsp.diagnostics.filter((d) => d.severity === severity).length;
  const errors = count("error");
  const warnings = count("warning");
  const next = () => {
    const problems = lsp.diagnostics.filter((d) => d.severity === "error" || d.severity === "warning");
    const target = problems.find((d) => d.line > line) ?? problems[0];
    if (target) onJump(target.line, target.col);
  };
  const label = {
    none: t("wb.lspHeuristic"),
    failed: t("wb.lspFailed", { server: lsp.server ?? "LSP" }),
    busy: `${lsp.server}: ${lsp.message ?? "…"}`,
    ready: lsp.server ?? "",
  }[lsp.status];
  return (
    <span className="wb-lsp-status">
      {errors + warnings > 0 && (
        <button type="button" className="wb-lsp-problems" title={t("wb.nextProblem")} onClick={next}>
          {errors > 0 && <span className="sev-error">{t("wb.errorsCount", { count: errors })}</span>}
          {warnings > 0 && <span className="sev-warning">{t("wb.warningsCount", { count: warnings })}</span>}
        </button>
      )}
      <span className={`wb-lsp-name is-${lsp.status}`} title={lsp.status === "failed" ? lsp.message : undefined}>
        {lsp.status === "busy" && <Spinner size={10} />}
        <span>{label}</span>
      </span>
    </span>
  );
}

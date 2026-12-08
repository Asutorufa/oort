/**
 * The side pane for Office deliverables (L3): `.xlsx` as sheet tabs over a sortable table,
 * `.docx` as a sandboxed page. Loaded on demand, with its parsers, the first time a document is
 * previewed, so none of it is in the initial bundle.
 */
import { useEffect, useMemo, useState } from "react";
import { attachmentUrl } from "../../../api";
import { ArrowLeftIcon, DownloadIcon, ExternalLinkIcon, Spinner, XIcon } from "../../../brand/Icons";
import { useT } from "../../../i18n";
import { useTheme } from "../../../theme/ThemeProvider";
import { formatBytes, type Delivered } from "../deliverables";
import { officeFormatOf, type OfficeFormat } from "../registry";
import { buildDocxSrcdoc, convertDocx } from "./docx";
import { PdfView } from "./PdfView";
import { columnName, looksLikeHeader, readXlsx, sortRows, XlsxError, type Sheet, type SortDir, type Workbook } from "./xlsx";

/** Larger files are only downloaded: parsing them would stall the page. */
export const MAX_OFFICE_PREVIEW_BYTES = 25 * 1024 * 1024;
const MAX_ROWS = 1000;
const MAX_COLS = 52;

type Loaded =
  | { kind: "xlsx"; book: Workbook }
  | { kind: "docx"; html: string; warnings: string[] }
  | { kind: "pdf"; data: ArrayBuffer };

type State = { status: "loading" } | { status: "error"; message: string } | { status: "ready"; doc: Loaded };

function useOfficeDocument(file: Delivered, format: OfficeFormat | null): State {
  const t = useT();
  const [state, setState] = useState<State>({ status: "loading" });
  useEffect(() => {
    if (!format) {
      setState({ status: "error", message: t("office.unsupported") });
      return;
    }
    if (file.size_bytes > MAX_OFFICE_PREVIEW_BYTES) {
      setState({ status: "error", message: t("attachment.tooLarge") });
      return;
    }
    setState({ status: "loading" });
    const abort = new AbortController();
    (async () => {
      const res = await fetch(attachmentUrl(file.attachment_id), { signal: abort.signal });
      if (!res.ok) throw new Error(`HTTP ${res.status}`);
      const buffer = await res.arrayBuffer();
      if (format === "pdf") {
        return { kind: "pdf", data: buffer } as const;
      }
      if (format === "xlsx") {
        return { kind: "xlsx", book: readXlsx(new Uint8Array(buffer), { maxRows: MAX_ROWS, maxCols: MAX_COLS }) } as const;
      }
      const { html, warnings } = await convertDocx(buffer);
      return { kind: "docx", html, warnings } as const;
    })().then(
      (doc) => !abort.signal.aborted && setState({ status: "ready", doc }),
      (e: unknown) => {
        if (abort.signal.aborted) return;
        const message = e instanceof XlsxError && /too large/.test(e.message) ? t("attachment.tooLarge") : t("office.failed");
        setState({ status: "error", message });
      },
    );
    return () => abort.abort();
  }, [file.attachment_id, file.size_bytes, format, t]);
  return state;
}

export default function OfficePreviewPane({ file, onClose }: { file: Delivered; onClose: () => void }) {
  const t = useT();
  const format = officeFormatOf(file.mime_type, file.filename);
  const state = useOfficeDocument(file, format);
  const [pdfPages, setPdfPages] = useState<number | null>(null);
  useEffect(() => {
    setPdfPages(null);
  }, [file.attachment_id]);
  const book = state.status === "ready" && state.doc.kind === "xlsx" ? state.doc.book : null;
  const isPdf = format === "pdf";
  return (
    <div className="canvas-pane office-pane">
      <header className="canvas-head">
        <button type="button" className="btn ghost canvas-mobile-back" onClick={onClose} aria-label={t("common.close")}>
          <ArrowLeftIcon size={15} />
        </button>
        <div className="canvas-head-title">
          <h3 className="office-title" title={file.filename}>
            {file.filename}
          </h3>
          <span className="office-badge">{t("office.badge")}</span>
          <span className="office-meta">
            {formatBytes(file.size_bytes)}
            {book && ` · ${t("office.sheets", { count: book.sheets.length })}`}
            {isPdf && pdfPages !== null && ` · ${t("office.pages", { count: pdfPages })}`}
          </span>
        </div>
        <div className="canvas-head-right">
          {isPdf && (
            <a
              className="cv-btn"
              href={`${attachmentUrl(file.attachment_id)}?inline=1`}
              target="_blank"
              rel="noreferrer noopener"
              title={t("office.openInTab")}
            >
              <ExternalLinkIcon size={13} />
              <span>{t("office.openInTab")}</span>
            </a>
          )}
          <a className="cv-btn" href={attachmentUrl(file.attachment_id)} download={file.filename}>
            <DownloadIcon size={13} />
            <span>{t("attachment.download")}</span>
          </a>
          <button type="button" className="msg-action-btn office-close" onClick={onClose} aria-label={t("office.close")} title={t("office.close")}>
            <XIcon size={15} />
          </button>
        </div>
      </header>
      <div className="office-body">
        {state.status === "loading" && (
          <div className="office-status">
            <Spinner size={14} />
            <span>{t("office.loading")}</span>
          </div>
        )}
        {state.status === "error" && (
          <div className="office-status error">
            <span>{state.message}</span>
            <a className="cv-btn" href={attachmentUrl(file.attachment_id)} download={file.filename}>
              <DownloadIcon size={13} />
              <span>{t("attachment.download")}</span>
            </a>
          </div>
        )}
        {state.status === "ready" && state.doc.kind === "xlsx" && <XlsxView book={state.doc.book} />}
        {state.status === "ready" && state.doc.kind === "docx" && <DocxView title={file.filename} html={state.doc.html} warnings={state.doc.warnings} />}
        {state.status === "ready" && state.doc.kind === "pdf" && <PdfView data={state.doc.data} onPageCount={setPdfPages} />}
      </div>
      <footer className="office-foot">{t("office.snapshot")}</footer>
    </div>
  );
}

// ---------- spreadsheet ----------

function XlsxView({ book }: { book: Workbook }) {
  const t = useT();
  const firstVisible = Math.max(
    0,
    book.sheets.findIndex((s) => !s.hidden),
  );
  const [index, setIndex] = useState(firstVisible);
  const sheet = book.sheets[index];
  if (!sheet) return <div className="office-status">{t("office.noSheets")}</div>;
  return (
    <div className="xlsx-view">
      {book.sheets.length > 1 && (
        <div className="xlsx-tabs" role="tablist" aria-label={t("office.sheetTabs")}>
          {book.sheets.map((s, i) => (
            <button
              key={i}
              type="button"
              role="tab"
              aria-selected={i === index}
              className={`xlsx-tab ${s.hidden ? "hidden-sheet" : ""}`}
              title={s.hidden ? t("office.hiddenSheet", { name: s.name }) : s.name}
              onClick={() => setIndex(i)}
            >
              {s.name}
            </button>
          ))}
        </div>
      )}
      {/* Keyed so that sorting starts over on another sheet. */}
      <SheetTable key={index} sheet={sheet} />
    </div>
  );
}

function SheetTable({ sheet }: { sheet: Sheet }) {
  const t = useT();
  const [sort, setSort] = useState<{ col: number; dir: SortDir } | null>(null);
  const header = useMemo(() => looksLikeHeader(sheet.rows), [sheet.rows]);
  const body = useMemo(() => (header ? sheet.rows.slice(1) : sheet.rows), [header, sheet.rows]);
  const cols = sheet.rows.reduce((n, r) => Math.max(n, r.length), 0);
  const order = useMemo(() => (sort ? sortRows(body, sort.col, sort.dir) : body.map((_, i) => i)), [body, sort]);
  if (sheet.rows.length === 0) return <div className="office-status">{t("office.emptySheet")}</div>;
  const next = (col: number) =>
    setSort((s) => (s?.col !== col ? { col, dir: "asc" } : s.dir === "asc" ? { col, dir: "desc" } : null));
  const rowNumber = (i: number) => sheet.firstRow + i + (header ? 1 : 0);
  return (
    <>
      <div className="xlsx-scroll">
        <table className="xlsx-table">
          <thead>
            <tr>
              <th className="xlsx-rownum" scope="col" aria-label={t("office.row")} />
              {Array.from({ length: cols }, (_, c) => {
                const label = (header && sheet.rows[0][c]?.text) || columnName(c);
                const dir = sort?.col === c ? sort.dir : null;
                return (
                  <th key={c} scope="col" aria-sort={dir === "asc" ? "ascending" : dir === "desc" ? "descending" : "none"}>
                    <button type="button" className="xlsx-sort" onClick={() => next(c)} title={t("office.sortBy", { name: label })}>
                      <span>{label}</span>
                      <span className="xlsx-sort-mark" aria-hidden="true">
                        {dir === "asc" ? "▲" : dir === "desc" ? "▼" : ""}
                      </span>
                    </button>
                  </th>
                );
              })}
            </tr>
          </thead>
          <tbody>
            {order.map((i) => (
              <tr key={i}>
                <th className="xlsx-rownum" scope="row">
                  {rowNumber(i)}
                </th>
                {Array.from({ length: cols }, (_, c) => {
                  const cell = body[i][c];
                  return (
                    <td key={c} className={cell?.num !== undefined ? "num" : undefined}>
                      {cell?.text}
                    </td>
                  );
                })}
              </tr>
            ))}
          </tbody>
        </table>
      </div>
      {sheet.truncated && <p className="office-note">{t("office.truncated", { rows: MAX_ROWS, cols: MAX_COLS })}</p>}
    </>
  );
}

// ---------- document ----------

function DocxView({ title, html, warnings }: { title: string; html: string; warnings: string[] }) {
  const t = useT();
  const { mode } = useTheme();
  const srcDoc = useMemo(() => buildDocxSrcdoc(html, mode), [html, mode]);
  return (
    <div className="docx-view">
      {/* No scripts and no same origin: links may only open in a new tab. */}
      <iframe title={title} sandbox="allow-popups allow-popups-to-escape-sandbox" srcDoc={srcDoc} referrerPolicy="no-referrer" />
      {warnings.length > 0 && (
        <p className="office-note" title={warnings.slice(0, 20).join("\n")}>
          {t("office.docxWarnings", { count: warnings.length })}
        </p>
      )}
    </div>
  );
}

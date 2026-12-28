import { memo, useEffect, useMemo, useRef, useState, type CSSProperties, type ReactNode } from "react";
import { createPortal } from "react-dom";
import { AnimatePresence, motion } from "motion/react";
import { attachmentUrl } from "../../api";
import { CopyIcon, DownloadIcon, WrapIcon, XIcon } from "../../brand/Icons";
import { useT } from "../../i18n";
import { useScopeLook } from "../../theme/ThemeProvider";
import { modalBackdrop, modalCard } from "../../lib/motion";
import { fromPress } from "../../lib/press";
import { useToast } from "../common/Toast";
import { Markdown } from "../chat/LazyMarkdown";
import { lightboxOpen } from "../chat/Lightbox";
import { displaySource, languageFor, MAX_PREVIEW_BYTES, skipHighlight, splitLines, type HastNode } from "./codeLines";
import { formatBytes, type Delivered } from "./deliverables";

type Content = { state: "loading" | "tooLarge" | "binary" | "failed" } | { state: "ready"; text: string; bytes: number };

/** The file's text, fetched while the viewer is open. A file known to be too large is not asked for. */
function useContent(file: Delivered): Content {
  const tooLarge = file.size_bytes > MAX_PREVIEW_BYTES;
  const [content, setContent] = useState<Content>({ state: tooLarge ? "tooLarge" : "loading" });
  useEffect(() => {
    if (tooLarge) return;
    const abort = new AbortController();
    const load = async (): Promise<Content> => {
      const res = await fetch(attachmentUrl(file.attachment_id), { signal: abort.signal });
      if (!res.ok) return { state: "failed" };
      const buffer = await res.arrayBuffer();
      if (buffer.byteLength > MAX_PREVIEW_BYTES) return { state: "tooLarge" };
      const text = new TextDecoder().decode(buffer);
      return text.includes("\0") ? { state: "binary" } : { state: "ready", text, bytes: buffer.byteLength };
    };
    load().then(
      (next) => !abort.signal.aborted && setContent(next),
      () => !abort.signal.aborted && setContent({ state: "failed" }),
    );
    return () => abort.abort();
  }, [file.attachment_id, tooLarge]);
  return content;
}

/** Only text and class names reach the page: the source is never parsed as markup. */
const render = (node: HastNode, key: number): ReactNode =>
  node.type === "text" ? (
    node.value
  ) : (
    <span key={key} className={node.properties?.className?.join(" ")}>
      {node.children.map(render)}
    </span>
  );

/** One row per line, so numbers stay beside their lines when these wrap. */
const Lines = memo(function Lines({ lines }: { lines: HastNode[][] }) {
  return lines.map((line, i) => (
    <div key={i} className="cv-line">
      <span className="cv-number" data-line={i + 1} aria-hidden="true" />
      <span className="cv-text">{line.length > 0 ? line.map(render) : <br />}</span>
    </div>
  ));
});

/** `runner.rs` → `RS`: the badge names the file type in a few letters. */
const extension = (name: string) => {
  const ext = /\.([a-z0-9]{1,6})$/i.exec(name)?.[1];
  return ext ? ext.toUpperCase() : null;
};

const isSvgFile = (file: Delivered) =>
  file.mime_type.split(";")[0].trim().toLowerCase() === "image/svg+xml" ||
  file.filename.toLowerCase().endsWith(".svg");

const isMarkdownFile = (file: Delivered) => {
  const mime = file.mime_type.split(";")[0].trim().toLowerCase();
  const name = file.filename.toLowerCase();
  return mime === "text/markdown" || name.endsWith(".md") || name.endsWith(".markdown");
};

function Viewer({ file, onClose }: { file: Delivered; onClose: () => void }) {
  const t = useT();
  const toast = useToast();
  const root = useRef<HTMLDivElement>(null);
  const look = useScopeLook();
  const content = useContent(file);
  const renderKind = isSvgFile(file) ? "svg" : isMarkdownFile(file) ? "markdown" : null;
  const [mode, setMode] = useState<"render" | "source">(renderKind ? "render" : "source");
  const [svgUrl, setSvgUrl] = useState<string | null>(null);
  const [svgFailed, setSvgFailed] = useState(false);
  const [wrap, setWrap] = useState(false);
  const [colored, setColored] = useState<HastNode[] | null>(null);
  const language = languageFor(file.filename);
  const ready = content.state === "ready" ? content : null;
  const source = useMemo(() => (ready ? displaySource(ready.text) : ""), [ready]);
  const skipped = useMemo(() => !!ready && skipHighlight(source, ready.bytes), [ready, source]);
  const lines = useMemo(() => (ready?.text ? splitLines(colored ?? [{ type: "text", value: source }]) : []), [ready, source, colored]);

  // SVG is rendered only via a Blob URL inside `<img>`, where browsers disable scripts and external loads.
  useEffect(() => {
    if (renderKind !== "svg" || !ready) return;
    setSvgFailed(false);
    const url = URL.createObjectURL(new Blob([ready.text], { type: "image/svg+xml" }));
    setSvgUrl(url);
    return () => {
      URL.revokeObjectURL(url);
      setSvgUrl(null);
    };
  }, [renderKind, ready]);

  // Plain text is shown at once; colors follow when the grammars have arrived.
  useEffect(() => {
    if (!ready || skipped || !language || mode !== "source") return;
    let open = true;
    import("./highlight").then(
      ({ highlight }) => open && setColored(highlight(source, language)),
      // Plain text is a fine preview too.
      () => {},
    );
    return () => {
      open = false;
    };
  }, [ready, source, skipped, language, mode]);

  useEffect(() => {
    const before = document.activeElement as HTMLElement | null;
    root.current?.focus();
    return () => before?.focus();
  }, []);

  useEffect(() => {
    // Captured so that Escape closes only the preview, not what lies under it.
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== "Escape" || lightboxOpen()) return;
      e.preventDefault();
      e.stopPropagation();
      onClose();
    };
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, [onClose]);

  const copy = async () => {
    try {
      // Absent outside secure contexts, which lands in `catch` too.
      await navigator.clipboard.writeText(ready!.text);
      toast(t("attachment.copied"));
    } catch {
      toast(t("msg.copyFailed"), "error");
    }
  };
  const download = (
    <a className="cv-btn" href={attachmentUrl(file.attachment_id)} download={file.filename}>
      <DownloadIcon size={15} />
      <span>{t("attachment.download")}</span>
    </a>
  );
  const notice = { loading: "attachment.loading", tooLarge: "attachment.tooLarge", binary: "attachment.binary", failed: "attachment.loadFailed" } as const;

  return (
    <motion.div
      ref={root}
      className="modal-backdrop cv-backdrop"
      {...look}
      role="dialog"
      aria-modal="true"
      aria-label={file.filename}
      tabIndex={-1}
      variants={modalBackdrop}
      initial="hidden"
      animate="shown"
      exit="exit"
      onClick={(e) => e.target === e.currentTarget && onClose()}
    >
      <motion.div className="modal cv-modal" ref={fromPress} variants={modalCard}>
        <div className="modal-head cv-head">
          <div className="cv-title">
            <span className="cv-lang-badge" title={language ?? undefined}>
              {extension(file.filename) ?? language ?? t("attachment.plainText")}
            </span>
            <h3 title={file.source_path ?? file.filename}>{(file.source_path ?? file.filename).split("/").filter(Boolean).join(" / ")}</h3>
            <div className="cv-meta tabular">
              {ready && <span>· {t("attachment.lines", { count: lines.length })}</span>}
              <span>· {formatBytes(ready?.bytes ?? file.size_bytes)}</span>
            </div>
          </div>
          <div className="cv-actions">
            {ready && (
              <>
                {renderKind && (
                  <div className="cv-mode-group" role="group">
                    <button type="button" className="cv-seg-btn" aria-pressed={mode === "render"} onClick={() => setMode("render")}>
                      {t(renderKind === "svg" ? "attachment.render" : "attachment.preview")}
                    </button>
                    <button type="button" className="cv-seg-btn" aria-pressed={mode === "source"} onClick={() => setMode("source")}>
                      {t("attachment.source")}
                    </button>
                  </div>
                )}
                {mode === "source" && (
                  <button type="button" className="cv-btn" aria-pressed={wrap} onClick={() => setWrap(!wrap)}>
                    <WrapIcon size={15} />
                    <span>{t("attachment.wrap")}</span>
                  </button>
                )}
                <button type="button" className="cv-btn" onClick={() => void copy()}>
                  <CopyIcon size={15} />
                  <span>{t("attachment.copyAll")}</span>
                </button>
              </>
            )}
            {download}
            <button type="button" className="icon-btn" onClick={onClose} aria-label={t("image.close")} title={t("image.close")}>
              <XIcon size={16} />
            </button>
          </div>
        </div>
        {mode === "source" && skipped && <div className="cv-note">{t("attachment.highlightSkipped")}</div>}
        {content.state === "ready" ? (
          mode === "render" && renderKind === "svg" ? (
            svgFailed ? (
              <div className="cv-empty" role="status">
                <p>{t("attachment.svgInvalid")}</p>
                <button type="button" className="cv-btn" onClick={() => setMode("source")}>
                  {t("attachment.source")}
                </button>
              </div>
            ) : (
              <div className="cv-scroll cv-svg-stage" tabIndex={0}>
                {svgUrl && <img src={svgUrl} alt={file.filename} onError={() => setSvgFailed(true)} />}
              </div>
            )
          ) : mode === "render" && renderKind === "markdown" ? (
            <div className="cv-scroll cv-md-stage" tabIndex={0}>
              <Markdown text={content.text} />
            </div>
          ) : (
            <div className="cv-scroll" tabIndex={0}>
              <div className={wrap ? "cv-body wrap" : "cv-body"} style={{ "--digits": String(lines.length).length } as CSSProperties}>
                <Lines lines={lines} />
              </div>
            </div>
          )
        ) : (
          <div className="cv-empty" role="status">
            <p>{t(notice[content.state])}</p>
            {content.state !== "loading" && download}
          </div>
        )}
      </motion.div>
    </motion.div>
  );
}

/** A text or code file with line numbers and highlighting. Its source is shown, never rendered. */
export function CodeViewer({ file, open, onClose }: { file: Delivered; open: boolean; onClose: () => void }) {
  return createPortal(<AnimatePresence>{open && <Viewer key="viewer" file={file} onClose={onClose} />}</AnimatePresence>, document.body);
}

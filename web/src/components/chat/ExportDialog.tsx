/** Export a conversation as Markdown or JSON (#72): opened by `/export` without a format. */
import { useEffect, useState } from "react";
import { AnimatePresence } from "motion/react";
import { errorText, sessions } from "../../api";
import { CopyIcon, DownloadIcon, Spinner } from "../../brand/Icons";
import { copyText, Modal } from "../common";
import { useToast } from "../common/Toast";
import { Checkbox, SegmentedControl } from "../ui";
import { useT } from "../../i18n";

const OPEN_EXPORT = "oort:open-export";

/** Opens the export dialog for a session (from anywhere). */
export function openExportDialog(sessionId: string, title: string) {
  window.dispatchEvent(new CustomEvent(OPEN_EXPORT, { detail: { sessionId, title } }));
}

/** Same file name rule as the server (`{sanitized-title}.md`). */
export function exportFileStem(title: string): string {
  const words = title.toLowerCase().match(/[\p{L}\p{N}]+/gu);
  return words?.join("-").slice(0, 80) || "conversation";
}

/** Downloads a same-origin URL without leaving the page. */
export function download(url: string) {
  const a = document.createElement("a");
  a.href = url;
  a.download = "";
  document.body.appendChild(a);
  a.click();
  a.remove();
}

/** Copies the whole conversation as Markdown; reports through a toast. */
export async function copyConversationMarkdown(
  sessionId: string,
  toast: ReturnType<typeof useToast>,
  t: ReturnType<typeof useT>,
  opts: { includeThinking?: boolean; includeTools?: boolean } = {},
) {
  try {
    await copyText(await sessions.exportMarkdown(sessionId, opts));
    toast(t("export.copied"));
  } catch (e) {
    toast(t("export.failed", { error: errorText(e) }), "error");
  }
}

/** Mounted once; listens for [`openExportDialog`]. */
export function ExportDialogHost() {
  const [target, setTarget] = useState<{ sessionId: string; title: string } | null>(null);
  useEffect(() => {
    const on = (e: Event) => setTarget((e as CustomEvent<{ sessionId: string; title: string }>).detail);
    window.addEventListener(OPEN_EXPORT, on);
    return () => window.removeEventListener(OPEN_EXPORT, on);
  }, []);
  return (
    <AnimatePresence>
      {target && <ExportDialog key={target.sessionId} {...target} onClose={() => setTarget(null)} />}
    </AnimatePresence>
  );
}

function ExportDialog({ sessionId, title, onClose }: { sessionId: string; title: string; onClose: () => void }) {
  const t = useT();
  const toast = useToast();
  const [format, setFormat] = useState<"md" | "json">("md");
  const [includeThinking, setThinking] = useState(false);
  const [includeTools, setTools] = useState(false);
  const [copying, setCopying] = useState(false);
  const ext = format === "md" ? ".md" : ".json";

  return (
    <Modal title={t("export.title")} subtitle={<span className="export-filename">{exportFileStem(title) + ext}</span>} onClose={onClose}>
      <div className="export-grid">
        <div className="export-field">
          <span className="export-label">{t("export.format")}</span>
          <SegmentedControl<"md" | "json">
            ariaLabel={t("export.format")}
            value={format}
            onChange={setFormat}
            options={[
              { value: "md", label: t("export.formatMd") },
              { value: "json", label: t("export.formatJson") },
            ]}
          />
        </div>
        {format === "md" && (
          <div className="export-field">
            <span className="export-label">{t("export.blocks")}</span>
            <div className="export-checks">
              <Checkbox checked={includeThinking} onChange={setThinking} label={t("export.thinking")} />
              <Checkbox checked={includeTools} onChange={setTools} label={t("export.tools")} />
            </div>
          </div>
        )}
      </div>
      <p className="export-hint">{t(format === "md" ? "export.hintMd" : "export.hintJson")}</p>
      <div className="modal-foot">
        {format === "md" && (
          <button
            type="button"
            className="btn"
            disabled={copying}
            onClick={async () => {
              setCopying(true);
              await copyConversationMarkdown(sessionId, toast, t, { includeThinking, includeTools });
              setCopying(false);
              onClose();
            }}
          >
            {copying ? <Spinner size={12} /> : <CopyIcon size={13} />}
            {t("export.copy")}
          </button>
        )}
        <button
          type="button"
          className="btn primary"
          onClick={() => {
            download(sessions.exportUrl(sessionId, { format, includeThinking, includeTools }));
            onClose();
          }}
        >
          <DownloadIcon size={13} />
          {t("export.download", { ext })}
        </button>
      </div>
    </Modal>
  );
}

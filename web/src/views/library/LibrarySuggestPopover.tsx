import { useState } from "react";
import { XIcon } from "../../brand/Icons";
import { useT } from "../../i18n";
import { NO_AUTOFILL_PROPS } from "../../lib/noAutofill";

interface Props {
  selection: string;
  lineRange?: { startLine?: number; endLine?: number };
  onSubmit: (note: string) => Promise<void>;
  onClose: () => void;
}

/** Inline suggest-edit popover reusing Canvas's `.canvas-annotate-popover` design. */
export function LibrarySuggestPopover({ selection, lineRange, onSubmit, onClose }: Props) {
  const t = useT();
  const [note, setNote] = useState("");
  const [sending, setSending] = useState(false);
  const rangeTag = lineRange?.startLine
    ? lineRange.endLine && lineRange.endLine !== lineRange.startLine
      ? `L${lineRange.startLine}-L${lineRange.endLine}`
      : `L${lineRange.startLine}`
    : null;

  const send = async () => {
    if (!note.trim() || sending) return;
    setSending(true);
    try {
      await onSubmit(note);
      onClose();
    } finally {
      setSending(false);
    }
  };

  return (
    <div className="canvas-annotate-popover" role="dialog" aria-label={t("canvas.suggestTitle")}>
      <div className="canvas-annotate-head">
        <span className="canvas-annotate-target" title={selection}>
          {rangeTag ? `${t("canvas.suggestTitle")} · ${rangeTag}` : t("canvas.suggestTitle")}
        </span>
        <button type="button" className="insp-icon" aria-label={t("common.close")} onClick={onClose}>
          <XIcon size={13} />
        </button>
      </div>
      <blockquote className="canvas-annotate-quote">{selection}</blockquote>
      <textarea
        autoFocus
        {...NO_AUTOFILL_PROPS}
        className="canvas-annotate-input"
        rows={2}
        value={note}
        placeholder={t("canvas.suggestPlaceholder")}
        disabled={sending}
        onChange={(e) => setNote(e.target.value)}
        onKeyDown={(e) => {
          if (e.key === "Escape") onClose();
          if ((e.metaKey || e.ctrlKey) && e.key === "Enter") {
            e.preventDefault();
            void send();
          }
        }}
      />
      <div className="canvas-annotate-actions">
        <button type="button" className="btn ghost small" onClick={onClose}>
          {t("common.cancel")}
        </button>
        <button
          type="button"
          className="btn primary small"
          disabled={sending || !note.trim()}
          onClick={() => void send()}
        >
          {t("canvas.annotateSend")}
        </button>
      </div>
    </div>
  );
}

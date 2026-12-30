import { motion } from "motion/react";
import { useState } from "react";
import { XIcon } from "../../brand/Icons";
import { useT } from "../../i18n";
import { popover } from "../../lib/motion";
import { NO_AUTOFILL_PROPS } from "../../lib/noAutofill";

interface Props {
  title: string;
  /** What the note is about, in the head; the title when left out. */
  target?: string;
  /** Hint of the head: the whole of what was picked. */
  hint?: string;
  quote?: string;
  snippet?: string;
  placeholder: string;
  /** False keeps the note open: it could not be sent. */
  onSubmit: (note: string) => Promise<boolean | void>;
  onClose: () => void;
}

/** A note to the agent about one element or passage; rises from the bottom of its stage. Goes in an `AnimatePresence`. */
export function AnnotatePopover({ title, target, hint, quote, snippet, placeholder, onSubmit, onClose }: Props) {
  const t = useT();
  const [note, setNote] = useState("");
  const [sending, setSending] = useState(false);

  const send = async () => {
    if (!note.trim() || sending) return;
    setSending(true);
    try {
      if ((await onSubmit(note)) !== false) onClose();
    } finally {
      setSending(false);
    }
  };

  return (
    <motion.div
      className="canvas-annotate-popover"
      role="dialog"
      aria-label={title}
      variants={popover("bottom")}
      initial="hidden"
      animate="shown"
      exit="exit"
    >
      <div className="canvas-annotate-head">
        <span className="canvas-annotate-target" title={hint}>
          {target ?? title}
        </span>
        <button type="button" className="insp-icon" aria-label={t("common.close")} onClick={onClose}>
          <XIcon size={13} />
        </button>
      </div>
      {quote && <blockquote className="canvas-annotate-quote">{quote}</blockquote>}
      {snippet && <code className="canvas-annotate-snippet">{snippet}</code>}
      <textarea
        autoFocus
        {...NO_AUTOFILL_PROPS}
        className="canvas-annotate-input"
        rows={2}
        value={note}
        placeholder={placeholder}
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
        <button type="button" className="btn primary small" disabled={sending || !note.trim()} onClick={() => void send()}>
          {t("canvas.annotateSend")}
        </button>
      </div>
    </motion.div>
  );
}

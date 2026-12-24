import { motion } from "motion/react";
import { useEffect } from "react";
import { useT } from "../../i18n";
import { backdrop, dialog } from "../../lib/motion";
import { fromPress } from "../../lib/press";
import { navigate } from "../../hooks/useHashRoute";
import { XIcon } from "../../brand/Icons";
import { sessionModeLabel } from "./MentionPicker";
import { parseReferencedSessions, type ReferencedSessionMention } from "./sessionMention";

export { parseReferencedSessions, type ReferencedSessionMention };

export function SessionMentionChip({
  mention,
  onClick,
}: {
  mention: ReferencedSessionMention;
  onClick: () => void;
}) {
  const t = useT();
  const modeText = sessionModeLabel(t, mention.mode);
  return (
    <button
      type="button"
      className="mention-chip mention-chip-session"
      title={`${t("thread.referencedSession")}: ${mention.title} (${modeText})`}
      onClick={onClick}
    >
      <span>@session: {mention.title}</span>
      <span className="mention-chip-sep">·</span>
      <span className="mention-chip-mode">{modeText}</span>
    </button>
  );
}

export function SessionMentionPreviewModal({
  mention,
  onClose,
}: {
  mention: ReferencedSessionMention;
  onClose: () => void;
}) {
  const t = useT();
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") onClose();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [onClose]);

  return (
    <motion.div className="session-mention-backdrop" variants={backdrop} initial="hidden" animate="shown" exit="exit" role="dialog" aria-modal="true" aria-label={t("thread.sessionPreviewTitle")} onClick={onClose}>
      <motion.div className="session-mention-modal" ref={fromPress} variants={dialog} onClick={(e) => e.stopPropagation()}>
        <div className="session-mention-modal-head">
          <div className="session-mention-modal-title-wrap">
            <h3 className="session-mention-modal-title">{mention.title}</h3>
            <div className="session-mention-modal-meta">
              <span className="mcp-badge-server accent">{sessionModeLabel(t, mention.mode)}</span>
              {mention.updatedAt && (
                <span className="muted">{t("thread.sessionUpdated", { date: mention.updatedAt })}</span>
              )}
            </div>
          </div>
          <button type="button" className="mcp-prompt-popover-close" aria-label={t("common.close")} onClick={onClose}>
            <XIcon size={15} />
          </button>
        </div>
        <pre className="session-mention-modal-body">{mention.body}</pre>
        <div className="session-mention-modal-foot">
          <button type="button" className="btn ghost sm" onClick={onClose}>
            {t("common.close")}
          </button>
          <button
            type="button"
            className="btn primary sm"
            onClick={() => {
              onClose();
              navigate("chat", mention.id);
            }}
          >
            {t("thread.openSession")}
          </button>
        </div>
      </motion.div>
    </motion.div>
  );
}

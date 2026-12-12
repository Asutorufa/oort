import { AnimatePresence, motion } from "motion/react";
import { ArrowUpIcon } from "../../brand/Icons";
import { useT } from "../../i18n";
import { collapse } from "../../lib/motion";

/**
 * Messages sent while the agent works, waiting to be taken in (oldest first). `onShowApproval`:
 * they are held by an unanswered approval, and this brings its card into view.
 */
export function QueuedBar({ queued, onShowApproval }: { queued: string[]; onShowApproval?: () => void }) {
  const t = useT();
  return (
    <AnimatePresence initial={false}>
      {queued.length > 0 && (
        <motion.ul key="queued" className="queued-bar" aria-label={t("composer.queuedList")} variants={collapse} initial="closed" animate="open" exit="closed">
          {queued.map((text, i) => (
            <li key={`${i}:${text}`}>
              <span className="queued-label">{t("composer.queued")}</span>
              <span className="queued-preview">{text.trim() || t("composer.queuedAttachment")}</span>
              {i === 0 && onShowApproval && (
                <button type="button" className="queued-reason" onClick={onShowApproval}>
                  {t("composer.queuedApproval")}
                  <ArrowUpIcon size={12} />
                </button>
              )}
            </li>
          ))}
        </motion.ul>
      )}
    </AnimatePresence>
  );
}

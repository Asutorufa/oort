import { AnimatePresence, motion } from "motion/react";
import { useT } from "../../i18n";
import { collapse } from "../../lib/motion";

/** Messages sent while the agent works, waiting to be taken in (oldest first). */
export function QueuedBar({ queued }: { queued: string[] }) {
  const t = useT();
  return (
    <AnimatePresence initial={false}>
      {queued.length > 0 && (
        <motion.ul key="queued" className="queued-bar" aria-label={t("composer.queuedList")} variants={collapse} initial="closed" animate="open" exit="closed">
          {queued.map((text, i) => (
            <li key={`${i}:${text}`}>
              <span className="queued-label">{t("composer.queued")}</span>
              <span className="queued-preview">{text.trim() || t("composer.queuedAttachment")}</span>
            </li>
          ))}
        </motion.ul>
      )}
    </AnimatePresence>
  );
}

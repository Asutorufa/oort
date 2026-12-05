import { AnimatePresence, motion, type Variants } from "motion/react";
import { useEffect, type ReactNode } from "react";
import { createPortal } from "react-dom";
import { XIcon } from "../../brand/Icons";
import { useT } from "../../i18n";
import { backdrop, spring } from "../../lib/motion";

const sheet: Variants = {
  hidden: { y: "100%" },
  shown: { y: 0, transition: spring },
  exit: { y: "100%", transition: { duration: 0.18, ease: "easeIn" } },
};

/** A phone bottom sheet: title row, then the caller's content; closes on the backdrop and Escape. */
export function BottomSheet({ open, onClose, title, badge, children }: { open: boolean; onClose: () => void; title: string; badge?: ReactNode; children: ReactNode }) {
  const t = useT();
  useEffect(() => {
    if (!open) return;
    const onKey = (e: KeyboardEvent) => e.key === "Escape" && onClose();
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [open, onClose]);
  return createPortal(
    <AnimatePresence>
      {open && (
        <motion.div key="sheet" className="sheet-backdrop" variants={backdrop} initial="hidden" animate="shown" exit="exit" onClick={onClose}>
          <motion.section variants={sheet} className="sheet" role="dialog" aria-modal="true" aria-label={title} onClick={(e) => e.stopPropagation()}>
            <span className="sheet-handle" aria-hidden="true" />
            <div className="sheet-head">
              <h2>{title}</h2>
              {badge}
              <button type="button" className="sheet-close" onClick={onClose} aria-label={t("common.close")}>
                <XIcon size={16} />
              </button>
            </div>
            {children}
          </motion.section>
        </motion.div>
      )}
    </AnimatePresence>,
    document.body,
  );
}

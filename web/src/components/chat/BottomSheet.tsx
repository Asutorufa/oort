import { AnimatePresence, motion } from "motion/react";
import { useEffect, type ReactNode } from "react";
import { createPortal } from "react-dom";
import { XIcon } from "../../brand/Icons";
import { useT } from "../../i18n";
import { sheet, sheetBackdrop } from "../../lib/motion";
import { useScopeLook } from "../../theme/ThemeProvider";

/** A phone bottom sheet: title row, then the caller's content; closes on the backdrop and Escape. */
export function BottomSheet({ open, onClose, title, badge, children }: { open: boolean; onClose: () => void; title: string; badge?: ReactNode; children: ReactNode }) {
  const t = useT();
  const look = useScopeLook();
  useEffect(() => {
    if (!open) return;
    const onKey = (e: KeyboardEvent) => e.key === "Escape" && onClose();
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [open, onClose]);
  return createPortal(
    <AnimatePresence>
      {open && (
        <motion.div key="sheet" className="sheet-backdrop" variants={sheetBackdrop} initial="hidden" animate="shown" exit="exit" onClick={onClose}>
          <motion.section variants={sheet} className="sheet" role="dialog" aria-modal="true" aria-label={title} {...look} onClick={(e) => e.stopPropagation()}>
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

// Header note of a live canvas: the file it follows, a pulse when it reloads, and why it
// could not be read.
import { AnimatePresence, motion } from "motion/react";
import { useT } from "../../i18n";
import { fade } from "../../lib/motion";
import type { LiveFileState } from "./useLiveCanvasFile";

export function LiveFileNote({ state }: { state: LiveFileState }) {
  const t = useT();
  const error = state.error ? t("canvas.liveFileError", { path: state.shownPath, error: state.error }) : null;
  return (
    <span className={`canvas-meta-note live ${error ? "error-text" : ""}`} title={error ?? t("canvas.liveFileHint")}>
      <AnimatePresence mode="wait" initial={false}>
        <motion.span key={state.updatedAt ?? 0} initial={{ opacity: 0.35 }} animate={{ opacity: 1 }} exit={{ opacity: 0.35 }} transition={fade}>
          {t("canvas.liveFile", { path: state.shownPath })}
        </motion.span>
      </AnimatePresence>
    </span>
  );
}

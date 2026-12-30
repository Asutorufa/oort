// Header note of a live canvas: the file it follows, which dims for a moment when it reloads, and why it
// could not be read.
import { AnimatePresence, motion } from "motion/react";
import { useT } from "../../i18n";
import { fade } from "../../lib/motion";
import type { LiveFileState } from "./useLiveCanvasFile";

export function LiveFileNote({ state }: { state: LiveFileState }) {
  const t = useT();
  const label = t("canvas.liveFile", { path: state.shownPath });
  const error = state.error ? t("canvas.liveFileError", { path: state.shownPath, error: state.error }) : null;
  return (
    <span className={`canvas-live-note ${error ? "error" : ""}`} role="img" aria-label={error ?? label} title={error ?? `${label} — ${t("canvas.liveFileHint")}`}>
      <AnimatePresence mode="wait" initial={false}>
        <motion.span key={state.updatedAt ?? 0} initial={{ opacity: 0.35 }} animate={{ opacity: 1 }} exit={{ opacity: 0.35 }} transition={fade}>
          <i />
          <span>{state.shownPath}</span>
        </motion.span>
      </AnimatePresence>
    </span>
  );
}

import { motion, useReducedMotion } from "motion/react";
import { useT } from "../../i18n";
import { snappy, tap } from "../../lib/motion";
import { setAdvanced, useUiMode } from "../../lib/uiMode";

/**
 * The chat header's Advanced toggle (#255). Shown only in Everyday mode: Workbench keeps its
 * header exactly as it was. Switching modes lives in the sidebar footer, Settings → General
 * and the command palette.
 */
export function EverydayHeaderControls() {
  const t = useT();
  const { mode, advanced } = useUiMode();
  const reduced = useReducedMotion() ?? false;
  if (mode !== "everyday") return null;
  return (
    <div className="ev-head-controls">
      <motion.button
        type="button"
        whileTap={tap}
        className={`btn ghost small ev-advanced ${advanced ? "on" : ""}`}
        aria-pressed={advanced}
        title={t("everyday.advancedHint")}
        onClick={() => setAdvanced(!advanced)}
      >
        {/* The dot pops when it lights up. */}
        <motion.span key={String(advanced)} className="ev-adv-dot" aria-hidden="true" initial={reduced ? false : { scale: 0.4 }} animate={{ scale: 1, transition: snappy }} />
        {t("everyday.advanced")}
      </motion.button>
    </div>
  );
}
